use super::*;

// One transform table fits even a WebGL2 uniform block. Short runs use the
// individual meshes so a sparse view doesn't upload a table for every part.
pub const PAGE_SIZE: usize = 64;
pub const MIN_RUN: usize = 16;
pub(super) const TABLE_BYTES: u64 = INSTANCE_STRIDE * PAGE_SIZE as u64;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct PageVertex {
    vertex: Vertex,
    slot: u32,
}

pub(super) const fn page_layout() -> wgpu::VertexBufferLayout<'static> {
    const ATTRS: [wgpu::VertexAttribute; 3] =
        wgpu::vertex_attr_array![0=>Float32x2,1=>Float32x2,7=>Uint32];
    wgpu::VertexBufferLayout {
        array_stride: size_of::<PageVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &ATTRS,
    }
}

pub(super) struct MeshPage {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    first: u32,
    starts: Vec<u32>,
    deforms: std::ops::Range<u64>,
}

pub(super) fn table_binding(
    device: &wgpu::Device,
    pipelines: &Pipelines,
    buffer: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Mesh transforms"),
        layout: &pipelines.table_layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 2,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer,
                offset: 0,
                size: std::num::NonZeroU64::new(TABLE_BYTES),
            }),
        }],
    })
}

impl WgpuRenderer {
    // A page has the exact vertex order of a contiguous slice of the deform
    // atlas. Retained meshes may have moved independently during a rebuild.
    pub(crate) fn pack_page(
        &mut self,
        first: u32,
        meshes: impl Iterator<Item = catchlight_core::Mesh>,
    ) {
        let Some(head) = self.mesh_buffers.get(first as usize) else {
            return;
        };
        let start = head.deform_offset;
        let mut end = start;
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        let mut starts = vec![0];
        for (slot, mesh) in meshes.enumerate() {
            let Some(buf) = self.mesh_buffers.get(first as usize + slot) else {
                return;
            };
            if slot >= PAGE_SIZE
                || vertices.len() + mesh.vertices.len() > u16::MAX as usize
                || buf.deform_offset != end
                || buf.vert_count as usize != mesh.vertices.len()
            {
                return;
            }
            let base = vertices.len() as u32;
            end += buf.deform_size;
            vertices.extend(mesh_vertices(&mesh).map(|vertex| PageVertex {
                vertex,
                slot: slot as u32,
            }));
            indices.extend(
                mesh.indices
                    .iter_u32()
                    .take(buf.num_indices as usize)
                    .map(|i| (base + i) as u16),
            );
            starts.push(indices.len() as u32);
        }
        let count = starts.len() - 1;
        if count < MIN_RUN || indices.is_empty() {
            return;
        }
        let page = MeshPage {
            first,
            starts,
            deforms: start..end,
            vertices: self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("Mesh page vertices"),
                    contents: bytemuck::cast_slice(&vertices),
                    usage: wgpu::BufferUsages::VERTEX,
                }),
            indices: self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("Mesh page indices"),
                    contents: bytemuck::cast_slice(&indices),
                    usage: wgpu::BufferUsages::INDEX,
                }),
        };
        for i in 0..count {
            self.page_of_mesh
                .insert(first as usize + i, self.pages.len());
        }
        self.pages.push(page);
    }

    pub(super) fn batch_length(&self, draws: &[PreparedPartDraw], slots: &[usize]) -> usize {
        let first = draws[slots[0]];
        if slots.len() < MIN_RUN || first.draw.blend_mode != BlendMode::Normal {
            return 1;
        }
        let id = first.draw.mesh_id;
        let Some(&index) = self.page_of_mesh.get(id as usize) else {
            return 1;
        };
        let page = &self.pages[index];
        let remaining = page.starts.len() - 1 - (id - page.first) as usize;
        let len = slots
            .iter()
            .take(remaining)
            .enumerate()
            .take_while(|&(i, &slot)| {
                let p = draws[slot];
                p.draw.mesh_id == id + i as u32
                    && p.draw.blend_mode == BlendMode::Normal
                    && p.draw.albedo == first.draw.albedo
                    && p.part_uniform_offset == first.part_uniform_offset
            })
            .count();
        if len >= MIN_RUN { len } else { 1 }
    }

    pub(super) fn draw_batch(
        &mut self,
        pass: &mut wgpu::RenderPass<'_>,
        draws: &[PreparedPartDraw],
        slots: &[usize],
    ) {
        let id = draws[slots[0]].draw.mesh_id;
        let Some(&index) = self.page_of_mesh.get(id as usize) else {
            return;
        };
        let start = (id - self.pages[index].first) as usize;
        let mut transforms = std::mem::take(&mut self.instance_scratch);
        transforms.clear();
        transforms.extend(
            slots
                .iter()
                .map(|&i| InstanceRaw::from_transform(draws[i].draw.transform)),
        );
        let offset = self
            .instances
            .reserve_aligned(TABLE_BYTES, self.table_alignment);
        self.frame_stats.instance_slots_reserved += slots.len() as u32;
        self.write_instances(offset + start as u64 * INSTANCE_STRIDE, &transforms);
        self.instance_scratch = transforms;
        let page = &self.pages[index];
        let base = self.deform_recording_base;
        pass.set_bind_group(3, &self.table_binding, &[offset as u32]);
        pass.set_vertex_buffer(0, page.vertices.slice(..));
        pass.set_vertex_buffer(
            1,
            self.deform_buffer
                .slice(base + page.deforms.start..base + page.deforms.end),
        );
        pass.set_index_buffer(page.indices.slice(..), wgpu::IndexFormat::Uint16);
        pass.draw_indexed(
            page.starts[start]..page.starts[start + slots.len()],
            0,
            0..1,
        );
        self.frame_draw_calls.fetch_add(1, Ordering::Relaxed);
    }
}

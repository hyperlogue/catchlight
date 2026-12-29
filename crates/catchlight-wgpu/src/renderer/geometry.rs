//! The resident meshes of one model, in one vertex and one index buffer.

use super::table::PAGE;
use super::{Aabb2, MeshError, WgpuRenderer};
use catchlight_core::UvCrop;
use catchlight_core::formats::clm::{ClmIndices, ClmMesh};
use glam::Vec2;
use std::ops::Range;
use wgpu::util::DeviceExt as _;

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct Vertex {
    position: Vec2,
    uv: Vec2,
    /// Place in its page of the part table.
    part: u32,
}

/// The static vertices, then the deform of each.
pub(super) const VERTEX_LAYOUTS: [Option<wgpu::VertexBufferLayout<'static>>; 2] = {
    const REST: [wgpu::VertexAttribute; 3] =
        wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Uint32];
    const DEFORM: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![3 => Float32x2];
    [
        Some(wgpu::VertexBufferLayout {
            array_stride: size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &REST,
        }),
        Some(wgpu::VertexBufferLayout {
            array_stride: size_of::<Vec2>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &DEFORM,
        }),
    ]
};

/// A mesh to make resident.
#[derive(Clone, Copy)]
pub struct MeshSource<'a> {
    pub slot: u32,
    pub mesh: &'a ClmMesh,
    /// Moves the UVs onto the texture's alpha crop.
    pub uv_crop: Option<UvCrop>,
    /// Whether `slot` holds something else, or nothing, so far.
    pub fresh: bool,
}

/// Where a mesh lies in the buffers.
#[derive(Clone, Debug)]
pub(super) struct MeshRange {
    pub(super) vertices: Range<usize>,
    pub(super) indices: Range<u32>,
    /// None for a mesh without vertices.
    pub(super) bounds: Option<Aabb2>,
}

pub(super) struct Geometry {
    pub(super) vertices: wgpu::Buffer,
    pub(super) indices: wgpu::Buffer,
    meshes: Vec<Option<MeshRange>>,
    vertex_count: usize,
}

impl Geometry {
    pub(super) fn empty(device: &wgpu::Device) -> Self {
        Self::upload(device, Staged::default())
    }

    fn upload(device: &wgpu::Device, mut staged: Staged) -> Self {
        let vertex_count = staged.vertices.len();
        // A buffer cannot be empty.
        if staged.vertices.is_empty() {
            staged.vertices.push(bytemuck::Zeroable::zeroed());
        }
        if staged.indices.is_empty() {
            staged.indices.push(0);
        }
        let buffer = |label, contents, usage| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage: usage | wgpu::BufferUsages::COPY_DST,
            })
        };
        Self {
            vertices: buffer(
                "Mesh vertices",
                bytemuck::cast_slice(&staged.vertices),
                wgpu::BufferUsages::VERTEX,
            ),
            indices: buffer(
                "Mesh indices",
                bytemuck::cast_slice(&staged.indices),
                wgpu::BufferUsages::INDEX,
            ),
            meshes: staged.meshes,
            vertex_count,
        }
    }

    pub(super) fn mesh(&self, slot: u32) -> Option<&MeshRange> {
        self.meshes.get(slot as usize)?.as_ref()
    }

    /// One past the last slot.
    pub(super) const fn slots(&self) -> usize {
        self.meshes.len()
    }

    pub(super) fn live(&self) -> usize {
        self.meshes.iter().flatten().count()
    }

    pub(super) const fn vertex_count(&self) -> usize {
        self.vertex_count
    }

    /// Whether `sources` lie exactly where the resident meshes do.
    fn fits(&self, sources: &[MeshSource<'_>]) -> bool {
        sources.len() == self.live()
            && sources.iter().all(|source| {
                self.mesh(source.slot).is_some_and(|mesh| {
                    mesh.vertices.len() == source.mesh.vertex_count()
                        && mesh.indices.len() == whole_triangles(&source.mesh.indices)
                })
            })
    }

    fn rewrite(&mut self, queue: &wgpu::Queue, source: MeshSource<'_>) -> Result<(), MeshError> {
        let Some(old) = self.mesh(source.slot).cloned() else {
            return Ok(());
        };
        let mut staged = Staged {
            first_vertex: old.vertices.start,
            first_index: old.indices.start,
            ..Staged::default()
        };
        staged.push(source)?;
        let at = |start: usize, stride: usize| (start * stride) as u64;
        queue.write_buffer(
            &self.vertices,
            at(old.vertices.start, size_of::<Vertex>()),
            bytemuck::cast_slice(&staged.vertices),
        );
        queue.write_buffer(
            &self.indices,
            at(old.indices.start as usize, size_of::<u32>()),
            bytemuck::cast_slice(&staged.indices),
        );
        self.meshes[source.slot as usize] = staged.meshes.pop().flatten();
        Ok(())
    }
}

/// Meshes on their way to the GPU.
#[derive(Default)]
struct Staged {
    vertices: Vec<Vertex>,
    indices: Vec<u32>,
    meshes: Vec<Option<MeshRange>>,
    /// Where the first of them goes.
    first_vertex: usize,
    first_index: u32,
}

impl Staged {
    /// Missing UVs become zeros and a trailing partial triangle is ignored,
    /// matching the importer.
    fn push(&mut self, source: MeshSource<'_>) -> Result<(), MeshError> {
        let MeshSource {
            slot,
            mesh,
            uv_crop,
            ..
        } = source;
        let positions = mesh.verts.as_chunks::<2>().0;
        let uvs = mesh.uvs.as_chunks::<2>().0;
        if !uvs.is_empty() && positions.len() != uvs.len() {
            return Err(MeshError::VertexUvMismatch {
                mesh_id: slot,
                vertices: positions.len(),
                uvs: uvs.len(),
            });
        }
        if let Some(index) = indices(&mesh.indices).find(|&i| i as usize >= positions.len()) {
            return Err(MeshError::IndexOutOfBounds {
                mesh_id: slot,
                index,
                vertices: positions.len(),
            });
        }

        let start = self.first_vertex + self.vertices.len();
        let first_index = self.first_index + self.indices.len() as u32;
        let origin = Vec2::from_array(mesh.origin);
        let mut bounds: Option<Aabb2> = None;
        let uvs = uvs.iter().map(|&uv| {
            let uv = Vec2::from_array(uv);
            uv_crop.map_or(uv, |crop| crop.map(uv))
        });
        self.vertices.extend(
            positions
                .iter()
                .zip(uvs.chain(std::iter::repeat(Vec2::ZERO)))
                .map(|(&position, uv)| {
                    let position = Vec2::from_array(position) - origin;
                    let sole = Aabb2::point(position);
                    bounds = Some(bounds.map_or(sole, |all| all.with(position)));
                    Vertex {
                        position,
                        uv,
                        part: slot % PAGE as u32,
                    }
                }),
        );
        self.indices.extend(
            indices(&mesh.indices)
                .take(whole_triangles(&mesh.indices))
                .map(|i| start as u32 + i),
        );
        self.meshes.push(Some(MeshRange {
            vertices: start..self.first_vertex + self.vertices.len(),
            indices: first_index..self.first_index + self.indices.len() as u32,
            bounds,
        }));
        Ok(())
    }
}

fn indices(indices: &ClmIndices) -> impl Iterator<Item = u32> {
    let (short, long): (&[u16], &[u32]) = match indices {
        ClmIndices::U16(short) => (short, &[]),
        ClmIndices::U32(long) => (&[], long),
    };
    short
        .iter()
        .map(|&i| u32::from(i))
        .chain(long.iter().copied())
}

const fn whole_triangles(indices: &ClmIndices) -> usize {
    let count = match indices {
        ClmIndices::U16(short) => short.len(),
        ClmIndices::U32(long) => long.len(),
    };
    count - count % 3
}

impl WgpuRenderer {
    /// Makes `sources`, in slot order, the resident meshes and returns those
    /// refused. `same_model` when slots name the parts they did, so deforms
    /// already staged for a puppet stay drawable.
    pub(crate) fn set_meshes(
        &mut self,
        sources: &[MeshSource<'_>],
        same_model: bool,
    ) -> Vec<MeshError> {
        let mut refused = Vec::new();
        if self.geometry.fits(sources) {
            for &source in sources.iter().filter(|s| s.fresh) {
                if let Err(error) = self.geometry.rewrite(&self.queue, source) {
                    self.geometry.meshes[source.slot as usize] = None;
                    refused.push(error);
                }
            }
            self.deforms.recheck();
            return refused;
        }

        let mut staged = Staged::default();
        for &source in sources {
            staged.meshes.resize_with(source.slot as usize, || None);
            refused.extend(staged.push(source).err());
        }
        let geometry = Geometry::upload(&self.device, staged);
        let kept = same_model.then_some(&self.geometry);
        self.deforms.lay_out(&self.device, kept, &geometry);
        self.geometry = geometry;
        refused
    }

    /// Drops every mesh, as a rebuild that keeps none does.
    #[doc(hidden)]
    pub fn clear_meshes(&mut self) {
        self.set_meshes(&[], false);
    }

    #[doc(hidden)]
    pub fn live_mesh_slots(&self) -> usize {
        self.geometry.live()
    }
}

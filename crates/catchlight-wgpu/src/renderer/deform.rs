//! Every puppet's deforms, in one vertex buffer.

use super::geometry::{Geometry, MeshRange};
use super::{RendererError, RendererResult, WgpuRenderer};
use catchlight_core::sort_by_rank;
use glam::Vec2;
use std::ops::Range;

/// One puppet's copy of the cache's mesh layout in the deform atlas, so
/// puppets sharing a [`crate::RenderCache`] do not overwrite each other's
/// deforms within one submit. Only the renderer that issued it accepts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeformSet {
    renderer: u64,
    index: u32,
}

impl DeformSet {
    #[doc(hidden)]
    #[must_use]
    pub const fn index(self) -> u32 {
        self.index
    }
}

/// What a set holds for one mesh.
#[derive(Clone, Copy, Default)]
struct Staged {
    /// Of the `Deform` staged last. None compares the offsets themselves.
    generation: Option<u64>,
    /// Whether a deform is staged; without one the offsets are zeros.
    moves: bool,
    /// Greatest absolute component. Deforms are added in the mesh's space, so
    /// growing its bounds by this much holds the deformed mesh.
    reach: f32,
    /// Whether the buffer lacks what the mirror holds.
    pending: bool,
    named: bool,
}

#[derive(Default)]
struct Set {
    live: bool,
    /// Holds what an earlier puppet left behind.
    stale: bool,
    /// By mesh slot.
    meshes: Vec<Staged>,
}

pub(super) struct Deforms {
    pub(super) buffer: wgpu::Buffer,
    /// What the buffer is to hold: a copy of the mesh layout for each set.
    mirror: Vec<Vec2>,
    /// Vertices from one set to the next.
    stride: usize,
    /// Slot 0 is [`WgpuRenderer::first_deform_set`].
    sets: Vec<Set>,
    free: Vec<u32>,
    /// Of the mirror, for the next upload.
    writes: Vec<Range<usize>>,
}

const OFFSET: usize = size_of::<Vec2>();

fn create_buffer(device: &wgpu::Device, vertices: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Deforms"),
        size: (vertices.max(1) * OFFSET) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

impl Deforms {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        Self {
            buffer: create_buffer(device, 0),
            mirror: Vec::new(),
            stride: 0,
            sets: vec![Set {
                live: true,
                ..Set::default()
            }],
            free: Vec::new(),
            writes: Vec::new(),
        }
    }

    const fn place(&self, set: u32, mesh: &MeshRange) -> Range<usize> {
        let base = set as usize * self.stride;
        base + mesh.vertices.start..base + mesh.vertices.end
    }

    /// `set`'s copy of the mesh layout, to bind beside the static vertices.
    pub(super) fn slice(&self, set: u32) -> wgpu::BufferSlice<'_> {
        let base = set as usize * self.stride;
        self.buffer.slice((base * OFFSET) as u64..)
    }

    /// By how much `set` can move a vertex of `slot`, per axis.
    pub(super) fn reach(&self, set: u32, slot: u32) -> f32 {
        self.sets
            .get(set as usize)
            .and_then(|set| set.meshes.get(slot as usize))
            .map_or(0.0, |staged| staged.reach)
    }

    /// A model rebuild restarts the generations deforms count, so compare
    /// offsets once instead.
    pub(super) fn recheck(&mut self) {
        for staged in self.sets.iter_mut().flat_map(|set| &mut set.meshes) {
            staged.generation = None;
        }
    }

    /// Moves to a new mesh layout. `kept` is the old one when its slots name
    /// the same parts: a second puppet's activation can come after the first
    /// one's list was collected, and that pose stays drawable.
    pub(super) fn lay_out(
        &mut self,
        device: &wgpu::Device,
        kept: Option<&Geometry>,
        geometry: &Geometry,
    ) {
        let old = std::mem::take(&mut self.mirror);
        let old_stride = std::mem::replace(&mut self.stride, geometry.vertex_count());
        // A new buffer holds zeros.
        self.buffer = create_buffer(device, self.stride * self.sets.len());
        self.mirror
            .resize(self.stride * self.sets.len(), Vec2::ZERO);
        for index in 0..self.sets.len() {
            let set = &mut self.sets[index];
            let stale = std::mem::take(&mut set.stale);
            let before = std::mem::take(&mut set.meshes);
            set.meshes.resize(geometry.slots(), Staged::default());
            let Some(kept) = kept.filter(|_| !stale) else {
                continue;
            };
            for (slot, staged) in before.into_iter().enumerate().filter(|(_, s)| s.moves) {
                let (Some(from), Some(to)) = (kept.mesh(slot as u32), geometry.mesh(slot as u32))
                else {
                    continue;
                };
                let from = index * old_stride + from.vertices.start..;
                let to = self.place(index as u32, to);
                let count = to.len();
                self.mirror[to].copy_from_slice(&old[from][..count]);
                self.sets[index].meshes[slot] = Staged {
                    generation: None,
                    pending: true,
                    ..staged
                };
            }
        }
    }

    fn acquire(&mut self) -> u32 {
        let set = Set {
            live: true,
            stale: true,
            meshes: Vec::new(),
        };
        if let Some(index) = self.free.pop() {
            self.sets[index as usize] = set;
            return index;
        }
        self.sets.push(Set {
            stale: false,
            ..set
        });
        self.sets.len() as u32 - 1
    }

    fn release(&mut self, index: u32) {
        if index != 0
            && let Some(set) = self.sets.get_mut(index as usize)
            && std::mem::take(&mut set.live)
        {
            self.free.push(index);
        }
    }

    /// Room for every set acquired so far.
    fn grow(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) -> bool {
        let needed = self.stride * self.sets.len();
        if self.mirror.len() >= needed {
            return false;
        }
        let sets = self.sets.len().next_power_of_two();
        self.mirror.resize(self.stride * sets, Vec2::ZERO);
        self.buffer = create_buffer(device, self.mirror.len());
        queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(&self.mirror));
        true
    }

    /// Stages what `set`'s puppet moves; every other mesh returns to rest.
    /// Each item is a mesh slot, its deform's generation, the offsets and the
    /// greatest absolute component among them.
    fn stage<'a>(
        &mut self,
        index: u32,
        geometry: &Geometry,
        moving: impl Iterator<Item = (u32, u64, &'a [Vec2], f32)>,
    ) {
        let base = index as usize * self.stride;
        let Some(set) = self.sets.get_mut(index as usize).filter(|set| set.live) else {
            tracing::warn!(set = index, "deforms for a set that is not in use");
            return;
        };
        let stale = std::mem::take(&mut set.stale);
        if stale {
            self.mirror[base..base + self.stride].fill(Vec2::ZERO);
            set.meshes.clear();
        }
        let blank = Staged {
            pending: stale,
            ..Staged::default()
        };
        set.meshes.resize(geometry.slots(), blank);
        for (slot, generation, offsets, reach) in moving {
            let (Some(mesh), Some(staged)) =
                (geometry.mesh(slot), set.meshes.get_mut(slot as usize))
            else {
                continue;
            };
            if offsets.len() != mesh.vertices.len() {
                tracing::warn!(
                    slot,
                    offsets = offsets.len(),
                    vertices = mesh.vertices.len(),
                    "a deform does not match its mesh; leaving the mesh at rest",
                );
                continue;
            }
            staged.named = true;
            if staged.generation == Some(generation) {
                continue;
            }
            let held = &mut self.mirror[base..][mesh.vertices.clone()];
            if held != offsets {
                held.copy_from_slice(offsets);
                staged.pending = true;
            }
            staged.generation = Some(generation);
            staged.moves = true;
            staged.reach = reach;
        }
        for (slot, staged) in set.meshes.iter_mut().enumerate() {
            if !std::mem::take(&mut staged.named)
                && staged.moves
                && let Some(mesh) = geometry.mesh(slot as u32)
            {
                self.mirror[base..][mesh.vertices.clone()].fill(Vec2::ZERO);
                *staged = Staged {
                    pending: true,
                    ..Staged::default()
                };
            }
        }
    }

    /// Asks for `slot` to be up to date by the next submit.
    pub(super) fn require(&mut self, set: u32, slot: u32, mesh: &MeshRange) {
        let place = self.place(set, mesh);
        if let Some(staged) = self
            .sets
            .get_mut(set as usize)
            .and_then(|set| set.meshes.get_mut(slot as usize))
            && std::mem::take(&mut staged.pending)
        {
            self.writes.push(place);
        }
    }

    /// Writes what was required, and returns how many writes and bytes it
    /// took. Queue writes precede the submitted commands, so this can follow
    /// the recording that found out which meshes are drawn.
    pub(super) fn upload(&mut self, queue: &wgpu::Queue) -> (u32, u64) {
        // A write costs as much as copying this many vertices more.
        const GAP: usize = 4096;
        sort_by_rank(&mut self.writes, |range| range.start as u64);
        let (mut writes, mut bytes) = (0, 0);
        for run in self
            .writes
            .chunk_by(|before, after| after.start <= before.end + GAP)
        {
            let (first, last) = (&run[0], &run[run.len() - 1]);
            let offsets: &[u8] = bytemuck::cast_slice(&self.mirror[first.start..last.end]);
            queue.write_buffer(&self.buffer, (first.start * OFFSET) as u64, offsets);
            writes += 1;
            bytes += offsets.len() as u64;
        }
        self.writes.clear();
        (writes, bytes)
    }
}

impl WgpuRenderer {
    /// The set [`crate::RenderCache::refresh`] uploads into. It is never
    /// released.
    pub const fn first_deform_set(&self) -> DeformSet {
        DeformSet {
            renderer: self.id,
            index: 0,
        }
    }

    const fn check_deform_set(&self, set: DeformSet) -> RendererResult<()> {
        if set.renderer == self.id {
            Ok(())
        } else {
            Err(RendererError::ForeignDeformSet)
        }
    }

    /// Take a deform set for one more puppet of this renderer's model. Release
    /// it with [`Self::release_deform_set`] so the index is reused.
    pub fn acquire_deform_set(&mut self) -> DeformSet {
        DeformSet {
            renderer: self.id,
            index: self.deforms.acquire(),
        }
    }

    /// Refuses a set another renderer issued. Releasing
    /// [`Self::first_deform_set`] or an already released set does nothing.
    pub fn release_deform_set(&mut self, set: DeformSet) -> RendererResult<()> {
        self.check_deform_set(set)?;
        self.deforms.release(set.index);
        Ok(())
    }

    #[doc(hidden)]
    pub fn live_deform_sets(&self) -> usize {
        self.deforms.sets.iter().filter(|set| set.live).count()
    }

    #[doc(hidden)]
    pub const fn reserved_deform_bytes(&self) -> u64 {
        (self.geometry.vertex_count() * OFFSET) as u64
    }

    /// Refuses a set another renderer issued. A mesh `moving` does not name
    /// returns to rest. Each item is a mesh slot, its deform's generation, the
    /// offsets and the greatest absolute component among them.
    pub(crate) fn stage_deforms<'a>(
        &mut self,
        set: DeformSet,
        moving: impl Iterator<Item = (u32, u64, &'a [Vec2], f32)>,
    ) -> RendererResult<()> {
        self.check_deform_set(set)?;
        if self.deforms.grow(&self.device, &self.queue) {
            self.frame_stats.buffer_reallocs += 1;
        }
        self.deforms.stage(set.index, &self.geometry, moving);
        Ok(())
    }

    /// Whether `set` holds a deform for the mesh.
    pub(super) fn is_deformed(&self, set: DeformSet, slot: u32) -> bool {
        self.deforms
            .sets
            .get(set.index as usize)
            .and_then(|set| set.meshes.get(slot as usize))
            .is_some_and(|staged| staged.moves)
    }
}

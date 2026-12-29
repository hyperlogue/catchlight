//! Works out what a list draws: which parts reach the screen, what clips
//! them, and which must wait until the ones below can be read.

use super::blend::{keeps_what_it_misses, reads_behind, renders_as_over};
use super::bounds::ScreenBounds;
use super::table::{Appearance, PartRecord};
use super::{RenderStats, WgpuRenderer};
use crate::collect::{DrawableInfo, MaskSourceData, RenderList};
use catchlight_core::{BlendMode, MaskMode};
use glam::{Mat4, Vec2};
use std::ops::Range;

/// A drawable that can change pixels.
#[derive(Clone, Debug)]
pub(super) struct Item {
    pub(super) content: Content,
    pub(super) blend: BlendMode,
    /// Of [`Plan::masks`].
    pub(super) mask: Option<u32>,
    /// What it can change.
    pub(super) bounds: ScreenBounds,
    /// Items of one layer never read each other, so one copy of the layers
    /// below serves them all.
    pub(super) layer: u32,
}

#[derive(Clone, Debug)]
pub(super) enum Content {
    Part {
        slot: u32,
        texture: u32,
    },
    /// Its items are drawn into a texture first.
    Composite {
        record: u32,
        items: Range<u32>,
    },
}

/// Clips to where its sources leave it: each marks or, when it dodges, clears
/// what it covers.
#[derive(Clone, Debug)]
pub(super) struct Mask {
    sources: Range<u32>,
    /// Every source dodges, so it starts out full.
    pub(super) inverted: bool,
    /// Holds everything it lets through.
    bounds: ScreenBounds,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct MaskSource {
    pub(super) shape: MaskShape,
    pub(super) dodges: bool,
    pub(super) bounds: ScreenBounds,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum MaskShape {
    Part {
        slot: u32,
        texture: u32,
    },
    /// Of [`Plan::coverage`].
    Composite(u32),
}

/// A composite as a mask: where any part within it is opaque enough.
#[derive(Clone, Debug)]
pub(super) struct Coverage {
    node: u32,
    pub(super) record: u32,
    parts: Range<u32>,
    bounds: ScreenBounds,
}

#[derive(Default)]
pub(super) struct Plan {
    /// The first page of the list's table. Meshes come first, by slot.
    pub(super) first_page: usize,
    pub(super) deform_set: u32,
    /// In drawing order, each canvas's together.
    pub(super) items: Vec<Item>,
    /// What the list draws onto its target.
    pub(super) root: Range<u32>,
    pub(super) masks: Vec<Mask>,
    sources: Vec<MaskSource>,
    pub(super) coverage: Vec<Coverage>,
    /// Slot and texture of each.
    covering: Vec<(u32, u32)>,
    /// Items of canvases still being planned.
    open: Vec<Item>,
    /// By mesh slot, where the meshes placed so far are.
    placed: Vec<Option<ScreenBounds>>,
}

const fn range(range: &Range<u32>) -> Range<usize> {
    range.start as usize..range.end as usize
}

impl Plan {
    pub(super) fn items(&self, items: &Range<u32>) -> &[Item] {
        &self.items[range(items)]
    }

    pub(super) fn sources(&self, mask: &Mask) -> &[MaskSource] {
        &self.sources[range(&mask.sources)]
    }

    pub(super) fn covering(&self, coverage: &Coverage) -> &[(u32, u32)] {
        &self.covering[range(&coverage.parts)]
    }

    fn clear(&mut self) {
        self.items.clear();
        self.masks.clear();
        self.sources.clear();
        self.coverage.clear();
        self.covering.clear();
        self.placed.clear();
    }
}

impl WgpuRenderer {
    /// Plans `list` for a viewport of `size` pixels. `reads` when blends can
    /// read what is below them; otherwise such a blend draws as Normal.
    pub(super) fn plan(
        &mut self,
        list: &RenderList,
        size: Vec2,
        reads: bool,
        stats: &mut RenderStats,
    ) {
        // A composite needs a record only when something in it draws.
        let slots = self.geometry.slots();
        let records = slots + list.composite_children.len() + list.composite_mask_sources.len();
        let (first_page, grew) =
            self.tables
                .reserve(&self.device, &self.queue, &self.shared, records);
        self.frame_stats.buffer_reallocs += u32::from(grew);

        let mut plan = std::mem::take(&mut self.plan);
        plan.clear();
        plan.first_page = first_page;
        plan.deform_set = list.deform_set.map_or(0, super::DeformSet::index);
        plan.placed.resize(slots, None);
        let mut planner = Planner {
            renderer: self,
            plan,
            list,
            stats,
            size,
            reads,
            next_record: slots as u32,
        };
        let (root, _) = planner.canvas(&list.root_drawables, true);
        self.plan = Plan {
            root,
            ..planner.plan
        };
    }
}

struct Planner<'a> {
    renderer: &'a mut WgpuRenderer,
    plan: Plan,
    list: &'a RenderList,
    stats: &'a mut RenderStats,
    size: Vec2,
    reads: bool,
    next_record: u32,
}

impl Planner<'_> {
    /// Plans everything one canvas shows. Returns its items, and what they
    /// can change together.
    fn canvas(&mut self, drawables: &[DrawableInfo], root: bool) -> (Range<u32>, ScreenBounds) {
        let start = self.plan.open.len();
        for drawable in drawables {
            match drawable {
                DrawableInfo::Part {
                    mesh_id,
                    texture_id,
                    transform,
                    blend_mode,
                    opacity,
                    tint,
                    screen_tint,
                    mask_sources,
                    mask_threshold,
                    ..
                } => {
                    let look = Appearance {
                        opacity: *opacity,
                        tint: *tint,
                        screen_tint: *screen_tint,
                        mask_threshold: *mask_threshold,
                    };
                    self.part(
                        *mesh_id,
                        *texture_id,
                        *transform,
                        look,
                        *blend_mode,
                        mask_sources,
                    );
                }
                DrawableInfo::Composite {
                    node_id,
                    blend_mode,
                    opacity,
                    tint,
                    screen_tint,
                    mask_sources,
                    mask_threshold,
                    ..
                } => {
                    let look = Appearance {
                        opacity: *opacity,
                        tint: *tint,
                        screen_tint: *screen_tint,
                        mask_threshold: *mask_threshold,
                    };
                    self.composite(*node_id, look, *blend_mode, mask_sources);
                }
            }
        }

        let Plan { items, open, .. } = &mut self.plan;
        let canvas = &mut open[start..];
        let bounds = canvas
            .iter()
            .fold(ScreenBounds::Empty, |all, item| all.union(item.bounds));
        for item in canvas.iter_mut() {
            if matches!(item.content, Content::Composite { .. })
                && !keeps_what_it_misses(item.blend)
            {
                item.bounds = if root {
                    ScreenBounds::Unbounded
                } else {
                    bounds
                };
            }
        }
        sort_into_layers(canvas);
        let first = items.len() as u32;
        items.extend(open.drain(start..));
        (first..items.len() as u32, bounds)
    }

    fn part(
        &mut self,
        slot: u32,
        texture: u32,
        transform: Mat4,
        look: Appearance,
        blend: BlendMode,
        mask_sources: &[MaskSourceData],
    ) {
        let Some(bounds) = self.place(slot, transform, look) else {
            self.stats.skipped_missing_mesh += 1;
            return;
        };
        if bounds == ScreenBounds::Empty {
            return;
        }
        if self.renderer.texture(texture).is_none() {
            self.stats.skipped_missing_texture += 1;
            return;
        }
        self.push(Content::Part { slot, texture }, blend, mask_sources, bounds);
    }

    fn composite(
        &mut self,
        node: u32,
        look: Appearance,
        blend: BlendMode,
        mask_sources: &[MaskSourceData],
    ) {
        let (items, bounds) = self.canvas(self.list.composite_children(node), false);
        if bounds == ScreenBounds::Empty {
            return;
        }
        // OVER is associative: such a composite looks the same when its items
        // are drawn one by one.
        if look.is_plain()
            && mask_sources.is_empty()
            && renders_as_over(blend)
            && self
                .plan
                .items(&items)
                .iter()
                .all(|item| renders_as_over(item.blend))
        {
            let Plan {
                items: planned,
                open,
                ..
            } = &mut self.plan;
            open.extend(planned.drain(items.start as usize..));
            return;
        }
        let record = self.blit_record(look);
        self.push(
            Content::Composite { record, items },
            blend,
            mask_sources,
            bounds,
        );
    }

    fn push(
        &mut self,
        content: Content,
        blend: BlendMode,
        mask_sources: &[MaskSourceData],
        mut bounds: ScreenBounds,
    ) {
        let mask = self.mask(mask_sources);
        if let Some(mask) = mask {
            bounds = bounds.intersection(self.plan.masks[mask as usize].bounds);
            if bounds == ScreenBounds::Empty && keeps_what_it_misses(blend) {
                return;
            }
        }
        let blend = if reads_behind(blend) && !self.reads {
            BlendMode::Normal
        } else {
            blend
        };
        self.plan.open.push(Item {
            content,
            blend,
            mask,
            bounds,
            layer: 0,
        });
    }

    /// The record of a texture that fills the viewport.
    fn blit_record(&mut self, look: Appearance) -> u32 {
        let record = self.next_record;
        self.next_record += 1;
        self.table()[record as usize] = PartRecord::blit(Vec2::ZERO, Vec2::ONE, look);
        record
    }

    fn table(&mut self) -> &mut [PartRecord] {
        self.renderer.tables.page(self.plan.first_page)
    }

    /// Writes a mesh's record and returns where it can be seen, or None if it
    /// is not resident.
    fn place(&mut self, slot: u32, transform: Mat4, look: Appearance) -> Option<ScreenBounds> {
        let set = self.plan.deform_set;
        let WgpuRenderer {
            geometry,
            deforms,
            tables,
            view_proj,
            ..
        } = &mut *self.renderer;
        let mesh = geometry.mesh(slot)?;
        let record = PartRecord::mesh(*view_proj * transform, look);
        let bounds = match mesh.bounds {
            Some(rest) if !mesh.indices.is_empty() => {
                ScreenBounds::of_mesh(&record, rest.grown(deforms.reach(set, slot)), self.size)
            }
            _ => ScreenBounds::Empty,
        };
        if bounds != ScreenBounds::Empty {
            tables.page(self.plan.first_page)[slot as usize] = record;
            deforms.require(set, slot, mesh);
        }
        self.plan.placed[slot as usize] = Some(bounds);
        Some(bounds)
    }

    /// Where a mask's part can be seen, or None if it cannot be drawn. A part
    /// that is drawn as well keeps the record that draws it, whose threshold
    /// is the same.
    fn place_source(
        &mut self,
        slot: u32,
        texture: u32,
        transform: Mat4,
        threshold: f32,
    ) -> Option<ScreenBounds> {
        let placed = self.plan.placed.get(slot as usize).copied().flatten();
        let bounds = placed.or_else(|| self.place(slot, transform, Appearance::mask(threshold)));
        let textured = self.renderer.texture(texture).is_some();
        self.stats.skipped_missing_mask_mesh += u32::from(bounds.is_none());
        self.stats.skipped_missing_mask_texture += u32::from(!textured);
        bounds.filter(|_| textured)
    }

    fn mask(&mut self, mask_sources: &[MaskSourceData]) -> Option<u32> {
        if mask_sources.is_empty() {
            return None;
        }
        let first = self.plan.sources.len();
        for source in mask_sources {
            let (shape, bounds) = match *source {
                MaskSourceData::Part {
                    mesh_id: slot,
                    texture_id: texture,
                    transform,
                    mask_threshold,
                    ..
                } => (
                    MaskShape::Part { slot, texture },
                    self.place_source(slot, texture, transform, mask_threshold),
                ),
                MaskSourceData::Composite { node_id, .. } => {
                    let Some(index) = self.coverage(node_id) else {
                        continue;
                    };
                    (
                        MaskShape::Composite(index),
                        Some(self.plan.coverage[index as usize].bounds),
                    )
                }
            };
            if let Some(bounds) = bounds.filter(|&b| b != ScreenBounds::Empty) {
                self.plan.sources.push(MaskSource {
                    shape,
                    dodges: source.mode() == MaskMode::DodgeMask,
                    bounds,
                });
            }
        }
        let inverted = mask_sources
            .iter()
            .all(|source| source.mode() == MaskMode::DodgeMask);

        // Neighbours often share a mask, so look at the latest first.
        let Plan { masks, sources, .. } = &mut self.plan;
        let (known, new) = sources.split_at(first);
        let same = masks
            .iter()
            .rposition(|mask| mask.inverted == inverted && known[range(&mask.sources)] == *new);
        if let Some(same) = same {
            sources.truncate(first);
            return Some(same as u32);
        }
        let bounds = if inverted {
            ScreenBounds::Unbounded
        } else {
            new.iter()
                .filter(|source| !source.dodges)
                .fold(ScreenBounds::Empty, |all, source| all.union(source.bounds))
        };
        masks.push(Mask {
            sources: first as u32..sources.len() as u32,
            inverted,
            bounds,
        });
        Some(masks.len() as u32 - 1)
    }

    fn coverage(&mut self, node: u32) -> Option<u32> {
        if let Some(known) = self.plan.coverage.iter().position(|c| c.node == node) {
            return Some(known as u32);
        }
        let source = self.list.composite_mask_source(node)?;
        let first = self.plan.covering.len() as u32;
        let mut bounds = ScreenBounds::Empty;
        for part in &source.parts {
            let (slot, texture) = (part.mesh_id, part.texture_id);
            let placed = self.place_source(slot, texture, part.transform, part.mask_threshold);
            if let Some(placed) = placed.filter(|&b| b != ScreenBounds::Empty) {
                bounds = bounds.union(placed);
                self.plan.covering.push((slot, texture));
            }
        }
        // Coverage is 0 or 1, so nothing passes a threshold of 1.
        let threshold = if source.opacity > 0.0 {
            source.mask_threshold / source.opacity
        } else {
            1.0
        };
        let record = self.blit_record(Appearance::mask(threshold));
        self.plan.coverage.push(Coverage {
            node,
            record,
            parts: first..self.plan.covering.len() as u32,
            bounds,
        });
        Some(self.plan.coverage.len() as u32 - 1)
    }
}

/// Puts each item in the first layer where it still covers what it covered in
/// order, and a blend that reads what is below it one layer above that.
fn sort_into_layers(items: &mut [Item]) {
    let Some(first) = items.iter().position(|item| reads_behind(item.blend)) else {
        return;
    };
    for i in first..items.len() {
        let (below, rest) = items.split_at_mut(i);
        let item = &mut rest[0];
        let under = below
            .iter()
            .filter(|under| under.bounds.overlaps(item.bounds))
            .map(|under| under.layer)
            .max()
            .unwrap_or(0);
        item.layer = under + u32::from(reads_behind(item.blend));
    }
    items.sort_by_key(|item| item.layer);
}

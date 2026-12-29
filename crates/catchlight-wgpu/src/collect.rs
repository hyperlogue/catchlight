//! Collects what a posed puppet shows into the [`RenderList`] a renderer
//! draws.
//!
//! A list holds dense render-cache slots, never Ids, and is meaningful only
//! against the cache it was collected from.

use crate::render_cache::RenderCache;
use crate::renderer::DeformSet;
use catchlight_core::{
    BlendMode, CompositeData, Mask, MaskMode, NodeIdx, NodeKind, PartData, Puppet,
};
use glam::{Mat4, Vec3};
use smallvec::SmallVec;
use std::collections::BTreeMap;

/// Names no mesh or texture: the renderer skips what has it, and counts it.
const NO_SLOT: u32 = u32::MAX;

/// A part, or a composite with everything within it.
#[derive(Debug, Clone, PartialEq)]
pub struct DrawableInfo {
    pub content: DrawableContent,
    /// Summed with every ancestor's. Higher draws in front.
    pub z_order: f32,
    pub blend_mode: BlendMode,
    pub opacity: f32,
    pub tint: Vec3,
    pub screen_tint: Vec3,
    pub mask_sources: MaskSources,
    pub mask_threshold: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DrawableContent {
    Part {
        mesh_id: u32,
        texture_id: u32,
        transform: Mat4,
    },
    /// What it draws is under this in [`RenderList::composite_children`].
    Composite { node_id: u32 },
}

pub type MaskSources = SmallVec<[MaskSourceData; 2]>;

#[derive(Debug, Clone, PartialEq)]
pub enum MaskSourceData {
    Part {
        mesh_id: u32,
        texture_id: u32,
        transform: Mat4,
        mode: MaskMode,
        mask_threshold: f32,
    },
    Composite {
        node_id: u32,
        mode: MaskMode,
    },
}

impl MaskSourceData {
    #[must_use]
    pub const fn mode(&self) -> MaskMode {
        match self {
            Self::Part { mode, .. } | Self::Composite { mode, .. } => *mode,
        }
    }

    #[must_use]
    pub const fn is_part(&self) -> bool {
        matches!(self, Self::Part { .. })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CompositeMaskPartData {
    pub mesh_id: u32,
    pub texture_id: u32,
    pub transform: Mat4,
    pub mask_threshold: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CompositeMaskSourceData {
    pub opacity: f32,
    pub mask_threshold: f32,
    pub parts: Vec<CompositeMaskPartData>,
}

/// What a puppet shows. A mesh has one place in it, and one part draws it.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct RenderList {
    pub(crate) root_drawables: Vec<DrawableInfo>,
    /// Indexed by the composite's own `node_id` slot; empty for any other node.
    pub(crate) composite_children: BTreeMap<u32, Vec<DrawableInfo>>,
    /// Indexed by the mask-source composite's `node_id` slot.
    pub(crate) composite_mask_sources: BTreeMap<u32, CompositeMaskSourceData>,
    /// `None` for the renderer's first set.
    pub(crate) deform_set: Option<DeformSet>,
}

impl RenderList {
    /// Back to front.
    #[must_use]
    pub fn root_drawables(&self) -> &[DrawableInfo] {
        &self.root_drawables
    }

    /// Back to front; empty unless `node_id` is a composite that draws children.
    pub fn composite_children(&self, node_id: u32) -> &[DrawableInfo] {
        self.composite_children
            .get(&node_id)
            .map_or(&[], Vec::as_slice)
    }

    /// Every composite that draws children, with its `node_id` slot.
    pub fn composites(&self) -> impl Iterator<Item = (u32, &[DrawableInfo])> {
        self.composite_children
            .iter()
            .filter(|(_, children)| !children.is_empty())
            .map(|(slot, children)| (*slot, children.as_slice()))
    }

    /// Every composite some drawable uses as a mask, with its `node_id` slot.
    pub fn composite_mask_sources(&self) -> impl Iterator<Item = (u32, &CompositeMaskSourceData)> {
        self.composite_mask_sources
            .iter()
            .map(|(slot, source)| (*slot, source))
    }

    #[must_use]
    pub fn composite_mask_source(&self, node_id: u32) -> Option<&CompositeMaskSourceData> {
        self.composite_mask_sources.get(&node_id)
    }

    /// The set [`crate::RenderCache::refresh_puppet`] collected this list
    /// for; `None` for the renderer's first set.
    #[must_use]
    pub const fn deform_set(&self) -> Option<DeformSet> {
        self.deform_set
    }

    pub(crate) fn drawables(&self) -> impl Iterator<Item = &DrawableInfo> {
        self.root_drawables
            .iter()
            .chain(self.composite_children.values().flatten())
    }

    pub(crate) fn drawables_mut(&mut self) -> impl Iterator<Item = &mut DrawableInfo> {
        self.root_drawables
            .iter_mut()
            .chain(self.composite_children.values_mut().flatten())
    }

    /// Takes what the composites in this list need out of the one they came
    /// from. A composite is in one list only, but others may be masked by it.
    pub(crate) fn take_composites(&mut self, from: &mut Self) {
        let nested = |drawables: &[DrawableInfo]| -> Vec<u32> {
            let ids = drawables.iter().filter_map(|draw| match draw.content {
                DrawableContent::Composite { node_id } => Some(node_id),
                DrawableContent::Part { .. } => None,
            });
            ids.collect()
        };
        let mut pending = nested(&self.root_drawables);
        while let Some(id) = pending.pop() {
            if let Some(children) = from.composite_children.remove(&id) {
                pending.extend(nested(&children));
                self.composite_children.insert(id, children);
            }
        }
        let masks: Vec<_> = self.drawables().flat_map(|d| &d.mask_sources).collect();
        let sources = masks.into_iter().filter_map(|mask| match mask {
            MaskSourceData::Composite { node_id, .. } => {
                let source = from.composite_mask_sources.get(node_id)?;
                Some((*node_id, source.clone()))
            }
            MaskSourceData::Part { .. } => None,
        });
        self.composite_mask_sources = sources.collect();
    }

    /// Leaves the buffers for the next collection.
    fn clear(&mut self) {
        self.root_drawables.clear();
        self.composite_children.values_mut().for_each(Vec::clear);
        self.composite_mask_sources.clear();
    }

    #[cfg(test)]
    pub(crate) fn set_children(&mut self, node_id: u32, children: Vec<DrawableInfo>) {
        self.composite_children.insert(node_id, children);
    }

    #[cfg(test)]
    pub(crate) fn set_mask_source(&mut self, node_id: u32, source: CompositeMaskSourceData) {
        self.composite_mask_sources.insert(node_id, source);
    }
}

/// What a node passes on to those beneath it.
#[derive(Debug, Clone, Copy)]
struct Beneath {
    shown: bool,
    /// The composite they draw into.
    composite: Option<NodeIdx>,
}

/// A node that draws.
#[derive(Debug, Clone, Copy)]
struct Found {
    node: NodeIdx,
    z_order: f32,
    /// The composite it draws into.
    composite: Option<NodeIdx>,
}

/// Kept between frames for its buffers alone.
#[derive(Debug, Default)]
pub struct Collector {
    /// Indexed by `NodeIdx.0`.
    beneath: Vec<Beneath>,
    found: Vec<Found>,
}

impl Collector {
    pub(crate) fn collect_into(
        &mut self,
        cache: &RenderCache,
        puppet: &Puppet,
        list: &mut RenderList,
    ) {
        self.find(cache, puppet);
        // Stable, so that equals keep the order of the tree.
        self.found.sort_by(|a, b| a.z_order.total_cmp(&b.z_order));
        list.clear();
        let source = Source { cache, puppet };
        for found in &self.found {
            let Some(drawable) = source.drawable(found, &mut list.composite_mask_sources) else {
                continue;
            };
            match found.composite {
                Some(composite) => list
                    .composite_children
                    .entry(composite.0)
                    .or_default()
                    .push(drawable),
                None => list.root_drawables.push(drawable),
            }
        }
    }

    /// Lists the nodes that draw, in the order of the tree.
    fn find(&mut self, cache: &RenderCache, puppet: &Puppet) {
        const TOP: Beneath = Beneath {
            shown: true,
            composite: None,
        };
        self.found.clear();
        self.beneath.clear();
        self.beneath.resize(puppet.len(), TOP);
        for &id in puppet.visible_nodes() {
            let Some(node) = puppet.get(id) else {
                continue;
            };
            let above = puppet
                .tree()
                .get_parent(id)
                .map_or(TOP, |parent| self.beneath[parent.0 as usize]);
            let mut beneath = Beneath {
                shown: above.shown && node.enabled,
                ..above
            };
            let draws = beneath.shown
                && match &node.kind {
                    NodeKind::Part(part) => {
                        cache.texture_slot(part).is_some()
                            && !part.blend_mode.hides_at(part.opacity)
                    }
                    NodeKind::Composite(composite)
                        if above.composite.is_none() || !is_pass_through(puppet, id, composite) =>
                    {
                        // A mask still finds the parts of a hidden one.
                        beneath.shown = !composite.blend_mode.hides_at(composite.opacity);
                        beneath.composite = Some(id);
                        beneath.shown
                    }
                    _ => false,
                };
            self.beneath[id.0 as usize] = beneath;
            if draws {
                self.found.push(Found {
                    node: id,
                    z_order: puppet.accumulated_z(id),
                    composite: above.composite,
                });
            }
        }
    }
}

/// Whether what is in a composite looks the same drawn straight into the one
/// around it, where it sorts by z among the rest. OVER is associative, so a
/// group that changes nothing by itself can go.
fn is_pass_through(puppet: &Puppet, id: NodeIdx, composite: &CompositeData) -> bool {
    composite.opacity == 1.0
        && composite.tint == Vec3::ONE
        && composite.screen_tint == Vec3::ZERO
        && composite.blend_mode == BlendMode::Normal
        && composite.masks.is_empty()
        && puppet
            .tree()
            .descendants(id)
            .filter_map(|id| puppet.get(id))
            .all(|node| match &node.kind {
                NodeKind::Composite(_) => false,
                NodeKind::Part(part) => part.blend_mode == BlendMode::Normal,
                _ => true,
            })
}

#[derive(Clone, Copy)]
struct Source<'a> {
    cache: &'a RenderCache,
    puppet: &'a Puppet,
}

impl Source<'_> {
    /// Adds what it is masked by to `composites`.
    fn drawable(
        self,
        found: &Found,
        composites: &mut BTreeMap<u32, CompositeMaskSourceData>,
    ) -> Option<DrawableInfo> {
        let (id, z_order) = (found.node, found.z_order);
        match &self.puppet.get(id)?.kind {
            NodeKind::Part(part) => Some(DrawableInfo {
                content: DrawableContent::Part {
                    mesh_id: self.mesh(id),
                    texture_id: self.texture(part),
                    transform: self.puppet.transforms().get(id),
                },
                z_order,
                blend_mode: part.blend_mode,
                opacity: part.opacity,
                tint: part.tint,
                screen_tint: part.screen_tint,
                mask_sources: self.mask_sources(&part.masks, composites),
                mask_threshold: part.mask_threshold,
            }),
            NodeKind::Composite(composite) => Some(DrawableInfo {
                content: DrawableContent::Composite { node_id: id.0 },
                z_order,
                blend_mode: composite.blend_mode,
                opacity: composite.opacity,
                tint: composite.tint,
                screen_tint: composite.screen_tint,
                mask_sources: self.mask_sources(&composite.masks, composites),
                mask_threshold: composite.mask_threshold,
            }),
            NodeKind::MeshGroup(_) | NodeKind::MotionResponse | NodeKind::Group => None,
        }
    }

    fn mask_sources(
        self,
        masks: &[Mask],
        composites: &mut BTreeMap<u32, CompositeMaskSourceData>,
    ) -> MaskSources {
        let sources = masks.iter().filter_map(|mask| {
            let (id, mode) = (mask.source, mask.mode);
            match &self.puppet.get(id)?.kind {
                NodeKind::Part(part) => Some(MaskSourceData::Part {
                    mesh_id: self.mesh(id),
                    texture_id: self.texture(part),
                    transform: self.puppet.transforms().get(id),
                    mode,
                    mask_threshold: part.mask_threshold,
                }),
                NodeKind::Composite(composite) => {
                    composites
                        .entry(id.0)
                        .or_insert_with(|| self.composite_mask_source(id, composite));
                    Some(MaskSourceData::Composite {
                        node_id: id.0,
                        mode,
                    })
                }
                NodeKind::MeshGroup(_) | NodeKind::MotionResponse | NodeKind::Group => None,
            }
        });
        sources.collect()
    }

    /// Holds every part within the composite, shown or not.
    fn composite_mask_source(
        self,
        id: NodeIdx,
        composite: &CompositeData,
    ) -> CompositeMaskSourceData {
        let parts = self.puppet.tree().descendants(id).filter_map(|id| {
            let NodeKind::Part(part) = &self.puppet.get(id)?.kind else {
                return None;
            };
            Some(CompositeMaskPartData {
                mesh_id: self.mesh(id),
                texture_id: self.cache.texture_slot(part)?,
                transform: self.puppet.transforms().get(id),
                mask_threshold: part.mask_threshold,
            })
        });
        CompositeMaskSourceData {
            opacity: composite.opacity,
            mask_threshold: composite.mask_threshold,
            parts: parts.collect(),
        }
    }

    fn mesh(self, id: NodeIdx) -> u32 {
        self.cache.mesh_slot_of_node(id.0).unwrap_or(NO_SLOT)
    }

    fn texture(self, part: &PartData) -> u32 {
        self.cache.texture_slot(part).unwrap_or(NO_SLOT)
    }
}

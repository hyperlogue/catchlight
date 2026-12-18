//! Retain a filtered run before its final blend, in the plane's own camera space.
use super::*;

#[derive(Clone, Copy, PartialEq)]
struct Optics {
    plane: usize,
    blend: BlendMode,
    mode: BlurMode,
    sigma: f32,
    reduction: u32,
    size: (u32, u32),
    height: f32,
}

pub(super) struct Entry {
    optics: Optics,
    draws: Vec<RenderList>,
    anchor: Vec2,
    image: Option<CompositeTexture>,
}

pub(super) struct Crop {
    pub image: CompositeTexture,
    pub hit: bool,
    origin: Vec2,
    scale: Vec2,
}

impl Crop {
    pub fn uniform(&self, base: &mut WgpuRenderer) -> u32 {
        let data = PartUniform {
            opacity: [1., self.scale.x, self.origin.x, self.origin.y],
            tint: [1., 1., 1., self.scale.y],
            ..PartUniform::default()
        };
        let offset = base.part_uniforms.reserve(base.shared.part_uniform_stride);
        base.part_uniforms.write(offset, bytemuck::bytes_of(&data));
        offset as u32
    }
}

impl Piece {
    // Deformed vertices live in a separate atlas, outside RenderList. A moving
    // mesh elsewhere in this puppet must not disqualify the static scenery.
    fn rigid(&self, tables: &HashMap<u64, Table>) -> bool {
        let Some(set) = self.list.deform_set else {
            return false;
        };
        let staged = &tables[&self.model].renderer.deform_sets[set.index as usize].staged;
        let active = |mesh: u32| staged.contains(mesh as usize);
        for draw in self.list.drawables() {
            let masks = match draw {
                DrawableInfo::Part {
                    mesh_id,
                    mask_sources,
                    ..
                } => {
                    if active(*mesh_id) {
                        return false;
                    }
                    mask_sources
                }
                DrawableInfo::Composite { mask_sources, .. } => mask_sources,
            };
            if masks
                .iter()
                .any(|m| matches!(m, MaskSourceData::Part { mesh_id, .. } if active(*mesh_id)))
            {
                return false;
            }
        }
        !self
            .list
            .composite_mask_sources
            .values()
            .flat_map(|m| &m.parts)
            .any(|p| active(p.mesh_id))
    }
}

impl SceneRenderer {
    pub(super) fn prepare_cache(
        &mut self,
        pieces: &mut [Piece],
        frame: crate::Framing,
        size: (u32, u32),
        limit: u32,
        stats: &mut SceneStats,
    ) {
        let mut remaining = self.blur_cache_budget.min(self.scratch_budget);
        if remaining == 0 || self.force_isolation || !pieces.iter().any(|p| p.item.sigma > 0.) {
            self.blurred.clear();
            return;
        }
        let bytes = u64::from(
            self.base
                .shared
                .surface_format
                .block_copy_size(None)
                .unwrap_or(16),
        );
        let mut used = 0;
        for run in pieces.chunk_by_mut(Piece::same_run) {
            if used == self.blurred.len() {
                self.blurred.push(None);
            }
            let slot = &mut self.blurred[used];
            used += 1;
            let item = run[0].item;
            if item.sigma == 0. {
                *slot = None;
                continue;
            }
            let tier = run[0].tier;
            // Add motion room outside the view and keep the entire kernel
            // border beyond that. Never change the selected reduction to fit.
            let extra = size.1.div_ceil(32).div_ceil(tier.reduction);
            let margin = extra * tier.reduction;
            let output = (size.0 + 2 * margin, size.1 + 2 * margin);
            let padded = (tier.size.0 + 2 * extra, tier.size.1 + 2 * extra);
            let cost = u64::from(output.0) * u64::from(output.1) * bytes;
            if cost > remaining
                || output.0.max(output.1) > limit
                || !BlurTier::fits(padded, limit, self.scratch_budget)
                || !run
                    .iter()
                    .all(|p| p.item.offset == item.offset && p.rigid(&self.tables))
            {
                *slot = None;
                continue;
            }
            let optics = Optics {
                plane: item.plane,
                blend: item.blend_mode,
                mode: self.blur_mode,
                sigma: item.sigma,
                reduction: tier.reduction,
                size,
                height: frame.height,
            };
            let center = frame.center - item.offset;
            // Require two matching frames before paying for overscan.
            // Zoom and focus pulls can reuse the draw list while settling.
            let entry = slot.get_or_insert_with(|| Entry {
                optics,
                draws: Vec::new(),
                anchor: center,
                image: None,
            });
            if !entry.draws.iter().eq(run.iter().map(|p| &p.list)) {
                entry.draws.clear();
                entry.draws.extend(run.iter().map(|p| p.list.clone()));
                entry.optics = optics;
                entry.image = None;
                continue;
            }
            if entry.optics != optics {
                entry.optics = optics;
                entry.image = None;
                continue;
            }
            remaining -= cost;
            let delta =
                (center - entry.anchor) * Vec2::new(1., -1.) * (size.1 as f32 / frame.height);
            let hit = entry.image.is_some() && delta.abs().max_element() <= margin as f32;
            if !hit {
                entry.anchor = center;
            }
            let shift = if hit { delta } else { Vec2::ZERO };
            let extent = Vec2::new(output.0 as f32, output.1 as f32);
            run[0].tier.size = padded;
            run[0].crop = Some(Crop {
                image: buffer(&self.base, &mut entry.image, stats, output),
                hit,
                origin: (Vec2::splat(margin as f32) + shift) / extent,
                scale: Vec2::new(size.0 as f32, size.1 as f32) / extent,
            });
        }
        self.blurred.truncate(used);
    }
}

//! Folding a pose through a model's bindings into the arena.

use glam::Vec2;

use crate::components::NodeKind;
use crate::deform::DeformSource;
use crate::interpolate::{GridPoint, Stencil, bicubic, bilinear};
use crate::model::{BindingTarget, DenseGrid, ScalarTarget};

use super::bake::BakedBinding;
use super::{Located, Puppet};

#[derive(Clone, Copy)]
pub(super) struct CachedDeform {
    inputs: Vec2,
    has_offsets: bool,
}

impl Puppet {
    pub(super) fn fold_binding(&mut self, b: &BakedBinding) {
        if b.width == 0 || b.height == 0 {
            return;
        }
        let x = self.located_at(b.x, &b.key_positions[0]);
        let y = match b.y {
            Some(slot) => self.located_at(slot, &b.key_positions[1]),
            None => Located::REST,
        };
        let point = GridPoint::new(
            (x.lo, x.hi, x.frac),
            (y.lo, y.hi, y.frac),
            b.width,
            b.height,
        );
        match (&*b.grid, b.target) {
            (DenseGrid::Scalar(dense), BindingTarget::Scalar(target)) => {
                if dense.len() < b.width * b.height {
                    return;
                }
                let value = Stencil::new(b.mode, b.width, b.height, &point, dense).sample();
                if value != target.identity() {
                    self.write_scalar(b, target, value);
                }
            }
            (DenseGrid::Deform(dense), BindingTarget::Deform) => {
                if dense.len() < b.width * b.height {
                    return;
                }
                self.write_deform(b, dense, &point, Vec2::new(x.value, y.value));
            }
            // A shape mismatch is a model bug; render the rest of the frame.
            _ => {}
        }
    }

    fn located_at(&self, slot: u32, axis: &[f32]) -> Located {
        let input = self
            .located
            .get(slot as usize)
            .copied()
            .unwrap_or(Located::REST);
        let (lo, hi, frac) = crate::interpolate::locate(
            axis,
            input.normalized,
            input.value == 0. && self.responses.owns(slot),
        );
        Located {
            lo,
            hi,
            frac,
            ..input
        }
    }

    fn write_scalar(&mut self, b: &BakedBinding, target: ScalarTarget, value: f32) {
        let Some(node) = self.arena.get_mut(b.node) else {
            return;
        };
        match target {
            ScalarTarget::Tx => node.transform.translation.x += value,
            ScalarTarget::Ty => node.transform.translation.y += value,
            ScalarTarget::Tz => node.transform.translation.z += value,
            ScalarTarget::Sx => node.transform.scale.x *= value,
            ScalarTarget::Sy => node.transform.scale.y *= value,
            ScalarTarget::Rx => node.transform.rotation.x += value,
            ScalarTarget::Ry => node.transform.rotation.y += value,
            ScalarTarget::Rz => node.transform.rotation.z += value,
            other => {
                match &mut node.kind {
                    NodeKind::Part(p) => write_colour(
                        other,
                        &mut p.opacity,
                        &mut p.tint,
                        &mut p.screen_tint,
                        value,
                    ),
                    NodeKind::Composite(c) => write_colour(
                        other,
                        &mut c.opacity,
                        &mut c.tint,
                        &mut c.screen_tint,
                        value,
                    ),
                    _ => {}
                }
                if other == ScalarTarget::ZOrder {
                    node.z_order += value;
                }
            }
        }
        if target.moves_geometry() {
            self.arena.mark_transform_dirty(b.node);
        }
    }

    fn write_deform(
        &mut self,
        b: &BakedBinding,
        dense: &[Vec<f32>],
        point: &GridPoint,
        memo_key: Vec2,
    ) {
        let Some(node) = self.arena.get_mut(b.node) else {
            return;
        };
        let stack = match &mut node.kind {
            NodeKind::Part(p) => &mut p.deform_stack,
            NodeKind::MeshGroup(mg) => &mut mg.deform_stack,
            _ => return,
        };
        let source = DeformSource::Param(b.index);
        let cached = &mut self.deform_samples[b.index as usize];
        if let Some(sample) = cached
            && sample.inputs == memo_key
        {
            if sample.has_offsets {
                stack.reactivate(source);
            }
            return;
        }
        let offsets = &mut self.deform_scratch[..b.deform_vertices];
        let stencil = Stencil::new(b.mode, b.width, b.height, point, dense);
        sample_deform(stencil, offsets);
        let has_offsets = offsets.iter().any(|offset| *offset != Vec2::ZERO);
        if has_offsets {
            stack.write_source(source, offsets);
        }
        *cached = Some(CachedDeform {
            inputs: memo_key,
            has_offsets,
        });
    }
}

fn sample_deform(stencil: Stencil<&Vec<f32>>, offsets: &mut [Vec2]) {
    let comp = |cell: &Vec<f32>, i: usize| {
        Vec2::new(
            cell.get(2 * i).copied().unwrap_or(0.0),
            cell.get(2 * i + 1).copied().unwrap_or(0.0),
        )
    };
    match stencil {
        Stencil::One(cell) => {
            for (i, o) in offsets.iter_mut().enumerate() {
                *o = comp(cell, i);
            }
        }
        Stencil::Linear(cells, f) => {
            let out: &mut [f32] = bytemuck::cast_slice_mut(offsets);
            if let [Some(a), Some(b), Some(c), Some(d)] = cells.map(|cell| cell.get(..out.len())) {
                for (i, value) in out.iter_mut().enumerate() {
                    *value = bilinear([a[i], b[i], c[i], d[i]], f);
                }
            } else {
                for (i, o) in offsets.iter_mut().enumerate() {
                    *o = bilinear(cells.map(|c| comp(c, i)), f);
                }
            }
        }
        Stencil::Cubic(cells, f) => {
            for (i, o) in offsets.iter_mut().enumerate() {
                *o = bicubic(
                    std::array::from_fn(|k| std::array::from_fn(|j| comp(cells[k][j], i))),
                    f,
                );
            }
        }
    }
}

fn write_colour(
    target: ScalarTarget,
    opacity: &mut f32,
    tint: &mut glam::Vec3,
    screen_tint: &mut glam::Vec3,
    value: f32,
) {
    match target {
        ScalarTarget::Opacity => *opacity *= value,
        ScalarTarget::TintR => tint.x *= value,
        ScalarTarget::TintG => tint.y *= value,
        ScalarTarget::TintB => tint.z *= value,
        ScalarTarget::ScreenTintR => screen_tint.x += value,
        ScalarTarget::ScreenTintG => screen_tint.y += value,
        ScalarTarget::ScreenTintB => screen_tint.z += value,
        _ => {}
    }
}

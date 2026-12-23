//! A dark sheet behind the hair that swings. It shows where strands part with
//! nothing else behind them, and moves as the strands around each place do
//! together.

use std::collections::BTreeMap;
use std::sync::Arc;

use glam::{DVec2, dvec2};

use super::draft::Draft;
use super::sway::{Share, Swing, Tilt};
use super::{Strand, far_from};
use crate::grid::{Gray, Grid, Mask, Window};
use crate::layers::Blend;
use crate::ops::cv::{self, Border};
use crate::ops::label::label;
use crate::ops::math::smoothstep_f32;
use crate::ops::{filter::Edge, par, sample};
use crate::rig::layers::{HairPiece, Layer, Rect, Stack};
use crate::rig::tree::Deform;

/// The name of its layer.
pub const FILL: &str = "hair fill";
/// Cells across a face.
const CELLS: f64 = 100.0;
/// How far inside the figure's outline it stays, how far it goes on under
/// what lies beside the hair, and how far from its outline.
const MARGIN: f64 = 0.08;
const UNDER: f64 = 0.12;
/// The width over which the motion of one strand gives way to the next.
const BLEND: f64 = 0.06;
/// How dark it is against the hair before it.
const DARK: f32 = 0.78;
/// The least area worth painting.
const LEAST: f64 = 0.01;

#[derive(Debug)]
pub struct Fill {
    origin: DVec2,
    /// The side of a cell in pixels of the canvas.
    step: f64,
    /// The strands around it, by the layer they were cut from, and how much of
    /// each place moves with them.
    strands: Vec<(Arc<Swing>, String, Window, Gray)>,
    /// How far each place turns with the hair behind the head.
    rear: Gray,
}

impl Fill {
    /// The sheet for `hair`, the layers of hair with the locks cut from them,
    /// and its picture. `strands` has each lock at the place `names` gives it.
    pub fn of(
        stack: &Stack,
        hair: &[(&Layer, &Draft, &BTreeMap<u32, usize>)],
        strands: &[Strand],
        face: f64,
    ) -> Option<(Self, Layer)> {
        let bounds = hair.iter().map(|(layer, ..)| {
            let [x, y, w, h] = layer.place;
            Rect::new(x, y, x + w, y + h)
        });
        let bounds = bounds.reduce(|a, b| {
            Rect::new(
                a.x0.min(b.x0),
                a.y0.min(b.y0),
                a.x1.max(b.x1),
                a.y1.max(b.y1),
            )
        })?;
        let step = face / CELLS;
        let origin = dvec2(bounds.x0, bounds.y0);
        let shape = (
            (bounds.h() / step).ceil() as usize,
            (bounds.w() / step).ceil() as usize,
        );
        let place = |y: usize, x: usize| origin + dvec2(x as f64 + 0.5, y as f64 + 0.5) * step;
        let plain = |l: &&Layer| l.opacity >= 1.0 && l.blend == Blend::Normal && l.masks.is_empty();
        let on =
            |layers: Vec<&Layer>| super::sheet::opacity(layers, origin, DVec2::splat(step), shape);
        let is_hair = |l: &&Layer| HairPiece::of(l).is_some();
        let (own, other) = par::join(
            || on(hair.iter().map(|(layer, ..)| *layer).collect()),
            || {
                let layers = stack.layers.iter().filter(plain);
                on(layers.filter(|l| !is_hair(l)).collect())
            },
        );
        // Which strand is in view at each place, and its colour.
        let found = Grid::par_from_fn(shape.0, shape.1, |y, x| {
            let p = place(y, x);
            hair.iter()
                .enumerate()
                .rev()
                .find_map(|(at, (_, draft, _))| {
                    let (name, rgb) = draft.paint_at(p)?;
                    Some((at, name, rgb))
                })
        });
        let (_, nearest) = sample::nearest(&found.map(Option::is_none));
        let strand = |at: usize, name: i32| {
            let names = hair[at].2;
            u32::try_from(name)
                .ok()
                .and_then(|name| names.get(&name).copied())
        };
        let owner = nearest.map(|&at| {
            let (at, name, _) = found[at]?;
            strand(at, name)
        });
        let inside = sample::inset(&own.zip(&other, |&own, &other| own.max(other) > 0.95));
        let alone = far_from(&own.zip(&other, |&own, &other| own > 0.5 && other < 0.5));
        let swings = |&owner: &Option<usize>| owner.is_some_and(|i| strands[i].swing.is_some());
        let swinging = far_from(&owner.map(swings));
        let region = Mask::from_fn(shape.0, shape.1, |y, x| {
            let at = (y, x);
            // What lies beside the hair does not move with it.
            let margin = if other[at] > 0.5 { UNDER } else { MARGIN };
            inside[at] > margin * CELLS && alone[at].max(swinging[at]) < UNDER * CELLS
        });
        let bits = label(&region, true);
        let areas = bits.areas();
        let region = bits.mask_where(|i| areas[i - 1] as f64 > LEAST * CELLS * CELLS);
        if !region.any() {
            return None;
        }

        let rear = Grid::par_from_fn(shape.0, shape.1, |y, x| {
            let Some((at, ..)) = found[nearest[(y, x)]] else {
                return 0.0;
            };
            let front = HairPiece::of(hair[at].0).is_some_and(HairPiece::front);
            let rests = f64::from(u8::from(!front));
            owner[(y, x)].map_or(rests, |i| strands[i].rear(place(y, x))) as f32
        });
        let sigma = BLEND * CELLS;
        let blur = |grid: &Gray| cv::gaussian_blur(grid, sigma, Border::Reflect101);
        let swinging = strands.iter().enumerate();
        let swinging: Vec<_> = swinging
            .filter(|(_, strand)| strand.swing.is_some())
            .collect();
        let shares = par::map(&swinging, |&(i, strand)| {
            let own = owner.map(|&owner| owner == Some(i));
            let window = own.bounds()?.grown((3.0 * sigma) as usize, shape);
            let share = blur(&own.crop(window).to_gray());
            let layer = strand.name.split_once(crate::rig::layers::STRAND)?.0;
            Some((
                Arc::clone(strand.swing.as_ref()?),
                layer.to_owned(),
                window,
                share,
            ))
        });
        let fill = Self {
            origin,
            step,
            strands: shares.into_iter().flatten().collect(),
            rear: blur(&rear),
        };

        let sums = found.map(|found| found.map_or([0.0; 4], |(.., [r, g, b])| [r, g, b, 1.0]));
        let sums = cv::gaussian_blur(&sums, 0.05 * CELLS, Border::Reflect101);
        let soft = cv::gaussian_blur(&region.to_gray(), 2.0, Border::Reflect101);
        let image = Grid::from_fn(shape.0, shape.1, |y, x| {
            let at = (y, x);
            let near = nearest[at];
            let [r, g, b, w] = if sums[at][3] > 0.05 {
                sums[at]
            } else {
                sums[near]
            };
            let alpha = smoothstep_f32((soft[at] - 0.45) / 0.4);
            let [r, g, b] = [r, g, b].map(|v| 255.0 * DARK * v / w.max(1e-3) + 0.5);
            [r, g, b, 255.0 * alpha + 0.5].map(|v| v.clamp(0.0, 255.0) as u8)
        });
        let window = region_window(&region)?;
        let image = image.crop(window);
        let corner = origin + dvec2(window.x0 as f64, window.y0 as f64) * step;
        let place = [
            corner.x,
            corner.y,
            window.w() as f64 * step,
            window.h() as f64 * step,
        ];
        let layer = Layer {
            tag: "back hair".to_owned(),
            ..Layer::new(FILL.to_owned(), place, image)
        };
        Some((fill, layer))
    }

    fn cell(&self, p: DVec2) -> DVec2 {
        (p - self.origin) / self.step - 0.5
    }

    /// How far `p` turns with the hair behind the head.
    pub fn rear(&self, p: DVec2) -> f64 {
        let at = self.cell(p);
        sample::at(&self.rear, at.y, at.x, Edge::Nearest)
    }

    fn share(&self, i: usize, p: DVec2) -> f64 {
        let (.., window, share) = &self.strands[i];
        let at = self.cell(p) - dvec2(window.x0 as f64, window.y0 as f64);
        let within = at.x > -1.0 && at.y > -1.0;
        if within && at.x < share.w() as f64 && at.y < share.h() as f64 {
            sample::at(share, at.y, at.x, Edge::Nearest)
        } else {
            0.0
        }
    }

    /// What moves it with the strands, each as far as `sway` lets those cut
    /// from its layer. Only what moves any of `points`.
    pub fn deforms<'a>(
        self: &Arc<Self>,
        tilts: &[Tilt<'a>],
        sway: impl Fn(&str) -> Option<Share<'a>>,
        points: &[DVec2],
    ) -> Vec<Deform<'a>> {
        let mut found = BTreeMap::<String, Vec<Deform<'a>>>::new();
        for (i, (swing, layer, ..)) in self.strands.iter().enumerate() {
            if points.iter().all(|&p| self.share(i, p) < 0.02) {
                continue;
            }
            let (own, sway) = (Arc::clone(self), sway(layer));
            let share: Share<'a> = Arc::new(move |p| {
                let sway = sway.as_ref().map_or(1.0, |sway| sway(p));
                sway * own.share(i, p)
            });
            for deform in swing.deforms(tilts, Some(&share)) {
                let param = deform.axes[0].param.id.to_string();
                found.entry(param).or_default().push(deform);
            }
        }
        let merged = found.into_values().map(|deforms| {
            let axes = deforms[0].axes.clone();
            Deform::new(axes, move |points, v| {
                let mut out = points.to_vec();
                for deform in &deforms {
                    let moved = (deform.field)(points, v).into_iter().zip(points);
                    for (out, (q, p)) in out.iter_mut().zip(moved) {
                        *out += q - p;
                    }
                }
                out
            })
        });
        let moves = |deform: &Deform<'a>| {
            let ends = [deform.axes[0].param.min, deform.axes[0].param.max];
            ends.iter().any(|&end| {
                let moved = (deform.field)(points, &[end]).into_iter().zip(points);
                moved.fold(0.0, |most, (q, p)| p.distance(q).max(most)) > 0.25
            })
        };
        merged.filter(moves).collect()
    }
}

fn region_window(region: &Mask) -> Option<Window> {
    Some(region.bounds()?.grown(2, region.shape()))
}

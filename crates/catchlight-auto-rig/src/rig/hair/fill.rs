//! A dark sheet behind the hair that swings. It shows where strands part with
//! nothing else behind them, and moves as the strands around each place do
//! together.

use glam::dvec2;

use super::view::{CELLS, MARGIN, View};
use super::{Strand, far_from};
use crate::grid::{Grid, Mask};
use crate::ops::cv::{self, Border};
use crate::ops::label::label;
use crate::ops::math::smoothstep_f32;
use crate::rig::layers::Layer;

/// The name of its layer.
pub const FILL: &str = "hair fill";
/// How far it goes on under what lies beside the hair, and how far from that
/// one's outline.
const UNDER: f64 = 0.12;
/// How dark it is against the hair before it.
const DARK: f32 = 0.78;
/// The least area worth painting.
const LEAST: f64 = 0.01;

/// Its picture.
pub fn sheet(view: &View, strands: &[Strand]) -> Option<Layer> {
    let View {
        origin,
        step,
        found,
        nearest,
        owner,
        own,
        other,
        inside,
        ..
    } = view;
    let (origin, step, shape) = (*origin, *step, found.shape());
    let alone = far_from(&own.zip(other, |&own, &other| own > 0.5 && other < 0.5));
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
    let window = region.bounds()?.grown(2, region.shape());
    let corner = origin + dvec2(window.x0 as f64, window.y0 as f64) * step;
    let size = dvec2(window.w() as f64, window.h() as f64) * step;
    let place = [corner.x, corner.y, size.x, size.y];
    Some(Layer {
        tag: "back hair".to_owned(),
        ..Layer::new(FILL.to_owned(), place, image.crop(window))
    })
}

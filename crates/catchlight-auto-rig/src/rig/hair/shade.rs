//! The tone of hair that shows only once the head turns: that of the hair in
//! view behind the head, near it. Whatever comes out side by side matches.

use glam::{DVec2, dvec2};

use super::draft::{Draft, TOP};
use super::paint::spread;
use super::sheet::Head;
use crate::grid::{Grid, Mask, Rgb, Rgba8};
use crate::ops::color::luma;
use crate::ops::cv::{self, Border};
use crate::ops::filter::Edge;
use crate::ops::math::{percentile_f32, smoothstep, smoothstep_f32};
use crate::ops::{morph, sample};
use crate::rig::layers::Rect;

/// Cells across a face.
const CELLS: f64 = 60.0;
/// Out of sight, hair is this dark against it, and no brighter than this
/// share of it is.
const DIM: f32 = 0.9;
const DARKER: f64 = 40.0;
/// How far from where it is hidden hair takes on the tone, and how much of
/// its own light and dark it keeps.
const INTO: f64 = 0.06;
const KEEP: f32 = 0.5;
/// Gaps this wide between two layers are cracks.
const CRACK: f64 = 0.008;

pub struct Shade {
    origin: DVec2,
    step: DVec2,
    rgb: Rgb,
}

impl Shade {
    pub fn read(drafts: &[Draft]) -> Option<Self> {
        let bounds = drafts.iter().map(|draft| {
            let (h, w) = draft.locks.shape();
            let end = draft.origin + dvec2(w as f64, h as f64) * draft.step;
            Rect::new(draft.origin.x, draft.origin.y, end.x, end.y)
        });
        let bounds = bounds.reduce(|a, b| {
            Rect::new(
                a.x0.min(b.x0),
                a.y0.min(b.y0),
                a.x1.max(b.x1),
                a.y1.max(b.y1),
            )
        })?;
        let first = drafts.first()?;
        let step = first.step * first.face / CELLS;
        let origin = dvec2(bounds.x0, bounds.y0);
        let size = (dvec2(bounds.w(), bounds.h()) / step).ceil();
        let mut sums = Grid::new(size.y as usize + 1, size.x as usize + 1, [0.0_f32; 4]);
        for draft in drafts {
            let (h, w) = draft.locks.shape();
            let shown = Mask::from_fn(h, w, |y, x| {
                let at = (y, x);
                let behind = if draft.front {
                    draft.level[at] > TOP && draft.locks[at] > 0
                } else {
                    draft.veil[at] < 0.5
                };
                behind && draft.alpha[at] > 0.9
            });
            let deep = sample::distance(&shown);
            let share = (draft.step / step).element_product() as f32;
            for (y, x, _) in deep.cells().filter(|(.., deep)| **deep > 1.5) {
                let cell = ((draft.middle((y, x)) - origin) / step).max(DVec2::ZERO);
                let sum = &mut sums[(cell.y as usize, cell.x as usize)];
                let [r, g, b] = draft.rgb[(y, x)];
                for (sum, v) in sum.iter_mut().zip([r, g, b, 1.0]) {
                    *sum += share * v;
                }
            }
        }
        if sums.data().iter().all(|sum| sum[3] <= 0.0) {
            return None;
        }
        let weight = sums.map(|sum| sum[3].min(1.0));
        let near = sums.map(|&[r, g, b, w]| [r, g, b].map(|v| v / w.max(1e-4)));
        let lights = near.zip(&weight, |&rgb, &w| (luma(rgb), w > 0.0));
        let lights: Vec<_> = lights.data().iter().filter(|(_, on)| *on).collect();
        let lights: Vec<_> = lights.into_iter().map(|(light, _)| *light).collect();
        let most = percentile_f32(&lights, DARKER);
        let near = near.map(|&rgb| {
            let by = (most / luma(rgb).max(1e-3)).min(1.0);
            rgb.map(|v| v * by)
        });
        let rgb = cv::gaussian_blur(&spread(&near, &weight), 4.0, Border::Reflect101);
        Some(Self { origin, step, rgb })
    }

    fn at(&self, p: DVec2) -> [f32; 3] {
        let cell = (p - self.origin) / self.step - 0.5;
        sample::at_rgb(&self.rgb, cell.y, cell.x, Edge::Nearest).map(|v| DIM * v as f32)
    }

    /// The same for each cell of `draft`.
    pub fn on(&self, draft: &Draft) -> Rgb {
        let (h, w) = draft.locks.shape();
        Grid::par_from_fn(h, w, |y, x| self.at(draft.middle((y, x))))
    }

    /// Tones down what lies hidden of the hair at the back, `image` and its
    /// `draft`, below the eyes. It is often painted in full light.
    pub fn dim(&self, draft: &mut Draft, image: &mut Rgba8, head: &Head) {
        let (h, w) = draft.locks.shape();
        let hidden = draft.veil.map(|&veil| veil > 0.5);
        if !hidden.any() {
            return;
        }
        // The soft edges of two layers side by side are no gap.
        let hairline = morph::ellipse((1.5 * draft.fine).ceil() as usize);
        let hidden = morph::close(&hidden, &hairline, 1);
        let deep = sample::inset(&hidden);
        // What shows in a crack keeps its color, but nothing around it.
        let crack = morph::ellipse(((CRACK * draft.face).round() as usize).max(1));
        let far = sample::inset(&morph::close(&hidden, &crack, 1));
        let into = deep.zip(&far, |&deep, &far| {
            let clear = smoothstep((deep / draft.fine - 1.0) / 2.0);
            clear * smoothstep(far / (INTO * draft.face))
        });
        let sums = draft
            .rgb
            .zip(&draft.drawn, |&[r, g, b], &a| [r * a, g * a, b * a, a]);
        let own = cv::gaussian_blur(&sums, 0.05 * draft.face, Border::Reflect101);
        // What each colour is multiplied by, and what is added to it.
        let tint = Grid::par_from_fn(h, w, |y, x| {
            let at = (y, x);
            let p = draft.middle(at);
            let low = smoothstep((head.at(p).y + 0.2) / 0.4);
            let into = into[at] * low;
            let [r, g, b, a] = own[at];
            if into <= 0.0 || a < 0.01 {
                return [[1.0; 3], [0.0; 3]];
            }
            let own = [r, g, b].map(|v| (v / a).max(0.01));
            let tone = self.at(p);
            let brighter = 1.0 - luma(tone) / luma(own);
            let share = into as f32 * smoothstep_f32(brighter / 0.1);
            let by = std::array::from_fn(|c| 1.0 - share + share * KEEP * tone[c] / own[c]);
            [by, tone.map(|v| share * (1.0 - KEEP) * v)]
        });
        let by = draft.by;
        let (rows, columns) = image.shape();
        let shaded = Grid::par_from_fn(rows, columns, |y, x| {
            let [r, g, b, a] = image[(y, x)];
            if a == 0 {
                return [r, g, b, a];
            }
            let cell = |i: usize| (i as f64 + 0.5) / by - 0.5;
            let read = |of: usize| {
                let part = |x: usize, y: usize| tint[(y.min(h - 1), x.min(w - 1))][of];
                bilinear(part, cell(x), cell(y))
            };
            let (by, add) = (read(0), read(1));
            let mut out = [r, g, b, a];
            for (c, v) in out.iter_mut().take(3).enumerate() {
                *v = (f32::from(*v) * by[c] + 255.0 * add[c] + 0.5).clamp(0.0, 255.0) as u8;
            }
            out
        });
        *image = shaded;
        draft.rgb.zip_apply(&tint, |rgb, [by, add]| {
            for (c, v) in rgb.iter_mut().enumerate() {
                *v = *v * by[c] + add[c];
            }
        });
    }
}

/// Between the four cells around a place.
fn bilinear(cells: impl Fn(usize, usize) -> [f32; 3], x: f64, y: f64) -> [f32; 3] {
    let (x, y) = (x.max(0.0), y.max(0.0));
    let (left, top) = (x as usize, y as usize);
    let (fx, fy) = (x.fract() as f32, y.fract() as f32);
    let [a, b, c, d] = [
        cells(left, top),
        cells(left + 1, top),
        cells(left, top + 1),
        cells(left + 1, top + 1),
    ];
    std::array::from_fn(|i| {
        (a[i] * (1.0 - fx) + b[i] * fx) * (1.0 - fy) + (c[i] * (1.0 - fx) + d[i] * fx) * fy
    })
}

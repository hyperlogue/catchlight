//! A hair layer at a common scale, and what its paint says about where the
//! hair runs and where it parts.

use std::f64::consts::FRAC_PI_2;

use glam::{DVec2, dvec2};

use super::super::frame::Anchors;
use super::super::layers::{FACE_LINE, FACE_OUT, HEADBACK, HairPiece, Layer, Stack, premultiplied};
use crate::grid::{Gray, Grid, Mask, Rgb};
use crate::layers::Blend;
use crate::ops::filter::{self, Edge};
use crate::ops::resample::{self, Taps};
use crate::ops::{color, morph, par, sample};

/// Working pixels across a face. The numbers of the splitter hold at this
/// scale only.
pub const FACE: f64 = 240.0;
/// Paint fainter than this is not hair to follow.
pub const FAINT: f32 = 0.2;
/// Clear pixels around the sheet, more than any step across it is long.
const PAD: usize = 6;
/// The tags of what lies on the face begin with these.
const ON_FACE: [&str; 5] = ["eye", "irides", "nose", "mouth", "blush"];

pub struct Sheet {
    /// Working pixels per canvas pixel.
    pub scale: f64,
    /// The canvas point at the corner of the first pixel.
    pub origin: DVec2,
    pub rgb: Rgb,
    pub alpha: Gray,
}

impl Sheet {
    pub fn read(layer: &Layer, face: f64) -> Self {
        let [x, y, w, h] = layer.place;
        let scale = FACE / face;
        let size = |length: f64| (length * scale).round().max(1.0) as usize;
        let paint = premultiplied(&layer.image);
        let shape = (size(h), size(w));
        let paint = if shape.1 < layer.image.w() {
            resample::shrink(&paint, shape)
        } else {
            resample::resize_cubic(&paint, shape)
        };
        let paint = paint.map(|p| p.map(|v| v.clamp(0.0, 1.0)));
        let paint = paint.pad(PAD, PAD, PAD, PAD, [0.0; 4]);
        let alpha = paint.map(|p| p[3]);
        // Colours in soft edges come from the solid paint next to them.
        let firm = if alpha.data().iter().any(|&a| a > 0.6) {
            sample::nearest_cell(&alpha.map(|&a| a <= 0.6))
        } else {
            alpha.like(|at| at)
        };
        let rgb = firm.map(|&at| {
            let [r, g, b, a] = paint[at];
            [r, g, b].map(|v| (v / a.max(1e-3)).clamp(0.0, 1.0))
        });
        Self {
            scale,
            origin: dvec2(x, y) - PAD as f64 / scale,
            rgb,
            alpha,
        }
    }

    pub fn to_canvas(&self, pixel: DVec2) -> DVec2 {
        self.origin + pixel / self.scale
    }

    pub fn solid(&self) -> Mask {
        self.alpha.map(|&a| a > FAINT)
    }
}

/// The head's own frame. Positions in it are in half face widths, across from
/// its middle line and down from the eyes.
pub struct Head {
    pub roll: super::super::frame::Roll,
    pub middle: DVec2,
    pub half: f64,
    /// How far the crown lies above the eyes.
    pub crown: f64,
}

impl Head {
    /// The head under `sheets`, its front hair if it has any.
    pub fn of<'a>(a: &Anchors, face: f64, sheets: impl IntoIterator<Item = &'a Sheet>) -> Self {
        let half = face / 2.0;
        let mut head = Self {
            roll: a.roll,
            middle: dvec2(f64::midpoint(a.cx, a.face.cx()), a.eye_y),
            half,
            crown: 0.0,
        };
        for sheet in sheets {
            let places = head.places(sheet);
            let hair = places.data().iter().zip(sheet.alpha.data());
            let top = hair.filter(|(_, alpha)| **alpha > 0.5).map(|(p, _)| -p.y);
            head.crown = top.fold(head.crown, f64::max);
        }
        // Loops of a ponytail can stand far above the head.
        head.crown = head.crown.min(2.6 * (a.chin_y - a.eye_y) / half);
        head
    }

    pub fn at(&self, p: DVec2) -> DVec2 {
        (self.roll.to_aligned(p) - self.middle) / self.half
    }

    pub fn places(&self, sheet: &Sheet) -> Grid<DVec2> {
        sheet
            .alpha
            .par_like(|(y, x)| self.at(sheet.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5))))
    }

    /// Whether hair at `place` lies on the skull and never swings.
    pub fn holds(&self, place: DVec2, front: bool) -> bool {
        let across = place.x * place.x;
        let edge = if front {
            (0.56 - 0.30 * across).clamp(0.12, 1.0)
        } else {
            (0.35 - 0.35 * across).clamp(-0.25, 1.0)
        };
        place.y < -self.crown * edge
    }
}

pub struct Strokes {
    /// Lab lightness.
    pub light: Gray,
    /// How strongly each pixel is inked.
    pub line: Grid<f64>,
    /// How much of a border each pixel is, by its ink or a step in colour.
    pub ink: Grid<f64>,
    /// The way the hair runs, either way along it.
    pub flow: Grid<DVec2>,
    /// How sure `flow` is.
    pub sure: Grid<f64>,
}

fn smooth(grid: &Gray, sigma: f64) -> Gray {
    let kernel = filter::gaussian_kernel(sigma, 0);
    resample::separable(grid, &kernel, &kernel)
}

/// First derivatives across and down.
fn slopes(grid: &Gray, sigma: f64) -> [Gray; 2] {
    let [flat, slope] = [0, 1].map(|order| filter::gaussian_kernel(sigma, order));
    let (across, down) = par::join(
        || resample::separable(grid, &flat, &slope),
        || resample::separable(grid, &slope, &flat),
    );
    [across, down]
}

/// How strong a dark line is through each pixel, and the angle it runs at.
fn ridges(light: &Gray) -> Grid<[f32; 2]> {
    let scales = par::map(&[1.0, 1.5, 2.2], |&sigma: &f64| {
        let [k0, k1, k2] = [0, 1, 2].map(|order| filter::gaussian_kernel(sigma, order));
        let xx = resample::separable(light, &k0, &k2);
        let yy = resample::separable(light, &k2, &k0);
        let xy = resample::separable(light, &k1, &k1);
        let unit = (sigma * sigma) as f32;
        light.par_like(|at| {
            let [xx, yy, xy] = [&xx, &yy, &xy].map(|grid| grid[at] * unit);
            let (mean, spread) = (f32::midpoint(xx, yy), ((xx - yy) / 2.0).hypot(xy));
            let (high, low) = (mean + spread, mean - spread);
            let strength = if high > low.abs() * 0.8 { high } else { 0.0 };
            let angle = 0.5 * (2.0 * xy).atan2(xx - yy) + FRAC_PI_2 as f32;
            [strength.max(0.0), angle]
        })
    });
    let mut best = Grid::new(light.h(), light.w(), [0.0; 2]);
    for scale in scales {
        best.zip_apply(&scale, |best, &found| {
            if found[0] > best[0] {
                *best = found;
            }
        });
    }
    best
}

/// How much the colour changes from one side of the hair to the other.
fn steps(lab: &[Gray; 3], alpha: &Gray) -> Gray {
    let inner = morph::erode(&alpha.map(|&a| a > 0.5), &morph::cross(), 2).to_gray();
    let fine = par::map(lab, |channel| slopes(channel, 0.8));
    let tensor = |a: usize, b: usize| {
        let sum =
            inner.par_like(|at| inner[at] * fine.iter().map(|g| g[a][at] * g[b][at]).sum::<f32>());
        smooth(&sum, 4.0)
    };
    let parts = par::map(&[(0, 0), (0, 1), (1, 1)], |&(a, b)| tensor(a, b));
    let broad = par::map(lab, |channel| slopes(channel, 1.2));
    inner.par_like(|at| {
        let [xx, xy, yy] = [0, 1, 2].map(|k| parts[k][at]);
        // Where the colours do not vary the hair counts as upright.
        let angle = 0.5 * (2.0 * xy).atan2(xx - yy) + FRAC_PI_2 as f32;
        let (sin, cos) = angle.sin_cos();
        let across = broad.iter().map(|[dx, dy]| dy[at] * cos - dx[at] * sin);
        across.map(|v| v * v).sum::<f32>().sqrt()
    })
}

/// The way the hair runs, from its ink and its outline.
fn flow(ridges: &Grid<[f32; 2]>, alpha: &Gray) -> (Grid<DVec2>, Grid<f64>) {
    let soft = smooth(alpha, 1.5);
    let sobel = |down: [f32; 3], across: [f32; 3]| resample::separable(&soft, &down, &across);
    let (side, slope) = ([1.0, 2.0, 1.0], [-1.0, 0.0, 1.0]);
    let (dx, dy) = (sobel(side, slope), sobel(slope, side));
    // Twice the angle, so that both ways along a line agree.
    let mut votes: [Gray; 3] = std::array::from_fn(|_| Grid::new(alpha.h(), alpha.w(), 0.0));
    for (y, x, &[strength, angle]) in ridges.cells() {
        let at = (y, x);
        let ink = (strength / 10.0).clamp(0.0, 1.0).powf(1.5);
        let (gx, gy) = (dx[at], dy[at]);
        let rim = (gx.hypot(gy) / 2.0).clamp(0.0, 1.0) * 0.6;
        let along = gy.atan2(gx) + FRAC_PI_2 as f32;
        let ([s1, c1], [s2, c2]) = (
            <[f32; 2]>::from((2.0 * angle).sin_cos()),
            <[f32; 2]>::from((2.0 * along).sin_cos()),
        );
        votes[0][at] = ink * c1 + rim * c2;
        votes[1][at] = ink * s1 + rim * s2;
        votes[2][at] = ink + rim;
    }
    let spread = par::map(&votes, |vote| {
        let (near, far) = par::join(|| smooth(vote, 5.0), || smooth(vote, 15.0));
        near.zip(&far, |a, b| f64::from(a + 0.15 * b))
    });
    let (h, w) = alpha.shape();
    let flow = Grid::par_from_fn(h, w, |y, x| {
        let at = (y, x);
        DVec2::from_angle(0.5 * spread[1][at].atan2(spread[0][at]))
    });
    let sure = Grid::par_from_fn(h, w, |y, x| {
        let at = (y, x);
        let agree = spread[0][at].hypot(spread[1][at]) / (spread[2][at] + 1e-4);
        (1.6 * agree).clamp(0.0, 1.0)
    });
    (flow, sure)
}

impl Strokes {
    pub fn of(sheet: &Sheet) -> Self {
        let lab = color::cv_lab(&sheet.rgb);
        let lab = [0, 1, 2].map(|c| lab.channel(c));
        let (ridges, step) = par::join(|| ridges(&lab[0]), || steps(&lab, &sheet.alpha));
        let line = smooth(&ridges.map(|r| r[0] / 12.0), 0.6);
        let step = smooth(&step, 0.6);
        let ink = line.zip(&step, |&line, &step| {
            let edge = (f64::from(step) / 12.0 - 0.12).clamp(0.0, 1.5);
            ((f64::from(line) - 0.10) / 0.55 + 0.45 * edge).clamp(0.0, 1.0)
        });
        let (flow, sure) = flow(&ridges, &sheet.alpha);
        let [light, ..] = lab;
        Self {
            light,
            line: line.map(|&v| f64::from(v)),
            ink,
            flow,
            sure,
        }
    }
}

/// What a hair layer can lie over.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Under {
    Skin,
    Neck,
    Body,
}

impl Under {
    pub fn of(layer: &Layer) -> Option<Self> {
        let tag = layer.tag.as_str();
        let plain = layer.opacity >= 1.0 && layer.blend == Blend::Normal && layer.masks.is_empty();
        let extra = tag.contains("hair")
            || tag.contains("shadow")
            || tag == "headwear"
            || tag == HEADBACK
            || tag == FACE_OUT
            || tag.starts_with(FACE_LINE)
            || ON_FACE.iter().any(|part| tag.starts_with(part))
            || HairPiece::of(layer).is_some();
        if !plain || extra {
            return None;
        }
        Some(match tag {
            "face" => Self::Skin,
            "neck" => Self::Neck,
            _ if tag.starts_with("ear") => Self::Skin,
            _ => Self::Body,
        })
    }
}

/// The body below the neck, with what it wears.
pub fn body(stack: &Stack) -> Vec<&Layer> {
    let layers = stack.layers.iter();
    layers
        .filter(|layer| Under::of(layer) == Some(Under::Body))
        .collect()
}

/// The face with all of its outline.
pub fn heads(stack: &Stack) -> impl Iterator<Item = &Layer> {
    let layers = stack.layers.iter();
    layers.filter(|layer| layer.tag == "face" || layer.tag == HEADBACK)
}

/// How opaque the chosen layers are together at each cell of a grid laid on
/// the canvas from `origin` with `step` between its cells.
pub fn opacity<'a>(
    layers: impl IntoIterator<Item = &'a Layer>,
    origin: DVec2,
    step: DVec2,
    (h, w): (usize, usize),
) -> Gray {
    let layers: Vec<_> = layers.into_iter().collect();
    let read = par::map(&layers, |layer| {
        let texels = layer.texels_per_unit();
        // A finer drawing is smoothed down to the grid's own detail.
        let ratio = (texels * step).max_element();
        let kernel = if ratio > 1.5 {
            filter::gaussian_kernel(0.4 * ratio, 0)
        } else {
            vec![1.0]
        };
        let corner = dvec2(layer.place[0], layer.place[1]);
        let taps = |cells: usize, count: usize, k: usize| {
            let places = (0..count).map(|i| {
                let p = origin[k] + (i as f64 + 0.5) * step[k];
                (p - corner[k]) * texels[k] - 0.5
            });
            Taps::at(cells, Edge::Constant, &kernel, places)
        };
        let (rows, columns) = layer.alpha.shape();
        resample::resample(&layer.alpha, &taps(rows, h, 1), &taps(columns, w, 0))
    });
    let mut out = Grid::new(h, w, 0.0_f32);
    for alpha in read {
        out.zip_apply(&alpha, |out, &a| *out = out.max(a));
    }
    out
}

/// How opaque skin, the neck and the clothes are under a sheet of hair.
pub struct Cover {
    /// The ears are skin too.
    pub skin: Gray,
    pub ears: Gray,
    /// The face without them.
    pub head: Gray,
    pub neck: Gray,
    pub body: Gray,
}

impl Cover {
    pub fn read(stack: &Stack, sheet: &Sheet) -> Self {
        let step = DVec2::splat(1.0 / sheet.scale);
        let of = |kind: Under| {
            let layers = stack.layers.iter().filter(|l| Under::of(l) == Some(kind));
            opacity(layers, sheet.origin, step, sheet.alpha.shape())
        };
        let ears = stack.layers.iter().filter(|l| l.tag.starts_with("ear"));
        let ears = opacity(ears, sheet.origin, step, sheet.alpha.shape());
        let head = opacity(heads(stack), sheet.origin, step, sheet.alpha.shape());
        let (skin, (neck, body)) = par::join(
            || of(Under::Skin),
            || par::join(|| of(Under::Neck), || of(Under::Body)),
        );
        Self {
            skin,
            ears,
            head,
            neck,
            body,
        }
    }
}

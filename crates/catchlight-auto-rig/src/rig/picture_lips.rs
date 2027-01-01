//! Closed lips between those of the drawing and those of a picture that was made
//! for the rig. The drawing has its mouth only a few dozen pixels wide, so next to
//! the pictures of an open one it is blurred and coarse.

use glam::{DVec2, dvec2};

use super::expr::{Curve, Hole};
use super::expression_art::{Line, unit};
use super::expression_guides::{Contour, MouthArtwork, MouthGuide, MouthName};
use super::mouth_art::DENSITY;
use crate::grid::{Gray, Grid, Mask, Rgb};
use crate::ops::color::luma;
use crate::ops::filter::{Edge, gaussian_1d, median_1d, smooth};
use crate::ops::label::label;
use crate::ops::math::{
    linspace, median, median_f32, median_rgb, quantile, quantile_f32, smoothstep,
};
use crate::ops::resample::{bilinear, gaussian, gaussian_axes};
use crate::ops::{morph, sample};
use crate::paint::nc_fill;

/// How much something takes of each colour of the light that bare skin gives back.
pub type Takes = [f32; 3];

/// Tells what closed lips take at points of the mouth.
pub type TakesAt<'a> = &'a dyn Fn(&Grid<DVec2>) -> Grid<Takes>;

/// What paint that is laid on a `face` takes of its light.
pub fn takes([r, g, b, alpha]: [f32; 4], face: [f32; 3]) -> Takes {
    let paint = [r, g, b];
    three(|c| alpha * (1.0 - paint[c] / face[c].max(0.05)))
}

/// The thinnest paint on a `face` that takes so much of its light.
pub fn paint(takes: Takes, face: [f32; 3]) -> [f32; 4] {
    let shown = three(|c| (face[c] * (1.0 - takes[c])).clamp(0.0, 1.0));
    let covers = three(|c| {
        let most = if shown[c] < face[c] {
            face[c]
        } else {
            1.0 - face[c]
        };
        (shown[c] - face[c]).abs() / most.max(1e-3)
    });
    let alpha = covers.into_iter().fold(0.0, f32::max).min(1.0);
    let [r, g, b] = three(|c| face[c] + (shown[c] - face[c]) / alpha.max(1e-3));
    [r, g, b, alpha].map(|v| v.clamp(0.0, 1.0))
}

/// How far the lips are laid out along their line and across it, in widths of the
/// mouth.
const ALONG: [f64; 2] = [-0.35, 1.35];
const ACROSS: [f64; 2] = [-0.45, 0.75];
/// The least that lips with a colour are pinker than the skin.
const PINK: f32 = 0.012;

fn three(f: impl FnMut(usize) -> f32) -> Takes {
    [0, 1, 2].map(f)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + t * (b - a)
}

fn mix(a: Takes, b: Takes, t: f32) -> Takes {
    three(|c| lerp(a[c], b[c], t))
}

/// How much pinker than the skin it is where so much is taken.
fn pink([r, g, _]: Takes) -> f32 {
    g - r
}

/// `values` at a place between two of them.
fn between(values: &[f64], x: f64) -> f64 {
    let last = values.len() - 1;
    let x = x.clamp(0.0, last as f64);
    let first = (x as usize).min(last - 1);
    values[first] + (x - first as f64) * (values[first + 1] - values[first])
}

/// A mouth laid out straight, with the line between its lips in the middle row.
#[derive(Debug, Clone, Copy)]
struct Space {
    /// How many cells there are to a width of the mouth.
    cells: f64,
}

impl Space {
    fn row(self, v: f64) -> f64 {
        (v - ACROSS[0]) * self.cells - 0.5
    }

    fn column(self, u: f64) -> f64 {
        (u - ALONG[0]) * self.cells - 0.5
    }

    fn u(self, x: usize) -> f64 {
        ALONG[0] + (x as f64 + 0.5) / self.cells
    }

    fn v(self, y: usize) -> f64 {
        ACROSS[0] + (y as f64 + 0.5) / self.cells
    }

    fn width(self) -> usize {
        ((ALONG[1] - ALONG[0]) * self.cells).round() as usize
    }

    fn grid<T: Send>(self, at: impl Fn(usize, usize) -> T + Send + Sync) -> Grid<T> {
        let height = ((ACROSS[1] - ACROSS[0]) * self.cells).round() as usize;
        Grid::par_from_fn(height, self.width(), at)
    }

    /// The cells between two places along the line and two across it.
    fn within(self, us: [f64; 2], vs: [f64; 2]) -> impl Iterator<Item = (usize, usize)> + Clone {
        let columns = self.column(us[0]).ceil() as usize..=self.column(us[1]) as usize;
        let rows = self.row(vs[0]).ceil() as usize..=self.row(vs[1]) as usize;
        rows.flat_map(move |y| columns.clone().map(move |x| (y, x)))
    }
}

/// What a picture of closed lips takes of the light of the `ground` that it is laid
/// on, at each of its pixels. One whose edges are soft can show the lips in a patch of
/// skin, and what that itself takes is none of theirs.
fn taken(art: &MouthArtwork, skin: [f32; 3], ground: [f32; 3]) -> Grid<Takes> {
    /// How much pinker than the skin the rim of bare lips is at least.
    const BARE: f32 = 0.05;
    let image = unit(&art.closed_image);
    let whole = image.map(|&paint| takes(paint, ground).map(|takes| takes.max(0.0)));
    if image.data().iter().all(|p| p[3] == 0.0 || p[3] == 1.0) {
        return whole;
    }
    let inside = sample::inset(&image.map(|p| p[3] > 0.5));
    let rgb: Rgb = image.map(|&[r, g, b, _]| [r, g, b]);
    let rim = inside.map(|inside| (2.5..=5.0).contains(inside));
    let lights: Vec<f32> = rgb.select(&rim).into_iter().map(luma).collect();
    if lights.is_empty() {
        return whole;
    }
    // A line can cross it.
    let pale = quantile_f32(&lights, 0.5) - 0.02;
    let rim = rim.zip(&rgb, |&rim, &rgb| rim && luma(rgb) >= pale);
    let colour = median_rgb(&rgb.select(&rim));
    if pink(three(|c| skin[c] - colour[c])) > BARE {
        return whole;
    }
    let patch = nc_fill(&rgb, &rim, 4.0);
    rgb.like(|at| {
        let own = smoothstep((inside[at] - 2.0) / 5.0) as f32;
        three(|c| own * (1.0 - rgb[at][c] / patch[at][c].max(0.05)).max(0.0))
    })
}

/// The line between the lips.
struct Stroke {
    /// How far below the middle row it is at each column and half of how wide it is,
    /// both in cells, and how sure it is there.
    off: Vec<f64>,
    half: Vec<f64>,
    known: Vec<f64>,
    /// Where along the mouth it starts and ends.
    ends: [f64; 2],
}

impl Stroke {
    fn none(space: Space) -> Self {
        let zero = || vec![0.0; space.width()];
        Self {
            off: zero(),
            half: zero(),
            known: zero(),
            ends: [0.0, 1.0],
        }
    }

    /// `bend` tells how far down the middle row really goes at each column.
    fn find(space: Space, takes: &Grid<Takes>, bend: &[f64]) -> Option<Self> {
        /// How far from the middle it is looked for. It is darker than the paint so
        /// far above it and below it, and no thicker than this to either side.
        const NEAR: f64 = 0.03;
        const BESIDE: f64 = 0.04;
        const THICK: f64 = 0.06;
        /// How far beyond the corners it can go.
        const PAST: f64 = 0.06;
        /// Over what length it bends, and its width changes.
        const BENDS: [f64; 2] = [0.126, 0.093];
        /// The least that it takes more than the paint beside it where it is strong,
        /// and the share of that from which on it tells where it is.
        const LEAST: f64 = 0.06;
        const FAINT: f64 = 0.1;
        let middle = space.row(0.0);
        let near = NEAR * space.cells;
        let near = (middle - near).ceil() as usize..=(middle + near) as usize;
        let [beside, thick] = [BESIDE, THICK].map(|reach| (reach * space.cells) as usize);
        let across = |x: usize| {
            let dark = |y: usize| f64::from(luma(takes[(y, x)]));
            let over = |y: usize, reach: usize| {
                let [mut above, mut below] = [f64::INFINITY; 2];
                for off in 0..=reach {
                    above = above.min(dark(y - off));
                    below = below.min(dark(y + off));
                }
                dark(y) - above.max(below)
            };
            let depths = near.clone().map(|y| (over(y, beside), y));
            let deepest = depths.max_by(|a, b| a.0.total_cmp(&b.0));
            let (depth, top) = deepest.unwrap_or((0.0, middle as usize));
            let level = dark(top) - 0.5 * over(top, thick);
            let edge = |step: isize| {
                let mut y = top;
                while y.abs_diff(top) < thick {
                    let next = y.wrapping_add_signed(step);
                    let (here, there) = (dark(y), dark(next));
                    if there < level {
                        return y as f64 + step as f64 * (here - level) / (here - there);
                    }
                    y = next;
                }
                y as f64
            };
            (depth, edge(-1), edge(1))
        };
        let across: Vec<_> = (0..space.width()).map(across).collect();
        let depth = |x: usize| {
            let within = (-PAST..1.0 + PAST).contains(&space.u(x));
            if within { across[x].0 } else { 0.0 }
        };
        let depths: Vec<f64> = (0..space.width()).map(depth).collect();
        let corners = [0.0, 1.0].map(|u| space.column(u) as usize);
        let inner = &depths[corners[0]..corners[1]];
        let strong = quantile(inner, 0.9);
        // The thin ends of lips alone would pass for one.
        if strong < LEAST || median(inner) < FAINT * strong {
            return None;
        }
        let weight = |x: usize| {
            let (share, width) = (depths[x] / strong, across[x].2 - across[x].1);
            let told = share > FAINT && width < 1.9 * thick as f64;
            if told { share } else { 0.0 }
        };
        let weights: Vec<f64> = (0..space.width()).map(weight).collect();
        let even = |value: &dyn Fn(usize) -> f64, wave: f64| -> Vec<f64> {
            let values: Vec<_> = (0..space.width()).map(|x| [value(x)]).collect();
            let even = smooth(&values, &weights, wave * space.cells);
            even.into_iter().map(|[value]| value).collect()
        };
        let row = |x: usize| f64::midpoint(across[x].1, across[x].2) - middle + bend[x];
        let course = even(&row, BENDS[0]);
        let off: Vec<f64> = course.iter().zip(bend).map(|(a, b)| a - b).collect();

        // It ends where it has half of the ink that it has just inside.
        let end = |corner: f64, side: f64| {
            let place = |inwards: f64| space.column(corner + side * inwards).round() as usize;
            let inside = [0.03, 0.04, 0.05, 0.06, 0.07, 0.08].map(|inwards| depths[place(inwards)]);
            let least = (0.5 * median(&inside)).max(FAINT * strong);
            let steps = (0..=(2.0 * PAST * space.cells) as usize).map(|i| i as f64 / space.cells);
            let mut steps = steps.map(|step| step - PAST);
            let found = steps.find(|&inwards| depths[place(inwards)] >= least);
            corner + side * found.unwrap_or(0.0)
        };
        let ends = [end(0.0, 1.0), end(1.0, -1.0)];
        let held = ends.map(|end| space.column(end));
        let share: Vec<f64> = depths.iter().map(|depth| depth / strong).collect();
        let share = gaussian_1d(&share, 0.008 * space.cells, Edge::Nearest);
        Some(Self {
            off: (0..space.width())
                .map(|x| between(&off, (x as f64).clamp(held[0], held[1])))
                .collect(),
            half: even(&|x| (across[x].2 - across[x].1) / 2.0, BENDS[1]),
            known: share
                .iter()
                .map(|share| ((share - 0.01) / 0.05).clamp(0.0, 1.0))
                .collect(),
            ends,
        })
    }

    /// How much of the light the line can take in a cell, where it is blurred for
    /// `blur` cells beyond its edges, which are `soft` cells wide.
    fn covers(&self, space: Space, (y, x): (usize, usize), blur: f64, soft: f64) -> f32 {
        let off = (y as f64 - space.row(0.0)).abs();
        let near = (self.half[x] + blur - off) / soft + 0.5;
        near.clamp(0.0, 1.0) as f32
    }

    /// `takes`, which has the line in the middle, with that as smooth along it as
    /// pixels that are `soft` cells wide hide.
    fn steadied(&self, space: Space, takes: &Grid<Takes>, soft: f64) -> Grid<Takes> {
        let steady = gaussian_axes(takes, 0.01, 2.5 * soft);
        takes.par_like(|at| {
            let u = space.u(at.1);
            let inside = (u - self.ends[0]).min(self.ends[1] - u) / 0.04;
            let near = self.covers(space, at, 3.0 * soft, 2.0 * soft);
            mix(takes[at], steady[at], near * smoothstep(inside) as f32)
        })
    }
}

/// What is painted below the line in the middle of the mouth.
#[derive(Debug, Clone, Copy)]
struct Below {
    /// How far down the lip reaches, and where the darkest of a shade below it is.
    end: f64,
    shade: Option<f64>,
}

impl Below {
    fn read(space: Space, paint: &Grid<Takes>) -> Self {
        /// Where a lip is painted in any case, and where it can end.
        const LIP: [f64; 2] = [0.03, 0.08];
        const ENDS: [f64; 2] = [0.055, 0.55];
        let at = |v: f64| (v * space.cells) as usize;
        let first = space.row(0.0).ceil() as usize;
        let columns = space.column(0.35).ceil() as usize..=space.column(0.65) as usize;
        let row = |i: usize| {
            let row: Vec<Takes> = columns.clone().map(|x| paint[(first + i, x)]).collect();
            median_rgb(&row)
        };
        let rows: Vec<Takes> = (0..at(ENDS[1])).map(row).collect();
        let lip = median_rgb(&rows[at(LIP[0])..at(LIP[1])]);
        let place = |i: usize| (i as f64 + 0.5) / space.cells;

        // Only a shade gets darker again further down.
        let (mut palest, mut rise, mut dip, mut darkest) = (at(ENDS[0]), 0.0, 0, 0);
        for i in at(ENDS[0])..rows.len() {
            if luma(rows[i]) < luma(rows[palest]) {
                palest = i;
            }
            let risen = luma(rows[i]) - luma(rows[palest]);
            if risen > rise {
                (rise, dip, darkest) = (risen, palest, i);
            }
        }
        if rise > (0.3 * luma(lip) + 0.006).max(0.015) {
            let pale = luma(rows[dip]) + 0.25 * rise;
            let starts = (dip..darkest).rev().find(|&i| luma(rows[i]) < pale);
            return Self {
                end: place(starts.unwrap_or(dip)),
                shade: Some(place(darkest)),
            };
        }
        let pale = |i: &usize| pink(rows[*i]) < 0.62 * pink(lip).max(PINK);
        let end = (at(ENDS[0])..rows.len()).find(pale);
        Self {
            end: place(end.unwrap_or(rows.len() - 1)),
            shade: None,
        }
    }
}

/// Closed lips in parts, laid out straight.
struct Lips {
    /// What the lips take, what something below them does, and the line over both.
    lip: Grid<Takes>,
    shade: Grid<Takes>,
    line: Grid<Takes>,
    half: Vec<f64>,
    below: Below,
}

impl Lips {
    /// `takes` has its line in the middle, and a pixel is `soft` cells wide in it.
    fn read(space: Space, takes: &Grid<Takes>, stroke: &Stroke, soft: f64) -> Self {
        /// How many pixels beyond its edges the line is still blurred.
        const BLURRED: f64 = 2.0;
        /// How long a gloss beside it is at most.
        const GLOSS: f64 = 0.17;
        let middle = space.row(0.0);
        let half: Vec<f64> = stroke
            .half
            .iter()
            .map(|half| half.max(0.6 * soft))
            .collect();
        let stroke = &Stroke {
            half,
            known: stroke.known.clone(),
            off: Vec::new(),
            ..*stroke
        };
        let beside = |side: f64| -> Vec<Takes> {
            let seen = |x: usize| {
                let off = stroke.half[x] + BLURRED * soft;
                bilinear(takes, x as f64, middle + side * off)
            };
            let seen: Vec<Takes> = (0..space.width()).map(seen).collect();
            let even = |c: usize| {
                let values: Vec<f64> = seen.iter().map(|seen| f64::from(seen[c])).collect();
                let long = (GLOSS * space.cells) as usize | 1;
                let steady = median_1d(&values, long, Edge::Nearest);
                gaussian_1d(&steady, 0.02 * space.cells, Edge::Nearest)
            };
            let channels = [0, 1, 2].map(even);
            let at = |x: usize| three(|c| channels[c][x] as f32);
            (0..space.width()).map(at).collect()
        };
        let [above, below] = [-1.0, 1.0].map(beside);
        let inked = |at: (usize, usize)| {
            let past = (-space.u(at.1)).max(space.u(at.1) - 1.0);
            let sure = stroke.known[at.1] * smoothstep((0.05 - past) / 0.02);
            stroke.covers(space, at, BLURRED * soft, soft) * sure as f32
        };
        let behind = takes.par_like(|at| {
            let under = smoothstep((at.0 as f64 - middle) / soft / 2.0 + 0.5) as f32;
            mix(takes[at], mix(above[at.1], below[at.1], under), inked(at))
        });
        let line = takes.par_like(|at| {
            three(|c| {
                let left = (1.0 - takes[at][c]) / (1.0 - behind[at][c]).max(0.03);
                inked(at) * (1.0 - left).clamp(0.0, 1.0)
            })
        });
        let paint = gaussian(&behind, 0.7 * soft);
        let below = Below::read(space, &paint);
        let part = |shade: bool| {
            paint.par_like(|at| {
                let past = (space.v(at.0) - below.end) * space.cells / (1.5 * soft) + 0.5;
                let under = below.shade.map_or(0.0, |_| past.clamp(0.0, 1.0)) as f32;
                let share = if shade { under } else { 1.0 - under };
                paint[at].map(|takes| share * takes)
            })
        };
        Self {
            lip: part(false),
            shade: part(true),
            line,
            half: stroke.half.clone(),
            below,
        }
    }

    /// Their paint in the colours of `own` lips. A lip that these do not show is that
    /// one itself.
    fn toned(mut self, space: Space, own: &Self, soft: f64) -> Self {
        let deep = (0.9 * own.below.end.min(self.below.end)).clamp(0.05, 0.11);
        let gain = |across: [f64; 2]| gain(space, across, [&own.lip, &self.lip]);
        let (upper, lower) = (gain([-0.11, -0.02]), gain([0.02, deep]));
        let tones = own.below.shade.and(self.below.shade);
        let tones = tones.map(|_| [&own.shade, &self.shade].map(|shade| deepest(space, shade)));
        let gloss = gloss(space, &self.lip, self.below.end, soft);
        let shine = shine(space, own, &gloss);
        let middle = space.row(0.0);
        self.lip = self.lip.par_like(|at| {
            let (takes, own) = (self.lip[at], own.lip[at]);
            let of = |gain: Option<Takes>| gain.map_or(own, |gain| three(|c| gain[c] * takes[c]));
            let under = smoothstep((at.0 as f64 - middle) / (4.0 * soft) + 0.5) as f32;
            let toned = mix(of(upper), of(lower), under);
            shine.map_or(toned, |shine| mix(toned, shine, gloss[at]))
        });
        self.shade = self.shade.map(|&takes| match (tones, lower) {
            (Some([own, drawn]), _) => own.map(|own| own * luma(takes) / luma(drawn).max(0.01)),
            (None, Some(gain)) => three(|c| gain[c] * takes[c]),
            (None, None) => takes,
        });
        if lower.is_none() {
            self.below.end = own.below.end;
        }
        self
    }
}

/// By how much more the drawing's lip takes than the picture's in the middle of the
/// mouth, where that has one.
fn gain(space: Space, across: [f64; 2], [own, picture]: [&Grid<Takes>; 2]) -> Option<Takes> {
    let zone = space.within([0.3, 0.7], across);
    let pinks: Vec<f32> = zone.clone().map(|at| pink(picture[at])).collect();
    let most = quantile_f32(&pinks, 0.95);
    if most < PINK {
        return None;
    }
    let painted: Vec<_> = zone.filter(|&at| pink(picture[at]) > 0.6 * most).collect();
    let middle = |lips: &Grid<Takes>| {
        let takes: Vec<Takes> = painted.iter().map(|&at| lips[at]).collect();
        median_rgb(&takes)
    };
    let (own, picture) = (middle(own), middle(picture));
    let gain = three(|c| (own[c] / picture[c].max(0.008)).clamp(-0.3, 1.15));
    Some(if pink(own) < PINK { [0.0; 3] } else { gain })
}

/// What a shade takes in the middle of its darker half.
fn deepest(space: Space, shade: &Grid<Takes>) -> Takes {
    let zone = space.within([0.15, 0.85], [0.055, 0.6]).map(|at| shade[at]);
    let darks: Vec<f32> = zone.clone().map(luma).collect();
    let most = quantile_f32(&darks, 0.99);
    median_rgb(
        &zone
            .filter(|&takes| luma(takes) > 0.5 * most)
            .collect::<Vec<_>>(),
    )
}

/// Where the lower lip, which ends at `end`, shines, from 0 to 1: in spots that take
/// less than it and that it goes all the way around.
fn gloss(space: Space, lip: &Grid<Takes>, end: f64, soft: f64) -> Gray {
    /// How much less a spot takes at least, and how large it is, in square widths of
    /// the mouth.
    const PALER: f32 = 0.25;
    const AREA: f64 = 2e-4;
    let body = space.within([0.35, 0.65], [0.03, end.clamp(0.05, 0.15)]);
    let body: Vec<f32> = body.map(|at| luma(lip[at])).collect();
    let body = median_f32(&body).max(0.01);
    let paler = lip.map(|&takes| 1.0 - luma(takes) / body);
    let solid: Mask = paler.map(|&paler| paler < PALER);
    let mut spots = morph::fill_holes(&solid).and_not(&solid);
    for (y, x, spot) in spots.cells_mut() {
        *spot &= (space.u(x) - 0.5).abs() < 0.3 && (0.03..end).contains(&space.v(y));
    }
    let labels = label(&spots, true);
    let areas = labels.areas();
    let least = AREA * space.cells * space.cells;
    let spots = labels.mask_where(|spot| areas[spot - 1] as f64 > least);
    let shown = paler.select(&spots);
    if shown.is_empty() {
        return paler.map(|_| 0.0);
    }
    let most = quantile_f32(&shown, 0.7);
    let near = gaussian(&spots.to_gray(), soft);
    near.zip(&paler, |&near, &paler| {
        smoothstep(3.0 * f64::from(near)) as f32 * (paler / most).clamp(0.0, 1.0)
    })
}

/// What the drawing's own lip takes where it shines the most near `gloss`, if it does.
fn shine(space: Space, own: &Lips, gloss: &Gray) -> Option<Takes> {
    let spots = gloss.map(|&gloss| gloss > 0.5).points();
    let count = spots.len().max(1) as f64;
    let v = spots.iter().map(|at| space.v(at.0)).sum::<f64>() / count;
    let u = spots.iter().map(|at| space.u(at.1)).sum::<f64>() / count;
    let near = space.within([u - 0.09, u + 0.09], [v - 0.06, v + 0.06]);
    let mut near: Vec<Takes> = near.map(|at| own.lip[at]).collect();
    near.sort_by(|&a, &b| luma(a).total_cmp(&luma(b)));
    let lip = luma(near[near.len() / 2]);
    let shine = median_rgb(&near[..(near.len() / 20).max(1)]);
    (!spots.is_empty() && lip - luma(shine) > 0.3 * lip.max(0.012)).then_some(shine)
}

/// What lips between `own` and `new` ones take, by the `share` of these, half of how
/// wide their line is at each column, and how far down their lower lip reaches. Their
/// lines come to the same width first, and their lower lips and the shades below to
/// the same place, so that none shows twice.
fn blended(space: Space, [own, new]: [&Lips; 2], share: f64) -> (Grid<Takes>, Vec<f64>, f64) {
    let part = |a: f64, b: f64| a + share * (b - a);
    let end = part(own.below.end, new.below.end);
    let darkest = own.below.shade.zip(new.below.shade);
    let darkest = darkest.map(|(a, b)| part(a, b));
    let half: Vec<f64> = own
        .half
        .iter()
        .zip(&new.half)
        .map(|(&a, &b)| part(a, b))
        .collect();
    let middle = space.row(0.0);
    let moved = |lips: &Lips| {
        let below = lips.below;
        let stretch = below.end / end;
        let down = below.shade.map_or(0.0, |shade| {
            let to = darkest.unwrap_or(shade - below.end + end);
            (shade - to) * space.cells
        });
        space.grid(|y, x| {
            let (along, off) = (x as f64, y as f64 - middle);
            let lip = off * if off > 0.0 { stretch } else { 1.0 };
            let lip = bilinear(&lips.lip, along, middle + lip);
            let shade = bilinear(&lips.shade, along, y as f64 + down);
            let line = middle + off * lips.half[x] / half[x];
            (
                three(|c| lip[c] + shade[c]),
                bilinear(&lips.line, along, line),
            )
        })
    };
    let [from, to] = [own, new].map(moved);
    let share = share as f32;
    let takes = space.grid(|y, x| {
        let ((paint, line), (painted, lined)) = (from[(y, x)], to[(y, x)]);
        let paint = mix(paint, painted, share);
        three(|c| {
            let left = |line: Takes| (1.0 - line[c]).max(1e-3);
            let left = left(line).powf(1.0 - share) * left(lined).powf(share);
            1.0 - (1.0 - paint[c]) * left
        })
    });
    (takes, half, end)
}

/// The closed lips of a picture, as the drawing would have them.
pub struct PictureLips {
    space: Space,
    takes: Grid<Takes>,
    /// How far below the seam the drawing's own line is at each column, and how far
    /// the new one reaches, in cells.
    course: Vec<f64>,
    reach: Vec<f64>,
    /// How far down the lower lip reaches, in all and by what it does in the picture,
    /// and whether there is a shade below it.
    end: f64,
    stretch: f64,
    shaded: bool,
    /// Whether what the drawing has beside its mouth stays.
    beside: bool,
}

impl PictureLips {
    /// `own` tells what the drawing's own closed lips take, if it has them, and `share`
    /// how much of them the picture's replace. `None` if it has them and the picture
    /// shows no line between its lips.
    pub fn new(
        guides: &MouthGuide,
        hole: &Hole,
        skin: [f32; 3],
        own: Option<TakesAt<'_>>,
        share: f64,
    ) -> Option<Self> {
        let (art, span) = (&guides.art, hole.span());
        let least = (span * DENSITY).max(100.0);
        let space = Space {
            cells: art.reference_width.clamp(least, 2.0 * least),
        };
        let (width, soft) = (space.width(), space.cells / art.reference_width);

        let blank = || space.grid(|_, _| [0.0; 3]);
        let places = || {
            space.grid(|y, x| {
                let x = hole.x0 + space.u(x) * span;
                dvec2(x, hole.seam_y(x) + space.v(y) * span)
            })
        };
        let drawn = own.map_or_else(blank, |own| own(&places()));
        let bend = (0..width).map(|x| {
            let x = hole.x0 + space.u(x) * span;
            (hole.seam_y(x) - hole.chord_y(x)) / span * space.cells
        });
        let line = Stroke::find(space, &drawn, &bend.collect::<Vec<_>>());
        let beside = line.is_some();
        let line = line.unwrap_or_else(|| Stroke::none(space));
        let course = line.off.clone();
        let drawn = drawn.par_like(|(y, x)| bilinear(&drawn, x as f64, y as f64 + course[x]));
        let drawn = Lips::read(space, &drawn, &line, 0.5 * space.cells / span);

        // Lips that are painted on white tint the skin. Without those of the drawing to
        // tell how much, they are the colours that they are.
        let ground = if own.is_some() { [1.0; 3] } else { skin };
        let mut picture = taken(art, skin, ground);
        if soft < 1.0 {
            picture = gaussian(&picture, 0.5 / soft);
        }
        let soft = soft.max(1.0);
        let at = Line::new(art.closed_corners, art.reference_width);
        let curve = Curve::new(&guides[MouthName::Closed].upper);
        let laid = |along: &(dyn Fn(f64) -> f64 + Sync), off: &[f64]| {
            space.grid(|y, x| {
                let u = along(space.u(x));
                let off = between(off, space.column(u)) / space.cells;
                let p = at.at(u, curve.at(u) + off + space.v(y));
                bilinear(&picture, p.x, p.y)
            })
        };
        let bend: Vec<f64> = (0..width)
            .map(|x| curve.at(space.u(x)) * space.cells)
            .collect();
        let found = Stroke::find(space, &laid(&|u| u, &vec![0.0; width]), &bend);
        if found.is_none() && own.is_some() {
            return None;
        }
        let mut stroke = found.unwrap_or_else(|| Stroke::none(space));
        // It starts and ends where the drawing's line does.
        let [from, to] = line.ends;
        let shift = [0, 1].map(|i| (stroke.ends[i] - line.ends[i]).clamp(-0.05, 0.05));
        let along = |u: f64| u + shift[0] + (u - from) / (to - from) * (shift[1] - shift[0]);
        let new = laid(&along, &stroke.off);
        for values in [&mut stroke.half, &mut stroke.known] {
            let moved = (0..width).map(|x| between(values, space.column(along(space.u(x)))));
            *values = moved.collect();
        }
        stroke.ends = line.ends;
        let new = Lips::read(space, &stroke.steadied(space, &new, soft), &stroke, soft);
        let deep = new.below.end;
        let new = if own.is_some() {
            new.toned(space, &drawn, soft)
        } else {
            new
        };

        // Without a line to follow, those of the drawing give no more than their
        // colours.
        let share = if beside { share } else { 1.0 };
        let (mut takes, half, end) = blended(space, [&drawn, &new], share);
        if beside {
            takes = takes.par_like(|at| {
                let (u, v) = (space.u(at.1), space.v(at.0));
                let aside = ((-v - 0.1) / 0.03).max(((u - 0.5).abs() - 0.6) / 0.05);
                mix(takes[at], drawn.lip[at], smoothstep(aside) as f32)
            });
        }
        let reach = half.iter().zip(&course);
        let reach = reach.map(|(half, off)| (half + 0.9 * soft + off).max(0.0));
        Some(Self {
            space,
            takes,
            reach: reach.collect(),
            course,
            end,
            stretch: end / deep,
            shaded: drawn.below.shade.or(new.below.shade).is_some(),
            beside,
        })
    }

    /// How far below the seam their line reaches.
    pub fn ink(&self, hole: &Hole) -> Contour {
        let us = linspace(0.0, 1.0, 33);
        let reach = |u: f64| between(&self.reach, self.space.column(u)) / self.space.cells;
        std::array::from_fn(|i| reach(us[i]) * hole.span())
    }

    /// How deep their lower lip is across the mouth where the picture's is as deep as
    /// `drawn`.
    pub fn depth(&self, drawn: &Contour) -> Contour {
        let most = if self.shaded { self.end } else { f64::INFINITY };
        drawn.map(|depth| (depth * self.stretch).min(most))
    }

    /// What they take at points of the mouth whose lips `hole` parts, and around them
    /// what the drawing's own do.
    pub fn over(&self, hole: &Hole, points: &Grid<DVec2>, own: &Grid<Takes>) -> Grid<Takes> {
        points.par_like(|at| {
            let p = points[at];
            let u = (p.x - hole.x0) / hole.span();
            let v = (p.y - hole.seam_y(p.x)) / hole.span();
            let along = (u - ALONG[0]).min(ALONG[1] - u) / 0.06;
            let across = (v - ACROSS[0]).min(ACROSS[1] - v) / 0.05;
            let kept = smoothstep(along.min(across)) as f32;
            let x = self.space.column(u);
            let y = self.space.row(v) - between(&self.course, x);
            let own = if self.beside { own[at] } else { [0.0; 3] };
            mix(own, bilinear(&self.takes, x, y), kept)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Rgba8;
    use crate::rig::expression_guides::tests::guide;

    const SKIN: [f32; 3] = [0.96, 0.84, 0.77];
    const INK: Takes = [0.7, 0.85, 0.9];
    const PINKISH: Takes = [0.02, 0.14, 0.13];

    /// A mouth 40 units wide.
    fn hole() -> Hole {
        let xs = vec![0.0, 20.0, 40.0];
        let edge = |y: f64| vec![50.0, y, 50.0];
        Hole::new(
            xs,
            edge(45.0),
            edge(55.0),
            [dvec2(0.0, 50.0), dvec2(40.0, 50.0)],
        )
    }

    /// Closed lips, in widths of the mouth.
    #[derive(Clone, Copy)]
    struct Drawn {
        ends: [f64; 2],
        /// How far the line sinks in the middle and half of how wide it is.
        sinks: f64,
        half: f64,
        /// How deep the lip is in the middle, and what it takes.
        deep: f64,
        lip: Takes,
        /// What a round gloss in the middle of it takes.
        gloss: Option<Takes>,
    }

    const OWN: Drawn = Drawn {
        ends: [0.0, 1.0],
        sinks: 0.0,
        half: 0.012,
        deep: 0.12,
        lip: PINKISH,
        gloss: None,
    };

    impl Drawn {
        fn takes(&self, u: f64, v: f64) -> Takes {
            let bow = 4.0 * u * (1.0 - u);
            let below = v - self.sinks * bow;
            match self.gloss {
                _ if !(self.ends[0]..self.ends[1]).contains(&u) => [0.0; 3],
                _ if below.abs() < self.half => INK,
                Some(gloss) if (u - 0.5).hypot(v - 0.07) < 0.03 => gloss,
                _ if below > 0.0 && below < self.deep * bow => self.lip,
                _ => [0.0; 3],
            }
        }

        fn at(self, points: &Grid<DVec2>) -> Grid<Takes> {
            points.map(|p| self.takes(p.x / 40.0, (p.y - 50.0) / 40.0))
        }

        /// A picture of them 200 pixels wide, painted on white.
        fn picture(self) -> MouthGuide {
            let mut guide = guide();
            guide.art.closed_image = Rgba8::from_fn(150, 300, |y, x| {
                let [u, v] = [x as f64 - 50.0, y as f64 - 50.0].map(|at| (at + 0.5) / 200.0);
                let takes = self.takes(u, v);
                let [r, g, b] = takes.map(|takes| (255.0 * (1.0 - takes)).round() as u8);
                [r, g, b, if takes == [0.0; 3] { 0 } else { 255 }]
            });
            guide.art.closed_corners = [dvec2(49.5, 49.5), dvec2(249.5, 49.5)];
            guide.art.reference_width = 200.0;
            guide
        }
    }

    /// What is taken down the mouth at `u`, 200 times for each of its widths, by lips
    /// between `own` and those of `guide`.
    fn down(own: Option<Drawn>, guide: &MouthGuide, share: f64, u: f64) -> Vec<Takes> {
        let hole = hole();
        let read = |points: &Grid<DVec2>| own.unwrap().at(points);
        let own = own.map(|_| &read as TakesAt<'_>);
        let lips = PictureLips::new(guide, &hole, SKIN, own, share).unwrap();
        let points = Grid::from_fn(100, 1, |y, _| dvec2(40.0 * u, 46.0 + 0.2 * y as f64));
        let beside = own.map_or_else(|| points.map(|_| [0.0; 3]), |own| own(&points));
        lips.over(&hole, &points, &beside).column(0)
    }

    fn v(at: usize) -> f64 {
        at as f64 / 200.0 - 0.1
    }

    /// Where a column is dark, which must be in one place.
    fn line(column: &[Takes]) -> [f64; 2] {
        let dark = |takes: &Takes| luma(*takes) > 0.4;
        let first = column.iter().position(dark).unwrap();
        let last = column.iter().rposition(dark).unwrap();
        assert!(column[first..=last].iter().all(dark));
        [v(first) - 0.0025, v(last) + 0.0025]
    }

    fn near(found: f64, wanted: f64, off: f64) {
        assert!((found - wanted).abs() < off, "{found} is not {wanted}");
    }

    #[test]
    fn paint_is_as_thin_as_what_it_takes_allows() {
        for (wanted, cover) in [
            ([0.0; 3], 0.0),
            ([0.1, 0.3, 0.2], 0.3),
            ([-0.02, 0.0, 0.05], 0.48),
        ] {
            let paint = paint(wanted, SKIN);
            near(f64::from(paint[3]), cover, 1e-3);
            for (found, wanted) in takes(paint, SKIN).into_iter().zip(wanted) {
                near(f64::from(found), f64::from(wanted), 1e-3);
            }
        }
    }

    #[test]
    fn lips_are_as_much_as_asked_between_those_drawn_and_those_of_the_picture() {
        let picture = Drawn {
            half: 0.032,
            deep: 0.24,
            ..OWN
        };
        let guide = picture.picture();
        for share in [0.0, 0.5, 0.8, 1.0] {
            let column = down(Some(OWN), &guide, share, 0.5);
            let part = |own: f64, new: f64| own + share * (new - own);
            let [top, bottom] = line(&column);
            near((bottom - top) / 2.0, part(OWN.half, picture.half), 0.004);
            let end = column.iter().rposition(|&takes| pink(takes) > 0.06);
            near(v(end.unwrap()), part(OWN.deep, picture.deep), 0.008);
        }
    }

    #[test]
    fn a_picture_gives_the_form_of_the_lips_and_the_drawing_their_colours() {
        let red = Drawn {
            lip: [0.05, 0.3, 0.25],
            deep: 0.2,
            ..OWN
        };
        let pale = Drawn {
            lip: [0.0; 3],
            ..OWN
        };
        let [r, g, b] = red.lip.map(|takes| 1.0 - takes);
        let seen = takes([r, g, b, 1.0], SKIN);
        for (own, wanted) in [(Some(OWN), OWN.lip), (Some(pale), pale.lip), (None, seen)] {
            let found = down(own, &red.picture(), 1.0, 0.5)[45];
            for (found, wanted) in found.into_iter().zip(wanted) {
                near(f64::from(found), f64::from(wanted), 0.01);
            }
        }
    }

    #[test]
    fn the_line_runs_where_the_drawing_has_it_and_ends_there() {
        let own = Drawn {
            ends: [0.03, 0.98],
            sinks: 0.02,
            ..OWN
        };
        let guide = OWN.picture();
        for (u, sinks) in [(0.25, 0.015), (0.5, 0.02), (0.8, 0.0128)] {
            let [top, bottom] = line(&down(Some(own), &guide, 1.0, u));
            near(f64::midpoint(top, bottom), sinks, 0.004);
        }
        let dark = |u: f64| {
            let column = down(Some(own), &guide, 1.0, u);
            column.into_iter().map(luma).fold(0.0, f32::max)
        };
        assert!(dark(0.045) > 0.4 && dark(0.015) < 0.2);
        assert!(dark(0.965) > 0.4 && dark(0.995) < 0.2);
    }

    #[test]
    fn skin_that_a_picture_shows_round_its_lips_is_none_of_theirs() {
        let mut guide = OWN.picture();
        let painted = guide.art.closed_image.clone();
        let patch = |y: usize, x: usize| {
            let off = ((x as f64 - 150.0) / 140.0).hypot((y as f64 - 60.0) / 55.0);
            ((1.0 - off) * 30.0).clamp(0.0, 1.0)
        };
        guide.art.closed_image = Rgba8::from_fn(150, 300, |y, x| {
            let [r, g, b, a] = painted[(y, x)];
            let lips = if a == 0 { [255; 3] } else { [r, g, b] };
            let [r, g, b] = [0, 1, 2].map(|c| {
                let skin = f64::from(SKIN[c]) * 0.94 * (1.0 - 0.0002 * x as f64);
                (f64::from(lips[c]) * skin).round() as u8
            });
            [r, g, b, (255.0 * patch(y, x)).round() as u8]
        });
        let bare = taken(&OWN.picture().art, SKIN, [1.0; 3]);
        let shown = taken(&guide.art, SKIN, [1.0; 3]);
        for (bare, shown) in bare.data().iter().zip(shown.data()) {
            for (bare, shown) in bare.iter().zip(shown) {
                near(f64::from(*shown), f64::from(*bare), 0.03);
            }
        }
    }

    #[test]
    fn a_gloss_shines_as_it_does_in_the_drawing() {
        let shiny = Some([-0.04, -0.15, -0.2]);
        let own = Drawn {
            gloss: shiny,
            ..OWN
        };
        let guide = Drawn {
            gloss: Some([0.0, 0.01, 0.0]),
            ..OWN
        };
        let guide = guide.picture();
        let middle = |own: Drawn| down(Some(own), &guide, 1.0, 0.5)[34];
        assert!(middle(own)[1] < -0.05, "{:?}", middle(own));
        let dull = middle(OWN);
        assert!(dull[1] > -0.01, "{dull:?}");
    }

    #[test]
    fn a_picture_without_a_line_is_taken_only_for_want_of_a_drawn_mouth() {
        let plain = Drawn {
            half: 0.0,
            lip: [0.05, 0.3, 0.25],
            ..OWN
        };
        let guide = plain.picture();
        let own = |points: &Grid<DVec2>| OWN.at(points);
        let hole = hole();
        assert!(PictureLips::new(&guide, &hole, SKIN, Some(&own), 0.8).is_none());
        assert!(pink(down(None, &guide, 0.8, 0.5)[35]) > 0.08);
    }

    #[test]
    fn a_drawing_without_a_line_gives_no_more_than_its_colours() {
        let blurred = Drawn { half: 0.0, ..OWN };
        let guide = OWN.picture();
        let [half, whole] = [0.5, 1.0].map(|share| down(Some(blurred), &guide, share, 0.5));
        assert_eq!(half, whole);
        line(&half);
    }
}

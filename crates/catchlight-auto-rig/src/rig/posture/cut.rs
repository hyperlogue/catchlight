//! Takes the arms and what they hold out of the body's drawing, and carries
//! on the paint beneath them.

use super::map::{REST, front_half};
use super::outline::Hidden;
use crate::grid::{Gray, Grid, Mask, Rgb, Rgba8, Window};
use crate::ops::color::luma;
use crate::ops::math::{percentile_f32, smoothstep};
use crate::ops::{par, resample, sample};
use crate::rig::layers::Layer;

/// How far paint goes on under a piece, in face heights, and the share of
/// that over which it fades.
const DEPTH: f64 = 0.25;
const FADE: f64 = 0.2;
/// The share of the way through to the far side of the piece above that it
/// may take, so that it never comes out there.
const THROUGH: f64 = 0.62;
/// How far it stays inside the figure at rest, in face heights, so that it
/// does not thicken the outline.
const INSET: f64 = 0.014;
/// What evens out the hidden outline, and how wide it is, in face heights.
const EVEN: f64 = 0.01;
const LINE: f64 = 0.0045;
/// An outline at least this bright against what it surrounds is none.
const FAINT: f32 = 0.8;
/// How far from a border its paint is free of the line along it, in texels.
const CLEAR: f64 = 2.5;
/// A garment goes on under a sleeve as cloth like the sleeve's, not as the
/// trim beside it: how near in colour paint is that counts in full, and how
/// little any other counts.
const ALIKE: f32 = 30.0;
const ODD: f32 = 0.03;
/// How far away such cloth may be: from this share of its distance on the
/// nearest paint is as good, and up to the first it is all there is.
const NEAR: [f64; 2] = [0.25, 0.6];
/// What evens out the weave of a sleeve, in face heights.
const WEAVE: f64 = 0.03;
/// How far a piece reaches past its border, over paint that is the same.
const FEATHER: f64 = 1.5;
/// How far the hidden half of an arm goes on past its end, under the other half
/// and under the body beside that, in face heights, and how far it stays from
/// the outline of the figure, in texels.
const LAP: f64 = 0.03;
const PAST: f64 = 0.15;
const WITHIN: f64 = 2.5;
const SOLID: u8 = 254;

/// `layer` as one layer for each of `names`, back to front, [`REST`] with all
/// that belongs to none. What lies under one of the `sleeves` is most likely
/// cloth like it.
pub fn cut(
    layer: &Layer,
    pieces: &Grid<u8>,
    names: &[(u8, &str)],
    sleeves: &[u8],
    unit: f64,
) -> Vec<Layer> {
    // The faint edge of the drawing goes with the piece beside it.
    let nearest = sample::nearest_cell(&pieces.map(|&piece| piece == 0));
    let rank = |piece: u8| Some(1 + names.iter().position(|(name, _)| *name == piece)?);
    let rest = rank(REST).unwrap_or(1);
    let order = layer.image.zip(&nearest, |pixel, &at| {
        if pixel[3] > 0 {
            rank(pieces[at]).unwrap_or(rest)
        } else {
            0
        }
    });
    let ranks: Vec<usize> = (1..=names.len()).collect();
    let ink = outline(layer, unit);
    let sleeves: Vec<bool> = std::iter::once(false)
        .chain(names.iter().map(|(piece, _)| sleeves.contains(piece)))
        .collect();
    let images = par::map(&ranks, |&at| {
        let other = front_half(names[at - 1].0).and_then(rank);
        paint(layer, &order, (at, other, rest), &sleeves, unit, ink)
    });
    let cut = names.iter().zip(images).zip(1..);
    cut.filter_map(|((&(_, name), image), at)| {
        let (place, image) = if at == rest {
            (layer.place, image)
        } else {
            let window = image.bounds_where(|pixel| pixel[3] > 0)?;
            let window = window.grown(2, image.shape());
            (layer.place_of(window), image.crop(window))
        };
        Some(Layer {
            name: name.to_owned(),
            ..layer.showing(place, image)
        })
    })
    .collect()
}

/// How bright the line around the figure is against the paint inside it.
fn outline(layer: &Layer, unit: f64) -> f32 {
    let inside = sample::inset(&layer.alpha.map(|&alpha| alpha > 0.5));
    let band = |from: f64, to: f64| {
        let [from, to] = [from * unit, to * unit].map(|v| v.max(1.0));
        let paint = layer.image.data().iter().zip(inside.data());
        let band = paint.filter(|&(_, inside)| (from..to).contains(inside));
        let band: Vec<f32> = band
            .map(|(&[r, g, b, _], _)| luma([r, g, b].map(f32::from)))
            .collect();
        if band.is_empty() {
            1.0
        } else {
            percentile_f32(&band, 50.0).max(1.0)
        }
    };
    band(0.0025, 0.006) / band(0.015, 0.025)
}

/// The rank of a piece, of the hidden half of an arm that of the other, and
/// that of the body, which lies over all hidden halves.
type Ranks = (usize, Option<usize>, usize);

/// A piece of the drawing and what lies around it. Its cells count from the
/// corner of a window.
struct Piece<'a> {
    layer: &'a Layer,
    order: &'a Grid<usize>,
    unit: f64,
    window: Window,
    /// It with the other half.
    own: Mask,
    /// What lies over it.
    over: Mask,
    /// How far each cell is from it, and by how much its hidden outline is
    /// farther, in texels.
    away: Grid<f64>,
    within: Gray,
}

impl<'a> Piece<'a> {
    fn of(
        layer: &'a Layer,
        order: &'a Grid<usize>,
        (rank, half, rest): Ranks,
        unit: f64,
    ) -> Option<Self> {
        let own = order.map(|&other| other == rank || Some(other) == half);
        let reach = (DEPTH * unit).ceil() as usize + 2;
        let window = own.bounds()?.grown(reach, order.shape());
        let own = own.crop(window);
        let over = order.crop(window);
        let over = over.zip(&own, |&other, &own| other > rank && !own);
        let away = sample::distance(&own.not());
        // Where the drawing is cut off, the paint under a piece goes on to its end.
        let (through, end) = sample::nearest(&own.or(&over));
        let outline = Hidden::new(&own, &over, unit, DEPTH + FADE);
        let within = own.par_like(|(y, x)| {
            let (away, through) = (away[(y, x)], through[(y, x)]);
            // No outline is drawn where a hidden half begins.
            let open = (1..rest).contains(&order[window.at(end[(y, x)])]);
            let inset = if open { 0.0 } else { INSET * unit };
            let part = THROUGH * (away + through) - away;
            let [depth, sure] = outline
                .as_ref()
                .map_or([0.0; 2], |outline| outline.at(y, x));
            (part + sure * (depth * unit - part)).min(through - inset) as f32
        });
        Some(Self {
            layer,
            order,
            unit,
            window,
            own,
            over,
            away,
            within: resample::gaussian(&within, EVEN * unit),
        })
    }

    /// A cell's texel in the layer.
    const fn texel(&self, cell: (usize, usize)) -> (usize, usize) {
        self.window.at(cell)
    }

    fn solid(&self, cell: (usize, usize)) -> bool {
        self.layer.image[self.texel(cell)][3] >= SOLID
    }

    /// Its colours carried on, below one of the `sleeves` those of cloth alike.
    fn tone(&self, sleeves: &[bool]) -> Rgb {
        let (h, w) = self.own.shape();
        let rgb = self.layer.image.crop(self.window).rgb();
        let clear = sample::distance(&self.over.not());
        let known = Grid::from_fn(h, w, |y, x| {
            let at = (y, x);
            let known = self.own[at] && clear[at] >= CLEAR && self.solid(at);
            f32::from(u8::from(known))
        });
        let tone = sample::spread(&rgb, &known);
        let sleeve = Mask::from_fn(h, w, |y, x| {
            sleeves[self.order[self.texel((y, x))]] && self.over[(y, x)]
        });
        if !sleeve.any() {
            return tone;
        }
        let sewn = sleeve.map(|&sleeve| f32::from(u8::from(sleeve)));
        let sewn = resample::gaussian(&sample::spread(&rgb, &sewn), WEAVE * self.unit);
        let like = |a: [f32; 3], b: [f32; 3], reach: f32| {
            let apart: f32 = a.into_iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum();
            (-apart / (3.0 * reach * reach)).exp()
        };
        let weight = Grid::par_from_fn(h, w, |y, x| {
            let at = (y, x);
            known[at] * like(rgb[at], sewn[at], ALIKE)
        });
        let there = sample::distance(&weight.map(|&weight| weight < 0.5));
        let alike = sample::spread(
            &rgb,
            &weight.zip(&known, |weight, known| weight + ODD * known),
        );
        Grid::par_from_fn(h, w, |y, x| {
            let at = (y, x);
            if !sleeve[at] {
                return tone[at];
            }
            // Such cloth may be far behind the paint at hand, or nowhere.
            let near = (self.away[at] + CLEAR) / there[at].max(CLEAR);
            let near = smoothstep((near - NEAR[0]) / (NEAR[1] - NEAR[0])) as f32;
            let share = near * like(alike[at], sewn[at], 2.0 * ALIKE);
            std::array::from_fn(|c| tone[at][c] + share * (alike[at][c] - tone[at][c]))
        })
    }

    /// What it shows once a piece over it has moved away, with a line in that
    /// share of its brightness along its outline.
    fn hidden(&self, tone: &Rgb, ink: f32) -> Grid<Option<[u8; 4]>> {
        let (h, w) = self.own.shape();
        let (depth, within) = (DEPTH * self.unit, &self.within);
        Grid::par_from_fn(h, w, |y, x| {
            let here = (y, x);
            let away = self.away[here];
            let lies = f64::from(within[here]);
            if !self.over[here] || !self.solid(here) || away >= depth || lies <= -1.0 {
                return None;
            }
            let down = within[((y + 1).min(h - 1), x)] - within[(y.saturating_sub(1), x)];
            let across = within[(y, (x + 1).min(w - 1))] - within[(y, x.saturating_sub(1))];
            let within = lies / f64::from(0.5 * down.hypot(across)).max(0.2);
            let line = (LINE * self.unit - within + 0.5).clamp(0.0, 1.0) as f32;
            let shade = if ink < FAINT {
                1.0 - line * (1.0 - ink)
            } else {
                1.0
            };
            let rgb = tone[here].map(|value| value * shade);
            let [r, g, b] = rgb.map(|value| value.round() as u8);
            let fade = smoothstep((depth - away) / (FADE * depth));
            let alpha = (within + 0.5).clamp(0.0, 1.0) * fade;
            Some([r, g, b, (255.0 * alpha).round() as u8])
        })
    }

    /// Ends the half of that `rank` a little way past the other, under which it
    /// has the same paint, since the two move as one.
    fn lap(&self, rank: usize, hidden: &mut Grid<Option<[u8; 4]>>) {
        let half = self.own.like(|at| self.order[self.texel(at)] == rank);
        let apart = sample::distance(&half.not());
        let inside = sample::inset(&self.own.or(&self.over));
        for (y, x, hidden) in hidden.cells_mut() {
            let at = (y, x);
            let past = (apart[at] - self.away[at]) / self.unit;
            if past > PAST {
                *hidden = None;
            } else if self.own[at] && past > 0.0 && past < LAP {
                let clear = self.solid(at) && inside[at] > WITHIN;
                *hidden = clear.then(|| self.layer.image[self.texel(at)]);
            }
        }
    }
}

/// The paint of a piece.
fn paint(
    layer: &Layer,
    order: &Grid<usize>,
    (rank, half, rest): Ranks,
    sleeves: &[bool],
    unit: f64,
    ink: f32,
) -> Rgba8 {
    let Some(piece) = Piece::of(layer, order, (rank, half, rest), unit) else {
        return Rgba8::new(order.h(), order.w(), [0; 4]);
    };
    let mut image = layer.image.clone();
    for (pixel, &other) in image.data_mut().iter_mut().zip(order.data()) {
        if other != rank {
            pixel[3] = 0;
        }
    }
    let mut hidden = piece.hidden(&piece.tone(sleeves), ink);
    if half.is_some() {
        piece.lap(rank, &mut hidden);
    }
    for (y, x, &away) in piece.away.cells() {
        let (here, there) = ((y, x), piece.texel((y, x)));
        if let Some(hidden) = hidden[here] {
            image[there] = hidden;
        } else if !piece.own[here]
            && !piece.over[here]
            && away < FEATHER
            && order[there] > 0
            && piece.solid(here)
        {
            let [r, g, b, _] = layer.image[there];
            image[there] = [r, g, b, (255.0 * (FEATHER - away)).min(255.0) as u8];
        }
    }
    image
}

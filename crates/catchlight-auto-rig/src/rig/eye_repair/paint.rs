//! Sorts what a drawing shows of an open eye into new paint for its layers.

use glam::{DVec2, dvec2};

use super::opening::{Eye, INK, Ink, Iris, Lash, Opening, without};
use super::softened;
use crate::grid::{Gray, Grid, Mask, Rgb, Rgb8};
use crate::layers::Blend;
use crate::ops::color::{linear, luma, srgb};
use crate::ops::cv::{self, Border};
use crate::ops::filter::{self, Edge, gaussian_1d, median_1d};
use crate::ops::math::quantile_f32;
use crate::ops::{morph, par, sample};
use crate::rig::ear_pieces::Paint;
use crate::rig::layers::{Layer, Stack};

// Lengths are in pixels of the drawing, or in cells where that is said.

/// How opaque what lies over the eye is at least where the drawing does not tell
/// the eye. In cells: how wide a square around that the same holds in, and over how
/// many it is blurred. Then it is made so many times as strong.
const FAINT: f32 = 0.1;
const HIDDEN: usize = 9;
const HIDDEN_BLUR: f64 = 3.0;
const HIDDEN_GAIN: f32 = 1.5;

/// How opaque the ink of the lashes is at most where the eye shows, how far that is
/// from more ink, and how open the eye is there.
const BARE: f32 = 0.25;
const CLEAR: f64 = 1.2;
const OPEN: f32 = 0.98;

/// How far from the iris its outline ends for sure, in widths of the iris.
const OFF_IRIS: f64 = 0.12;
/// How bright the white is at least, as a share of the light that this share of
/// what may be white falls short of. It takes more than so many cells to tell.
const WHITE: f32 = 0.92;
const BRIGHT: f64 = 0.8;
const LEAST: usize = 30;
/// How smoothly it goes on from what shows of it, and in cells from the given one.
const WHITE_SPREAD: f64 = 0.6;
const GIVEN_SPREAD: f64 = 3.0;

/// How far from the white a colour is that is of something else, of 1.
const APART: f32 = 0.2;
/// How wide the outline of the iris is at most, in widths of the iris, and how
/// steep the directions are, in degrees, in which the lids hide it.
const WIDEST: f64 = 0.13;
const STEEP: f64 = 66.0;
/// Over how many degrees its width is evened out and then smoothed, and the least
/// one that counts.
const EVEN: usize = 31;
const SMOOTH: f64 = 5.0;
const THIN: f64 = 0.25;
/// Over how much its edge is blurred, and how many times as steep it is made then,
/// how much of the lower lash goes around it, and how smoothly the paint of the
/// iris goes on.
const EDGE_BLUR: f64 = 0.45;
const EDGE_GAIN: f32 = 2.0;
const CUT: f64 = 0.6;
const IRIS_SPREAD: f64 = 0.4;
/// The part of the iris that is no more opaque than usual, and the share of that
/// from which on all of its paint is its own.
const USUAL: f64 = 0.8;
const SOLID: f32 = 0.97;

/// How far from the iris the white is free of it, over how much that begins, how
/// far the tone of such white reaches, and how much of it there has to be.
const FREE: f64 = 1.2;
const FREE_BLUR: f64 = 0.5;
const TONE: f64 = 2.0;
const ENOUGH: f32 = 0.15;

/// How opaque the lash is where nothing was cut off it.
const WHOLE: f32 = 0.95;
/// How far the opening goes on under ink, and how opaque that is. In cells: over
/// how many its edge is blurred there.
const UNDER: f64 = 1.2;
const HIDES: f32 = 0.6;
const UNDER_BLUR: f64 = 1.2;
/// How far around the open eye the lids go, and over how much they end.
const LIDS: f64 = 1.5;
const LIDS_BLUR: f64 = 0.4;

/// New paint for the layers of an eye, over the grid of its lash.
pub struct Repainted {
    /// How opaque the opening is, and how much of the lids goes.
    pub opening: Gray,
    pub parted: Gray,
    pub white: Paint,
    pub iris: Paint,
    pub lash: Paint,
    pub lower: Paint,
}

impl Repainted {
    pub fn of(stack: &Stack, picture: &Rgb8, eye: &Eye, opening: &Opening, ink: Ink) -> Self {
        let fine = eye.lash.cells.fine;
        let view = View {
            drawn: drawn(stack, picture, eye, opening),
            stack,
            eye,
            opening,
            fine,
        };
        let bare = view.bare(&ink);
        let white = view.white_behind(&bare);
        let outline = view.outline(&white, &bare);
        let around = (CUT * fine) as usize;
        let ink = Ink {
            lower: without(&eye.lower, &outline.inside, around),
            ..ink
        };
        // More shows without the outline of the iris.
        let bare = view.bare(&ink);
        let iris = view.iris(&white, &bare, &outline);
        let white = view.white(&white, &bare, &outline);
        let lash = joined(&ink, fine as usize);

        let grown = |by: f64| morph::dilate(&opening.whole, &morph::cross(), (by * fine) as usize);
        let near = grown(UNDER);
        let under = near.like(|at| near[at] && lash[at][3].max(ink.lower[at][3]) > HIDES);
        let under = softened(&opening.whole.or(&under), UNDER_BLUR, 2.0);
        Self {
            opening: opening.open.zip(&under, |&open, &under| open.max(under)),
            parted: blurred(&grown(LIDS).to_gray(), LIDS_BLUR * fine),
            white: white.map(|&[r, g, b]| [r, g, b, 1.0]),
            iris,
            lash,
            lower: ink.lower,
        }
    }
}

fn blurred<T: cv::Texel>(grid: &Grid<T>, by: f64) -> Grid<T> {
    cv::gaussian_blur(grid, by, Border::Reflect101)
}

fn mixed(a: [f32; 3], b: [f32; 3], share: f32) -> [f32; 3] {
    std::array::from_fn(|c| a[c] + (b[c] - a[c]) * share)
}

/// `paint` where it is `known`, which goes on from there over everything else.
fn filled(paint: &Rgb, known: &Mask, smooth: f64) -> Rgb {
    let mut all = sample::spread(paint, &known.to_gray());
    for _ in 0..2 {
        let soft = blurred(&all, 2.0 * smooth);
        all = soft.like(|at| if known[at] { paint[at] } else { soft[at] });
    }
    all
}

/// What shows where paint, which is times its alpha, lies over a colour.
fn over(blend: Blend, [r, g, b, alpha]: [f32; 4], under: [f32; 3]) -> [f32; 3] {
    if alpha == 0.0 {
        return under;
    }
    let paint = [r, g, b].map(|v| linear(v / alpha) * alpha);
    std::array::from_fn(|c| srgb(blend.over(paint[c], alpha, linear(under[c]))))
}

/// Whether a layer is of the face or of the eye with this `lash`.
fn is_own(layer: &Layer, lash: &Lash) -> bool {
    let mut kinds = ["eye", "irides"].iter();
    let eye = kinds.any(|kind| layer.tag.starts_with(kind));
    layer.tag == "face" || eye && layer.tag.ends_with(&lash.tag(""))
}

/// The colours of the open eye. They are those of the drawing, and where something
/// lies over the eye those that the given layers show.
fn drawn(stack: &Stack, picture: &Rgb8, eye: &Eye, opening: &Opening) -> Rgb {
    let cells = &eye.lash.cells;
    let own = |layer: &&Layer| layer.opacity > 0.0 && is_own(layer, eye.lash);
    let layers = stack.layers.iter().filter(own);
    let layers: Vec<_> = layers.map(|layer| (layer, cells.reader(layer))).collect();
    let laid = |at| {
        layers.iter().fold([1.0; 3], |under, (layer, read)| {
            let masked = !layer.masks.is_empty();
            let shown = if masked { eye.open[at] } else { 1.0 };
            let shown = shown * layer.opacity as f32;
            over(layer.blend, read(at).map(|v| v * shown), under)
        })
    };
    let (drawn, hidden) = (cells.drawn(picture), hidden(stack, eye));
    hidden.par_like(|at| {
        if opening.open[at] == 0.0 {
            [0.0; 3]
        } else if hidden[at] == 0.0 {
            drawn(at)
        } else {
            mixed(drawn(at), laid(at), hidden[at])
        }
    })
}

/// How little the drawing tells the eye in each cell, as hair, glasses or their
/// shadow lie over it.
fn hidden(stack: &Stack, eye: &Eye) -> Gray {
    let (h, w) = eye.open.shape();
    let mut hidden = Gray::new(h, w, 0.0);
    let iris = stack.position(&eye.lash.tag("irides"));
    let above = stack.layers.iter().skip(iris.map_or(0, |iris| iris + 1));
    for layer in above.filter(|layer| !is_own(layer, eye.lash)) {
        let paint = eye.lash.cells.read(Some(layer));
        let opaque = layer.opacity as f32 / FAINT;
        hidden.zip_apply(&paint, |hidden, paint| {
            *hidden = hidden.max((opaque * paint[3]).min(1.0));
        });
    }
    let near = blurred(&filter::maximum(&hidden, (HIDDEN, HIDDEN)), HIDDEN_BLUR);
    near.map(|&near| (HIDDEN_GAIN * near).min(1.0))
}

/// An eye in the drawing it was cut from.
struct View<'a> {
    stack: &'a Stack,
    eye: &'a Eye<'a>,
    opening: &'a Opening,
    drawn: Rgb,
    /// How many cells there are to a pixel of the drawing.
    fine: f64,
}

impl View<'_> {
    /// Where the eye itself shows, clear of the lids and of `ink`.
    fn bare(&self, ink: &Ink) -> Mask {
        let open = &self.opening.open;
        let away = sample::distance(&open.like(|at| ink.over(at) < BARE));
        open.like(|at| open[at] > OPEN && away[at] > CLEAR * self.fine)
    }

    /// The white of the eye as it goes on behind the iris and the lids.
    fn white_behind(&self, bare: &Mask) -> Rgb {
        let iris = &self.eye.iris;
        let clear = bare.like(|at| bare[at] && iris.away[at] > OFF_IRIS * iris.width);
        if clear.count() <= LEAST {
            let lash = self.eye.lash;
            let given = lash.cells.read(self.stack.get(&lash.tag("eyewhite")));
            let solid = given.map(|paint| paint[3] > 0.5);
            return filled(&given.map(|&[r, g, b, _]| [r, g, b]), &solid, GIVEN_SPREAD);
        }
        let light = self.drawn.map(|&colour| luma(colour));
        let least = WHITE * quantile_f32(&light.select(&clear), BRIGHT);
        let white = clear.like(|at| clear[at] && light[at] >= least);
        filled(&self.drawn, &white, WHITE_SPREAD * self.fine)
    }

    /// The outline of the iris, which is what lies around it and is not `white`.
    /// Where that is hidden, there may be more of it.
    fn outline(&self, white: &Rgb, bare: &Mask) -> Outline {
        let inked = bare.like(|at| {
            let off = self.drawn[at].iter().zip(white[at]);
            let off = off.map(|(own, white)| (own - white).powi(2)).sum::<f32>();
            let ink = if bare[at] {
                off.sqrt() > APART
            } else {
                self.opening.open[at] > OPEN
            };
            ink || self.eye.lower[at][3] > INK
        });
        Outline::of(&self.eye.iris, &inked, self.fine)
    }

    /// The iris with its `outline` and the shade that the lash casts on it.
    fn iris(&self, white: &Rgb, bare: &Mask, outline: &Outline) -> Paint {
        let Iris { paint, away, .. } = &self.eye.iris;
        let lash = self.eye.lash;
        let [own, shadow] =
            ["irides", "eyelash-shadow"].map(|kind| self.stack.get(&lash.tag(kind)));
        let shadow = shadow.filter(|shadow| own.is_some_and(|own| own.rank < shadow.rank));
        let shade = lash.cells.read(shadow);
        let (blend, dark) = shadow.map_or((Blend::Normal, 0.0), |shadow| {
            (shadow.blend, shadow.opacity as f32)
        });
        let alphas = paint.data().iter().map(|paint| paint[3]);
        let alphas: Vec<f32> = alphas.filter(|&alpha| alpha > 0.5).collect();
        let usual = quantile_f32(&alphas, USUAL);
        let grown = softened(&outline.inside, EDGE_BLUR * self.fine, EDGE_GAIN);
        let alpha = paint.like(|at| {
            let grows = outline.inside[at] || away[at] > 0.0;
            paint[at][3].max(if grows { usual * grown[at] } else { 0.0 })
        });
        let own = paint.map(|paint| paint[3] >= SOLID * usual);
        let edge = paint.like(|at| !own[at] && alpha[at] > 0.5 && bare[at]);
        let colour = paint.par_like(|at| {
            let ([r, g, b, full], alpha) = (paint[at], alpha[at]);
            if own[at] {
                let shade = shade[at].map(|v| v * dark);
                over(blend, shade, [r / full, g / full, b / full])
            } else if edge[at] {
                // What shows there is part white.
                let ink = |c: usize| (self.drawn[at][c] - (1.0 - alpha) * white[at][c]) / alpha;
                std::array::from_fn(|c| ink(c).clamp(0.0, 1.0))
            } else {
                [0.0; 3]
            }
        });
        let colour = filled(&colour, &own.or(&edge), IRIS_SPREAD * self.fine);
        colour.zip(&alpha, |&[r, g, b], &alpha| {
            [r * alpha, g * alpha, b * alpha, alpha]
        })
    }

    /// The white as it is drawn where it shows. Its tone goes on from there, over
    /// the soft edges of what lies on it, to where it is that `behind` the rest.
    fn white(&self, behind: &Rgb, bare: &Mask, outline: &Outline) -> Rgb {
        let (drawn, away) = (&self.drawn, &self.eye.iris.away);
        let free = |past: f64| past > FREE * self.fine;
        let clear = bare.like(|at| bare[at] && free(outline.past[at]) && free(away[at]));
        let sure = blurred(&clear.to_gray(), FREE_BLUR * self.fine);
        let near = clear.like(|at| {
            let [r, g, b] = drawn[at];
            if clear[at] { [r, g, b, 1.0] } else { [0.0; 4] }
        });
        let near = blurred(&near, TONE * self.fine);
        drawn.like(|at| {
            let [r, g, b, weight] = near[at];
            let tone = [r, g, b].map(|v| v / weight.max(1e-6));
            let white = mixed(behind[at], tone, (weight / ENOUGH).min(1.0));
            mixed(white, drawn[at], (2.0 * sure[at] - 1.0).max(0.0))
        })
    }
}

/// Where the iris ends with its outline.
struct Outline {
    /// How far each cell is past that.
    past: Grid<f64>,
    /// The cells that are not, in directions where the iris has an outline.
    inside: Mask,
}

impl Outline {
    /// It is what is `inked` next to the iris in each direction. Ink that goes on
    /// for longer is of something else.
    fn of(iris: &Iris, inked: &Mask, fine: f64) -> Self {
        let (h, w) = inked.shape();
        let last = dvec2(w as f64, h as f64) - 1.0;
        let found = par::range(360, |degree| {
            let way = DVec2::from_angle((degree as f64).to_radians());
            let cell = |far: f64| {
                let at = (iris.middle + far * way).clamp(DVec2::ZERO, last);
                (at.y as usize, at.x as usize)
            };
            let steps = 0..(4.0 * iris.width) as usize;
            let mut inwards = steps.rev().map(|step| 0.5 * step as f64);
            let end = inwards.find(|&far| iris.paint[cell(far)][3] > 0.5);
            let end = end.unwrap_or(0.0);
            let steps = 0..(2.0 * WIDEST * iris.width).ceil() as usize;
            let mut outwards = steps.map(|step| 0.5 * step as f64);
            let wide = outwards.find(|wide| !inked[cell(end + wide)]);
            let steep = way.y.abs().atan2(way.x.abs()).to_degrees() >= STEEP;
            (end, wide.filter(|_| !steep).unwrap_or(0.0))
        });
        let (ends, widths): (Vec<f64>, Vec<f64>) = found.into_iter().unzip();
        // Of three turns the middle one goes on past both of its ends.
        let widths = median_1d(&widths.repeat(3), EVEN, Edge::Nearest);
        let widths = gaussian_1d(&widths, SMOOTH, Edge::Nearest);
        let widths = &widths[360..720];
        let there = Grid::par_from_fn(h, w, |y, x| {
            let from = dvec2(x as f64, y as f64) - iris.middle;
            let degrees = from.y.atan2(from.x).to_degrees().rem_euclid(360.0);
            let (at, share) = (degrees as usize % 360, degrees.fract());
            let there = |all: &[f64]| all[at] + (all[(at + 1) % 360] - all[at]) * share;
            let wide = there(widths);
            (from.length() - there(&ends) - wide, wide)
        });
        Self {
            inside: there.map(|&(past, wide)| past <= 0.0 && wide > THIN * fine),
            past: there.map(|&(past, _)| past),
        }
    }
}

/// The lash, which goes on over the lower one within so many cells, as the two were
/// cut apart where they meet.
fn joined(ink: &Ink, cells: usize) -> Paint {
    let solid = ink.lash.map(|paint| paint[3] > 0.5);
    let near = morph::dilate(&solid, &morph::cross(), cells);
    ink.lash.like(|at| {
        let (lash, lower) = (ink.lash[at], ink.lower[at]);
        if !near[at] || lower[3] <= INK || lash[3] >= WHOLE {
            return lash;
        }
        let alpha = (lash[3] + lower[3]).min(1.0);
        let [r, g, b, own] = if lash[3] < 0.5 { lower } else { lash };
        [r, g, b, own].map(|v| v * alpha / own)
    })
}

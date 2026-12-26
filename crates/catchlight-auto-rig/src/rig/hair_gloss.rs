//! The gloss on the front hair: the ring of light that a drawing paints round
//! the head. It is taken off the hair and laid back over it as two sheets, so
//! that it can slide over the hair and shine. Lengths are in face widths unless
//! they say otherwise.

use glam::{DVec2, dvec2};

use super::frame::Anchors;
use super::hair::{FACE, Sheet, Strokes};
use super::layers::{HairPiece, Layer, Rect, SOLID, Stack, onto};
use crate::grid::{Grid, Mask, Rgb};
use crate::layers::{Blend, Place};
use crate::ops::color::{linear, linear_u8, luminance, srgb_u8};
use crate::ops::label::label;
use crate::ops::math::{median, smoothstep, smoothstep_f32};
use crate::ops::{cv, filter, morph, resample, sample};
use crate::tags;

const TAG: &str = "front-hair-gloss";

/// How bright gloss is on the near side of a head that turns in full, on the
/// far side, and on a strand that bends in full.
pub(super) const NEAR: f64 = 1.25;
pub(super) const FAR: f64 = 0.6;
pub(super) const GLINT: f64 = 1.2;
/// The share of the light in its picture that a sheet shows at rest, so that it
/// can get as bright as that. It cannot give back more.
const REST: f64 = 1.0 / (NEAR * GLINT);

/// How far up and down a strand its own tone is read, in how many steps, and
/// the least of them that lie on hair.
const REACH: f64 = 0.3;
const STEPS: usize = 25;
const HAIR: usize = 7;
/// The share of those steps that no gloss reaches.
const PLAIN: f64 = 0.35;
/// How much brighter than its strand gloss is.
const BRIGHTER: f32 = 0.16;
/// The least piece of gloss, in square face widths.
const LEAST: f64 = 0.0012;
/// How far above the eyes the ring lies at least, and the most it spreads up
/// and down from its middle.
const ABOVE: f64 = 0.1;
const SPREADS: f64 = 0.21;
/// How far past the edge of the gloss its light goes on, and fades there.
const SPILLS: f64 = 0.02;
const FADES: f64 = 0.03;
/// How wide the edge of the head is, where a drawing puts light from behind,
/// and the edge of the hair within it, where it puts a line. Both stay there.
const EDGE: f64 = 0.03;
const LINE: f64 = 0.006;
/// How wide a patch of strands agrees on a tone.
const PATCH: f64 = 0.05;
/// How far past the middle of the head either half of the ring fades.
const HALVES: f64 = 0.35;

pub fn is(layer: &Layer) -> bool {
    tags::is_hair_gloss(&layer.tag)
}

/// Picks the hair that lies over the face.
fn in_front(stack: &Stack) -> impl Fn(&Layer) -> bool + use<> {
    let face = stack.get("face").map_or(0, |face| face.rank);
    move |layer| {
        let front = HairPiece::of(layer).is_some_and(HairPiece::front);
        front && layer.plain() && layer.rank > face
    }
}

fn brightness(light: [f32; 3]) -> f32 {
    luminance(light.map(f64::from)) as f32
}

/// The ring of gloss.
#[derive(Debug, Clone)]
pub struct Ring {
    origin: DVec2,
    /// Cells per pixel of the drawing.
    scale: f64,
    /// The light of the hair without gloss, and how much of the gloss goes.
    under: Grid<[f32; 4]>,
}

/// The gloss on the front hair, if no layer holds it already. The hair in
/// `stack` is not yet cut.
pub fn find(stack: &Stack, a: &Anchors) -> Option<Ring> {
    if stack.layers.iter().any(is) {
        return None;
    }
    let front = in_front(stack);
    let hair: Vec<_> = stack.layers.iter().filter(|layer| front(layer)).collect();
    let sheet = Sheet::read(&above_the_eyes(&hair, a)?, a.face.w());
    // Drawn lines are closed, so that no strand and no gloss ends at them.
    let light = filter::per_channel(&sheet.rgb.map(|rgb| rgb.map(linear)), |light| {
        filter::grey_closing(light, &morph::disk(2))
    });
    let hair = sheet.alpha.map(|&alpha| alpha > 0.6);
    let flow = Strokes::of(&sheet).flow;
    let plain = hair.par_like(|at| without_gloss(&light, &hair, &flow, at));
    let gloss = ring(&light, &plain, &sheet, a);
    if !gloss.any() {
        return None;
    }
    let away = sample::distance(&gloss.not());
    let within = [
        sample::distance(&hair),
        sample::distance(&drawn(stack, &sheet)),
    ];
    // Past the hair, its tone goes on as the nearest has it.
    let nearest = sample::nearest_cell(&plain.map(Option::is_none));
    let level = |v: f32| srgb_u8(f64::from(v));
    let tone = nearest.map(|&at| plain[at].unwrap_or_default().map(level));
    let tone = cv::median_blur(&tone, 2 * (PATCH * FACE / 2.0) as usize + 1);
    Some(Ring {
        origin: sheet.origin,
        scale: sheet.scale,
        under: tone.like(|at| {
            let [r, g, b] = tone[at].map(|v| linear_u8(v) as f32);
            let near = 1.0 - smoothstep((away[at] / FACE - SPILLS) / FADES);
            let past = |i: usize, edge: f64| smoothstep((within[i][at] / FACE - edge) / edge);
            [r, g, b, (near * past(0, LINE) * past(1, EDGE)) as f32]
        }),
    })
}

/// `hair` as it shows, down to where the strands of the ring are read, at the
/// scale of a [`Sheet`].
fn above_the_eyes(hair: &[&Layer], a: &Anchors) -> Option<Layer> {
    let bounds = Rect::union_all(hair.iter().map(|layer| layer.bbox(SOLID)))?;
    let scale = FACE / a.face.w();
    let bottom = bounds.y1.min(a.eye_y + REACH * a.face.w());
    let size = (dvec2(bounds.w(), bottom - bounds.y0) * scale).round();
    if size.min_element() < 1.0 {
        return None;
    }
    let (h, w) = (size.y as usize, size.x as usize);
    let place = [bounds.x0, bounds.y0, size.x / scale, size.y / scale];
    let mut flat = Grid::new(h, w, [0.0; 4]);
    for (window, paint) in hair.iter().filter_map(|layer| layer.light(place, (h, w))) {
        for (y, x, paint) in paint.cells() {
            let under = &mut flat[window.at((y, x))];
            *under = std::array::from_fn(|c| under[c] * (1.0 - paint[3]) + paint[c]);
        }
    }
    let image = flat.map(|&[r, g, b, alpha]| {
        let [r, g, b] = [r, g, b].map(|v| srgb_u8(f64::from(v / alpha.max(1e-6))));
        [r, g, b, (255.0 * alpha).round() as u8]
    });
    Some(Layer::new(TAG, place, image))
}

/// Where anything at all is drawn on the cells of `sheet`.
fn drawn(stack: &Stack, sheet: &Sheet) -> Mask {
    let (h, w) = sheet.alpha.shape();
    let size = dvec2(w as f64, h as f64) / sheet.scale;
    let place = [sheet.origin.x, sheet.origin.y, size.x, size.y];
    let mut drawn = Mask::new(h, w, false);
    for layer in stack.layers.iter().filter(|layer| layer.plain()) {
        let alpha = onto(&layer.alpha, layer.place, place, (h, w));
        drawn.zip_apply(&alpha, |drawn, &alpha| *drawn |= alpha > 0.6);
    }
    drawn
}

/// The light of the hair at `start` without gloss: that of its strand above or
/// below, whichever is brighter.
fn without_gloss(
    light: &Rgb,
    hair: &Mask,
    flow: &Grid<DVec2>,
    start: (usize, usize),
) -> Option<[f32; 3]> {
    let [one, two] = [1.0, -1.0].map(|way| {
        let mut seen = Vec::with_capacity(STEPS);
        let mut p = dvec2(start.1 as f64, start.0 as f64);
        let mut along = way * flow[start];
        for _ in 0..STEPS {
            let at = (p.y.round() as usize, p.x.round() as usize);
            if p.min_element() < 0.0 || at.0 >= hair.h() || at.1 >= hair.w() || !hair[at] {
                break;
            }
            seen.push(light[at]);
            along = flow[at] * flow[at].dot(along).signum();
            p += along * (REACH * FACE / STEPS as f64);
        }
        let plain = (PLAIN * seen.len() as f64) as usize;
        (seen.len() >= HAIR).then(|| {
            let order = |a: &[f32; 3], b: &[f32; 3]| brightness(*a).total_cmp(&brightness(*b));
            *seen.select_nth_unstable_by(plain, order).1
        })
    });
    let (one, two) = (one?, two?);
    let brighter = brightness(one) > brightness(two);
    Some(if brighter { one } else { two })
}

/// The pieces of gloss that make up the ring.
fn ring(light: &Rgb, plain: &Grid<Option<[f32; 3]>>, sheet: &Sheet, a: &Anchors) -> Mask {
    let bright = light.zip(plain, |&light, plain| {
        plain.is_some_and(|plain| {
            brightness(light) > (1.0 + BRIGHTER) * brightness(plain).max(0.004)
        })
    });
    let found = label(&morph::open(&bright, &morph::disk(2), 1), true);
    let above = bright.like(|(y, x)| {
        let p = sheet.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5));
        (a.eye_y - a.roll.to_aligned(p).y) / a.face.w()
    });
    let sizes = found.areas().into_iter().map(|size| size as f64);
    let height = |(sum, size): (f64, f64)| (sum / size, size);
    let pieces: Vec<_> = found
        .sums(&above)
        .into_iter()
        .zip(sizes)
        .map(height)
        .collect();
    let large = found.mask_where(|piece| {
        let (above, size) = pieces[piece - 1];
        above > ABOVE && size >= LEAST * FACE * FACE
    });
    let middle = median(&above.select(&large));
    let level = found.mask_where(|piece| (pieces[piece - 1].0 - middle).abs() < SPREADS);
    large.and(&level)
}

impl Ring {
    /// Takes the gloss off the hair in `stack` and lays it over the hair.
    pub fn lift(&self, stack: &mut Stack, a: &Anchors) {
        let front = in_front(stack);
        let hair = stack.layers.iter().filter(|layer| front(layer));
        let finest = hair.max_by(|a, b| a.texels_per_unit().x.total_cmp(&b.texels_per_unit().x));
        let Some((place, shape)) = finest.and_then(|layer| self.frame(layer)) else {
            return;
        };
        let mut gloss = Rgb::new(shape.0, shape.1, [0.0; 3]);
        let mut top = 0;
        let hair = stack.layers.iter_mut().enumerate();
        for (at, layer) in hair.filter(|(_, layer)| front(layer)) {
            top = at;
            let Some((window, before)) = layer.light(place, shape) else {
                continue;
            };
            self.dull(layer, place);
            let Some((_, after)) = layer.light(place, shape) else {
                continue;
            };
            for (y, x, before) in before.cells() {
                let (after, gloss) = (after[(y, x)], &mut gloss[window.at((y, x))]);
                *gloss = std::array::from_fn(|c| {
                    gloss[c] * (1.0 - before[3]) + (before[c] - after[c]).max(0.0)
                });
            }
        }
        // The character's own left is on the viewer's right.
        let halves = [("l", 1.0), ("r", -1.0)];
        let halves = halves.map(|(side, way)| half(&gloss, place, a, side, way));
        let halves = halves.into_iter().flatten();
        stack.layers.splice(top + 1..top + 1, halves);
        *stack = Stack::new(stack.world, std::mem::take(&mut stack.layers));
    }

    /// The place of the ring, up to the edges of the texels of `layer`, and how
    /// many of them it holds.
    fn frame(&self, layer: &Layer) -> Option<(Place, (usize, usize))> {
        let window = self.under.bounds_where(|under| under[3] > 0.0)?;
        let ends = [(window.x0, window.y0), (window.x1, window.y1)];
        let [from, to] =
            ends.map(|(x, y)| layer.to_texel(self.origin + dvec2(x as f64, y as f64) / self.scale));
        let (from, size) = (from.floor(), to.ceil() - from.floor());
        let (corner, extent) = (layer.to_canvas(from), size / layer.texels_per_unit());
        let place = [corner.x, corner.y, extent.x, extent.y];
        Some((place, (size.y as usize, size.x as usize)))
    }

    /// Takes the gloss off `layer` within `place`.
    fn dull(&self, layer: &mut Layer, place: Place) {
        let Some((window, _)) = layer.window(place) else {
            return;
        };
        let mut part = layer.image.crop(window);
        for (y, x, pixel) in part.cells_mut() {
            let (y, x) = window.at((y, x));
            let at = (layer.centre(y, x) - self.origin) * self.scale - 0.5;
            let [r, g, b, goes] = resample::bilinear(&self.under, at.x, at.y);
            let under = [r, g, b];
            let light = [pixel[0], pixel[1], pixel[2]].map(|v| linear_u8(v) as f32);
            let brighter = brightness(light) / brightness(under).max(1e-4) - 1.0;
            let goes = goes * smoothstep_f32((brighter - 0.01) / 0.03);
            for c in (0..3).filter(|_| goes > 0.0) {
                let gloss = (light[c] - under[c]).clamp(0.0, REST as f32);
                pixel[c] = srgb_u8(f64::from(light[c] - goes * gloss));
            }
        }
        let mut image = layer.image.clone();
        image.paste(window.y0, window.x0, &part);
        layer.repaint(image);
    }
}

/// The half of `gloss` that lies `way` along from the head's axis.
fn half(gloss: &Rgb, place: Place, a: &Anchors, side: &str, way: f64) -> Option<Layer> {
    let texel = dvec2(place[2] / gloss.w() as f64, place[3] / gloss.h() as f64);
    let image = gloss.like(|(y, x)| {
        let p = dvec2(place[0], place[1]) + dvec2(x as f64 + 0.5, y as f64 + 0.5) * texel;
        let across = way * (a.roll.to_aligned(p).x - a.axis) / a.face.w();
        let share = smoothstep(0.5 + 0.5 * across / HALVES) / REST;
        let light = gloss[(y, x)].map(|v| f64::from(v) * share);
        // The colour is as bright as it can be, which keeps faint light exact.
        let alpha = (255.0 * light.into_iter().fold(0.0, f64::max)).ceil();
        let [r, g, b] = light.map(|v| srgb_u8(255.0 * v / alpha.max(1.0)));
        [r, g, b, alpha as u8]
    });
    let window = image.bounds_where(|pixel| pixel[3] > 0)?;
    let whole = Layer::new(format!("{TAG}-{side}"), place, image);
    Some(Layer {
        tag: TAG.to_owned(),
        blend: Blend::Add,
        opacity: REST,
        ..whole.showing(whole.place_of(window), whole.image.crop(window))
    })
}

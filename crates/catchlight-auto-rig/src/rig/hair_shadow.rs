//! The shade that hair casts. A drawing darkens the skin and the clothes next
//! to the hair, and the layers come without most of that. What is darker in
//! the drawing than in its layers, and joins the hair, becomes a sheet that
//! goes with the hair. Lengths are in face widths unless they say otherwise.

use super::frame::Anchors;
use super::layers::{FACE_COVER, HEADBACK, HairPiece, Layer, Rect, SOLID, Stack};
use super::rest_view::{RestView, Top, Under};
use crate::grid::{Gray, Grid, Mask, Rgb, Rgb8, Window};
use crate::layers::Blend;
use crate::ops::color::{luminance, srgb, srgb_u8};
use crate::ops::label::label;
use crate::ops::math::smoothstep;
use crate::ops::{filter, morph, par, resample, sample};
use crate::tags::HAIR_SHADOW;

/// The share of the light that shade leaves at most. What leaves less than the
/// second is other paint, and light under the third is too little to tell.
const DARK: f32 = 0.93;
const PAINT: f32 = 0.35;
const BLACK: f32 = 0.012;
/// How far from the hair its shade reaches, fading at the end.
const REACH: f64 = 0.13;
const ENDS: f64 = 0.03;
/// How far shade goes on under the hair that casts it, and over how much it
/// fades there and under what else hides it.
const UNDER: f64 = 0.1;
const FADES: f64 = 0.06;
/// How far lines and edges can hide whether there is shade.
const HIDDEN: f64 = 0.03;
/// How far past the shade that was found its soft edge goes on, in pixels.
const EDGE: f64 = 2.3;
/// How much darker than the paint around it a line is, in the layers and in the
/// drawing, whose shade is not even. In levels.
const LINES: [f32; 2] = [14.0, 26.0];
/// How far along the hair shade joins it at least, against the root of its
/// area.
const JOINS: f64 = 0.36;
/// The most of its rim that may be lines the layers lack. With more, it is hair
/// that the layers lack.
const LACKING: f64 = 0.06;
/// The least shade that is worth a sheet, in pixels.
const LEAST: usize = 40;

/// The shade on one thing.
#[derive(Debug, Clone)]
pub struct Shade {
    on: Under,
    sheet: Layer,
}

/// The shade that hair casts in `picture`, if no layer holds it already. The
/// hair in `stack` is not yet cut.
pub fn find(stack: &Stack, picture: &Rgb8, a: &Anchors) -> Vec<Shade> {
    let layers = &stack.layers;
    let hair = layers.iter().filter(|layer| HairPiece::of(layer).is_some());
    let bounds = Rect::union_all(hair.map(|layer| layer.bbox(SOLID)));
    let (Some(bounds), false) = (bounds, layers.iter().any(|layer| layer.tag == HAIR_SHADOW))
    else {
        return Vec::new();
    };
    let around = bounds.pad(0.0, 2.0 * REACH * a.face.w());
    let (h, w) = picture.shape();
    let window = Window {
        y0: (around.y0.max(0.0) as usize).min(h),
        y1: (around.y1.max(0.0) as usize).min(h),
        x0: (around.x0.max(0.0) as usize).min(w),
        x1: (around.x1.max(0.0) as usize).min(w),
    };
    let view = RestView::of(stack, picture, window);
    let shades = par::map(&[Under::Face, Under::Ears, Under::Body], |&on| {
        let rank = layers[last(layers, on)?].rank;
        let sheet = sheet(&view, on, rank, a.face.w())?;
        Some(Shade { on, sheet })
    });
    shades.into_iter().flatten().collect()
}

/// Lays each shade over what it falls on, and lets it show nowhere else.
pub fn lay(stack: &mut Stack, shades: Vec<Shade>) {
    for Shade { on, mut sheet } in shades {
        let Some(at) = last(&stack.layers, on) else {
            continue;
        };
        let masks = stack.layers[..=at].iter().filter(|layer| {
            // The part of the cheek's line that fades has the head behind it.
            let own = Top::of(layer) == Some(Top::Bare(on)) && !layer.tag.contains(FACE_COVER);
            let skin = on != Under::Body && layer.tag == HEADBACK;
            layer.masks.is_empty() && (own || skin) && layer.window(sheet.place).is_some()
        });
        sheet.masks = masks.map(|layer| layer.name.clone()).collect();
        stack.layers.insert(at + 1, sheet);
    }
    *stack = Stack::new(stack.world, std::mem::take(&mut stack.layers));
}

/// The layer that a shade on `on` lies over: the last that is not in front of
/// the hair.
fn last(layers: &[Layer], on: Under) -> Option<usize> {
    let hair = layers
        .iter()
        .rposition(|layer| HairPiece::of(layer).is_some())?;
    let own = |layer: &Layer| Top::of(layer) == Some(Top::Bare(on));
    layers[..hair].iter().rposition(own)
}

/// The shade on `on` of the hair above `rank`.
fn sheet(view: &RestView, on: Under, rank: usize, face: f64) -> Option<Layer> {
    let bare = |top: &Top| *top == Top::Bare(on);
    let casts = |top: &Top| matches!(top, Top::Hair(own) if *own > rank);
    let near = |view: &RestView, window: Window| {
        view.crop(window.grown((2.0 * REACH * face) as usize, view.top.shape()))
    };
    let view = near(view, view.top.bounds_where(casts)?);
    let view = near(&view, view.top.bounds_where(bare)?);
    let seen = Seen {
        bare: view.top.map(bare),
        far: sample::distance(&view.top.map(casts).not()),
        view,
        face,
    };
    let dark = Dark::of(&seen);
    let found = dark.cast(&seen);
    if found.count() < LEAST {
        return None;
    }
    let (colour, alpha) = dark.paint(&seen, &found);
    let image = colour.zip(&alpha, |rgb, &alpha| {
        let [r, g, b] = rgb.map(|v| srgb_u8(f64::from(v)));
        [r, g, b, (255.0 * alpha).round() as u8]
    });
    let window = image.bounds_where(|pixel| pixel[3] > 0)?;
    let corner = seen.view.window;
    let (x, y) = (corner.x0 + window.x0, corner.y0 + window.y0);
    let place = [x, y, window.w(), window.h()].map(|v| v as f64);
    let name = format!("{HAIR_SHADOW}-{}", format!("{on:?}").to_lowercase());
    Some(Layer {
        tag: HAIR_SHADOW.to_owned(),
        blend: Blend::Multiply,
        ..Layer::new(name, place, image.crop(window))
    })
}

/// One thing beside the hair.
struct Seen {
    view: RestView,
    face: f64,
    /// Where it shows.
    bare: Mask,
    /// How far each pixel is from the hair over it.
    far: Grid<f64>,
}

/// Where the drawing is darker than its layers.
struct Dark {
    /// The share of the layers' light that the drawing leaves.
    left: Gray,
    /// Where no line and no edge is in the way.
    clear: Mask,
    dark: Mask,
    /// Lines of the drawing that the layers lack.
    lacking: Mask,
}

fn luminances(rgb: &Rgb) -> Gray {
    rgb.map(|rgb| luminance(rgb.map(f64::from)) as f32)
}

/// What is darker by `least` levels than the paint `around` it.
fn lines(light: &Gray, around: &Mask, least: f32) -> Mask {
    let level = light.map(|&v| 255.0 * srgb(v));
    filter::grey_closing(&level, around).zip(&level, |closed, level| closed - level > least)
}

impl Dark {
    fn of(seen: &Seen) -> Self {
        let (drawn, laid) = (luminances(&seen.view.drawn), luminances(&seen.view.laid));
        let left = drawn.zip(&laid, |drawn, laid| drawn / laid.max(BLACK));
        let laid = lines(&laid, &morph::disk(2), LINES[0]);
        let drawn = lines(&drawn, &morph::square(3), LINES[1]);
        let known = morph::dilate(&laid, &morph::disk(2), 1);
        // The soft edge of a brow is no shade. Beside the hair shade is deepest.
        let other = left.like(|at| left[at] <= PAINT && seen.far[at] > 4.0);
        let inked = morph::dilate(&laid.or(&drawn).or(&other), &morph::square(3), 1);
        let depth = sample::distance(&seen.bare);
        let clear = left.like(|at| depth[at] > 1.6 && !inked[at] && left[at] > PAINT);
        Self {
            dark: clear.zip(&left, |&clear, &left| clear && left < DARK),
            lacking: left.like(|at| drawn[at] && !known[at] && depth[at] > 4.0),
            left,
            clear,
        }
    }

    /// What of it the hair casts.
    fn cast(&self, seen: &Seen) -> Mask {
        // Lines, edges and marks go with what is next to them.
        let (away, clear) = sample::nearest(&self.clear.not());
        let shaded = away.like(|at| {
            self.dark[clear[at]]
                && away[at] <= HIDDEN * seen.face
                && (seen.bare[at] || seen.view.top[at] == Top::Mark)
        });
        let areas = label(&shaded, false);
        let joins = areas.counts(&seen.far.map(|&far| far < 2.6));
        let (outside, nearest) = sample::nearest(&shaded.not());
        let inside = sample::distance(&shaded);
        let mut rims = vec![[0.0; 2]; areas.count + 1];
        for (y, x, &area) in nearest.map(|&at| areas.map[at]).cells() {
            if outside[(y, x)] <= 2.0 && inside[(y, x)] <= 1.0 {
                let [all, lacking] = &mut rims[area as usize];
                *all += 1.0;
                *lacking += f64::from(self.lacking[(y, x)]);
            }
        }
        let sizes = areas.areas();
        let cast = areas.mask_where(|area| {
            let least = (JOINS * (sizes[area - 1] as f64).sqrt()).max(4.0);
            let [all, lacking] = rims[area];
            joins[area - 1] as f64 >= least && lacking < LACKING * all
        });
        cast.zip(&seen.far, |&cast, &far| cast && far < REACH * seen.face)
    }

    /// The colour of the shade in `found` and how dense it is, also where hair
    /// or a mark hides it.
    fn paint(&self, seen: &Seen, found: &Mask) -> (Rgb, Gray) {
        let RestView {
            drawn, laid, top, ..
        } = &seen.view;
        let left = drawn.zip(laid, |drawn, laid| {
            std::array::from_fn(|c| (drawn[c] / laid[c].max(BLACK)).min(1.0))
        });
        let shaded = found.and(&self.dark).to_gray();
        let colour = resample::gaussian(&sample::spread(&left, &shaded), 2.0);
        let away = sample::distance(&found.not());
        let dense = away.like(|at| {
            let full = 1.0 - luminance(colour[at].map(f64::from));
            let share = f64::from(1.0 - self.left[at]) / full.max(0.02);
            [if away[at] < EDGE { share as f32 } else { 0.0 }; 3]
        });
        let dense = sample::spread(&dense, &self.clear.to_gray());
        let alpha = away.like(|at| {
            let under = |least| 1.0 - smoothstep((away[at] / seen.face - least) / FADES);
            let shown = match top[at] {
                _ if seen.bare[at] => f64::from(away[at] < EDGE),
                Top::Mark | Top::Hair(_) => under(UNDER),
                _ => under(0.0),
            };
            let ends = ((REACH - seen.far[at] / seen.face) / ENDS).clamp(0.0, 1.0);
            (f64::from(dense[at][0]).clamp(0.0, 1.0) * shown * ends) as f32
        });
        (colour, alpha)
    }
}

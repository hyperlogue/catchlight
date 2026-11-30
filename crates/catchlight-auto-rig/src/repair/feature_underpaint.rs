use crate::facepaint::{UNDERPAINT_COVER, UNDERPAINT_WINDOW, repaint};
use crate::grid::Mask;
use crate::layers::Layers;
use crate::ops::color::luma;
use crate::ops::filter::{Edge, grey_closing, median};
use crate::ops::label::label;
use crate::ops::morph::{cross, dilate, square};
use crate::ops::sample::distance;
use crate::paint::nc_fill;

const FEATURE_PARTS: [&str; 6] = [
    "eyebrow-",
    "eyelash-",
    "eyelid-crease-",
    "eye-aperture-",
    "eyewear",
    "front hair",
];
const UNDERPAINT_RELIEF: f32 = 30.0;
const UNDERPAINT_DETAIL: f32 = 3.0;
const UNDERPAINT_HIDDEN: f64 = 0.6;

pub fn feature_underpaint(layers: &mut Layers) {
    let Some(face) = layers.get("face") else {
        return;
    };
    let (h, w) = face.image.shape();
    let mut covered = Mask::new(h, w, false);
    for part in &layers.parts {
        if !FEATURE_PARTS.iter().any(|name| part.name.starts_with(name)) {
            continue;
        }
        let on = face.sample_alpha(part).map(|&a| a > UNDERPAINT_COVER);
        covered = covered.or(&on);
        if part.name == "eyewear"
            && let Some(lens) = on.bounds()
        {
            covered.paste(lens.y0, lens.x0, &Mask::new(lens.h(), lens.w(), true));
        }
    }
    if !covered.any() {
        return;
    }

    let rgb = face.image.rgb();
    let luma = rgb.map(|&p| luma(p));
    let inside = face.image.map(|p| p[3] > 128);
    let window = (UNDERPAINT_WINDOW * h.max(w) as f64).round_ties_even() as usize;
    let window = (window | 1).max(3);
    let closed = grey_closing(&luma, &square(window));
    let drawn = closed.zip(&luma, |closed, luma| closed - luma > UNDERPAINT_RELIEF);
    let keep = dilate(&drawn, &cross(), 4);
    let edge = distance(&inside);
    let open = Mask::from_fn(h, w, |y, x| {
        inside[(y, x)] && !keep[(y, x)] && edge[(y, x)] > 2.0
    });
    let size = 2 * window + 1;
    let off = luma.zip(&median(&luma, (size, size), Edge::Reflect), |a, b| a - b);
    let mut mark = Mask::new(h, w, false);
    for side in [1.0, -1.0] {
        let strokes = open.zip(&off, |&open, off| open && side * off > UNDERPAINT_DETAIL);
        let strokes = label(&dilate(&strokes, &cross(), 1).and(&open), false);
        let (hidden, areas) = (strokes.counts(&covered), strokes.areas());
        mark = mark.or(&strokes.mask_where(|label| {
            hidden[label - 1] as f64 / areas[label - 1] as f64 >= UNDERPAINT_HIDDEN
        }));
    }
    let mark = mark.and(&dilate(&covered, &cross(), 1));
    if !mark.any() {
        return;
    }
    let filled = nc_fill(&rgb, &inside.and_not(&mark), 4.0);
    if let Some(face) = layers.get_mut("face") {
        repaint(&mut face.image, &mark, &filled);
    }
}

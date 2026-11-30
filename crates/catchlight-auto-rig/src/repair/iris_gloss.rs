use crate::grid::{Mask, Rgb, Rgba8};
use crate::layers::{Layers, Order};
use crate::ops::color::{max_channel, min_channel};
use crate::ops::label::label;
use crate::ops::math::median_rgb;
use crate::ops::morph::{dilate, disk};
use crate::ops::sample::nearest;
use crate::paint::polar_fill;

const GLOSS_V: f32 = 235.0;
const GLOSS_CHROMA: f32 = 0.12;
const GLOSS_MIN_FRAC: f64 = 0.0005;
const GLOSS_MAX_FRAC: f64 = 0.05;
const GLOSS_MIN_PX: f64 = 4.0;
const GLOSS_FILL: f64 = 0.4;
const GLOSS_GROW: f64 = 0.07;

fn highlights(rgb: &Rgb, inner: &Mask) -> (Mask, Rgb) {
    let bright = inner.zip(rgb, |&inner, &rgb| {
        let value = max_channel(rgb);
        let chroma = (value - min_channel(rgb)) / value.max(1.0);
        inner && value >= GLOSS_V && chroma <= GLOSS_CHROMA
    });
    let area = inner.count() as f64;
    let sizes = GLOSS_MIN_PX.max(GLOSS_MIN_FRAC * area)..=GLOSS_MAX_FRAC * area;
    let mut keep = inner.map(|_| false);
    let mut core = rgb.map(|_| [0.0; 3]);
    let labels = label(&bright, false);
    for (index, window) in labels.windows().into_iter().enumerate() {
        let cells = || {
            (window.y0..window.y1)
                .flat_map(|y| (window.x0..window.x1).map(move |x| (y, x)))
                .filter(|&cell| labels.map[cell] as usize == index + 1)
        };
        let colours: Vec<[f32; 3]> = cells().map(|cell| rgb[cell]).collect();
        let size = colours.len() as f64;
        if sizes.contains(&size) && size / (window.h() * window.w()) as f64 >= GLOSS_FILL {
            let colour = median_rgb(&colours);
            for cell in cells() {
                keep[cell] = true;
                core[cell] = colour;
            }
        }
    }
    (keep, core)
}

pub fn iris_gloss(layers: &mut Layers) {
    for side in ["r", "l"] {
        let name = format!("irides-{side}");
        let Some(iris) = layers.get_mut(&name) else {
            continue;
        };
        let inner = iris.image.map(|pixel| pixel[3] > 128);
        let Some(window) = inner.bounds() else {
            continue;
        };
        let rgb = iris.image.rgb();
        let (keep, core) = highlights(&rgb, &inner);
        if !keep.any() {
            continue;
        }
        let centre = (
            (window.x0 + window.x1) as f64 / 2.0,
            (window.y0 + window.y1) as f64 / 2.0,
        );
        let (rx, ry) = (window.w() as f64 / 2.0, window.h() as f64 / 2.0);
        let grow = (GLOSS_GROW * rx.min(ry)).round_ties_even().max(2.0) as usize;
        let hole = dilate(&keep, &disk(grow), 1);
        let base = polar_fill(&rgb, &inner.and_not(&hole), centre, rx, ry);

        let (_, source) = nearest(&keep.not());
        let gloss = Rgba8::from_fn(rgb.h(), rgb.w(), |y, x| {
            let at = (y, x);
            let lit = core[source[at]];
            let floor = max_channel(base[at]);
            let share = (max_channel(rgb[at]) - floor) / (max_channel(lit) - floor).max(1.0);
            let share = if hole[at] { share.clamp(0.0, 1.0) } else { 0.0 };
            let [r, g, b] = lit;
            [r, g, b, share * 255.0].map(|v| v.clamp(0.0, 255.0) as u8)
        });
        iris.image.set_rgb(&Rgb::from_fn(rgb.h(), rgb.w(), |y, x| {
            let at = (y, x);
            if hole[at] { base[at] } else { rgb[at] }
        }));
        let place = iris.place;
        let gloss_name = format!("eye-gloss-{side}");
        layers.mint(&gloss_name, gloss, place, Order::After(&name), &[]);
    }
}

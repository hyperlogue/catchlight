use crate::figure::cut;
use crate::fringe::THROW_RATIO;
use crate::grid::{Gray, Grid};
use crate::layers::{Blend, Layers, Part, Place};
use crate::ops::color::linear_u8;
use crate::ops::filter::{gaussian, maximum};
use crate::ops::sample::shift;

const TINT: [u8; 3] = [80, 55, 65];
const UNSEEN: f64 = 0.23;
const MARKS: [&str; 7] = ["brow", "iris", "irides", "eye", "nose", "mouth", "lash"];

fn strength(
    layers: &Layers,
    face: &Part,
    window: Place,
    coverage: &Gray,
    throw: f64,
) -> Option<Grid<f64>> {
    let (h, w) = coverage.shape();
    let canvas = [0.0, 0.0, layers.width as f64, layers.height as f64];
    let source = cut(layers.source.as_ref()?, canvas, window, (h, w));
    let skin = cut(&face.image, face.place, window, (h, w));
    let alpha = skin.zip(&source, |skin, drawn| {
        let (mut dark, mut full) = (0.0, 0.0);
        for c in 0..3 {
            let base = linear_u8(skin[c]);
            let ink = base * (1.0 - linear_u8(TINT[c]));
            dark += ink * (base - linear_u8(drawn[c]));
            full += ink * ink;
        }
        dark / full.max(1e-6)
    });
    let silhouette = shift(coverage, -throw * h as f64 / window[3], 0.0);
    let mut weight = Gray::from_fn(h, w, |y, x| {
        let i = (y, x);
        let seen = skin[i][3] > 248
            && silhouette[i] < 0.16
            && coverage[i] > 0.18
            && alpha[i] > -0.03
            && alpha[i] < 0.55;
        if seen { coverage[i] } else { 0.0 }
    });
    for part in &layers.parts {
        if MARKS.iter().any(|mark| part.name.starts_with(mark)) {
            let mark = cut(&part.image.alpha(), part.place, window, (h, w));
            weight.fill_where(&maximum(&mark, (3, 3)).map(|&alpha| alpha > 8), 0.0);
        }
    }
    let sigma = (throw * 0.8).max(1.25);
    let mass = gaussian(&weight, sigma);
    let measured = Grid::from_fn(h, w, |y, x| {
        let i = (y, x);
        let found = alpha[i] / f64::from(coverage[i].max(0.18));
        f64::from(weight[i]) * found.clamp(0.04, 0.52)
    });
    Some(gaussian(&measured, sigma).zip(&mass, |total, &mass| {
        (total + 0.012 * UNSEEN) / f64::from(mass + 0.012)
    }))
}

pub fn fringe_shadow(layers: &mut Layers) {
    let (Some(hair), Some(face)) = (layers.get("front hair"), layers.get("face")) else {
        return;
    };
    let [x, y, w, h] = face.place;
    let throw = THROW_RATIO * h;
    let window = [x - 0.15 * w, y - 0.15 * h, 1.3 * w, 1.3 * h];
    let [width, height] = [window[2], window[3]].map(|v| v.round_ties_even().max(1.0) as usize);
    let [hx, hy, hw, hh] = hair.place;
    let thrown = [hx, hy + throw, hw, hh];
    let coverage = cut(&hair.image.alpha(), thrown, window, (height, width));
    let coverage = gaussian(&coverage.map(|&v| f32::from(v)), (throw / 4.0).max(0.5));
    let unit = coverage.map(|v| v / 255.0);
    let strength = strength(layers, face, window, &unit, throw)
        .unwrap_or_else(|| Grid::new(height, width, UNSEEN));
    let opacity = hair.opacity;
    let [r, g, b] = TINT;
    let texture = coverage.zip(&strength, |&coverage, strength| {
        let alpha = f64::from(coverage) * strength * opacity;
        [r, g, b, alpha.round_ties_even() as u8]
    });
    let index = layers.position("hair-shadow").unwrap_or_else(|| {
        let takes_shadow = |part: &Part| {
            part.name == "face"
                || (part.blend == Blend::Normal && part.masks.iter().any(|mask| mask == "face"))
        };
        let below = layers.parts.iter().rposition(takes_shadow);
        let index = below.map_or(layers.parts.len(), |below| below + 1);
        let shadow = Part::new("hair-shadow", window, Grid::new(0, 0, [0; 4]));
        layers.parts.insert(index, shadow);
        index
    });
    let shadow = &mut layers.parts[index];
    shadow.place = window;
    shadow.image = texture;
    shadow.blend = Blend::Multiply;
    shadow.opacity = 1.0;
    shadow.masks = vec!["face".to_owned()];
}

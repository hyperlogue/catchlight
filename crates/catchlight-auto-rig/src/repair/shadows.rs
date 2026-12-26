use crate::grid::Grid;
use crate::layers::{Blend, Layers, Part, Place};
use crate::ops::resample::gaussian;

const SHADOW_RECIPES: [(&str, &str, &str, usize, f64, f32); 5] = [
    ("hair-shadow", "front hair", "face", 6, 1.5, 0.19),
    ("face-shadow", "face", "neck", 10, 2.0, 0.10),
    ("bottomwear-shadow", "bottomwear", "legwear", 12, 2.0, 0.19),
    ("eyelash-shadow-r", "eyelash-r", "eyewhite-r", 2, 1.0, 0.16),
    ("eyelash-shadow-l", "eyelash-l", "eyewhite-l", 2, 1.0, 0.16),
];
const SHADOW_RGB: u8 = 3;
const SHADOW_FLOOR: u8 = 4;

#[must_use]
pub fn neck_shadow_place([x, y, w, h]: Place, neck_top: f64) -> Place {
    [x, neck_top + 0.8 * (y - neck_top), w, 0.8 * h]
}

pub fn shadows(layers: &mut Layers) {
    for (tag, blocker, receiver, drop, feather, level) in SHADOW_RECIPES {
        let painted = layers
            .get(tag)
            .is_some_and(|part| part.blend == Blend::Multiply);
        if matches!(tag, "hair-shadow" | "face-shadow") && painted || !layers.has(blocker) {
            continue;
        }
        let Some(receiver_top) = layers.get(receiver).map(|part| part.place[1]) else {
            continue;
        };
        let cast = layers.canvas_alpha(&[blocker]);
        let region = Grid::from_fn(layers.height, layers.width, |y, x| {
            f32::from(u8::from(y >= drop && cast[(y - drop, x)] > 0.5))
        });
        let alpha = gaussian(&region, feather).map(|v| (v * level * 255.0).clamp(0.0, 255.0) as u8);
        let Some(window) = alpha.map(|&alpha| alpha >= SHADOW_FLOOR).bounds() else {
            continue;
        };
        let image = alpha
            .crop(window)
            .map(|&alpha| [SHADOW_RGB, SHADOW_RGB, SHADOW_RGB, alpha]);
        let mut place = [window.x0, window.y0, window.w(), window.h()].map(|v| v as f64);
        if tag == "face-shadow" {
            place = neck_shadow_place(place, receiver_top);
        }
        let mut shadow = Part::new(tag, place, image);
        shadow.blend = Blend::ColorBurn;
        shadow.masks = vec![receiver.to_owned()];
        shadow.after = Some(receiver.to_owned());
        match layers.get_mut(tag) {
            Some(part) => {
                shadow.region = part.region;
                shadow.before = part.before.take();
                *part = shadow;
            }
            None => layers.parts.push(shadow),
        }
    }
}

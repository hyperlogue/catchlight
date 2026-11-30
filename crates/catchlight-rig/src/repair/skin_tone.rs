use crate::facepaint::{REBUILD_EDGE, REBUILD_FEATHER, apply_gain, skin_gain};
use crate::grid::Gray;
use crate::layers::Layers;
use crate::ops::morph::{cross, dilate};
use crate::ops::sample::distance;

const TONE_PARTS: [&str; 8] = [
    "face",
    "ears-l",
    "ears-r",
    "nose",
    "blush-l",
    "blush-r",
    "blush-deep-l",
    "blush-deep-r",
];
const TONE_SLACK: usize = 2;

pub fn skin_tone(layers: &mut Layers) {
    let Some(index) = layers.position("face") else {
        return;
    };
    let face = &layers.parts[index];
    let Some(drawing) = layers.sample_source(face) else {
        return;
    };
    let mut over = Gray::new(layers.height, layers.width, 0.0);
    for part in &layers.parts[index + 1..] {
        if !part.name.starts_with("blush-deep") {
            let opacity = part.opacity as f32;
            over.zip_apply(&layers.own_canvas_alpha(part), |over, alpha| {
                *over = over.max(alpha * opacity);
            });
        }
    }
    let over = dilate(&over.map(|&v| v > 1.0 / 255.0), &cross(), TONE_SLACK);
    let over = face.sample_canvas(&over.to_gray());
    let (sx, _) = face.texels_per_unit();
    let inside = distance(&face.image.map(|p| p[3] > 250));
    let bare = inside.zip(&over, |&inside, &over| {
        inside > (REBUILD_EDGE + REBUILD_FEATHER) * sx && over == 0.0
    });
    let Some(gain) = skin_gain(&face.image, &drawing, &bare) else {
        return;
    };
    for part in &mut layers.parts {
        if TONE_PARTS.contains(&part.name.as_str()) {
            apply_gain(&mut part.image, gain);
        }
    }
}

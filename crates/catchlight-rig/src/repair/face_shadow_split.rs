use crate::facepaint::{fringe_cover, one_colour, split_shadow};
use crate::grid::Rgba8;
use crate::layers::{Blend, Layers, Part, Place};
use crate::ops::color::{linear_u8, srgb_u8};

fn unshade_blush(layers: &mut Layers, [fx, fy, fw, fh]: Place, shadow: &Rgba8) {
    let sx = shadow.w() as f64 / fw;
    let sy = shadow.h() as f64 / fh;
    for name in ["blush-l", "blush-r"] {
        let Some(blush) = layers.get_mut(name) else {
            continue;
        };
        if one_colour(&blush.image) {
            continue;
        }
        let left = ((blush.place[0] - fx) * sx).round_ties_even() as usize;
        let top = ((blush.place[1] - fy) * sy).round_ties_even() as usize;
        for y in 0..blush.image.h().min(shadow.h().saturating_sub(top)) {
            for x in 0..blush.image.w().min(shadow.w().saturating_sub(left)) {
                let over = shadow[(top + y, left + x)];
                let a = f64::from(over[3]) / 255.0;
                let pixel = &mut blush.image[(y, x)];
                for c in 0..3 {
                    let shade = 1.0 - a + a * linear_u8(over[c]);
                    pixel[c] = srgb_u8(linear_u8(pixel[c]) / shade.max(1e-6));
                }
            }
        }
    }
}

pub fn face_shadow_split(layers: &mut Layers) {
    let Some(index) = layers.position("face") else {
        return;
    };
    if layers.has("hair-shadow") {
        return;
    }
    let face = &layers.parts[index];
    let place = face.place;
    let covered = fringe_cover(layers, face);
    let Some((skin, shadow)) = split_shadow(&face.image, &covered) else {
        return;
    };
    layers.parts[index].image = skin;
    let Some(shadow) = shadow else {
        return;
    };
    unshade_blush(layers, place, &shadow);
    let paints =
        |part: &&Part| part.blend == Blend::Normal && part.masks.iter().any(|mask| mask == "face");
    let below = layers.parts.iter().rfind(paints);
    let mut part = Part::new("hair-shadow", place, shadow);
    part.blend = Blend::Multiply;
    part.masks.push("face".to_owned());
    part.after = Some(below.map_or("face", |part| &part.name).to_owned());
    layers.parts.push(part);
}

//! Bits of the hair's lines that a drawing's split leaves with the eyes, the
//! brows and the nose. The hair hides them at rest, and bares them as it moves
//! off the face.

use glam::DVec2;

use super::hair::opacity;
use super::layers::{HairPiece, Layer};
use crate::grid::Rgba8;
use crate::layers::Blend;
use crate::ops::color::luma;
use crate::ops::label::label;
use crate::ops::math::{argmax, median_rgb};
use crate::ops::morph;

/// How much darker than the skin ink is, in levels.
const INK: f32 = 18.0;
/// The share of a scrap that lies hidden at least.
const HIDDEN: f64 = 0.7;
/// How far its faint rim reaches, in pixels.
const RIM: f64 = 1.5;

/// Takes them off.
pub fn clear(layers: &mut [Layer]) {
    let Some(face) = layers.iter().find(|layer| layer.tag == "face") else {
        return;
    };
    let shown = face.image.map(|pixel| pixel[3] > 127);
    let skin = luma(median_rgb(&face.image.rgb().select(&shown)));
    for at in 0..layers.len() {
        if let Some(image) = without(&layers[at], &layers[at + 1..], skin) {
            layers[at].repaint(image);
        }
    }
}

fn without(layer: &Layer, above: &[Layer], skin: f32) -> Option<Rgba8> {
    let is = |tag: &str| layer.tag.starts_with(tag);
    let lid = is("eyelid-top");
    if layer.blend != Blend::Normal || !(lid || is("eyebrow") || is("eyelash") || is("nose")) {
        return None;
    }
    let ink = layer.image.map(|&[r, g, b, alpha]| {
        (skin - luma([r, g, b].map(f32::from))).max(0.0) * f32::from(alpha) / 255.0
    });
    let bits = label(&ink.map(|&ink| ink > INK), true);
    if bits.count == 0 {
        return None;
    }
    let hair = above.iter().filter(|layer| HairPiece::of(layer).is_some());
    let fine = layer.texels_per_unit();
    let [x, y, ..] = layer.place;
    let hidden = opacity(hair, DVec2::new(x, y), fine.recip(), ink.shape());
    let all = bits.sums(&ink);
    let hidden = bits.sums(&ink.zip(&hidden, |&ink, &hidden| ink * hidden));
    // A lid is skin, with its crease on a layer of its own.
    let own = (!lid).then(|| argmax(&all) + 1);
    let scraps = bits.mask_where(|bit| Some(bit) != own && hidden[bit - 1] > HIDDEN * all[bit - 1]);
    if !scraps.any() {
        return None;
    }
    let rim = (RIM * fine.max_element()).ceil() as usize;
    let mut image = layer.image.clone();
    image.fill_where(&morph::dilate(&scraps, &morph::square(3), rim), [0; 4]);
    Some(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_under_the_hair_goes_and_the_brow_and_what_shows_stay() {
        let block = |name, [x, y, w, h]: [f64; 4], colour| {
            Layer::new(
                name,
                [x, y, w, h],
                Rgba8::new(h as usize, w as usize, colour),
            )
        };
        let drawn = |name, stroke: bool| {
            let image = Rgba8::from_fn(30, 60, |y, x| {
                let line = |at: usize| (at..at + 2).contains(&x) && (5..25).contains(&y);
                let stroke = stroke && x < 30 && (10..14).contains(&y);
                let alpha = if stroke || line(36) || line(50) {
                    255
                } else {
                    0
                };
                [60, 40, 30, alpha]
            });
            Layer::new(name, [20.0, 20.0, 60.0, 30.0], image)
        };
        let mut layers = vec![
            block("face", [0.0, 0.0, 100.0, 100.0], [250, 220, 200, 255]),
            drawn("eyebrow-l", true),
            drawn("eyelid-top-l", false),
            block("eyebrow-r", [70.0, 60.0, 20.0, 4.0], [60, 40, 30, 255]),
            block("front hair", [66.0, 0.0, 34.0, 100.0], [90, 60, 50, 255]),
        ];
        clear(&mut layers);
        let shown = |layer: usize, x: usize| layers[layer].image[(12, x)][3] > 0;
        assert!(shown(1, 10) && shown(1, 36) && !shown(1, 50));
        assert!(shown(2, 36) && !shown(2, 50));
        assert!(layers[3].image.data().iter().all(|pixel| pixel[3] > 0));
    }
}

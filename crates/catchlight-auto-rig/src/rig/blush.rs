//! A blush for a face that was drawn without one.

use super::frame::{Anchors, SIDES};
use super::layers::{BLUSH_DEEP, FACE_LINE, Layer, SOLID, Stack};
use super::side_face::{blush_shows, depth, faded, is_skin};
use crate::facepaint::{cheek, painted_blush};
use crate::grid::Grid;

/// Paints a blush under each eye, right over the face and its line, unless the
/// character brought its own.
pub fn add(stack: &mut Stack, a: &Anchors) {
    if stack.layers.iter().any(|l| l.tag.starts_with("blush")) {
        return;
    }
    let Some(at) = stack.position("face") else {
        return;
    };
    let face = &stack.layers[at];
    let Some(bounds) = face.bbox(SOLID) else {
        return;
    };
    let (h, w) = face.image.shape();
    let (sides, zones): (Vec<_>, Vec<_>) = SIDES
        .into_iter()
        .filter_map(|side| {
            let opening = a.eyes.get(side)?.opening;
            let outward = if side == "l" { 1.0 } else { -1.0 };
            let cheek = cheek([opening.x0, opening.y0, opening.x1, opening.y1], outward);
            let away = |y, x| cheek.away(a.roll.to_aligned(face.centre(y, x)));
            Some((side, Grid::par_from_fn(h, w, away)))
        })
        .unzip();
    // The paint of a face that was split thins out before its outline.
    let whole = face.image.zip(&face.alpha, |&[r, g, b, _], &alpha| {
        [r, g, b, (alpha * 255.0).round() as u8]
    });
    let Some(blushes) = painted_blush(&whole, zones) else {
        return;
    };
    let shows = blush_shows(&depth(face), bounds.w() * face.texels_per_unit().x);
    let skin = stack.layers.iter().filter(|layer| is_skin(layer));
    let skin: Vec<_> = skin.map(|layer| layer.name.clone()).collect();
    let made = sides.into_iter().zip(blushes).filter_map(|(side, image)| {
        let name = format!("{BLUSH_DEEP}-{side}");
        let whole = Layer::new(&name, face.place, image);
        let whole = faded(whole, |y, x, alpha| alpha * shows[(y, x)]);
        let painted = whole.alpha.map(|&alpha| alpha > 0.0);
        let mut blush = whole.cut_out(&painted, &name)?;
        blush.masks.clone_from(&skin);
        Some(blush)
    });
    let made: Vec<_> = made.collect();
    let line = |layer: &Layer| layer.name.starts_with(FACE_LINE);
    let over = stack.layers.iter().rposition(line).unwrap_or(at) + 1;
    stack.edit(|layers| {
        layers.splice(over..over, made);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expressions::tests::character;
    use crate::rig::frame::measure;
    use crate::rig::side_face::with_side_face;

    #[test]
    fn a_face_without_a_blush_gets_one_over_it_under_each_eye() {
        let mut stack = character();
        let a = measure(&stack).unwrap();
        add(&mut stack, &a);
        let face = stack.position("face").unwrap();
        for (layer, side) in stack.layers[face + 1..].iter().zip(SIDES) {
            assert_eq!(layer.name, format!("blush-deep-{side}"));
            assert_eq!(layer.masks, ["face"]);
            let eye = a.eyes[side].opening;
            let [x, y, w, h] = layer.place;
            assert!(x < eye.cx() && eye.cx() < x + w && y + h > eye.y1);
        }

        let given = stack.clone();
        add(&mut stack, &a);
        assert_eq!(stack, given, "a character keeps the blush it came with");
    }

    #[test]
    fn a_blush_thins_out_before_the_outline_of_a_face_that_was_split() {
        let stack = character();
        let a = measure(&stack).unwrap();
        let mut stack = with_side_face(stack, &a, true);
        add(&mut stack, &a);
        for side in SIDES {
            let blush = stack.get(&format!("blush-deep-{side}")).unwrap();
            assert!(blush.masks.len() > 1, "{:?}", blush.masks);
            let line = |layer: &Layer| layer.name.starts_with(FACE_LINE);
            let line = stack.layers.iter().rposition(line).unwrap();
            assert!(stack.position(&blush.name).unwrap() > line);
            let alpha = |y: usize, x: usize| i32::from(blush.image[(y, x)][3]);
            let (h, w) = blush.image.shape();
            let edges = (0..h).flat_map(|y| [alpha(y, 0), alpha(y, w - 1)]);
            assert!(edges.max().unwrap() < 16);
            let steps = (0..h).flat_map(|y| (1..w).map(move |x| (y, x)));
            let steps = steps.map(|(y, x)| (alpha(y, x) - alpha(y, x - 1)).abs());
            assert!(steps.max().unwrap() < 30);
        }
    }
}

//! A blush for a face that was drawn without one.

use super::frame::{Anchors, SIDES};
use super::layers::{BLUSH_DEEP, Layer, Stack};
use crate::facepaint::{cheek, painted_blush};
use crate::grid::Grid;

/// Paints a blush under each eye, right over the face, unless the character
/// brought its own.
pub fn add(stack: &mut Stack, a: &Anchors) {
    if stack.layers.iter().any(|l| l.tag.starts_with("blush")) {
        return;
    }
    let Some(at) = stack.position("face") else {
        return;
    };
    let face = &stack.layers[at];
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
    let Some(blushes) = painted_blush(&face.image, zones) else {
        return;
    };
    let made = sides.into_iter().zip(blushes).filter_map(|(side, image)| {
        let name = format!("{BLUSH_DEEP}-{side}");
        let whole = Layer::new(&name, face.place, image);
        let painted = whole.alpha.map(|&alpha| alpha > 0.0);
        let mut blush = whole.cut_out(&painted, &name)?;
        blush.masks = vec![face.name.clone()];
        Some(blush)
    });
    let made: Vec<_> = made.collect();
    stack.edit(|layers| {
        layers.splice(at + 1..at + 1, made);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expressions::tests::character;
    use crate::rig::frame::measure;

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
}

use crate::facepaint::{Cheek, cheek, eye_opening, fringe_cover, split_blush};
use crate::layers::{Layers, Part};

fn face_cheeks(layers: &Layers, face: &Part) -> Option<[Cheek; 2]> {
    let [fx, fy, ..] = face.place;
    let (sx, sy) = face.texels_per_unit();
    let [left, right] = [("l", 1.0), ("r", -1.0)].map(|(side, outward)| {
        let [x, y, w, h] = eye_opening(layers, side)?.place;
        let opening = [
            (x - fx) * sx,
            (y - fy) * sy,
            (x + w - fx) * sx,
            (y + h - fy) * sy,
        ];
        Some(cheek(opening, outward))
    });
    Some([left?, right?])
}

pub fn blush_split(layers: &mut Layers) {
    let Some(index) = layers.position("face") else {
        return;
    };
    if layers.has("blush-l") {
        return;
    }
    let face = &layers.parts[index];
    let [fx, fy, ..] = face.place;
    let (sx, sy) = face.texels_per_unit();
    let Some((base, blushes)) = face_cheeks(layers, face)
        .and_then(|cheeks| split_blush(&face.image, &cheeks, &fringe_cover(layers, face)))
    else {
        return;
    };
    let mut made = Vec::new();
    for (side, blush) in ["l", "r"].into_iter().zip(blushes) {
        let arts = [("blush", Some(blush.overlay)), ("blush-deep", blush.deep)];
        for (name, art) in arts {
            let Some((art, window)) = art.and_then(|art| {
                let window = art.map(|p| p[3] > 0).bounds()?;
                Some((art.crop(window), window))
            }) else {
                break;
            };
            let place = [
                fx + window.x0 as f64 / sx,
                fy + window.y0 as f64 / sy,
                window.w() as f64 / sx,
                window.h() as f64 / sy,
            ];
            let mut part = Part::new(format!("{name}-{side}"), place, art);
            part.masks.push("face".to_owned());
            part.after = Some("face".to_owned());
            made.push(part);
        }
    }
    if !made.is_empty() {
        layers.parts[index].image = base;
        layers.parts.extend(made);
    }
}

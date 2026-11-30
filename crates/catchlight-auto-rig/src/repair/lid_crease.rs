use glam::{DAffine2, DVec2};

use crate::lashsplit::socket_tilt;
use crate::layers::{Layers, Order};
use crate::lidcrease::split_paint;

pub fn lid_crease(layers: &mut Layers) {
    let (s, c) = socket_tilt(layers).sin_cos();
    let turned = |x: f64, y: f64| DVec2::new(x * c + y * s, y * c - x * s);
    for side in ["r", "l"] {
        let name = format!("eyelash-{side}");
        let crease = format!("eyelid-crease-{side}");
        if layers.has(&crease) {
            continue;
        }
        let Some(lash) = layers.get_mut(&name) else {
            continue;
        };
        let place = lash.place;
        let [x, y, w, h] = place;
        let uv_to_eye = DAffine2::from_cols(turned(w, 0.0), turned(0.0, h), turned(x, y));
        let Some(paint) = split_paint(&lash.image, uv_to_eye) else {
            continue;
        };
        lash.image = paint.lash;
        let masks = lash.masks.clone();
        let masks: Vec<&str> = masks.iter().map(String::as_str).collect();
        layers.mint(&crease, paint.crease, place, Order::Before(&name), &masks);
    }
}

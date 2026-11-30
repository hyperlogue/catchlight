use crate::facepaint::{light, skin_field};
use crate::grid::{Grid, Mask};
use crate::layers::Layers;
use crate::ops::color::{luminance, srgb_u8};
use crate::ops::math::{median, smoothstep};
use crate::ops::sample::distance;

const MOUTH_REACH: f64 = 0.45;
const MOUTH_MARGIN: f64 = 0.25;
const MOUTH_FEATHER: f64 = 0.35;
const MOUTH_PLAIN: f64 = 0.8;

pub fn mouth_underpaint(layers: &mut Layers) {
    let (Some(index), Some(mouth)) = (layers.position("face"), layers.get("mouth")) else {
        return;
    };
    let Some(drawn) = mouth.image.map(|p| p[3] > 127).bounds() else {
        return;
    };
    let face = &layers.parts[index];
    let image = &face.image;
    let (h, w) = image.shape();
    let [fx, fy, fw, fh] = face.place;
    let (sx, sy) = face.texels_per_unit();
    let [mx, my, mw, mh] = mouth.place;
    let across = |x: usize| mx + x as f64 / mouth.image.w() as f64 * mw;
    let down = |y: usize| my + y as f64 / mouth.image.h() as f64 * mh;
    let (x0, x1) = (across(drawn.x0), across(drawn.x1));
    let (top, bottom) = (down(drawn.y0), down(drawn.y1));
    let chin = fy + fh;
    let nose = layers.get("nose").map_or_else(
        || top - 0.25 * (chin - top),
        |nose| nose.place[1] + nose.place[3],
    );
    let bottom = bottom.max(top + MOUTH_REACH * (chin - nose).max(0.0));
    let (margin, feather) = (MOUTH_MARGIN * (x1 - x0), MOUTH_FEATHER * (x1 - x0));
    let (cx, cy) = (f64::midpoint(x0, x1), f64::midpoint(top, bottom));
    let (rx, ry) = ((x1 - x0) / 2.0 + margin, (bottom - top) / 2.0 + margin);
    let world = |y: usize, x: usize| (fx + (x as f64 + 0.5) / sx, fy + (y as f64 + 0.5) / sy);
    let past = Grid::from_fn(h, w, |y, x| {
        let (x, y) = world(y, x);
        (((x - cx) / rx).hypot((y - cy) / ry) - 1.0) * rx.min(ry)
    });
    let inside = image.map(|p| p[3] > 250);
    let edge = distance(&inside).map(|d| d / sx);
    let band = 0.02 * fw;
    let weight = past.zip(&edge, |past, edge| {
        let near = (1.0 - past / feather).clamp(0.0, 1.0);
        smoothstep(near * ((edge - band) / band).clamp(0.0, 1.0))
    });
    if !weight.data().iter().any(|&v| v > 0.0) {
        return;
    }
    let light = light(image);
    let luma = light.map(|&p| luminance(p));
    let ring = Mask::from_fn(h, w, |y, x| {
        let i = (y, x);
        inside[i] && edge[i] > 2.0 * band && past[i] > feather && past[i] < 2.5 * feather
    });
    let seen = luma.select(&ring);
    if seen.len() < 50 {
        return;
    }
    let tone = median(&seen);
    let plain = ring.zip(&luma, |&ring, luma| {
        ring && (luma / tone - 1.0).abs() < 0.08
    });
    if (plain.count() as f64) < MOUTH_PLAIN * seen.len() as f64 {
        return;
    }
    let at = |y, x| {
        let (x, y) = world(y, x);
        (x / fw, y / fh)
    };
    let field = skin_field(&light, &plain, at, true);
    let pixels = layers.parts[index].image.data_mut();
    for ((pixel, skin), weight) in pixels.iter_mut().zip(field.data()).zip(weight.data()) {
        for c in 0..3 {
            let old = f64::from(pixel[c]);
            let skin = f64::from(srgb_u8(skin[c]));
            pixel[c] = (old + weight * (skin - old)).round_ties_even() as u8;
        }
    }
}

use crate::figure::cut;
use crate::grid::{Gray, Grid, Mask, Rgb8, Rgba8};
use crate::layers::{Layers, Part, Region};
use crate::ops::label::label;
use crate::ops::math::percentile;
use crate::ops::sample;

struct Head {
    pixels: Rgba8,
    drawing: Rgb8,
    skin: Mask,
    eye_y: f64,
    mouth_y: f64,
    face_w: f64,
    face_h: f64,
}

pub fn restore_ears(layers: &mut Layers) {
    let (Some(head), Some(drawing)) = (&layers.head, &layers.source) else {
        return;
    };
    let (Some(face), Some(mouth)) = (layers.get("face"), layers.get("mouth")) else {
        return;
    };
    let middle = |part: &Part| part.place[1] + part.place[3] / 2.0;
    let eyes: Vec<f64> = layers
        .parts
        .iter()
        .filter(|part| part.name.starts_with("irides-"))
        .map(middle)
        .collect();
    if eyes.is_empty() {
        return;
    }
    let [fx, fy, fw, fh] = face.place;
    let (x, y) = ((fx - 0.32 * fw).floor(), fy.floor());
    let size = (fh.ceil() as usize, (1.64 * fw).ceil() as usize);
    let window = [x, y, size.1 as f64, size.0 as f64];
    let canvas = [0.0, 0.0, layers.width as f64, layers.height as f64];
    let head = Head {
        pixels: cut(head, canvas, window, size),
        drawing: cut(drawing, canvas, window, size),
        skin: cut(&face.image.alpha(), face.place, window, size).map(|&alpha| alpha > 128),
        eye_y: eyes.iter().sum::<f64>() / eyes.len() as f64 - y,
        mouth_y: middle(mouth) - y,
        face_w: fw,
        face_h: fh,
    };
    for side in ["r", "l"] {
        let name = format!("ears-{side}");
        if layers.has(&name) {
            continue;
        }
        let ear = head.visible_ear(side == "r");
        let Some((ear, window)) = ear.and_then(|ear| {
            let window = ear.map(|pixel| pixel[3] > 0).bounds()?;
            Some((ear.crop(window), window))
        }) else {
            continue;
        };
        let place = [
            x + window.x0 as f64,
            y + window.y0 as f64,
            window.w() as f64,
            window.h() as f64,
        ];
        let mut part = Part::new(name, place, ear);
        part.region = Some(Region::Ears);
        let index = layers.position("face").unwrap_or(layers.parts.len());
        layers.parts.insert(index, part);
    }
}

impl Head {
    fn visible_ear(&self, right: bool) -> Option<Rgba8> {
        let reach = self.mouth_y - self.eye_y;
        if reach <= 0.0 {
            return None;
        }
        let (h, w) = self.skin.shape();
        let mut distance = Gray::new(h, w, f32::NEG_INFINITY);
        for y in 0..h {
            let row = self.skin.row(y);
            let edge = if right {
                row.iter().position(|&set| set)
            } else {
                row.iter().rposition(|&set| set)
            };
            let empty = if right { 0 } else { w - 1 };
            let edge = edge.unwrap_or(empty) as f32;
            for (x, out) in distance.row_mut(y).iter_mut().enumerate() {
                *out = if right {
                    edge - x as f32
                } else {
                    x as f32 - edge
                };
            }
        }
        let candidates = Mask::from_fn(h, w, |y, x| {
            let (row, away) = (y as f64, f64::from(distance[(y, x)]));
            let pixel = self.pixels[(y, x)];
            let drawn = self.drawing[(y, x)];
            row >= self.eye_y - 0.3 * reach
                && row <= self.mouth_y + 0.12 * reach
                && self.skin.row(y).contains(&true)
                && away > 0.0
                && away < self.face_w * 0.30
                && pixel[3] > 100
                && (0..3).all(|c| pixel[c].abs_diff(drawn[c]) < 40)
        });
        let labels = label(&candidates, true);
        let areas = labels.areas();
        let largest = (0..areas.len()).rev().max_by_key(|&index| areas[index])?;
        let region = labels.mask(largest + 1);
        let away: Vec<f64> = distance
            .select(&region)
            .into_iter()
            .map(f64::from)
            .collect();
        let rows = region.bounds()?.h() - 1;
        if (away.len() as f64) < 0.006 * self.face_w * self.face_h
            || (rows as f64) < 0.10 * self.face_h
            || percentile(&away, 90.0) < 0.045 * self.face_w
            || away.iter().copied().fold(f64::INFINITY, f64::min) > 0.05 * self.face_w
        {
            return None;
        }
        let radius = (0.045 * self.face_w).max(2.0);
        let gap = sample::distance(&region.not());
        Some(Grid::from_fn(h, w, |y, x| {
            let [r, g, b, a] = self.pixels[(y, x)];
            let gap = gap[(y, x)];
            let kept = f64::from(distance[(y, x)]) >= -0.06 * self.face_w && gap <= radius;
            let cover = if kept {
                (radius - gap).clamp(0.0, 1.0)
            } else {
                0.0
            };
            [r, g, b, (f64::from(a) * cover).round_ties_even() as u8]
        }))
    }
}

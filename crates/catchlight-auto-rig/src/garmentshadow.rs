//! The shade that one layer of a drawing casts on another.

use crate::grid::{Gray, Grid, Rgba8};
use crate::layers::{Blend, Layers, Part, Place};
use crate::ops::{cv, pil};
use crate::tags;

const CLEAR: f32 = 0.03;

#[derive(Debug, Clone)]
pub struct Contact {
    pub blocker: usize,
    pub receiver: usize,
    pub place: Place,
    pub blocker_alpha: Gray,
    pub receiver_alpha: Gray,
    pub visible: Gray,
}

#[must_use]
pub fn throw(layers: &Layers) -> f64 {
    throw_distance(
        layers.get("face").map(|face| face.place),
        layers.height as f64,
    )
}

#[must_use]
pub fn throw_distance(face: Option<Place>, height: f64) -> f64 {
    face.map_or(0.005 * height, |face| 0.035 * face[3]).max(1.0)
}

fn bounds([x, y, w, h]: Place, margin: f64) -> Place {
    let (x0, y0) = ((x - margin).floor(), (y - margin).floor());
    [
        x0,
        y0,
        (x + w + margin).ceil() - x0,
        (y + h + margin).ceil() - y0,
    ]
}

fn overlaps([x, y, w, h]: Place, [bx, by, bw, bh]: Place) -> bool {
    x < bx + bw && bx < x + w && y < by + bh && by < y + h
}

fn sample(alpha: &Grid<u8>, place: Place, [left, top, width, height]: Place) -> Gray {
    let [x, y, w, h] = place;
    let (sx, sy) = (alpha.w() as f64 / w, alpha.h() as f64 / h);
    let matrix = [sx, 0.0, (left - x) * sx, 0.0, sy, (top - y) * sy];
    pil::affine(alpha, matrix, (height as usize, width as usize))
        .map(|&alpha| f32::from(alpha) / 255.0)
}

fn covered<'a>(
    masks: impl IntoIterator<Item = (&'a Grid<u8>, Place)>,
    grid: Place,
    alpha: &mut Gray,
) {
    let mut clip = alpha.map(|_| 0.0_f32);
    for (mask, place) in masks {
        clip.zip_apply(&sample(mask, place, grid), |clip, &alpha| {
            *clip = clip.max(alpha);
        });
    }
    alpha.zip_apply(&clip, |alpha, &clip| *alpha *= clip);
}

fn coverage(layers: &Layers, part: &Part, grid: Place) -> Gray {
    let opacity = part.opacity as f32;
    let mut alpha = sample(&part.image.alpha(), part.place, grid);
    for alpha in alpha.data_mut() {
        *alpha *= opacity;
    }
    if !part.masks.is_empty() {
        let masks: Vec<(Grid<u8>, Place)> = part
            .masks
            .iter()
            .filter_map(|name| layers.get(name))
            .filter(|mask| overlaps(mask.place, grid))
            .map(|mask| (mask.image.alpha(), mask.place))
            .collect();
        let masks = masks.iter().map(|(mask, place)| (mask, *place));
        covered(masks, grid, &mut alpha);
    }
    alpha
}

pub fn contacts(layers: &Layers, mut visit: impl FnMut(Contact)) {
    let surface =
        |name: &str| tags::CANONICAL.contains(&name) || matches!(name, "trouser-l" | "trouser-r");
    let materials: Vec<(usize, &Part)> = layers
        .parts
        .iter()
        .enumerate()
        .filter(|(_, part)| {
            part.opacity > 0.0 && part.blend == Blend::Normal && surface(&part.name)
        })
        .collect();
    let reach = 6.0 * throw(layers);
    for (at, &(blocker, part)) in materials.iter().enumerate().skip(1) {
        if !tags::is_garment(&part.name) {
            continue;
        }
        let grid = bounds(part.place, reach);
        let source = coverage(layers, part, grid);
        let clear = source.map(|&alpha| alpha <= CLEAR);
        if !clear.data().contains(&false) {
            continue;
        }
        let near = cv::distance_l2_3(&clear).map(|&away| away <= reach as f32);
        let mut exposed = source.map(|_| 1.0_f32);
        let hide = |exposed: &mut Gray, alpha: &Gray| {
            exposed.zip_apply(alpha, |exposed, &alpha| *exposed *= 1.0 - alpha);
        };
        for (_, front) in &materials[at + 1..] {
            if overlaps(front.place, grid) {
                hide(&mut exposed, &coverage(layers, front, grid));
            }
        }
        for &(receiver, part) in materials[..at].iter().rev() {
            if !overlaps(part.place, grid) {
                continue;
            }
            let alpha = coverage(layers, part, grid);
            let touched = alpha.zip(&near, |&alpha, &near| alpha > CLEAR && near);
            if touched.count() < 3 {
                continue;
            }
            let visible = alpha.zip(&exposed, |alpha, exposed| alpha * exposed);
            hide(&mut exposed, &alpha);
            visit(Contact {
                blocker,
                receiver,
                place: grid,
                blocker_alpha: source.clone(),
                receiver_alpha: alpha,
                visible,
            });
        }
    }
}

#[must_use]
pub fn texture(
    alpha: &Grid<u8>,
    place: Place,
    length: f64,
    masks: &[(Grid<u8>, Place)],
) -> (Rgba8, Place) {
    if !masks.is_empty() {
        let grid = bounds(place, 0.0);
        let mut clipped = sample(alpha, place, grid);
        let masks = masks.iter().map(|(mask, place)| (mask, *place));
        covered(masks, grid, &mut clipped);
        let clipped = clipped.map(|alpha| (255.0 * alpha).round_ties_even() as u8);
        return texture(&clipped, grid, length, &[]);
    }
    let [x, y, w, h] = place;
    let soften = (0.22 * length).max(0.45);
    let dropped = [x, y + length, w, h];
    let grid = bounds(dropped, 3.0 * soften);
    let projected = sample(alpha, dropped, grid);
    let blurred = cv::gaussian_blur(&projected, soften, cv::Border::Zero);
    let pixels = blurred.map(|&alpha| [84, 65, 77, (alpha * 51.0).round_ties_even() as u8]);
    (pixels, grid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shadows_fall_below_their_garment() {
        let alpha = Grid::new(10, 20, 255);
        let place = [5.0, 5.0, 20.0, 10.0];
        let (pixels, grid) = texture(&alpha, place, 4.0, &[]);
        assert_eq!(grid, [2.0, 6.0, 26.0, 16.0]);
        assert_eq!(pixels[(8, 13)], [84, 65, 77, 51]);
        assert_eq!(pixels[(0, 13)][3], 0);
        let half = Grid::new(10, 10, 255);
        let masks = [(half, [5.0, 5.0, 10.0, 10.0])];
        let (clipped, _) = texture(&alpha, place, 4.0, &masks);
        assert_eq!((clipped[(8, 8)][3], clipped[(8, 20)][3]), (51, 0));
        assert_eq!(throw_distance(Some(place), 1000.0), 1.0);
        assert_eq!(throw_distance(None, 1000.0), 5.0);
    }
}

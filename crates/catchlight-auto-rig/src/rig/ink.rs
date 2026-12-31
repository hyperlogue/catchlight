//! Shapes filled with paint, with a soft edge.

use glam::{DVec2, dvec2};

use super::frame::Roll;
use super::layers::{Layer, Rect};
use super::mouth_art::texels;
use crate::grid::{Grid, Mask};

/// A smooth bend from `a` past `b` to `c`.
pub fn bend([a, b, c]: [DVec2; 3]) -> impl Iterator<Item = DVec2> {
    (0..=12).map(move |i| {
        let t = f64::from(i) / 12.0;
        a.lerp(b, t).lerp(b.lerp(c, t), t)
    })
}

/// Around what is as far above and below a line as `edges` says for each x.
pub fn band([from, to]: [f64; 2], edges: impl Fn(f64) -> [f64; 2]) -> Vec<DVec2> {
    const STEPS: i32 = 128;
    let edge = |i: i32, side: usize| {
        let x = from + (to - from) * f64::from(i) / f64::from(STEPS);
        dvec2(x, edges(x)[side])
    };
    let lower = (0..=STEPS).rev().map(|i| edge(i, 1));
    (0..=STEPS).map(|i| edge(i, 0)).chain(lower).collect()
}

/// A layer with what lies within any of `outlines`, in the colour and with the
/// opacity that `paint` gives each place, from 0 to 1. Places have the head
/// upright.
pub fn fill(
    name: &str,
    outlines: &[Vec<DVec2>],
    roll: &Roll,
    density: f64,
    paint: impl Fn(DVec2) -> [f64; 4] + Send + Sync,
) -> Option<Layer> {
    let bounds = Rect::of(&outlines.concat()).pad(0.0, 2.0 / density);
    let (place, points) = texels(roll, &bounds, density).ok()?;
    let (h, w) = points.shape();
    let corner = dvec2(place[0], place[1]);
    let scale = dvec2(w as f64, h as f64) / dvec2(place[2], place[3]);
    let to_texel = |&p: &DVec2| (roll.to_canvas(p) - corner) * scale;
    let outlines: Vec<Vec<DVec2>> = outlines
        .iter()
        .map(|line| line.iter().map(to_texel).collect())
        .collect();
    let covered = covered(&outlines, (h, w));
    let image = Grid::par_from_fn(h, w, |y, x| {
        let [r, g, b, a] = paint(points[(y, x)]);
        let alpha = a * covered[(y, x)];
        [r, g, b, alpha].map(|v| (255.0 * v.clamp(0.0, 1.0)).round() as u8)
    });
    Some(Layer::new(name, place, image))
}

/// How much of each texel lies within one of `outlines`, which are in texels.
fn covered(outlines: &[Vec<DVec2>], (h, w): (usize, usize)) -> Grid<f64> {
    const FINE: usize = 4;
    let mut inside = Mask::new(h * FINE, w * FINE, false);
    for outline in outlines {
        let points: Vec<DVec2> = outline.iter().map(|&p| p * FINE as f64).collect();
        for y in 0..h * FINE {
            let row = y as f64 + 0.5;
            let next = points.iter().cycle().skip(1);
            let edges = points.iter().zip(next);
            let mut crossings: Vec<f64> = edges
                .filter(|(a, b)| (a.y <= row) != (b.y <= row))
                .map(|(a, b)| a.x + (b.x - a.x) * (row - a.y) / (b.y - a.y))
                .collect();
            crossings.sort_by(f64::total_cmp);
            for run in crossings.as_chunks::<2>().0 {
                let [from, to] = run.map(|x| x.round().max(0.0) as usize);
                for x in from..to.min(w * FINE) {
                    inside[(y, x)] = true;
                }
            }
        }
    }
    Grid::par_from_fn(h, w, |y, x| {
        let cells = (0..FINE * FINE).map(|i| (FINE * y + i / FINE, FINE * x + i % FINE));
        cells.filter(|&cell| inside[cell]).count() as f64 / (FINE * FINE) as f64
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::lash::tests::LEVEL;

    #[test]
    fn a_shape_is_filled_to_its_edge_and_shapes_over_one_another_are_one() {
        let square = |x: f64| {
            let [a, b] = [dvec2(x, 10.0), dvec2(x + 4.0, 13.0)];
            vec![a, dvec2(b.x, a.y), b, dvec2(a.x, b.y)]
        };
        let red = |_: DVec2| [1.0, 0.0, 0.0, 0.5];
        let layer = fill("two", &[square(20.0), square(22.5)], &LEVEL, 4.0, red).unwrap();
        let sum: f64 = layer.alpha.data().iter().map(|&a| f64::from(a)).sum();
        assert!((sum / 16.0 - 0.5 * 6.5 * 3.0).abs() < 0.1, "{}", sum / 16.0);
        assert_eq!(layer.pixel(dvec2(23.0, 11.5)), Some([255, 0, 0, 128]));
        assert_eq!(layer.sample(dvec2(23.0, 9.7)), 0.0);
    }

    #[test]
    fn a_band_goes_there_above_a_line_and_back_below() {
        let around = band([2.0, 6.0], |x| [x - 1.0, x + 2.0]);
        assert_eq!(around[0], dvec2(2.0, 1.0));
        assert_eq!(around[around.len() / 2], dvec2(6.0, 8.0));
        assert_eq!(around[around.len() - 1], dvec2(2.0, 4.0));
    }
}

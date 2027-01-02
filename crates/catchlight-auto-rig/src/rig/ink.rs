//! Lines of paint, with soft edges.

use glam::{DVec2, dvec2};

use super::frame::Roll;
use super::layers::{Layer, Rect};
use super::mouth_art::texels;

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

/// A line `from` one x `to` another, in the colour and with the opacity that `paint`
/// gives each place on it. `course` has how low it lies at an x and half of how thick it
/// is, and `soft` how wide its edges are.
pub fn line(
    name: &str,
    [from, to]: [f64; 2],
    course: impl Fn(f64) -> [f64; 2] + Send + Sync,
    soft: f64,
    roll: &Roll,
    density: f64,
    paint: impl Fn(f64) -> [f64; 4] + Send + Sync,
) -> Option<Layer> {
    let around = band([from, to], |x| {
        let [y, half] = course(x);
        [y - half - soft, y + half + soft]
    });
    let (place, points) = texels(roll, &Rect::of(&around), density).ok()?;
    let step = 0.01 * (to - from);
    let image = points.par_map(|&p| {
        let x = p.x.clamp(from, to);
        let [y, half] = course(x);
        let slope = (course(x + step)[0] - course(x - step)[0]) / (2.0 * step);
        let off = (p.y - y).abs() / slope.hypot(1.0);
        let covers = (half.min(off + 0.5 * soft) + half.min(0.5 * soft - off)) / soft;
        let [r, g, b, a] = paint(x);
        let shown = if p.x == x { a * covers } else { 0.0 };
        [r, g, b, shown].map(|v| (255.0 * v.clamp(0.0, 1.0)).round() as u8)
    });
    Some(Layer::new(name, place, image))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_band_goes_there_above_a_line_and_back_below() {
        let around = band([2.0, 6.0], |x| [x - 1.0, x + 2.0]);
        assert_eq!(around[0], dvec2(2.0, 1.0));
        assert_eq!(around[around.len() / 2], dvec2(6.0, 8.0));
        assert_eq!(around[around.len() - 1], dvec2(2.0, 4.0));
    }
}

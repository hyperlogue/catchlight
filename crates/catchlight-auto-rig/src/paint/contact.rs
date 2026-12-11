use glam::{DVec2, dvec2};

use crate::grid::Rgba8;
use crate::ops::color::luma;
use crate::ops::filter::{Edge, gaussian_1d};
use crate::ops::math::quantile;

/// The narrow line where the two lips meet, in source texel coordinates.
pub fn trace(image: &Rgba8) -> Option<Vec<DVec2>> {
    let shade = |p: &[u8; 4]| 255.0 - f64::from(luma([p[0], p[1], p[2]].map(f32::from)));
    let solid: Vec<_> = image
        .data()
        .iter()
        .filter(|p| p[3] > 102)
        .map(shade)
        .collect();
    if solid.is_empty() {
        return None;
    }
    let skin = 0.75 * quantile(&solid, 0.12).min(61.0);
    let dark = image.map(|p| f64::from(p[3]) / 255.0 * (shade(p) - skin).max(0.0));
    let peak = dark.data().iter().copied().fold(0.0, f64::max);
    let pigment: Vec<_> = dark
        .data()
        .iter()
        .copied()
        .filter(|&v| v > (0.14 * peak).max(5.0))
        .collect();
    if pigment.is_empty() {
        return None;
    }
    let peak = quantile(&pigment, 0.90);
    let bounds = dark.bounds_where(|&v| v > (0.31 * peak).max(10.0))?;
    let width = bounds.w() as f64;
    let mut columns = Vec::new();
    let mut centres = Vec::new();
    let mut thickness = Vec::new();
    let mut extent = Vec::new();
    let mut white = 0;
    for x in bounds.x0..bounds.x1 {
        let column: Vec<_> = (0..image.h()).map(|y| dark[(y, x)]).collect();
        let darkest = column.iter().copied().fold(0.0, f64::max);
        if darkest < (0.22 * peak).max(6.0) {
            continue;
        }
        let (mut sum, mut moment) = (0.0, 0.0);
        let (mut top, mut bottom) = (image.h(), 0);
        let mut mass = 0.0;
        let mut enamel = false;
        for (y, &value) in column.iter().enumerate() {
            let weight = (value - 0.67 * darkest).max(0.0);
            if weight > 0.0 {
                top = top.min(y);
                bottom = y;
                sum += weight;
                moment += weight * (y as f64 + 0.5);
            }
            if value > 0.42 * darkest {
                mass += value / darkest;
            }
            let [r, g, b, a] = image[(y, x)];
            enamel |= a > 180 && r.min(g).min(b) > 226 && r.max(g).max(b) - r.min(g).min(b) < 18;
        }
        columns.push(x as f64 + 0.5);
        centres.push(moment / sum);
        let u = (x - bounds.x0) as f64 / width;
        if (0.14..0.86).contains(&u) {
            extent.push((bottom - top) as f64 / width);
            thickness.push(mass / width);
            white += usize::from(enamel);
        }
    }
    // A broad dark cavity or two inked edges around visible teeth need
    // the open-mouth treatment, even if the corners meet in a thin line.
    if columns.len() < 6
        || (columns.len() as f64) < 0.74 * width
        || thickness.is_empty()
        || quantile(&thickness, 0.65) > 0.088
        || quantile(&extent, 0.65) > 0.075
        || white as f64 > 0.42 * thickness.len() as f64
    {
        return None;
    }
    let ys = gaussian_1d(&centres, (0.025 * width).max(0.6), Edge::Nearest);
    Some(
        columns
            .into_iter()
            .zip(ys)
            .map(|(x, y)| dvec2(x, y))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_a_curved_closed_lip_at_either_density() {
        for k in [1, 2] {
            let centre = |x: f64| 7.0 + 4.0 * (1.0 - ((x - 32.0) / 26.0).powi(2));
            let image = Rgba8::from_fn(20 * k, 64 * k, |y, x| {
                let x = (x as f64 + 0.5) / k as f64;
                let y = (y as f64 + 0.5) / k as f64;
                if (6.0..58.0).contains(&x) && (y - centre(x)).abs() < 1.25 {
                    [86, 47, 52, 230]
                } else {
                    [0; 4]
                }
            });
            let line = trace(&image).unwrap();
            assert_eq!(line.len(), 52 * k);
            assert!(
                line.iter()
                    .all(|p| (p.y / k as f64 - centre(p.x / k as f64)).abs() < 0.85)
            );
        }
    }

    #[test]
    fn an_empty_crop_an_open_cavity_and_visible_teeth_have_no_closed_seam() {
        assert!(trace(&Rgba8::new(20, 64, [0; 4])).is_none());
        for teeth in [false, true] {
            let image = Rgba8::from_fn(20, 64, |y, x| {
                if !(6..58).contains(&x) || !(5..15).contains(&y) {
                    [0; 4]
                } else if teeth && (7..13).contains(&y) {
                    [242, 242, 240, 255]
                } else {
                    [90, 40, 40, 255]
                }
            });
            assert!(trace(&image).is_none());
        }
    }
}

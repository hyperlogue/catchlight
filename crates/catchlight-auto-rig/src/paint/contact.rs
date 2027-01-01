use glam::{DVec2, dvec2};

use crate::grid::{Mask, Rgba8, Window};
use crate::ops::color::luma;
use crate::ops::filter::{Edge, gaussian_1d, smooth};
use crate::ops::math::{percentiles_f32, quantile};

/// The line where drawn lips meet, by the texels it passes through, and how
/// far its ink reaches below its middle.
pub struct Seam {
    pub line: Vec<DVec2>,
    pub below: Vec<f64>,
}

impl Seam {
    /// Whether its ink covers a texel.
    pub fn covers(&self, y: usize, x: usize) -> bool {
        let first = self.line.first().map_or(0, |start| start.x as usize);
        let at = |i: usize| Some((self.line.get(i)?.y, *self.below.get(i)?));
        let found = x.checked_sub(first).and_then(at);
        found.is_some_and(|(row, below)| (y as f64 - row).abs() <= below)
    }
}

/// Follows the darkest way across closed lips that bends gently. The line can
/// fade in the middle, where the lips catch light and their shadow on the
/// chin is the darker of the two. Where it is gone, it runs on evenly.
pub fn seam(image: &Rgba8) -> Option<Seam> {
    /// Over what share of its length it bends.
    const BENDS: f64 = 0.126;
    const STEEPEST: usize = 2;
    const BEND: f64 = 0.15;
    /// The palest line that lips can be drawn as without any paint beside it.
    const INK: f64 = 165.0;
    let solid = image.map(|p| p[3] > 100);
    let light = image.map(|&[r, g, b, _]| luma([r, g, b].map(f32::from)).min(f32::from(g)));
    let [dark, mut pale] = percentiles_f32(&light.select(&solid), [5.0, 95.0]);
    if pale - dark < 24.0 {
        if dark > INK {
            return None;
        }
        // Nothing but the line is there.
        pale = dark + 90.0;
    }
    let shade = solid.zip(&light, |&on, &light| {
        let share = (f64::from(light) - dark) / (pale - dark);
        if on { share.clamp(0.0, 1.0) } else { 1.0 }
    });
    let ink: Mask = shade.map(|&shade| shade <= 0.4);
    let Window { x0, x1, .. } = ink.bounds()?;
    let h = image.h();
    let mut total: Vec<f64> = (0..h).map(|y| shade[(y, x0)]).collect();
    let mut came: Vec<Vec<usize>> = Vec::new();
    for x in x0 + 1..x1 {
        let best = |y: usize| {
            let near = y.saturating_sub(STEEPEST)..(y + STEEPEST + 1).min(h);
            let ways = near.map(|from| (total[from] + BEND * from.abs_diff(y) as f64, from));
            ways.min_by(|a, b| a.0.total_cmp(&b.0))
        };
        let ways: Vec<(f64, usize)> = (0..h).filter_map(best).collect();
        total = (0..h).map(|y| ways[y].0 + shade[(y, x)]).collect();
        came.push(ways.into_iter().map(|(_, from)| from).collect());
    }
    let mut y = (0..h).min_by(|&a, &b| total[a].total_cmp(&total[b]))?;
    let (mut line, mut below, mut sure) = (Vec::new(), Vec::new(), Vec::new());
    for x in (x0..x1).rev() {
        sure.push(((0.8 - shade[(y, x)]) / 0.4).clamp(0.0, 1.0));
        let inked = |y: &usize| ink[(*y, x)];
        let top = y - (0..y).rev().take_while(inked).count();
        let bottom = (y + 1..h).take_while(inked).last().unwrap_or(y);
        let (top, bottom) = if inked(&y) { (top, bottom) } else { (y, y) };
        line.push(dvec2(x as f64, f64::midpoint(top as f64, bottom as f64)));
        below.push((bottom - top) as f64 / 2.0 + 0.5);
        if x > x0 {
            y = came[x - x0 - 1][y];
        }
    }
    for values in [&mut below, &mut sure] {
        values.reverse();
    }
    line.reverse();
    let rows: Vec<_> = line.iter().map(|p: &DVec2| [p.y]).collect();
    let even = smooth(&rows, &sure, BENDS * rows.len() as f64);
    for ((p, [even]), sure) in line.iter_mut().zip(even).zip(sure) {
        p.y = even + sure * (p.y - even);
    }
    Some(Seam { line, below })
}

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
    fn a_line_that_fades_in_the_middle_is_not_drawn_down_to_the_lips_shadow() {
        let line = |x: f64| 5.0 + 4.0 * (1.0 - ((x - 32.0) / 30.0).powi(2));
        let image = Rgba8::from_fn(30, 64, |y, x| {
            let (y, x) = (y as f64, x as f64);
            let middle = (x - 32.0).abs();
            if !(2.0..=62.0).contains(&x) {
                [0; 4]
            } else if (y - line(x)).abs() < 1.2 {
                let shade = if middle > 14.0 { 50 } else { 190 };
                [shade, shade, shade, 255]
            } else if middle < 16.0 && (y - 21.0).abs() < 1.5 {
                [130, 130, 130, 255]
            } else if middle < 22.0 && (line(x)..24.0).contains(&y) {
                [240, 240, 240, 255]
            } else {
                [0; 4]
            }
        });
        let seam = seam(&image).unwrap();
        assert_eq!(seam.line.len(), 61);
        for (p, below) in seam.line.iter().zip(&seam.below) {
            assert!((p.y - line(p.x)).abs() < 1.5, "{p}");
            assert!((0.5..2.0).contains(below), "{p} {below}");
        }
        assert!(super::seam(&Rgba8::new(20, 64, [0; 4])).is_none());
    }

    #[test]
    fn a_line_runs_on_evenly_where_it_is_gone() {
        // The edge of the lower lip is the darkest there.
        let image = Rgba8::from_fn(24, 64, |y, x| {
            let (below, x) = (y as f64 - 10.0, x as f64);
            match (x - 32.0).abs() {
                30.0.. => [0; 4],
                6.0.. if below.abs() < 1.2 => [50, 40, 40, 255],
                ..6.0 if (below - 3.0).abs() < 1.2 => [225, 190, 180, 255],
                _ if (0.0..10.0).contains(&below) => [250, 215, 205, 255],
                _ => [0; 4],
            }
        });
        let seam = seam(&image).unwrap();
        let off = seam.line.iter().map(|p| (p.y - 10.0).abs());
        let most = off.fold(0.0, f64::max);
        assert!(most < 1.0, "{most}");
    }

    #[test]
    fn lips_can_be_nothing_but_their_line() {
        let line = |x: f64| 10.0 - 0.01 * (x - 32.0).powi(2);
        let drawn = |colour: [u8; 3]| {
            Rgba8::from_fn(20, 64, |y, x| {
                let (off, x) = (y as f64 - line(x as f64), x as f64);
                let inked = (4.0..60.0).contains(&x) && off.abs() < 1.6;
                let [r, g, b] = colour;
                [r, g, b, if inked { 255 } else { 0 }]
            })
        };
        let seam = seam(&drawn([90, 40, 30])).unwrap();
        assert_eq!(seam.line.len(), 56);
        assert!(seam.line.iter().all(|p| (p.y - line(p.x)).abs() < 0.8));
        // Pale paint is lips without a line.
        assert!(super::seam(&drawn([240, 170, 160])).is_none());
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

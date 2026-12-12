use glam::DVec2;

use crate::face_landmarks::Landmarks;
use crate::grid::Rgb8;
use crate::ops::color::{linear, luminance};
use crate::ops::filter::Edge;
use crate::ops::math::{interp, linspace, median};
use crate::ops::sample::at_rgb;
use crate::rig::layers::Rect;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Light {
    pub opacity: f64,
    pub depth: f64,
}

impl Default for Light {
    fn default() -> Self {
        Self {
            opacity: 1.0,
            depth: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Cast {
    up: Option<Light>,
    down: Option<Light>,
}

impl Cast {
    /// Ratios relative to the artist's neutral cast. Compare each turn only
    /// with the same turn in the level row, then reject inconsistent changes.
    pub fn fit(cells: &[Option<Light>; 9]) -> Self {
        let row = |r: usize| {
            let pairs: Vec<_> = (0..3)
                .filter_map(|c| Some((cells[3 * r + c]?, cells[3 + c]?)))
                .collect();
            if pairs.len() < 2 {
                return None;
            }
            let ratio = |get: fn(Light) -> f64, tolerance: f64, low: f64, high: f64| {
                let ratios: Vec<_> = pairs.iter().map(|&(a, b)| get(a) / get(b)).collect();
                let middle = median(&ratios);
                let scatter: Vec<_> = ratios.iter().map(|r| (r / middle).ln().abs()).collect();
                if median(&scatter) < tolerance {
                    middle.clamp(low, high)
                } else {
                    1.0
                }
            };
            Some(Light {
                opacity: ratio(|s| s.opacity, 0.15, 0.45, 1.0),
                depth: ratio(|s| s.depth, 0.27, 0.68, 1.55),
            })
        };
        Self {
            up: row(0),
            down: row(2),
        }
    }

    pub fn at(self, pitch: f64) -> Light {
        // Without a measured view, expose more throat on a lift and
        // lengthen the cast on a nod without darkening the artist's ink.
        let end = if pitch >= 0.0 {
            self.up.unwrap_or(Light {
                opacity: 0.74,
                depth: 0.72,
            })
        } else {
            self.down.unwrap_or(Light {
                opacity: 1.0,
                depth: 1.28,
            })
        };
        let t = pitch.abs().min(1.0);
        Light {
            opacity: 1.0 + t * (end.opacity - 1.0),
            depth: 1.0 + t * (end.depth - 1.0),
        }
    }
}

/// Sample down the neck at stationary, shoulder-registered columns. In a
/// chin-up view the centre landmark can double back onto a jaw corner. The
/// two corners still bracket the actual boundary in the painted image.
pub fn measure(
    graph: &Rgb8,
    cell: &Rect,
    middle: &Landmarks,
    seen: &Landmarks,
    offset: DVec2,
) -> Option<Light> {
    let centre = middle[2].at + offset;
    let mean_eye =
        |range: std::ops::Range<usize>| middle[range].iter().map(|p| p.at).sum::<DVec2>() / 6.0;
    let axis = mean_eye(17..23) - mean_eye(11..17);
    let span = axis.length();
    if span < 6.0 || seen[1..4].iter().filter(|p| p.score > 0.20).count() < 2 {
        return None;
    }
    let across = axis * axis.x.signum() / span;
    let down = across.perp();
    let jaw = [1, 2, 3].map(|i| {
        let p = seen[i].at - centre;
        (p.dot(across), p.dot(down))
    });
    let mut points = vec![jaw[0], jaw[2]];
    if seen[2].score >= 0.28
        && points
            .iter()
            .all(|(x, _)| (x - jaw[1].0).abs() >= 0.035 * span)
    {
        points.push(jaw[1]);
    }
    points.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (xs, ys): (Vec<_>, Vec<_>) = points.into_iter().unzip();
    if xs[0] > -0.13 * span || xs[xs.len() - 1] < 0.13 * span {
        return None;
    }
    let colour = |p: DVec2| at_rgb(graph, p.y - 0.5, p.x - 0.5, Edge::Nearest).map(|c| c / 255.0);
    let mut strengths = Vec::new();
    let mut depths = Vec::new();
    let mut densities = Vec::new();
    let probe = linspace(-0.15, 0.15, 53);
    let rows = linspace(-0.060, 0.255, 64);
    for x in linspace(-0.25 * span, 0.25 * span, 21) {
        let base = centre + x * across + interp(x, &xs, &ys) * down;
        if [base - 0.21 * span * down, base + 0.41 * span * down]
            .iter()
            .any(|p| p.x < cell.x0 || p.x >= cell.x1 || p.y < cell.y0 || p.y >= cell.y1)
        {
            continue;
        }
        let profile: Vec<_> = probe
            .iter()
            .map(|&t| luminance(colour(base + t * span * down)))
            .collect();
        let highest = (2..probe.len() - 2)
            .map(|i| {
                (
                    i,
                    profile[i - 2] - profile[i + 2] - 0.05 * probe[i].abs() / 0.15,
                )
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))?;
        if highest.1 <= 0.035 {
            continue;
        }
        let root = base + probe[highest.0] * span * down;
        let sample: Vec<_> = rows
            .iter()
            .map(|&t| colour(root + t * span * down))
            .collect();
        let band = |lo: f64, hi: f64| {
            sample
                .iter()
                .zip(&rows)
                .filter(|&(_, t)| lo < *t && *t < hi)
                .map(|(c, _)| *c)
                .collect::<Vec<_>>()
        };
        let middle = |colours: &[[f64; 3]]| {
            std::array::from_fn(|c| median(&colours.iter().map(|p| p[c]).collect::<Vec<_>>()))
        };
        let skin = middle(&band(-1.0, -0.022));
        let shade = middle(&band(0.03, 0.08));
        let lit = luminance(skin);
        if lit <= 0.19
            || skin.iter().all(|&v| v >= 0.96)
            || skin[0] < 0.98 * skin[2]
            || shade[0] < 0.82 * shade[2]
            || luminance(shade) >= 0.91 * lit
        {
            continue;
        }
        let absorption = |p: [f64; 3]| (1.0 - luminance(p) / lit).clamp(0.0, 1.0);
        let mass = band(0.018, 0.25);
        depths.push(0.232 * mass.iter().map(|&c| absorption(c)).sum::<f64>() / mass.len() as f64);
        densities.push(median(
            &band(0.035, 0.085)
                .into_iter()
                .map(absorption)
                .collect::<Vec<_>>(),
        ));
        strengths.push(1.0 - luminance(shade.map(linear)) / luminance(skin.map(linear)).max(1e-6));
    }
    if strengths.len() < 13 {
        return None;
    }
    let density = median(&densities);
    let depth = median(&depths);
    let opacity = median(&strengths);
    (density > 0.095 && depth > 0.012 && opacity > 0.0).then_some(Light {
        opacity,
        depth: depth / density,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::face_landmarks::Landmark;
    use glam::dvec2;

    #[test]
    fn shadow_reading_follows_the_painted_jaw_and_rejects_a_collar() {
        let mut marks = [Landmark {
            at: dvec2(90.0, 100.0),
            score: 1.0,
        }; 28];
        marks[1].at = dvec2(42.0, 92.0);
        marks[3].at = dvec2(138.0, 92.0);
        for eye in &mut marks[11..17] {
            eye.at = dvec2(50.0, 66.0);
        }
        for eye in &mut marks[17..23] {
            eye.at = dvec2(130.0, 66.0);
        }
        let skin = [219, 173, 132];
        let drawing = |paint: [u8; 3], depth: f64| {
            Rgb8::from_fn(180, 180, |y, x| {
                let jaw = 100.0 - (x as f64 + 0.5 - 90.0).abs() / 6.0;
                if (jaw..jaw + depth).contains(&(y as f64 + 0.5)) {
                    paint
                } else {
                    skin
                }
            })
        };
        let cell = Rect::new(0.0, 0.0, 180.0, 180.0);
        let mut seen = marks;
        seen[2] = seen[1];
        let read = |image: &Rgb8| measure(image, &cell, &marks, &seen, DVec2::ZERO);
        let level = read(&drawing([72, 46, 33], 9.0)).unwrap();
        let lifted = read(&drawing([139, 102, 78], 16.0)).unwrap();
        assert!(lifted.opacity < level.opacity && lifted.depth > 1.35 * level.depth);
        assert!(read(&drawing([37, 62, 132], 16.0)).is_none());
        assert!(read(&drawing(skin, 16.0)).is_none());
    }

    #[test]
    fn a_lifted_chin_can_broaden_and_lighten_the_cast() {
        let base = Some(Light {
            opacity: 0.80,
            depth: 0.12,
        });
        let up = Some(Light {
            opacity: 0.56,
            depth: 0.18,
        });
        let mut cells = [base; 9];
        cells[..3].fill(up);
        cells[0] = None;
        let light = Cast::fit(&cells);
        assert_eq!(light.at(0.0), Light::default());
        let half = light.at(0.5);
        assert!((half.opacity - 0.85).abs() < 1e-7 && (half.depth - 1.25).abs() < 1e-7);
        assert_eq!(light.at(-0.75), Light::default());
        cells[1] = None;
        let sparse = Cast::fit(&cells);
        assert!(sparse.up.is_none());
        let fallback = sparse.at(0.5);
        assert!(fallback.opacity < 1.0 && fallback.depth < 1.0);
        assert_eq!(Cast::default().at(0.0), Light::default());
        assert!(Cast::default().at(-0.5).depth > 1.0);
        assert_eq!(Cast::fit(&[base; 9]).at(0.5), Light::default());
    }
}

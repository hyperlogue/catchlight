use glam::{DVec2, dvec2};

use super::frame::Anchors;
use super::layers::Layer;
use crate::ops::filter::{Edge, gaussian_1d};
use crate::ops::math::{interp, linspace};

/// Lower envelope of the face in the head's aligned frame, with the shadow
/// evaluated at the neck's columns. A rotated V-shaped chin slides across the
/// receiver and changes the local cast height on either side.
pub(super) struct Jaw {
    xs: Vec<f64>,
    ys: Vec<f64>,
    chin: usize,
}

impl Jaw {
    pub(super) fn measure(face: &Layer, a: &Anchors) -> Option<Self> {
        let xs = linspace(a.face.x0, a.face.x1, 97);
        let mut low = vec![f64::NEG_INFINITY; xs.len()];
        let step = xs[1] - xs[0];
        if step <= 0.0 {
            return None;
        }
        for p in a.roll.solid_points(face) {
            if p.y < a.eye_y {
                continue;
            }
            let column = ((p.x - xs[0]) / step)
                .round()
                .clamp(0.0, (xs.len() - 1) as f64) as usize;
            low[column] = low[column].max(p.y);
        }
        let (cols, rows): (Vec<_>, Vec<_>) = xs
            .iter()
            .copied()
            .zip(low)
            .filter(|(_, y)| y.is_finite())
            .unzip();
        if cols.len() < 5 {
            return None;
        }
        let ys: Vec<_> = xs.iter().map(|&x| interp(x, &cols, &rows)).collect();
        let ys = gaussian_1d(&ys, 1.1, Edge::Nearest);
        let chin = ys.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1))?.0;
        Some(Self { xs, ys, chin })
    }

    pub(super) fn height(&self, x: f64) -> f64 {
        interp(x, &self.xs, &self.ys)
    }

    pub(super) fn project(
        &self,
        points: &[DVec2],
        follow: impl Fn(DVec2) -> DVec2,
        stretch: f64,
    ) -> Vec<DVec2> {
        let turned: Vec<_> = self
            .xs
            .iter()
            .zip(&self.ys)
            .map(|(&x, &y)| follow(dvec2(x, y)))
            .collect();
        // Keep the point of the painted V under the moving chin. Sliding
        // only partway leaves a second corner in the cast on sharp jaws.
        let drift = turned[self.chin].x - self.xs[self.chin];
        // At a deep turn the far jaw can overlap in projection. Only its
        // lowest point at the receiving column casts the visible edge.
        let bottom = |x: f64| {
            let mut lowest = f64::NEG_INFINITY;
            for pair in turned.windows(2) {
                let [p, q] = [pair[0], pair[1]];
                if x >= p.x.min(q.x) && x <= p.x.max(q.x) && (q.x - p.x).abs() > 1e-8 {
                    lowest = lowest.max(p.y + (q.y - p.y) * (x - p.x) / (q.x - p.x));
                }
            }
            if lowest.is_finite() {
                lowest
            } else {
                turned
                    .iter()
                    .min_by(|a, b| (a.x - x).abs().total_cmp(&(b.x - x).abs()))
                    .map_or(turned[self.chin].y, |p| p.y)
            }
        };
        points
            .iter()
            .map(|p| {
                let x = p.x + drift;
                dvec2(x, bottom(x) + (p.y - self.height(p.x)) * stretch)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shadow_depth_is_measured_at_the_receiving_column() {
        let jaw = Jaw {
            xs: vec![0.0, 10.0, 20.0],
            ys: vec![10.0, 20.0, 10.0],
            chin: 1,
        };
        let at = [dvec2(6.0, 19.0), dvec2(14.0, 20.0)];
        assert_eq!(jaw.project(&at, |p| p, 1.0), at);
        let delta = dvec2(4.0, -3.0);
        let result = jaw.project(&at, |p| p + delta, 0.75);
        for (i, p) in result.iter().enumerate() {
            let x = at[i].x + delta.x;
            let home = 20.0 - (at[i].x - 10.0).abs();
            let turned = 17.0 - (x - 14.0).abs();
            let expected = dvec2(x, turned + 0.75 * (at[i].y - home));
            assert!(expected.distance(*p) < 1e-9);
        }
    }
}

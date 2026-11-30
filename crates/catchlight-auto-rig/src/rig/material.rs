use std::collections::BTreeMap;

use glam::DVec2;

use crate::ops::mesh::Triangle;

#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    corners: Vec<Option<(Triangle, [f64; 3])>>,
}

impl Track {
    #[must_use]
    pub fn valid(&self) -> usize {
        self.corners.iter().flatten().count()
    }

    #[must_use]
    pub fn evaluate(&self, vertices: &[DVec2]) -> Vec<Option<DVec2>> {
        let at = |(corners, weights): &(Triangle, [f64; 3])| {
            let corners = corners.iter().zip(weights);
            corners.map(|(&i, &weight)| vertices[i] * weight).sum()
        };
        self.corners
            .iter()
            .map(|found| found.as_ref().map(at))
            .collect()
    }
}

#[must_use]
pub fn bind(vertices: &[DVec2], triangles: &[Triangle], points: &[DVec2]) -> Track {
    let weigh = |triangle: &Triangle, p: DVec2| {
        let [a, b, c] = triangle.map(|i| vertices[i]);
        let (e, f, d) = (b - a, c - a, p - a);
        let det = e.perp_dot(f);
        let scale = (e.length() * f.length()).max(f64::MIN_POSITIVE);
        let (b, c) = (d.perp_dot(f) / det, e.perp_dot(d) / det);
        let weights = [1.0 - b - c, b, c];
        let inside = weights.iter().all(|w| (-1e-9..=1.0 + 1e-9).contains(w));
        (det.abs() > 1e-12 * scale && inside).then_some((*triangle, weights))
    };
    let support = |(triangle, weights): &(Triangle, [f64; 3])| -> BTreeMap<usize, f64> {
        let corners = triangle.iter().copied().zip(*weights);
        corners.filter(|(_, weight)| weight.abs() > 1e-8).collect()
    };
    let locate = |&p: &DVec2| {
        let mut hits = triangles.iter().filter_map(|triangle| weigh(triangle, p));
        let (triangle, weights) = hits.next()?;
        let first = support(&(triangle, weights));
        let same = |other: &BTreeMap<usize, f64>| {
            first.keys().eq(other.keys())
                && first
                    .values()
                    .zip(other.values())
                    .all(|(a, b)| (a - b).abs() <= 1e-7)
        };
        if !hits.all(|hit| same(&support(&hit))) {
            return None;
        }
        let weights = weights.map(|w| w.clamp(0.0, 1.0));
        let total: f64 = weights.iter().sum();
        Some((triangle, weights.map(|w| w / total)))
    };
    Track {
        corners: points.iter().map(locate).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::dvec2;

    const SQUARE: [DVec2; 5] = [
        DVec2::ZERO,
        dvec2(4.0, 0.0),
        dvec2(4.0, 4.0),
        dvec2(0.0, 4.0),
        dvec2(1.0, 0.5),
    ];

    #[test]
    fn a_point_follows_its_triangle() {
        let points = [dvec2(3.0, 1.0), dvec2(2.0, 2.0), dvec2(5.0, 1.0)];
        let track = bind(&SQUARE, &[[0, 1, 2], [0, 2, 3]], &points);
        assert_eq!(track.valid(), 2);
        let moved = SQUARE.map(|p| p * dvec2(2.0, 1.0) + 1.0);
        assert_eq!(
            track.evaluate(&moved),
            [Some(dvec2(7.0, 2.0)), Some(dvec2(5.0, 3.0)), None]
        );
    }

    #[test]
    fn a_point_under_two_triangles_follows_neither() {
        let tris = [[0, 1, 2], [4, 1, 2], [0, 0, 1]];
        let points = [dvec2(3.0, 1.0), dvec2(0.5, 0.1), SQUARE[1]];
        let track = bind(&SQUARE, &tris, &points);
        let found = track.evaluate(&SQUARE);
        assert_eq!(found, [None, Some(points[1]), Some(points[2])]);
    }
}

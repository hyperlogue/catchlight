use glam::{DVec2, dvec2};

use super::layers::Layer;
use crate::grid::Grid;
use crate::ops::cv;

pub const LIFT_LIMIT: f64 = 0.018;
const SHORT_LINKS: usize = 2;
const SHORT_LIMITS: [f64; SHORT_LINKS] = [8.1, 19.8];
const FREE_LIMITS: [f64; 2] = [60.0, 45.0];

#[must_use]
pub fn length_unit(face_height: f64, figure_height: f64) -> f64 {
    let body = (figure_height / 6.0).clamp(0.75 * face_height, 1.5 * face_height);
    0.75 * face_height + 0.25 * body
}

#[must_use]
pub fn link_count(length: f64, unit: f64, front: bool) -> usize {
    let ratio = length / unit;
    if ratio < 0.90 {
        2
    } else if !front && ratio >= 1.55 {
        4
    } else {
        3
    }
}

#[must_use]
pub fn limits(links: usize, front: bool, cap: f64) -> Vec<f64> {
    let root = if front { 2.5 } else { 1.0 };
    (0..links)
        .map(|link| {
            let limit = match link {
                _ if links <= SHORT_LINKS => SHORT_LIMITS[link],
                0 => root,
                1 => FREE_LIMITS[0],
                _ => FREE_LIMITS[1],
            };
            limit.min(cap)
        })
        .collect()
}

#[must_use]
pub fn along(p: DVec2, path: &[DVec2]) -> f64 {
    let mut start = 0.0;
    let mut best = (f64::INFINITY, 0.0);
    for pair in path.windows(2) {
        let segment = pair[1] - pair[0];
        let length = segment.length();
        let u = (p - pair[0]).dot(segment) / (length * length).max(1e-9);
        let u = u.clamp(0.0, 1.0);
        let gap = p.distance(pair[0] + u * segment);
        if gap < best.0 {
            best = (gap, start + u * length);
        }
        start += length;
    }
    best.1
}

#[must_use]
pub fn outline_alpha(layer: &Layer) -> (Grid<f32>, DVec2) {
    let [x, y, w, h] = layer.place;
    let origin = dvec2(x.floor(), y.floor());
    let end = dvec2((x + w).ceil(), (y + h).ceil());
    let size = end - origin;
    let texels = layer.texels_per_unit();
    let shift = layer.to_texel(origin + 0.5) - 0.5;
    let row =
        |scale: [f64; 2], shift: f64| [scale[0], scale[1], shift].map(|v| f64::from(v as f32));
    let matrix = [row([texels.x, 0.0], shift.x), row([0.0, texels.y], shift.y)];
    let size = (size.y as usize, size.x as usize);
    let alpha = cv::warp_affine_inverse(&layer.alpha, &matrix, size);
    (alpha, origin)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Rgba8;

    #[test]
    fn longer_locks_have_more_links() {
        let unit = length_unit(100.0, 1200.0);
        assert_eq!(unit, 112.5);
        assert_eq!(length_unit(100.0, 300.0), 93.75);
        let links = |ratio: f64| [true, false].map(|front| link_count(ratio * unit, unit, front));
        assert_eq!(
            (links(0.5), links(1.0), links(1.6)),
            ([2; 2], [3; 2], [3, 4])
        );
        assert_eq!(limits(2, true, 20.0), [8.1, 19.8]);
        assert_eq!(limits(3, true, 20.0), [2.5, 20.0, 20.0]);
        assert_eq!(limits(4, false, 50.0), [1.0, 50.0, 45.0, 45.0]);
    }

    #[test]
    fn a_point_is_placed_along_its_nearest_link() {
        let path = [DVec2::ZERO, dvec2(0.0, 10.0), dvec2(10.0, 10.0)];
        assert_eq!(along(dvec2(-3.0, 4.0), &path), 4.0);
        assert_eq!(along(dvec2(6.0, 12.0), &path), 16.0);
        assert_eq!(along(dvec2(0.0, -5.0), &path), 0.0);
        assert_eq!(along(dvec2(30.0, 10.0), &path), 20.0);
    }

    #[test]
    fn alpha_is_laid_on_whole_canvas_pixels() {
        let image = Rgba8::new(8, 6, [0, 0, 0, 255]);
        let layer = Layer::new("front hair", [10.5, 20.0, 3.0, 4.0], image);
        let (alpha, origin) = outline_alpha(&layer);
        assert_eq!((alpha.shape(), origin), ((4, 4), dvec2(10.0, 20.0)));
        assert_eq!(alpha.row(1), [0.5, 1.0, 1.0, 0.5]);
    }
}

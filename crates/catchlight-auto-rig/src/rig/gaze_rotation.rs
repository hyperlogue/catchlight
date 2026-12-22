use std::sync::Arc;

use glam::{DMat2, DVec2, dvec2};

use super::frame::Roll;
use super::layers::{Layer, Rect};
use super::tree::{Axis, Deform, Param, Part};
use crate::ops::filter::{Edge, gaussian_1d};
use crate::ops::math::{interp, linspace, smoothstep};
use crate::ops::mesh::Triangle;

const ANGLES: DVec2 = dvec2(20.83, 21.13);
pub const KEYS: [f64; 5] = [-1.0, -0.5, 0.0, 0.5, 1.0];
const SIGNS: [DVec2; 4] = [
    dvec2(-1.0, -1.0),
    dvec2(-1.0, 1.0),
    dvec2(1.0, -1.0),
    dvec2(1.0, 1.0),
];
const LOWER_FOLLOW: f64 = 3.0 / 21.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Aperture {
    xs: Vec<f64>,
    top: Vec<f64>,
    bottom: Vec<f64>,
    height: f64,
}

impl Aperture {
    fn measure(layer: &Layer, basis: DMat2) -> Option<Self> {
        let mut points = layer.solid_points(129.0 / 255.0);
        if points.is_empty() {
            return None;
        }
        for p in &mut points {
            *p = basis * *p;
        }
        let bounds = Rect::of(&points);
        let edges = linspace(bounds.x0, bounds.x1, 56);
        let mut spans = [None::<(f64, f64)>; 55];
        for p in points {
            let bin = edges.partition_point(|&edge| edge <= p.x);
            let span = spans[bin.clamp(1, 55) - 1].get_or_insert((p.y, p.y));
            *span = (span.0.min(p.y), span.1.max(p.y));
        }
        let used = || {
            spans
                .iter()
                .enumerate()
                .filter_map(|(i, s)| Some((i, (*s)?)))
        };
        if used().count() < 8 {
            return None;
        }
        let smooth = |values: Vec<f64>| gaussian_1d(&values, 0.9, Edge::Reflect);
        let top = smooth(used().map(|(_, span)| span.1).collect());
        let bottom = smooth(used().map(|(_, span)| span.0).collect());
        let gaps = top.iter().zip(&bottom).map(|(top, bottom)| top - bottom);
        let height = gaps.fold(0.0, f64::max);
        (height > 0.0).then(|| Self {
            xs: used()
                .map(|(i, _)| (edges[i] + edges[i + 1]) / 2.0)
                .collect(),
            top,
            bottom,
            height,
        })
    }

    fn lid_weights(&self, p: DVec2) -> DVec2 {
        let (first, last) = (self.xs[0], self.xs[self.xs.len() - 1]);
        let width = last - first;
        let hi = interp(p.x, &self.xs, &self.top);
        let lo = interp(p.x, &self.xs, &self.bottom);
        let upper = smoothstep((p.y - lo) / (hi - lo).max(0.12 * self.height));
        let offset = (p.x - f64::midpoint(first, last)).abs();
        let middle = 1.0 - smoothstep((offset / (0.5 * width) - 0.26) / 0.78);
        let outside = (p.y - hi).max(lo - p.y).max(0.0);
        let falloff = (1.0 - smoothstep((outside / self.height - 0.20) / 0.85))
            * (1.0 - smoothstep((offset / width - 0.50) / 0.31));
        let mix = |lower: f64, top: f64| lower * (1.0 - upper) + top * upper;
        falloff
            * dvec2(
                mix(0.10 + 0.02 * middle, 0.10 + 0.205 * middle),
                mix(
                    0.055 + (LOWER_FOLLOW - 0.055) * middle,
                    0.15 + 0.37 * middle,
                ),
            )
    }
}

fn project(plane: DVec2, angles: DVec2, distance: f64, travel: DVec2) -> DVec2 {
    let angle = angles.length();
    if angle == 0.0 {
        return DVec2::ZERO;
    }
    let direction = angles / angle;
    let along = plane.dot(direction);
    let depth = -along * angle.sin();
    let rotated = plane + along * direction * (angle.cos() - 1.0);
    (rotated + travel) / (1.0 - depth / distance) - plane
}

fn areas<'a>(points: &'a [DVec2], tris: &'a [Triangle]) -> impl Iterator<Item = f64> + 'a {
    tris.iter().map(|t| {
        let [a, b, c] = t.map(|i| points[i]);
        (b - a).perp_dot(c - a)
    })
}

/// How far the iris travels at full gaze toward -x/-y (`low`) and +x/+y
/// (`high`), in rig units along the eye's rolled axes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Travel {
    pub low: DVec2,
    pub high: DVec2,
}

impl Travel {
    #[must_use]
    pub const fn even(travel: DVec2) -> Self {
        Self {
            low: travel,
            high: travel,
        }
    }

    /// The offset at `pose`, each axis scaled by the travel on its side.
    #[must_use]
    pub fn at(&self, pose: DVec2) -> DVec2 {
        let pick = |v: f64, low: f64, high: f64| v * if v < 0.0 { low } else { high };
        dvec2(
            pick(pose.x, self.low.x, self.high.x),
            pick(pose.y, self.low.y, self.high.y),
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Gaze {
    basis: DMat2,
    centre: DVec2,
    distance: f64,
    travel: Travel,
    gains: [f64; 4],
    aperture: Aperture,
}

impl Gaze {
    #[must_use]
    pub fn fit(
        aperture: &Layer,
        irises: &[Part<'_>],
        roll: &Roll,
        travel: Travel,
    ) -> Option<Arc<Self>> {
        let iris = irises.iter().find(|p| p.layer.tag.starts_with("irides-"))?;
        if travel.low.min(travel.high).min_element() < 0.0
            || travel.low.y.min(travel.high.y) == 0.0
            || travel.low.x.max(travel.high.x) == 0.0
        {
            return None;
        }
        let (s, c) = roll.angle.sin_cos();
        let basis = DMat2::from_cols(dvec2(c, s), dvec2(s, -c));
        let aperture = Aperture::measure(aperture, basis)?;
        let bounds = Rect::of(&iris.mesh.verts);
        let centre = dvec2(bounds.cx(), bounds.cy());
        let verts = iris.mesh.verts.iter();
        let plane: Vec<DVec2> = verts.map(|&p| basis * (p - centre)).collect();
        let extent = Rect::of(&plane);
        let distance = 2.8 * extent.w().max(extent.h());
        if distance <= 0.0 {
            return None;
        }
        let mut gains = [0.0; 4];
        for (gain, sign) in gains.iter_mut().zip(SIGNS) {
            let angles = ANGLES.map(f64::to_radians) * sign;
            let direction = angles.normalize();
            let width = |gain: f64| {
                let shown = plane.iter().map(|&p| {
                    (p + project(p, gain * angles, distance, travel.at(sign))).dot(direction)
                });
                spread(shown)
            };
            let target = 0.94 * spread(plane.iter().map(|p| p.dot(direction)));
            let (mut lo, mut hi) = (0.0, 1.0);
            if width(hi) >= target {
                return None;
            }
            for _ in 0..22 {
                let mid = f64::midpoint(lo, hi);
                if width(mid) > target {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            *gain = f64::midpoint(lo, hi);
        }
        let gaze = Self {
            basis,
            centre,
            distance,
            travel,
            gains,
            aperture,
        };
        let steady = irises.iter().all(|part| gaze.keeps_shape(part));
        steady.then(|| Arc::new(gaze))
    }

    fn keeps_shape(&self, part: &Part<'_>) -> bool {
        let (points, tris) = (&part.mesh.verts, &part.mesh.tris);
        let rest: Vec<f64> = areas(points, tris).collect();
        let poses = KEYS.iter().flat_map(|&x| KEYS.map(|y| dvec2(x, y)));
        rest.iter().any(|area| area.abs() > 1e-6)
            && poses.into_iter().all(|pose| {
                let moved: Vec<DVec2> = points
                    .iter()
                    .map(|&p| self.look(p, pose, share(part)))
                    .collect();
                let pairs = areas(&moved, tris).zip(&rest);
                let mut pairs = pairs.filter(|(_, rest)| rest.abs() > 1e-6);
                pairs.all(|(moved, rest)| moved / rest > 0.45)
            })
    }

    fn look(&self, p: DVec2, pose: DVec2, share: f64) -> DVec2 {
        let weights = SIGNS.map(|sign| (1.0 + pose.x * sign.x) * (1.0 + pose.y * sign.y));
        let gains = self.gains.iter().zip(weights);
        let gain: f64 = gains.map(|(gain, weight)| gain * weight / 4.0).sum();
        let offset = project(
            self.basis * (p - self.centre),
            ANGLES.map(f64::to_radians) * pose * gain,
            self.distance,
            self.travel.at(pose) * share,
        );
        p + self.basis * offset
    }

    pub fn bind_iris<'a>(self: &Arc<Self>, part: &mut Part<'a>, drivers: &[Param; 2]) {
        let (gaze, share) = (Arc::clone(self), share(part));
        let axes = drivers.each_ref().map(|driver| Axis::new(driver, KEYS));
        part.deforms.push(Deform::each(axes, move |p, v| {
            gaze.look(p, dvec2(v[0], v[1]), share)
        }));
    }

    pub fn bind_lid<'a>(
        self: &Arc<Self>,
        part: &mut Part<'a>,
        drivers: &[Param; 2],
        opening: &Param,
    ) {
        let weight = |&p: &DVec2| self.aperture.lid_weights(self.basis * p).max_element();
        if part.mesh.verts.iter().map(weight).fold(0.0, f64::max) < 0.001 {
            return;
        }
        for (axis, driver) in drivers.iter().enumerate() {
            let gaze = Arc::clone(self);
            let (low, high) = (self.travel.low[axis], self.travel.high[axis]);
            let along = self.basis.col(axis);
            let axes = [
                Axis::new(driver, [-1.0, 0.0, 1.0]),
                Axis::new(opening, [0.0, 0.3, 1.0]),
            ];
            part.deforms.push(Deform::each(axes, move |p, v| {
                let weight = gaze.aperture.lid_weights(gaze.basis * p)[axis];
                let follow = interp(v[1], &[0.0, 0.3, 1.0], &[0.0, 0.18, 1.0]);
                let reach = if v[0] < 0.0 { low } else { high };
                p + weight * v[0] * follow * reach * along
            }));
        }
    }
}

#[must_use]
pub fn share(part: &Part<'_>) -> f64 {
    if part.layer.tag.starts_with("eye-gloss-") {
        0.75
    } else {
        1.0
    }
}

fn spread(values: impl Iterator<Item = f64>) -> f64 {
    let (lo, hi) = values.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
        (lo.min(v), hi.max(v))
    });
    hi - lo
}

#[cfg(test)]
mod tests {
    use super::super::frame::{measure, tests::portrait};
    use super::super::parts::{Detail, mesh};
    use super::*;
    use crate::grid::Rgba8;

    fn look(values: [f64; 2]) -> Vec<DVec2> {
        let stack = portrait();
        let anchors = measure(&stack).unwrap();
        let aperture = stack.get("eyewhite-r").unwrap();
        let iris = stack.get("irides-r").unwrap();
        let mut part = Part::new(iris, mesh(iris, Detail::Feature, None));
        let travel = Travel::even(dvec2(3.6, 1.2));
        let parts = std::slice::from_ref(&part);
        let gaze = Gaze::fit(aperture, parts, &anchors.roll, travel).unwrap();
        let drivers = ["x", "y"].map(|id| Param::new(id, -1.0, 1.0, 0.0));
        gaze.bind_iris(&mut part, &drivers);
        let moved = (part.deforms[0].field)(&part.mesh.verts, &values);
        moved
            .iter()
            .zip(&part.mesh.verts)
            .map(|(a, b)| a - b)
            .collect()
    }

    #[test]
    fn a_centred_gaze_is_still_and_a_turned_one_follows_the_driver() {
        assert!(look([0.0, 0.0]).iter().all(|shift| shift.length() < 1e-6));
        let mean = |values| look(values).iter().sum::<DVec2>();
        assert!(mean([1.0, 0.0]).x > 0.0 && mean([-1.0, 0.0]).x < 0.0);
        assert!(mean([0.0, 1.0]).y < 0.0 && mean([0.0, -1.0]).y > 0.0);
    }

    #[test]
    fn each_side_of_a_gaze_travels_its_own_distance() {
        let travel = Travel {
            low: dvec2(2.0, 1.0),
            high: dvec2(6.0, 3.0),
        };
        assert_eq!(travel.at(dvec2(-1.0, 0.5)), dvec2(-2.0, 1.5));
        assert_eq!(travel.at(dvec2(0.5, -1.0)), dvec2(3.0, -1.0));
        assert_eq!(travel.at(DVec2::ZERO), DVec2::ZERO);
    }

    #[test]
    fn a_blank_opening_has_no_gaze() {
        let anchors = measure(&portrait()).unwrap();
        let blank = Layer::new(
            "eye-aperture-r",
            [0.0, 0.0, 4.0, 4.0],
            Rgba8::new(4, 4, [0; 4]),
        );
        assert!(Gaze::fit(&blank, &[], &anchors.roll, Travel::even(DVec2::ONE)).is_none());
    }
}

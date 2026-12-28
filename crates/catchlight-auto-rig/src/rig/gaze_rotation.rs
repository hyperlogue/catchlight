//! Where an iris goes in its eye. A gaze says where the character looks, against
//! where the drawing does. So an eye turns in the head by the gaze, less what
//! the head itself turns.

use std::sync::Arc;

use catchlight_extension_humanoid::HeadGaze;
use glam::{DMat2, DVec2, dvec2};

use super::frame::Roll;
use super::layers::{Layer, Rect};
use super::tree::{Axis, Deform, Param, Part};
use crate::ops::filter::{Edge, gaussian_1d};
use crate::ops::math::{interp, linspace, smoothstep};

/// How far aside, up or down a full gaze looks, in degrees.
pub const FULL: f64 = HeadGaze::FULL as f64;
pub const KEYS: [f64; 9] = [-1.0, -0.75, -0.5, -0.25, 0.0, 0.25, 0.5, 0.75, 1.0];
/// How far one turns the flat iris, in degrees. More would leave the painted
/// highlights too narrow.
const TURN: f64 = 14.0;
/// How far the viewer is from the iris, in widths of that.
const DISTANCE: f64 = 2.8;
const LOWER_FOLLOW: f64 = 3.0 / 21.0;

/// The way of an iris between the corners of its eye, in rig units to the
/// viewer's right.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Course {
    /// Where it lies, from the middle between the corners.
    pub at: f64,
    /// How far from there it touches one.
    pub reach: f64,
    /// How far each degree takes it that the eye turns.
    pub pace: f64,
}

impl Course {
    /// How far it goes as the eye turns by `degrees` to the viewer's right. It
    /// slows down before a corner and stops there.
    #[must_use]
    pub fn by(&self, degrees: f64) -> f64 {
        const SLOW: f64 = 0.75;
        let side = if degrees < 0.0 { -1.0 } else { 1.0 };
        let (at, to) = (side * self.at, side * (self.at + self.pace * degrees));
        let (slow, most) = ((SLOW * self.reach).max(at), self.reach.max(at));
        let to = if to <= slow {
            to
        } else {
            let room = (most - slow).max(1e-9);
            slow + room * (1.0 - (-(to - slow) / room).exp())
        };
        side * (to - at)
    }
}

/// An iris as the flat disc that turns with the eye.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Disc {
    basis: DMat2,
    centre: DVec2,
    distance: f64,
}

impl Disc {
    #[must_use]
    pub fn of(iris: &Part<'_>, roll: &Roll) -> Self {
        let basis = basis(roll);
        let bounds = Rect::of(&iris.mesh.verts);
        let centre = dvec2(bounds.cx(), bounds.cy());
        let level = iris.mesh.verts.iter().map(|&p| basis * (p - centre));
        let extent = Rect::of(&level.collect::<Vec<_>>());
        Self {
            basis,
            centre,
            distance: DISTANCE * extent.w().max(extent.h()).max(1e-6),
        }
    }

    /// How far a place of it moves as it narrows in a `gaze` aside and up.
    #[must_use]
    pub fn narrows(&self, p: DVec2, gaze: DVec2) -> DVec2 {
        let most = gaze.length();
        if most == 0.0 {
            return DVec2::ZERO;
        }
        let (sin, cos) = (most * TURN.to_radians()).sin_cos();
        let (flat, way) = (self.basis * (p - self.centre), gaze / most);
        let along = flat.dot(way);
        let turned = flat + along * (cos - 1.0) * way;
        self.basis * (turned / (1.0 + along * sin / self.distance) - flat)
    }
}

/// The ways to the viewer's right and up across a head tilted by `roll`.
#[must_use]
pub fn ways(roll: &Roll) -> [DVec2; 2] {
    let (sin, cos) = roll.angle.sin_cos();
    [dvec2(cos, sin), dvec2(sin, -cos)]
}

/// Takes steps on the canvas to those along [`ways`], and back.
fn basis(roll: &Roll) -> DMat2 {
    let [right, up] = ways(roll);
    DMat2::from_cols(right, up)
}

/// The opening of an eye, whose lids follow the iris.
#[derive(Debug, Clone, PartialEq)]
pub struct Aperture {
    basis: DMat2,
    xs: Vec<f64>,
    top: Vec<f64>,
    bottom: Vec<f64>,
    height: f64,
}

impl Aperture {
    /// Missing where it shows too little.
    #[must_use]
    pub fn measure(layer: &Layer, roll: &Roll) -> Option<Arc<Self>> {
        let basis = basis(roll);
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
        if height <= 0.0 {
            return None;
        }
        let middle = |(i, _): (usize, _)| f64::midpoint(edges[i], edges[i + 1]);
        Some(Arc::new(Self {
            basis,
            xs: used().map(middle).collect(),
            top,
            bottom,
            height,
        }))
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

    /// Lets `part` follow the iris, which a full gaze takes by `reach` to the
    /// viewer's left, right, down and up.
    pub fn bind<'a>(
        self: &Arc<Self>,
        part: &mut Part<'a>,
        gaze: &[Param; 2],
        opening: &Param,
        reach: [[f64; 2]; 2],
    ) {
        let weight = |&p: &DVec2| self.lid_weights(self.basis * p).max_element();
        if part.mesh.verts.iter().map(weight).fold(0.0, f64::max) < 0.001 {
            return;
        }
        for (axis, (driver, reach)) in gaze.iter().zip(reach).enumerate() {
            let aperture = Arc::clone(self);
            let along = self.basis.col(axis);
            let axes = [
                Axis::new(driver, [-1.0, 0.0, 1.0]),
                Axis::new(opening, [0.0, 0.3, 1.0]),
            ];
            part.deforms.push(Deform::each(axes, move |p, v| {
                let weight = aperture.lid_weights(aperture.basis * p)[axis];
                let follow = interp(v[1], &[0.0, 0.3, 1.0], &[0.0, 0.18, 1.0]);
                p + weight * v[0] * follow * reach[usize::from(v[0] > 0.0)] * along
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

#[cfg(test)]
mod tests {
    use super::super::frame::{measure, tests::portrait};
    use super::super::parts::{Detail, mesh};
    use super::*;
    use crate::grid::Rgba8;

    #[test]
    fn every_degree_takes_an_iris_as_far_until_it_comes_to_a_corner() {
        let course = Course {
            at: 3.0,
            reach: 9.0,
            pace: 0.3,
        };
        assert_eq!(course.by(0.0), 0.0);
        for degrees in [-30.0, -12.0, 5.0, 12.0] {
            assert!((course.by(degrees) - 0.3 * degrees).abs() < 1e-9);
        }
        let ends = [-90.0, 90.0].map(|degrees| course.at + course.by(degrees));
        assert!((ends[0] + 9.0).abs() < 0.01 && (ends[1] - 9.0).abs() < 0.01);
        // One drawn past a corner stays there, and comes back as others do.
        let past = Course { at: -9.5, ..course };
        assert!(past.by(-20.0).abs() < 1e-6);
        assert!((past.by(20.0) - 6.0).abs() < 1e-9);
    }

    #[test]
    fn an_iris_narrows_the_way_it_looks_and_keeps_its_height() {
        let stack = portrait();
        let roll = measure(&stack).unwrap().roll;
        let iris = stack.get("irides-r").unwrap();
        let part = Part::new(iris, mesh(iris, Detail::Feature));
        let disc = Disc::of(&part, &roll);
        let sizes = |gaze: DVec2| {
            let verts = part.mesh.verts.iter();
            let moved = Rect::of(
                &verts
                    .map(|&p| p + disc.narrows(p, gaze))
                    .collect::<Vec<_>>(),
            );
            dvec2(moved.w(), moved.h())
        };
        let still = sizes(DVec2::ZERO);
        assert_eq!(still, {
            let bounds = Rect::of(&part.mesh.verts);
            dvec2(bounds.w(), bounds.h())
        });
        for side in [-1.0, 1.0] {
            let [aside, up] = [dvec2(side, 0.0), dvec2(0.0, side)].map(|g| sizes(g) / still);
            assert!(aside.x < 0.98 && (0.98..1.05).contains(&aside.y), "{aside}");
            assert!(up.y < 0.98 && (0.98..1.05).contains(&up.x), "{up}");
        }
    }

    #[test]
    fn a_blank_opening_moves_no_lids() {
        let roll = measure(&portrait()).unwrap().roll;
        let place = [0.0, 0.0, 4.0, 4.0];
        let blank = Layer::new("eye-aperture-r", place, Rgba8::new(4, 4, [0; 4]));
        assert!(Aperture::measure(&blank, &roll).is_none());
    }
}

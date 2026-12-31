use glam::{DVec2, dvec2};

use super::layers::{Layer, SOLID, opacity, span};
use super::sleeve::Sleeve;
use crate::grid::Grid;
use crate::ops::math::smoothstep;
use crate::ops::sample;

/// How far down the upper arm, from the shoulder to the elbow, the sleeve
/// stays sewn to the body.
const ARMPIT: f64 = 0.3;
/// How far from the seam, in upper-arm lengths, the sleeve swings freely.
const REACH: f64 = 0.3;
/// Spacing of the stitches along the seam, in upper-arm lengths.
const STITCH: f64 = 0.05;
/// The band beside the seam that stays on the body, in upper-arm lengths.
/// A lattice cell wide, so a cell holding sewn paint does not start to turn.
const HOLD: f64 = 0.1;
/// How close the body has to come for the sleeve to be sewn to it there,
/// as a share of the body's width. Pieces cut apart only touch.
const TOUCH: f64 = 0.02;

/// Where a sleeve is sewn to the body: over the shoulder and down to the
/// armpit. The sleeve follows the body there and frees itself with distance.
#[derive(Debug, Clone, PartialEq)]
pub struct Seam {
    corner: DVec2,
    /// Canvas units to the sewn paint, one cell per unit.
    distance: Grid<f64>,
    hold: f64,
    reach: f64,
    pub sleeve: Sleeve,
    /// Points the sleeve and the body both paint, where the two are welded.
    pub stitches: Vec<DVec2>,
}

impl Seam {
    #[must_use]
    pub fn measure(sleeve: &Layer, body: &Layer, shoulder: DVec2, elbow: DVec2) -> Option<Self> {
        let bone = elbow - shoulder;
        let bounds = sleeve.bbox(SOLID)?;
        if bone.length() < 1.0 {
            return None;
        }
        let (hold, reach) = (HOLD * bone.length(), REACH * bone.length());
        let pad = (hold + reach).ceil();
        let corner = dvec2(bounds.x0.floor(), bounds.y0.floor()) - pad;
        let size = dvec2(bounds.x1.ceil(), bounds.y1.ceil()) + pad - corner;
        let (h, w) = (size.y as usize, size.x as usize);
        let at = |y: usize, x: usize| corner + dvec2(x as f64, y as f64) + 0.5;
        let place = span(corner, DVec2::ONE, (h, w));
        let solid = |layer| opacity([layer], place, (h, w)).map(|&a| f64::from(a) >= SOLID);
        let apart = solid(body).not();
        if apart.count() == h * w {
            return None;
        }
        let gap = sample::distance(&apart);
        let touch = (TOUCH * body.place[2]).max(1.5);
        let sleeve = solid(sleeve);
        let along = |y, x| (at(y, x) - shoulder).dot(bone) / bone.length_squared();
        let touching =
            sleeve.like(|(y, x)| sleeve[(y, x)] && along(y, x) <= ARMPIT && gap[(y, x)] <= touch);
        let sewn = sleeve.like(|(y, x)| touching[(y, x)] || sleeve[(y, x)] && along(y, x) <= 0.0);
        if !sewn.any() {
            return None;
        }
        let held = if touching.any() { &touching } else { &sewn };
        let cloth = Sleeve::new(shoulder, bone, corner, &sleeve, held);
        let mut stitches: Vec<DVec2> = Vec::new();
        for (y, x) in sewn.points() {
            let p = at(y, x);
            let spaced = |held: &DVec2| held.distance(p) >= STITCH * bone.length();
            if !apart[(y, x)] && stitches.iter().all(spaced) {
                stitches.push(p);
            }
        }
        Some(Self {
            corner,
            distance: sample::distance(&sewn.not()),
            hold,
            reach,
            sleeve: cloth,
            stitches,
        })
    }

    fn distance(&self, p: DVec2) -> f64 {
        let (h, w) = self.distance.shape();
        let cell = p - self.corner - 0.5;
        let held = cell.clamp(DVec2::ZERO, dvec2(w as f64 - 1.0, h as f64 - 1.0));
        let x = (held.x as usize).min(w - 2);
        let y = (held.y as usize).min(h - 2);
        let f = held - dvec2(x as f64, y as f64);
        let d = &self.distance;
        let top = d[(y, x)] * (1.0 - f.x) + d[(y, x + 1)] * f.x;
        let bottom = d[(y + 1, x)] * (1.0 - f.x) + d[(y + 1, x + 1)] * f.x;
        top * (1.0 - f.y) + bottom * f.y + cell.distance(held)
    }

    /// 0 where the sleeve moves with the body, 1 where it swings with the arm.
    #[must_use]
    pub fn free(&self, p: DVec2) -> f64 {
        smoothstep((self.distance(p) - self.hold) / self.reach)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Rgba8;

    fn seam() -> Seam {
        let paint = |h, w| Rgba8::new(h, w, [9, 9, 9, 255]);
        let body = Layer::new("torso", [100.0, 0.0, 100.0, 300.0], paint(300, 100));
        let sleeve = Layer::new("upper-arm-l", [190.0, 20.0, 50.0, 200.0], paint(200, 50));
        Seam::measure(&sleeve, &body, dvec2(205.0, 40.0), dvec2(215.0, 220.0)).unwrap()
    }

    #[test]
    fn a_sleeve_is_sewn_over_the_shoulder_and_down_to_the_armpit() {
        let seam = seam();
        for sewn in [dvec2(235.0, 25.0), dvec2(195.0, 60.0), dvec2(201.0, 90.0)] {
            assert_eq!(seam.free(sewn), 0.0, "{sewn}");
        }
        // Beside the body but below the armpit, and at the armpit's height
        // on the far side of the sleeve.
        for loose in [dvec2(195.0, 160.0), dvec2(239.0, 90.0)] {
            assert!(seam.free(loose) > 0.1, "{loose}");
        }
    }

    #[test]
    fn stitches_run_down_the_overlap_and_stop_at_the_armpit() {
        let seam = seam();
        assert!(seam.stitches.len() >= 6, "{:?}", seam.stitches);
        for (i, p) in seam.stitches.iter().enumerate() {
            assert!(
                (190.0..201.0).contains(&p.x) && (20.0..96.0).contains(&p.y),
                "{p}"
            );
            assert_eq!(seam.free(*p), 0.0);
            assert!(seam.stitches[..i].iter().all(|q| q.distance(*p) >= 9.0));
        }
    }

    #[test]
    fn the_sleeve_frees_itself_with_distance_even_past_its_paint() {
        let seam = seam();
        let down: Vec<f64> = [100.0, 120.0, 140.0, 160.0, 400.0]
            .iter()
            .map(|&y| seam.free(dvec2(215.0, y)))
            .collect();
        assert!(down.is_sorted(), "{down:?}");
        assert_eq!(down[4], 1.0);
        assert_eq!(seam.free(dvec2(900.0, 60.0)), 1.0);
    }
}

//! Makes the two sides of a straight head alike. A face drawn turned shows its
//! far side with less perspective than a head has, and its nose and chin off
//! the middle line. That reads as part of the turn until it faces the front.

use std::f64::consts::PI;

use glam::{DVec2, dvec2};

use super::{DIRECTIONS, On, Skull, reach, smooth_around, way};
use crate::ops::math::{interp, linspace, ramp, smoothstep};
use crate::rig::frame::{Anchors, mean};

/// The most by which a drawing makes an ear too wide or narrow.
const UNEVEN: f64 = 1.35;
/// The farthest a feature is drawn off the middle line, or the outline off the
/// one that both sides share.
const OFF: f64 = 0.12;
/// How much the side of the face nearer to the viewer tells of its outline.
const NEAR: f64 = 0.67;
/// The turns in degrees from which a head counts as drawn turned, and at which
/// it does in full.
pub const ASIDE: [f64; 2] = [6.0, 14.0];

/// Pairs are of what lies to the left and right of the viewer.
#[derive(Debug, Clone)]
pub(super) struct Even {
    /// How much of it a look to the front takes.
    pub aside: f64,
    line: Line,
    /// How much farther out the outline gets each way from the middle of the
    /// face, and where it then lies.
    wider: Vec<f64>,
    pub outline: Vec<f64>,
    /// How much wider each ear gets.
    pub ears: [f64; 2],
}

/// The line down the middle of a drawn face.
#[derive(Debug, Clone)]
struct Line {
    /// How far to the side it starts between the eyes.
    start: f64,
    /// The rows of the eyes, the mouth and the chin, and how far each lies off
    /// the line straight down from the start.
    rows: Vec<f64>,
    lean: Vec<f64>,
    /// The same for the nose.
    nose: f64,
}

impl Line {
    fn read(head: &Skull, a: &Anchors, edge: &[DVec2]) -> Self {
        let mut line = Vec::new();
        if let [Some(left), Some(right)] = ["r", "l"].map(|side| a.eyes.get(side)) {
            let ends = [left.lash, right.lash].into_iter().flatten();
            line.push(mean(ends.map(|p| straight(head, a, p, On::Feature))).x);
        }
        let start = line.first().copied().unwrap_or(0.0);
        let (mut rows, mut line) = (vec![0.0], vec![start]);
        if let Some(mouth) = a.mouth {
            let mouth = straight(head, a, dvec2(mouth.cx(), mouth.cy()), On::Feature);
            rows.push(mouth.y);
            line.push(mouth.x);
        }
        let bottom = edge.iter().map(|p| p.y).fold(0.0, f64::max);
        let chin = edge.iter().copied().filter(|p| p.y > bottom - 0.05);
        rows.push(bottom);
        line.push(mean(chin).x);
        let off = |x: f64| (x - start).clamp(-OFF, OFF);
        let nose = a.nose_middle.map(|p| straight(head, a, p, On::Nose).x);
        Self {
            start,
            rows,
            lean: line.into_iter().map(off).collect(),
            nose: nose.map_or(0.0, off),
        }
    }

    /// Where `p` lies once the line is straight.
    fn upright(&self, p: DVec2) -> DVec2 {
        dvec2(p.x - interp(p.y, &self.rows, &self.lean), p.y)
    }
}

/// Where a place of the aligned frame lies on the straight `head`.
fn straight(head: &Skull, a: &Anchors, p: DVec2, on: On) -> DVec2 {
    head.straight_at(head.seen(a.roll.to_canvas(p)), on)
}

/// How far a line around the middle, given from there, lies out every way.
fn polar(line: impl Iterator<Item = DVec2>) -> Vec<f64> {
    let mut line: Vec<_> = line.map(|p| (p.x.atan2(p.y), p.length())).collect();
    line.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (angles, out): (Vec<_>, Vec<_>) = line.into_iter().unzip();
    let ways = linspace(-PI, PI, DIRECTIONS + 1).into_iter();
    ways.map(|angle| interp(angle, &angles, &out)).collect()
}

/// How much wider the ears get. The far one can be cut off where the head hides
/// it, so the near one tells.
fn ears(head: &Skull, a: &Anchors) -> [f64; 2] {
    let [Some(left), Some(right)] = ["r", "l"].map(|side| a.ears.get(side)) else {
        return [1.0; 2];
    };
    let [left, right] = [left, right].map(|ear| ear.w() * head.ear_width(ear, 0.0));
    let wider = |near: f64, far: f64| (near / far).clamp(1.0 / UNEVEN, UNEVEN);
    if head.rest.yaw > 0.0 {
        [1.0, wider(left, right)]
    } else {
        [wider(right, left), 1.0]
    }
}

impl Even {
    /// Where the middle line starts between the eyes.
    pub const fn middle(&self) -> f64 {
        self.line.start
    }

    /// Reads what the two sides of the straight `head` show differently, by
    /// what no hair hides of them on the canvas. Missing where the drawing faces
    /// the viewer, as they differ on purpose there.
    pub fn read(head: &Skull, a: &Anchors, bare: impl Fn(DVec2) -> bool) -> Option<Self> {
        let aside = head.rest.yaw.to_degrees().abs();
        let aside = smoothstep((aside - ASIDE[0]) / (ASIDE[1] - ASIDE[0]));
        if aside == 0.0 {
            return None;
        }
        let around = linspace(-PI, PI, DIRECTIONS + 1);
        let edge: Vec<_> = around.iter().map(|&angle| head.edge(way(angle))).collect();
        let line = Line::read(head, a, &edge);
        let middle = head.middle() + dvec2(line.start, 0.0);
        let own = polar(edge.iter().map(|&p| line.upright(p) - middle));
        // Where hair hides one side only, its sheet can end anywhere. It goes
        // along with what shows next to that.
        let shows = edge.iter().map(|&p| {
            let inside = head.middle().lerp(p, 0.96);
            bare(head.canvas(head.seen_at(inside, head.rest, On::Skin)))
        });
        let shows: Vec<bool> = shows.collect();
        let known = |i: usize| shows[i] || !shows[DIRECTIONS - i];
        let at: Vec<_> = (0..=DIRECTIONS).filter(|&i| known(i)).collect();
        let filled = |of: &[f64]| -> Vec<f64> {
            let (at, of): (Vec<_>, Vec<_>) = at.iter().map(|&i| (i as f64, of[i])).unzip();
            let all = (0..=DIRECTIONS).map(|i| interp(i as f64, &at, &of));
            all.collect()
        };
        // The two sides differ smoothly. A piece of neck or a lock on the sheet
        // that bends the outline of one must not bend the other's.
        let own = own.iter().zip(&around);
        let own: Vec<_> = own.map(|(own, &angle)| own / head.shared(angle)).collect();
        let own = smooth_around(&filled(&own), 3.0);
        let wider = (0..=DIRECTIONS).map(|i| {
            let near = (i < DIRECTIONS / 2) == (head.rest.yaw > 0.0);
            let share = match known(DIRECTIONS - i) {
                false => 1.0,
                true if near => NEAR,
                true => 1.0 - NEAR,
            };
            let wider = share + (1.0 - share) * own[DIRECTIONS - i] / own[i];
            wider.clamp(1.0 - 2.0 * OFF, 1.0 + 2.0 * OFF)
        });
        let wider = smooth_around(&filled(&wider.collect::<Vec<_>>()), 4.0);
        let mut even = Self {
            aside,
            line,
            wider,
            outline: Vec::new(),
            ears: ears(head, a),
        };
        let outline = edge.iter().map(|&p| even.place(head, p, On::Skin));
        even.outline = polar(outline.map(|p| p - head.middle()));
        Some(even)
    }

    /// Where a place of the straight `head` goes.
    pub fn place(&self, head: &Skull, p: DVec2, on: On) -> DVec2 {
        let mut to = self.line.upright(p);
        if on == On::Nose {
            to.x += (p.x - self.line.nose - to.x) * ramp(p.y / 0.15);
        }
        if !matches!(on, On::Skin | On::HeadSide) {
            return to;
        }
        let start = dvec2(self.line.start, 0.0);
        let out = to - start - head.middle();
        let share = smoothstep((out.length() / reach(&head.outline, out) - 0.3) / 0.6);
        let wider = 1.0 + (reach(&self.wider, out) - 1.0) * share;
        head.middle() + out * wider + start
    }
}

#[cfg(test)]
mod tests {
    use super::super::Look;
    use super::super::tests::{head, look};
    use super::*;
    use crate::grid::Rgba8;
    use crate::rig::layers::{Layer, Rect, Stack};

    /// The fixture as if drawn turned by `yaw` degrees by a hand that errs. The
    /// far side is too wide, and what lies below the eyes leans toward it.
    struct Drawing {
        head: Skull,
        far: f64,
        anchors: Anchors,
    }

    impl Drawing {
        fn of(yaw: f64) -> Self {
            let (mut head, mut anchors) = head(0.0);
            head.rest = look(yaw, 0.0);
            let around = linspace(-PI, PI, DIRECTIONS + 1).into_iter();
            head.outline = around.map(|angle| head.shared(angle)).collect();
            anchors.facing = head.rest.yaw;
            let mut drawing = Self {
                head,
                far: yaw.signum(),
                anchors,
            };
            for (tag, side) in [("r", -1.0), ("l", 1.0)] {
                let ends = |ends: [f64; 2]| {
                    let mut ends = ends.map(|x| drawing.at(dvec2(side * x, 0.0), On::Feature));
                    ends.sort_by(|a, b| a.x.total_cmp(&b.x));
                    ends
                };
                let lash = ends([0.3, 0.75]);
                drawing.anchors.eyes.get_mut(tag).unwrap().lash = lash;
            }
            let mouth = drawing.at(dvec2(0.0, 0.75), On::Feature);
            let mouth = Rect::new(mouth.x - 9.0, mouth.y - 2.0, mouth.x + 9.0, mouth.y + 2.0);
            drawing.anchors.mouth = Some(mouth);
            drawing.anchors.nose_middle = Some(drawing.at(dvec2(0.0, 0.35), On::Nose));
            drawing
        }

        /// Where it shows a place of the head it means.
        fn at(&self, p: DVec2, on: On) -> DVec2 {
            let wide = if p.x * self.far > 0.0 { 1.05 } else { 1.0 };
            let p = dvec2(p.x * wide + 0.07 * p.y.max(0.0) * self.far, p.y);
            self.head.canvas(self.head.seen_at(p, self.head.rest, on))
        }

        fn read(&self) -> Skull {
            self.read_behind(|_| false, |_| false)
        }

        /// The same behind `hair`, and without what is `off` the face's sheet.
        fn read_behind(&self, hair: impl Fn(DVec2) -> bool, off: impl Fn(DVec2) -> bool) -> Skull {
            let around = linspace(-PI, PI, 361).into_iter();
            let edge = around.map(|angle| self.at(self.head.edge(way(angle)), On::Skin));
            let edge: Vec<_> = edge.collect();
            let inside = |p: DVec2| {
                let crossed = edge.windows(2).filter(|ends| {
                    let [a, b] = [ends[0] - p, ends[1] - p];
                    (a.y > 0.0) != (b.y > 0.0) && a.x + (b.x - a.x) * a.y / (a.y - b.y) > 0.0
                });
                crossed.count() % 2 == 1
            };
            let bounds = Rect::of(&edge).pad(0.0, 2.0);
            let (h, w) = (2 * bounds.h() as usize, 2 * bounds.w() as usize);
            let place = [bounds.x0, bounds.y0, w as f64 / 2.0, h as f64 / 2.0];
            let sheet = |tag: &str, on: &dyn Fn(DVec2) -> bool| {
                let image = Rgba8::from_fn(h, w, |y, x| {
                    let p = dvec2(place[0], place[1]) + dvec2(x as f64 + 0.5, y as f64 + 0.5) / 2.0;
                    [230, 190, 170, if on(p) { 255 } else { 0 }]
                });
                Layer::new(tag, place, image)
            };
            let layers = vec![
                sheet("face", &|p| inside(p) && !off(p)),
                sheet("front hair", &|p| hair(p)),
            ];
            Skull::of(&Stack::new(DVec2::splat(300.0), layers), &self.anchors)
        }
    }

    #[test]
    fn from_the_front_both_sides_of_a_face_drawn_turned_are_alike() {
        for yaw in [-22.0, 22.0] {
            let drawing = Drawing::of(yaw);
            let even = drawing.read();
            let mut own = even.clone();
            own.even = None;
            // How far the nose, the mouth, the chin and the middles of three
            // rows of the outline show beside the middle of the eyes.
            let beside = |skull: &Skull, look| {
                let shown = |p, on| skull.seen(skull.turned(drawing.at(p, on), look, on)).x;
                let edge = |degrees: f64| {
                    let p = drawing.head.edge(way(degrees.to_radians()));
                    shown(p, On::Skin)
                };
                let eyes = [-0.75, -0.3, 0.3, 0.75].map(|x| shown(dvec2(x, 0.0), On::Feature));
                let middle = eyes.iter().sum::<f64>() / 4.0;
                let nose = shown(dvec2(0.0, 0.35), On::Nose);
                let mouth = shown(dvec2(0.0, 0.75), On::Feature);
                let sides = |degrees: f64| f64::midpoint(edge(-degrees), edge(degrees));
                [
                    nose,
                    mouth,
                    edge(0.0),
                    sides(35.0),
                    sides(60.0),
                    sides(85.0),
                ]
                .map(|x| x - middle)
            };
            let front = Look::default();
            let least = [0.01, 0.03, 0.06, 0.05, 0.05, 0.03];
            for (i, (now, own)) in beside(&even, front)
                .into_iter()
                .zip(beside(&own, front))
                .enumerate()
            {
                assert!(
                    now.abs() < 0.012 && own.abs() > least[i],
                    "{yaw} {i} {now} {own}"
                );
            }
            // The drawing itself stays as it is, and so does all beyond it.
            for look in [even.rest, look(1.5 * yaw, 0.0)] {
                assert_eq!(beside(&even, look), beside(&own, look));
            }
        }
    }

    #[test]
    fn a_jaw_that_hair_hides_bends_neither_side() {
        for yaw in [-22.0, 22.0] {
            let drawing = Drawing::of(yaw);
            let near = -drawing.far;
            // A lock over the jaw, under which the sheet goes on a bit.
            let beyond = |share: f64, degrees: f64| {
                let head = &drawing.head;
                move |p: DVec2| {
                    let out = head.straight_at(head.seen(p), On::Skin) - head.middle();
                    let angle = (near * out.x).atan2(out.y).to_degrees();
                    (angle - 45.0).abs() < degrees
                        && out.length() > share * reach(&head.outline, out)
                }
            };
            let of = |own: &[f64], degrees: f64| reach(own, way((near * degrees).to_radians()));
            let [bare, behind] = [
                drawing.read(),
                drawing.read_behind(beyond(0.6, 25.0), beyond(0.8, 15.0)),
            ];
            let cut = of(&bare.outline, 45.0) - of(&behind.outline, 45.0);
            assert!(cut > 0.08, "{cut}");
            let wider = |degrees| of(&behind.even.as_ref().unwrap().wider, degrees);
            assert!((wider(-45.0) - 1.0).abs() < 0.02, "{yaw} {}", wider(-45.0));
            let beside = [15.0, 75.0].map(wider);
            eprintln!(
                "NEAR {yaw} behind {:.3?}",
                (0..20)
                    .map(|i| wider(5.0 * f64::from(i)))
                    .collect::<Vec<_>>()
            );
            eprintln!(
                "NEAR {yaw} cut {:.3?}",
                (0..20)
                    .map(|i| of(&bare.outline, 5.0 * f64::from(i))
                        - of(&behind.outline, 5.0 * f64::from(i)))
                    .collect::<Vec<_>>()
            );
            eprintln!(
                "FAR {yaw} behind {:.3?}",
                (0..20)
                    .map(|i| wider(-5.0 * f64::from(i)))
                    .collect::<Vec<_>>()
            );
            let [least, most] = [f64::min, f64::max].map(|of| of(beside[0], beside[1]));
            for degrees in [35.0, 45.0, 55.0] {
                let wider = wider(degrees);
                assert!(
                    (least - 0.01..most + 0.01).contains(&wider),
                    "{yaw} {wider}"
                );
            }
        }
    }

    #[test]
    fn a_face_drawn_from_the_front_keeps_its_two_sides() {
        for (yaw, evened) in [(-15.0, true), (-5.0, false), (0.0, false), (5.0, false)] {
            assert_eq!(head(yaw).0.even.is_some(), evened, "{yaw}");
        }
    }
}

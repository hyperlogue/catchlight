//! Both eyes of a head as the drawing shows them, and the one shape they have
//! from the front. A head drawn turned often looks at the viewer, so that its
//! eyes are turned in it.

use glam::{DVec2, dvec2};

use super::{On, Rect, Skull};
use crate::ops::filter::{Edge, gaussian_1d};
use crate::ops::math::{interp, median, quantile, ramp};
use crate::rig::layers::{SOLID, Stack};

/// The least that an opening counts as high, in widths of the eye.
const LEAST: f64 = 0.12;
/// How many places along a line are read.
const PLACES: usize = 41;

/// The row of a line at even shares of the way from its one end to the other.
#[derive(Debug, Clone)]
struct Line(Vec<f64>);

impl Line {
    /// What `pick` finds in the rows of the points near each share.
    fn read(points: &[DVec2], soft: f64, pick: impl Fn(&[f64]) -> f64) -> Self {
        let last = (PLACES - 1) as f64;
        let mut found = vec![Vec::new(); PLACES];
        for p in points {
            let at = (p.x * last).round();
            if (0.0..=last).contains(&at) {
                found[at as usize].push(p.y);
            }
        }
        let found = found.iter().enumerate();
        let found = found.filter(|(_, rows)| !rows.is_empty());
        let (at, rows): (Vec<_>, Vec<_>) = found.map(|(i, rows)| (i as f64, pick(rows))).unzip();
        let rows: Vec<_> = (0..PLACES).map(|i| interp(i as f64, &at, &rows)).collect();
        Self(gaussian_1d(&rows, soft, Edge::Nearest))
    }

    fn at(&self, share: f64) -> f64 {
        let at = share.clamp(0.0, 1.0) * (PLACES - 1) as f64;
        let i = (at as usize).min(PLACES - 2);
        self.0[i] + (self.0[i + 1] - self.0[i]) * (at - i as f64)
    }
}

/// The two ends of what lies at `points`, but for stray ones.
fn ends(points: &[DVec2]) -> [f64; 2] {
    let xs: Vec<_> = points.iter().map(|p| p.x).collect();
    [0.005, 0.995].map(|part| quantile(&xs, part))
}

fn shares(points: &[DVec2], [from, to]: [f64; 2]) -> Vec<DVec2> {
    let share = |p: &DVec2| dvec2((p.x - from) / (to - from), p.y);
    points.iter().map(share).collect()
}

/// An eye on the straight head. Places across it run outwards from the middle of
/// the face, and shares from the inner end of the lash to the outer one.
#[derive(Debug, Clone)]
struct Eye {
    ends: [f64; 2],
    upper: Line,
    lower: Line,
    /// The shares between which it is open.
    open: [f64; 2],
    /// The share and the row of the middle of the iris, and its size.
    iris: DVec2,
    size: DVec2,
}

impl Eye {
    fn read(places: impl Fn(&str) -> Option<Vec<DVec2>>) -> Option<Self> {
        let opening = places("eye-aperture").or_else(|| places("eyewhite"))?;
        let lash = places("eyelash").unwrap_or_else(|| opening.clone());
        let iris = Rect::of(&places("irides")?);
        let ends = ends(&lash);
        let [lash, opening] = [lash, opening].map(|points| shares(&points, ends));
        let middle = shares(&[dvec2(iris.cx(), iris.cy())], ends)[0];
        Some(Self {
            ends,
            upper: Line::read(&lash, 1.0, median),
            lower: Line::read(&opening, 1.0, |rows| quantile(rows, 0.98)),
            open: self::ends(&opening),
            iris: middle,
            size: dvec2(iris.w(), iris.h()),
        })
    }

    fn width(&self) -> f64 {
        self.ends[1] - self.ends[0]
    }

    fn place(&self, share: f64) -> f64 {
        self.ends[0] + share * self.width()
    }

    /// Where `p` of this eye lies in the shape `to`.
    fn onto(&self, to: &Self, p: DVec2) -> DVec2 {
        let share = (p.x - self.ends[0]) / self.width();
        let [upper, lower] = [&self.upper, &self.lower].map(|line| line.at(share));
        let [high, low] = [to.upper.at(share) - upper, to.lower.at(share) - lower];
        let down = ramp((p.y - upper) / (lower - upper).max(LEAST * self.width()));
        dvec2(to.place(share), p.y + high + (low - high) * down)
    }
}

/// Both brows, by how far out from the middle of the face each reaches.
#[derive(Debug, Clone)]
struct Brows {
    ends: [[f64; 2]; 2],
    lines: [Line; 2],
    /// How far from the first to the second the one line lies that both get.
    part: f64,
}

impl Brows {
    /// How far down a place of a brow goes that lies that far `out`.
    fn down(&self, right: bool, out: f64) -> f64 {
        let [[a, b], [c, d]] = self.ends;
        // Beyond the end of either they go along as there.
        let out = out.min(b.min(d)).max(a.max(c));
        let row = |i: usize| {
            let [from, to] = self.ends[i];
            self.lines[i].at((out - from) / (to - from))
        };
        let [left, right_row] = [row(0), row(1)];
        left + (right_row - left) * self.part - if right { right_row } else { left }
    }
}

/// How much of a layer the hair over the face leaves in view.
fn shown(stack: &Stack, tag: &str) -> f64 {
    let hair = stack.layers.iter().filter(|l| l.tag == "front hair");
    let hair: Vec<_> = hair.collect();
    let points = stack.get(tag).map(|layer| layer.solid_points(SOLID));
    let points = points.unwrap_or_default();
    let seen = |p: &&DVec2| hair.iter().all(|hair| hair.sample(**p) < 0.5);
    points.iter().filter(seen).count() as f64 / points.len().max(1) as f64
}

/// Both eyes, the one on the viewer's left first.
#[derive(Debug, Clone)]
pub(super) struct Pair {
    /// Where the middle line of the face passes between them.
    middle: f64,
    drawn: [Eye; 2],
    alike: Eye,
    /// The share where an iris looks ahead.
    ahead: f64,
    brows: Option<Brows>,
}

const SIDES: [(&str, f64); 2] = [("r", -1.0), ("l", 1.0)];

impl Pair {
    /// Missing unless both eyes are open.
    pub fn read(head: &Skull, stack: &Stack, middle: f64) -> Option<Self> {
        let places = |kind: &str, (tag, side): (&str, f64), on: On| {
            let points = stack.get(&format!("{kind}-{tag}"))?.solid_points(SOLID);
            let outwards = |p| {
                let p = head.straight_at(head.seen(p), on);
                dvec2(side * (p.x - middle), p.y)
            };
            let places: Vec<_> = points.into_iter().map(outwards).collect();
            (!places.is_empty()).then_some(places)
        };
        let [left, right] = SIDES.map(|side| Eye::read(|kind| places(kind, side, On::Feature)));
        let drawn = [left?, right?];
        let near = usize::from(head.rest.yaw < 0.0);
        Some(Self {
            middle,
            alike: drawn[near].clone(),
            // The eyes glance aside together.
            ahead: f64::midpoint(drawn[0].iris.x, drawn[1].iris.x),
            drawn,
            brows: Self::brows(stack, |side| places("eyebrow", side, On::Brow)),
        })
    }

    fn brows(
        stack: &Stack,
        places: impl Fn((&'static str, f64)) -> Option<Vec<DVec2>>,
    ) -> Option<Brows> {
        let [left, right] = SIDES.map(places);
        let points = [left?, right?];
        let ends = points.each_ref().map(|points| ends(points));
        let lines = [0, 1].map(|i| Line::read(&shares(&points[i], ends[i]), 2.5, median));
        // One that hair hides tells little.
        let [left, right] = SIDES.map(|(tag, _)| shown(stack, &format!("eyebrow-{tag}")).powi(2));
        let meet = ends[0][0].max(ends[1][0]) < ends[0][1].min(ends[1][1]);
        meet.then(|| Brows {
            ends,
            lines,
            part: right / (left + right).max(1e-6),
        })
    }
}

impl Skull {
    /// `change`, which moves a place of an eye on the straight head, as the
    /// drawing shows it.
    fn on_eye(&self, p: DVec2, right: bool, change: impl Fn(&Pair, &Eye, DVec2) -> DVec2) -> DVec2 {
        let Some(pair) = &self.pair else { return p };
        let side = SIDES[usize::from(right)].1;
        let q = self.straight_at(self.seen(p), On::Feature);
        let own = dvec2(side * (q.x - pair.middle), q.y);
        let to = change(pair, &pair.drawn[usize::from(right)], own);
        let to = dvec2(pair.middle + side * to.x, to.y);
        let [from, to] = [q, to].map(|q| self.seen_at(q, self.rest, On::Feature));
        p + self.step(to - from)
    }

    /// Where a place of the lids goes for both eyes to be as alike as they are
    /// with the head turned by `yaw`.
    pub fn lids(&self, p: DVec2, right: bool, yaw: f64) -> DVec2 {
        let share = self.evened(yaw);
        self.on_eye(p, right, |pair, eye, own| {
            own.lerp(eye.onto(&pair.alike, own), share)
        })
    }

    /// Where a place of a brow goes.
    pub fn brow(&self, p: DVec2, right: bool, yaw: f64) -> DVec2 {
        let pair = self.pair.as_ref();
        let Some((pair, brows)) = pair.and_then(|pair| Some((pair, pair.brows.as_ref()?))) else {
            return p;
        };
        let from = self.straight_at(self.seen(p), On::Brow);
        let down = brows.down(right, (from.x - pair.middle).abs());
        p + self.step(dvec2(0.0, down * self.evened(yaw)))
    }

    /// Where a place of an iris goes.
    pub fn iris(&self, p: DVec2, right: bool, yaw: f64) -> DVec2 {
        let share = self.evened(yaw);
        self.on_eye(p, right, |Pair { alike, ahead, .. }, eye, own| {
            let off = own - dvec2(eye.place(eye.iris.x), eye.iris.y);
            let to = dvec2(alike.place(*ahead), alike.iris.y);
            own.lerp(to + off * alike.size / eye.size, share)
        })
    }

    /// How far an iris can go to the left and to the right before it reaches a
    /// corner of its eye, with the head turned by `yaw`, on the drawing's scale.
    /// Missing where the eyes stay as they are drawn.
    pub fn room(&self, right: bool, yaw: f64) -> Option<[f64; 2]> {
        let pair = self.pair.as_ref()?;
        let eye = &pair.drawn[usize::from(right)];
        let share = eye.iris.x + (pair.ahead - eye.iris.x) * self.evened(yaw);
        let half = 0.5 * eye.size.x / eye.width();
        let ends = eye.ends.map(|x| {
            let at = dvec2(pair.middle + SIDES[usize::from(right)].1 * x, 0.0);
            self.seen_at(at, self.rest, On::Feature).x
        });
        let width = (ends[1] - ends[0]).abs() * self.unit;
        let [from, to] = pair.alike.open;
        let [inner, outer] = [share - half - from, to - half - share].map(|by| by.max(0.0) * width);
        Some(if right {
            [inner, outer]
        } else {
            [outer, inner]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::Look;
    use super::super::tests::head;
    use super::*;
    use crate::grid::Rgba8;
    use crate::rig::layers::Layer;

    const KINDS: [(&str, On); 4] = [
        ("eyewhite", On::Feature),
        ("eyelash", On::Feature),
        ("irides", On::Feature),
        ("eyebrow", On::Brow),
    ];

    /// The eyes of a head drawn turned, by a hand that makes the farther one too
    /// large and its brow too high. Both glance to the viewer's right.
    fn drawn(head: &Skull) -> Stack {
        let place = [90.0, 50.0, 120.0, 70.0];
        let on = |kind: &str, p: DVec2| {
            let lid = |p: DVec2| 1.0 - (p.x / 0.22).powi(2);
            match kind {
                "eyewhite" => (-0.12 * lid(p)..0.09 * lid(p)).contains(&p.y),
                "eyelash" => lid(p) > 0.0 && (-0.03..0.01).contains(&(p.y + 0.12 * lid(p))),
                "irides" => (p - dvec2(0.0, -0.01)).length() < 0.09,
                _ => p.x.abs() < 0.25 && (p.y + 0.3).abs() < 0.02,
            }
        };
        let layer = |(kind, at): (&str, On), (tag, side): (&str, f64)| {
            let far = side * head.rest.yaw > 0.0;
            let image = Rgba8::from_fn(210, 360, |y, x| {
                let p = dvec2(place[0], place[1]) + (dvec2(x as f64, y as f64) + 0.5) / 3.0;
                let q = head.straight_at(head.seen(p), at);
                let mut own = dvec2(side * q.x - 0.5, q.y);
                if kind == "irides" {
                    own.x -= 0.04 * side;
                }
                if far {
                    let wide = if kind == "eyebrow" { 1.0 } else { 1.1 };
                    own = own / dvec2(wide, 1.2) + dvec2(0.0, 0.01);
                }
                [90, 60, 50, if on(kind, own) { 255 } else { 0 }]
            });
            Layer::new(format!("{kind}-{tag}"), place, image)
        };
        let layers = KINDS
            .iter()
            .flat_map(|&kind| SIDES.map(|side| layer(kind, side)));
        Stack::new(dvec2(300.0, 400.0), layers.collect())
    }

    #[test]
    fn from_the_front_both_eyes_are_mirror_images_that_look_ahead() {
        for yaw in [-20.0, 20.0] {
            let mut head = head(yaw).0;
            let stack = drawn(&head);
            // The box each part shows in, from the middle of the face outwards.
            let boxes = |head: &Skull, look: Look| {
                KINDS.map(|(kind, on)| {
                    SIDES.map(|(tag, side)| {
                        let layer = stack.get(&format!("{kind}-{tag}")).unwrap();
                        let right = side > 0.0;
                        let shown = layer.solid_points(0.5).into_iter().map(|p| {
                            let p = match kind {
                                "irides" => head.iris(p, right, look.yaw),
                                "eyebrow" => head.brow(p, right, look.yaw),
                                _ => head.lids(p, right, look.yaw),
                            };
                            head.seen(head.turned(p, look, on)) * dvec2(side, 1.0)
                        });
                        Rect::of(&shown.collect::<Vec<_>>())
                    })
                })
            };
            let apart = |[a, b]: [Rect; 2]| {
                let sides = [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1];
                sides.iter().fold(0.0, |most: f64, by| most.max(by.abs()))
            };
            let (rest, front) = (head.rest, Look::default());
            head.pair = None;
            let [own, still] = [front, rest].map(|look| boxes(&head, look));
            head.pair = Pair::read(&head, &stack, 0.0);
            for (i, (now, own)) in boxes(&head, front).into_iter().zip(own).enumerate() {
                let kind = KINDS[i].0;
                assert!(apart(now) < 0.015, "{yaw} {kind} {}", apart(now));
                assert!(apart(own) > 0.025, "{yaw} {kind} {}", apart(own));
            }
            for (now, still) in boxes(&head, rest).into_iter().zip(still) {
                assert!((0..2).all(|i| apart([now[i], still[i]]) < 1e-9), "{yaw}");
            }
        }
    }

    #[test]
    fn an_iris_can_go_as_far_as_the_corner_it_is_nearer_to_leaves() {
        let mut head = head(20.0).0;
        head.pair = None;
        assert_eq!(head.room(true, 0.0), None);
        head.pair = Pair::read(&head, &drawn(&head), 0.0);
        for right in [false, true] {
            // Drawn with a glance to the right, and looking ahead.
            let [back, on] = head.room(right, head.rest.yaw).unwrap();
            assert!(back > 1.3 * on, "{right} {back} {on}");
            let [left, right] = head.room(right, 0.0).unwrap();
            assert!((left / right - 1.0).abs() < 0.1, "{left} {right}");
        }
    }
}

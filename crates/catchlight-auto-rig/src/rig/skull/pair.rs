//! Both eyes of a head as the drawing shows them, and the one shape they have
//! from the front. A head drawn turned often looks at the viewer, so that its
//! eyes are turned in it.

use std::ops::Range;

use glam::{DVec2, dvec2};

use super::{On, Rect, Skull};
use crate::ops::filter::{Edge, gaussian_1d};
use crate::ops::label::runs;
use crate::ops::math::{interp, median, quantile, ramp, smoothstep};
use crate::rig::gaze_rotation::{Course, FULL};
use crate::rig::lash::Closure;
use crate::rig::layers::{Layer, SOLID, Stack};

/// The least that an opening counts as high, in widths of the eye.
const LEAST: f64 = 0.12;
/// How many places along a line are read.
const PLACES: usize = 41;
/// Over how many of them the line of a lash or a brow is smoothed. The two
/// drawn eyes never match to the last bend, and one line would kink the other.
const SMOOTH: f64 = 2.5;
/// How far a look of [`FULL`] takes an iris in a drawing, in widths of the eye.
const DRAWN: f64 = 0.24;
/// Eyes drawn within so many degrees of the viewer look at them. The turn of the
/// head is not read more closely than that.
const VIEWER: f64 = 8.0;

/// The row of a line at even shares of the way from its one end to the other.
#[derive(Debug, Clone)]
struct Line(Vec<f64>);

impl Line {
    /// What `pick` finds in the rows of the points near each share. Missing
    /// where they show no line.
    fn read(points: &[DVec2], soft: f64, pick: impl Fn(&[f64]) -> f64) -> Option<Self> {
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
        if at.len() < 2 {
            return None;
        }
        let rows: Vec<_> = (0..PLACES).map(|i| interp(i as f64, &at, &rows)).collect();
        Some(Self(gaussian_1d(&rows, soft, Edge::Nearest)))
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

/// The ink of the stroke of a lash that bounds the eye, followed from its middle
/// to both ends. Lines above it are left out, and so is what hangs from its
/// outer end deeper than two strokes.
fn stroke(lash: &Layer) -> Vec<DVec2> {
    let solid = lash.solid();
    let Some(window) = solid.bounds() else {
        return Vec::new();
    };
    let ink = |x: usize| {
        let column: Vec<bool> = (0..solid.h()).map(|y| solid[(y, x)]).collect();
        runs(&column)
    };
    let third = window.w() / 3;
    let middle = window.x0 + third..window.x1 - third;
    let thickest = middle
        .clone()
        .flat_map(|x| ink(x).into_iter().map(move |run| (x, run)));
    let Some(start) = thickest.max_by_key(|(_, run)| run.len()) else {
        return Vec::new();
    };
    // A gap in it is no longer than it is thick.
    let thick = start.1.len();
    let follow = |at: &mut (usize, Range<usize>), x: usize| {
        if x.abs_diff(at.0) > thick {
            return None;
        }
        let touches = |run: &Range<usize>| run.start <= at.1.end && at.1.start <= run.end;
        let next = ink(x).into_iter().filter(touches).max_by_key(Range::len);
        let next = next.map(|run| (x, run));
        *at = next.clone().unwrap_or_else(|| at.clone());
        Some(next)
    };
    let back = (window.x0..start.0).rev().scan(start.clone(), follow);
    let on = (start.0..window.x1).scan(start, follow);
    let columns: Vec<_> = back.chain(on).flatten().collect();
    let deep = columns.iter().filter(|(x, _)| middle.contains(x));
    let deep: Vec<_> = deep.map(|(_, run)| 2.0 * run.len() as f64).collect();
    let deep = median(&deep) as usize;
    let places = columns.into_iter().flat_map(|(x, run)| {
        let end = run.end.min(run.start + deep);
        (run.start..end).map(move |y| lash.centre(y, x))
    });
    places.collect()
}

/// An eye on the straight head. Places across it run outwards from the middle of
/// the face, and shares from the inner end of the lash to the outer one.
#[derive(Debug, Clone)]
struct Eye {
    ends: [f64; 2],
    upper: Line,
    lower: Line,
    /// Where its lids meet.
    shut: Line,
    /// The shares between which it is open.
    open: [f64; 2],
    /// The share and the row of the middle of the iris, and its size.
    iris: DVec2,
    size: DVec2,
}

impl Eye {
    fn read(places: impl Fn(&str) -> Option<Vec<DVec2>>, shut: &[DVec2]) -> Option<Self> {
        let opening = places("eye-aperture").or_else(|| places("eyewhite"))?;
        // A scrap of a lash does not say where the eye ends.
        let wide = |points: &[DVec2]| {
            let [from, to] = ends(points);
            to - from
        };
        let lash = places("eyelash").filter(|lash| 2.0 * wide(lash) > wide(&opening));
        let lash = lash.unwrap_or_else(|| opening.clone());
        let iris = Rect::of(&places("irides")?);
        let ends = ends(&lash);
        let [lash, opening] = [lash, opening].map(|points| shares(&points, ends));
        let middle = shares(&[dvec2(iris.cx(), iris.cy())], ends)[0];
        let lower = Line::read(&opening, 1.0, |rows| quantile(rows, 0.98))?;
        Some(Self {
            ends,
            upper: Line::read(&lash, SMOOTH, median)?,
            // A scrap of a lash says as little about how it shuts.
            shut: Line::read(&shares(shut, ends), 1.0, median).unwrap_or_else(|| lower.clone()),
            lower,
            open: self::ends(&opening),
            iris: middle,
            size: dvec2(iris.w(), iris.h()),
        })
    }

    fn width(&self) -> f64 {
        self.ends[1] - self.ends[0]
    }

    /// Whether both can have one shape. Hair or a patch leaves some eyes with
    /// little paint.
    fn matches(&self, other: &Self) -> bool {
        let alike = |a: f64, b: f64, most: f64| a.max(b) < most * a.min(b);
        // The skull puts the ends of an eye in their place, but a flat iris on it
        // comes out wider the more it is drawn turned.
        alike(self.width(), other.width(), 1.3)
            && alike(self.size.x, other.size.x, 2.0)
            && alike(self.size.y, other.size.y, 2.0)
    }

    fn place(&self, share: f64) -> f64 {
        self.ends[0] + share * self.width()
    }

    /// Where `p` of this eye lies in the shape `to`. The more it shuts, the more
    /// its lids go as a whole: no bend of the open ones is left in them.
    fn onto(&self, to: &Self, p: DVec2, open: f64) -> DVec2 {
        let share = (p.x - self.ends[0]) / self.width();
        let [upper, lower] = [&self.upper, &self.lower].map(|line| line.at(share));
        let [high, low] = [to.upper.at(share) - upper, to.lower.at(share) - lower];
        let down = ramp((p.y - upper) / (lower - upper).max(LEAST * self.width()));
        let (drawn, shut) = (
            high + (low - high) * down,
            to.shut.at(share) - self.shut.at(share),
        );
        dvec2(to.place(share), p.y + shut + (drawn - shut) * open)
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
    /// Missing unless both eyes are open and show enough to be told apart from
    /// what hides them. They shut by `closures`.
    pub fn read(
        head: &Skull,
        stack: &Stack,
        middle: f64,
        closures: &[Option<Closure>; 2],
    ) -> Option<Self> {
        let outwards = |p: DVec2, side: f64, on: On| {
            let p = head.straight_at(head.seen(p), on);
            dvec2(side * (p.x - middle), p.y)
        };
        let places = |kind: &str, (tag, side): (&str, f64), on: On| {
            let layer = stack.get(&format!("{kind}-{tag}"))?;
            let points = match kind {
                "eyelash" => stroke(layer),
                _ => layer.solid_points(SOLID),
            };
            let outwards = |p| outwards(p, side, on);
            let places: Vec<_> = points.into_iter().map(outwards).collect();
            (!places.is_empty()).then_some(places)
        };
        let [left, right] = [0, 1].map(|i| {
            let (side, line) = (SIDES[i], closures[i].as_ref()?.places(4 * PLACES));
            let shut = line.iter().map(|&p| head.roll.to_canvas(p));
            let shut: Vec<_> = shut.map(|p| outwards(p, side.1, On::Feature)).collect();
            Eye::read(|kind| places(kind, side, On::Feature), &shut)
        });
        let drawn = [left?, right?];
        if !drawn[0].matches(&drawn[1]) {
            return None;
        }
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
        if ends[0][0].max(ends[1][0]) >= ends[0][1].min(ends[1][1]) {
            return None;
        }
        let line = |i: usize| Line::read(&shares(&points[i], ends[i]), SMOOTH, median);
        // One that hair hides tells little.
        let [left, right] = SIDES.map(|(tag, _)| shown(stack, &format!("eyebrow-{tag}")).powi(2));
        Some(Brows {
            ends,
            lines: [line(0)?, line(1)?],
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
    /// with the head turned by `yaw`, when they are `open` that far.
    pub fn lids(&self, p: DVec2, right: bool, yaw: f64, open: f64) -> DVec2 {
        let share = self.evened(yaw);
        self.on_eye(p, right, |pair, eye, own| {
            own.lerp(eye.onto(&pair.alike, own, open), share)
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
        if share == 0.0 {
            return p;
        }
        self.on_eye(p, right, |Pair { alike, ahead, .. }, eye, own| {
            let off = own - dvec2(eye.place(eye.iris.x), eye.iris.y);
            let to = dvec2(alike.place(*ahead), alike.iris.y);
            own.lerp(to + off * alike.size / eye.size, share)
        })
    }

    /// The way of an iris from where it lies on a head that faces the viewer, on
    /// the drawing's scale, and where both look, in degrees to the viewer's
    /// right. A full gaze takes them by the share `gaze` of the width of an eye.
    /// Missing where the eyes stay as they are drawn.
    pub fn ahead(&self, right: bool, gaze: f64) -> Option<(Course, f64)> {
        let pair = self.pair.as_ref()?;
        let (eye, side) = (&pair.drawn[usize::from(right)], SIDES[usize::from(right)].1);
        let ends = eye.ends.map(|x| {
            let at = dvec2(pair.middle + side * x, 0.0);
            self.seen_at(at, self.rest, On::Feature).x
        });
        let scale = (ends[1] - ends[0]).abs() * self.unit;
        let [from, to] = pair.alike.open;
        let open = to - from;
        let course = Course {
            at: side * (pair.ahead - f64::midpoint(from, to)) * scale,
            reach: 0.5 * (open - eye.size.x / eye.width()).max(0.0) * scale,
            pace: gaze / FULL * open * scale,
        };
        let aside = 0.5 * (pair.drawn[1].iris.x - pair.drawn[0].iris.x) / open;
        let looks = self.rest.yaw.to_degrees() + aside / DRAWN * FULL;
        Some((course, looks * smoothstep(looks.abs() / VIEWER - 1.0)))
    }
}

#[cfg(test)]
mod tests {
    use super::super::Look;
    use super::super::tests::head;
    use super::*;
    use crate::grid::Rgba8;
    use crate::ops::math::Polynomial;
    use crate::rig::{frame, lash_paint};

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

    fn closures(head: &Skull, stack: &Stack) -> [Option<Closure>; 2] {
        SIDES.map(|(tag, _)| {
            let white = stack.get(&format!("eyewhite-{tag}"))?.bbox(SOLID)?;
            let opening = head.roll.box_to_aligned(&white);
            let ends = [opening.x0, opening.x1].map(|x| dvec2(x, opening.cy()));
            let eye = frame::Eye {
                opening,
                corners: ends,
                lash: ends,
                region: opening,
                iris: None,
            };
            Some(lash_paint::shutting(stack, &eye, tag, &head.roll).0)
        })
    }

    fn read(head: &Skull, stack: &Stack) -> Option<Pair> {
        Pair::read(head, stack, 0.0, &closures(head, stack))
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
                                _ => head.lids(p, right, look.yaw, 1.0),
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
            head.pair = read(&head, &stack);
            for (i, (now, own)) in boxes(&head, front).into_iter().zip(own).enumerate() {
                let kind = KINDS[i].0;
                assert!(apart(now) < 0.015, "{yaw} {kind} {}", apart(now));
                assert!(apart(own) > 0.025, "{yaw} {kind} {}", apart(own));
            }
            for (now, still) in boxes(&head, rest).into_iter().zip(still) {
                assert!((0..2).all(|i| apart([now[i], still[i]]) < 1e-9), "{yaw}");
            }

            // And so are the lines on which they shut, from the outer end inwards.
            let mut closures = closures(&head, &stack).into_iter();
            let [left, mut right] = SIDES.map(|(_, side)| {
                let line = closures.next().flatten().unwrap().places(9).into_iter();
                let shown = line.map(|p| {
                    let p = head.lids(head.roll.to_canvas(p), side > 0.0, front.yaw, 0.0);
                    head.seen(head.turned(p, front, On::Feature)) * dvec2(side, 1.0)
                });
                shown.collect::<Vec<_>>()
            });
            right.reverse();
            for (a, b) in left.iter().zip(&right) {
                assert!(a.distance(*b) < 0.015, "{yaw} {a} {b}");
            }
        }
    }

    #[test]
    fn no_bend_of_an_open_lash_is_left_in_the_shut_one() {
        let mut head = head(20.0).0;
        let mut layers = drawn(&head).layers;
        let far = layers.iter_mut().find(|layer| layer.tag == "eyelash-l");
        let far = far.unwrap();
        far.repaint(far.image.like(|(y, x)| {
            let wave = (4.0 * (x as f64 / 9.0).sin()).round() as isize;
            let y = y.saturating_add_signed(wave).min(far.image.h() - 1);
            far.image[(y, x)]
        }));
        let stack = Stack::new(dvec2(300.0, 400.0), layers);
        head.pair = read(&head, &stack);
        let [_, closure] = closures(&head, &stack);
        let line = closure.unwrap().places(80);
        let bends = |open: f64| {
            let line = line.iter().map(|&p| {
                let p = head.lids(head.roll.to_canvas(p), true, 0.0, open);
                (p.x, p.y)
            });
            let (xs, ys): (Vec<_>, Vec<_>) = line.unzip();
            let smooth = Polynomial::fit(&xs, &ys, 3);
            let off = xs.iter().zip(&ys).map(|(&x, y)| (y - smooth.at(x)).abs());
            off.fold(0.0, f64::max)
        };
        let [shut, drawn] = [0.0, 1.0].map(bends);
        assert!(shut < 0.2 && drawn > 4.0 * shut, "{shut} {drawn}");
    }

    #[test]
    fn lines_over_a_lash_and_its_wing_do_not_bend_the_line_through_it() {
        let lash = |more: bool| {
            let image = Rgba8::from_fn(60, 100, |y, x| {
                let bow = 20 + (x.abs_diff(45) / 6).pow(2) / 3;
                let line = more && y == bow - 9 && x < 60;
                let wing = more && x > 80 && y > bow;
                let on = x >= 10 && (bow..bow + 6).contains(&y) || line || wing;
                [60, 40, 40, if on { 255 } else { 0 }]
            });
            Layer::new("eyelash-l", [0.0, 0.0, 100.0, 60.0], image)
        };
        let row = |lash: &Layer, x: f64| {
            let places = stroke(lash).into_iter().filter(|p| p.x == x);
            median(&places.map(|p| p.y).collect::<Vec<_>>())
        };
        let [plain, drawn] = [false, true].map(lash);
        assert!(stroke(&drawn).iter().all(|p| p.x > 10.0));
        for x in 10..100 {
            let x = f64::from(x) + 0.5;
            let off = row(&drawn, x) - row(&plain, x);
            assert!((0.0..=3.0).contains(&off), "{off} at {x}");
        }
        assert!(stroke(&Layer::new("eyelash-l", [0.0; 4], Rgba8::new(4, 4, [0; 4]))).is_empty());
    }

    #[test]
    fn an_eye_or_a_brow_with_little_paint_is_left_as_it_is_drawn() {
        let head = head(20.0).0;
        let whole = drawn(&head).layers;
        // Only the paint of a layer from the share `from` of its width on.
        let cut = |tag: &str, from: f64| {
            let mut layers = whole.clone();
            for layer in layers.iter_mut().filter(|layer| layer.tag == tag) {
                let points: Vec<_> = layer.solid_points(0.5).iter().map(|p| p.x).collect();
                let start = quantile(&points, from);
                layer.repaint(layer.image.like(|(y, x)| {
                    let [r, g, b, a] = layer.image[(y, x)];
                    [r, g, b, if layer.centre(y, x).x < start { 0 } else { a }]
                }));
            }
            read(&head, &Stack::new(dvec2(300.0, 400.0), layers))
        };
        let uncut = cut("", 0.0).unwrap();
        for from in [0.8, 0.999, 1.1] {
            for tag in ["eyelash-r", "eyelash-l"] {
                let pair = cut(tag, from).unwrap();
                for (now, before) in pair.drawn.iter().zip(&uncut.drawn) {
                    let share = now.width() / before.width();
                    assert!((0.8..1.25).contains(&share), "{tag} {from} {share}");
                }
            }
            assert!(cut("irides-l", from).is_none(), "{from}");
            assert!(cut("eyebrow-l", from).is_some(), "{from}");
        }
        // Hair leaves more than half of it in view.
        assert!(cut("eyelash-l", 0.35).is_none());
    }

    #[test]
    fn eyes_drawn_to_look_at_the_viewer_do_and_others_look_aside() {
        for yaw in [-20.0, 20.0] {
            let mut head = head(yaw).0;
            head.pair = None;
            assert!(head.ahead(true, 0.16).is_none());
            head.pair = read(&head, &drawn(&head));
            let ahead = [false, true].map(|right| head.ahead(right, 0.16).unwrap());
            // Each is a mirror image of the other, and both look one way.
            let [left, right] = ahead.map(|(course, _)| course);
            assert!((left.at + right.at).abs() < 0.1 * right.reach, "{ahead:?}");
            assert_eq!(ahead[0].1, ahead[1].1);
        }
    }
}

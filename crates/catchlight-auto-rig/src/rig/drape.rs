//! How hair goes along with a shoulder that lifts. Hair does not shrink, so as
//! the body comes up under a lock, that slides over the clothes, is pressed
//! together no more than a little anywhere, and bows out to the side. One that
//! hangs far down is pulled straight by its weight and does not bow.
//!
//! Lengths are in face heights unless they say otherwise.

use std::f64::consts::TAU;

use glam::{DVec2, DVec3, dvec2, dvec3};

use super::frame::Anchors;
use super::hair;
use super::layers::{Layer, SOLID, Stack};
use super::tuck::{CELLS, Far, passes};
use crate::ops::math::smoothstep;
use crate::ops::par;

/// How far above the body the hair that lies on it hangs freely again.
const HANGS: f64 = 0.7;
/// How far below the top of the clothes hair has to reach to rest on them. Hair
/// that ends at the shoulders hangs clear of them.
const LOW: f64 = 0.25;
/// How much of its way hair that lies well inside of the body slides, and how
/// far inside that is.
const SLIDES: f64 = 0.4;
const INSIDE: f64 = 0.3;
/// How far a lock bows out. At about 0.75 it would keep all of its length, but
/// curls that bow so far look like springs.
const BOWS: f64 = 0.3;
/// How far below the edge of the body the bow begins.
const BELOW: f64 = 0.25;
/// How far a lock may hang down the body before its weight pulls it straight,
/// and how far one hangs that does not bow at all.
const HEAVY: [f64; 2] = [0.5, 1.0];
/// How far hair has to go on before the body to lie there.
const LIES: f64 = 0.1;
/// How far beside a lock hair counts as part of it.
const WIDE: f64 = 0.12;

/// What the body does to the hair above it, by columns of the drawing.
#[derive(Debug, Clone)]
struct Edge {
    step: f64,
    /// Where the body begins, in pixels; whether it does; and how straight its
    /// weight pulls the hair there.
    columns: Vec<DVec3>,
}

impl Edge {
    /// Nothing below `low`, in pixels, counts as the edge.
    fn of(hair: &[&Layer], body: &[&Layer], stack: &Stack, a: &Anchors, low: f64) -> Self {
        let tall = a.face.h();
        let step = tall / CELLS;
        let [wide, high] = [stack.world.x, stack.world.y].map(|size| (size / step).ceil() as usize);
        let place = |x: usize, y: usize| dvec2(x as f64 + 0.5, y as f64 + 0.5) * step;
        let clothes = body.iter().filter(|layer| !is_neck(layer));
        let clothes: Vec<_> = clothes.collect();
        let shows = |layer: &Layer, p: DVec2| layer.sample(p) > 0.5;
        let columns: Vec<usize> = (0..wide).collect();
        let tops = par::map(&columns, |&x| {
            let mut rows = (0..high).map(|y| place(x, y));
            rows.find(|&p| clothes.iter().any(|layer| shows(layer, p)))
                .map(|p| p.y.min(low))
        });
        let near = |x: usize| {
            let clothed = (0..wide).filter(|&other| tops[other].is_some());
            tops[clothed.min_by_key(|other| other.abs_diff(x))?]
        };
        let reach = par::map(&columns, |&x| {
            let top = near(x)?;
            // How far the lowest hair goes on, before the clothes and behind.
            let mut ends = [0.0_f64; 2];
            for p in (0..high).map(|y| place(x, y)).filter(|p| p.y > top) {
                let over = clothes.iter().filter(|layer| shows(layer, p));
                let over = over.map(|layer| layer.rank).max();
                for layer in hair.iter().filter(|layer| shows(layer, p)) {
                    let behind = over.is_none_or(|over| layer.rank < over);
                    ends[usize::from(behind)] = (p.y - top) / tall;
                }
            }
            Some((top, ends))
        });
        let about = (WIDE * CELLS) as usize;
        let columns = (0..wide).map(|x| {
            let top = reach[x].map_or(low, |(top, _)| top);
            let beside = &reach[x.saturating_sub(about)..(x + about + 1).min(wide)];
            let [before, behind] = [0, 1].map(|side| {
                let ends = beside.iter().flatten().map(|(_, ends)| ends[side]);
                ends.fold(0.0, f64::max)
            });
            // Where no lock lies before the body, it goes by the hair behind.
            let hangs = if before > LIES { before } else { behind };
            let taut = smoothstep((hangs - HEAVY[0]) / (HEAVY[1] - HEAVY[0]));
            dvec3(top, f64::from(u8::from(tops[x].is_some())), taut)
        });
        Self {
            step,
            columns: softened(columns.collect()),
        }
    }

    fn at(&self, x: f64) -> DVec3 {
        let last = self.columns.len() - 1;
        let at = (x / self.step - 0.5).clamp(0.0, last as f64);
        let from = at as usize;
        self.columns[from].lerp(self.columns[(from + 1).min(last)], at.fract())
    }
}

fn is_neck(layer: &Layer) -> bool {
    matches!(&*layer.tag, "neck" | "collar-back")
}

/// Evened out over about a fifth of a face height to each side.
fn softened(mut columns: Vec<DVec3>) -> Vec<DVec3> {
    const REACH: isize = 4;
    for _ in 0..3 {
        let last = columns.len() as isize - 1;
        let evened = (0..=last).map(|x| {
            let near = (x - REACH..=x + REACH).map(|x| columns[x.clamp(0, last) as usize]);
            near.sum::<DVec3>() / (2 * REACH + 1) as f64
        });
        columns = evened.collect();
    }
    columns
}

/// How long hair drapes over the body.
#[derive(Debug, Clone)]
pub struct Drape {
    tall: f64,
    /// From hair that lies on the body or ends at it, and from places on hair
    /// that are off the body.
    lies: Option<Far>,
    off: Option<Far>,
    edge: Edge,
}

impl Drape {
    /// None is long enough if all of `hair` ends at the shoulders, of which the
    /// lower one is at `joint`, in pixels.
    #[must_use]
    pub fn of(hair: &[&Layer], stack: &Stack, a: &Anchors, joint: f64) -> Option<Self> {
        let tall = a.face.h();
        let low = a.shoulder_y + LOW * tall;
        let ends = hair.iter().filter_map(|layer| layer.bbox(SOLID));
        if ends.map(|bounds| bounds.y1).fold(low, f64::max) <= low {
            return None;
        }
        let mut body = hair::body(stack);
        body.retain(|layer| layer.opacity > 0.0 && !passes(layer));
        let under = |p: DVec2| {
            let under = body.iter().filter(|under| under.sample(p) > 0.5);
            under.map(|under| under.rank).max()
        };
        // A lock that goes behind a shoulder can be painted in front of it and
        // end at its edge.
        let around = [(0.0, 0.0), (0.0, 1.0), (0.0, 2.0), (-2.0, 0.0), (2.0, 0.0)];
        let lies = Far::of(hair, a, HANGS * tall, |p, cell| {
            let under = around.map(|(x, y)| under(p + dvec2(x, y) * cell));
            let under = under.into_iter().flatten().min();
            under.is_some_and(|under| {
                let mut over = hair.iter().filter(|layer| layer.rank > under);
                over.any(|layer| layer.sample(p) > 0.5)
            })
        });
        let edge = joint.max(a.shoulder_y) + 0.05 * tall;
        Some(Self {
            tall,
            lies,
            off: Far::of(hair, a, INSIDE * tall, |p, _| under(p).is_none()),
            edge: Edge::of(hair, &body, stack, a, edge),
        })
    }

    /// How firmly the body holds each place on hair, from 0 where it hangs from
    /// the head to 1 where it lies at the edge of the body.
    #[must_use]
    pub fn share(&self, p: DVec2) -> f64 {
        let lies = self.lies.as_ref();
        let inside = self.off.as_ref().map_or(1.0, |off| smoothstep(off.at(p)));
        lies.map_or(0.0, |far| 1.0 - smoothstep(far.at(p))) * (1.0 - SLIDES * inside)
    }

    /// How far a place on hair bows out as the body there comes up by `rise`, in
    /// pixels.
    #[must_use]
    pub fn bow(&self, p: DVec2, rise: f64, behind: bool) -> f64 {
        let edge = self.edge.at(p.x);
        let below = if behind { 0.0 } else { BELOW };
        let up = ((edge.x - p.y) / self.tall + below) / (HANGS + below);
        let up = up.clamp(0.0, 1.0);
        // Bends no more in one place than in another, as a lock has few rows.
        let arch = 0.5 - 0.5 * (TAU * up).cos();
        BOWS * (rise.max(0.0) * HANGS * self.tall).sqrt() * arch * edge.y * (1.0 - edge.z)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::build::tests::solid;
    use crate::rig::frame::measure;
    use crate::rig::frame::tests::portrait;

    /// Hair behind the head and a lock before it, down to these heights. The
    /// clothes begin at 180.
    fn drape(back: f64, front: f64) -> Option<Drape> {
        let mut layers = portrait().layers;
        layers[0] = solid("back hair", [85.0, 20.0, 130.0, back - 20.0]);
        layers.push(solid("front hair", [95.0, 20.0, 20.0, front - 20.0]));
        let stack = Stack::new(portrait().world, layers);
        let hair = ["back hair", "front hair"].map(|tag| stack.get(tag).unwrap());
        Drape::of(&hair, &stack, &measure(&stack).unwrap(), 185.0)
    }

    #[test]
    fn a_lock_that_ends_at_the_edge_of_the_clothes_rests_on_them() {
        assert!(drape(175.0, 179.0).is_none());
        let drape = drape(250.0, 179.0).unwrap();
        let share = |y| drape.share(dvec2(105.0, y));
        assert!(share(177.0) > 0.9 && share(80.0) == 0.0);
        assert!((0.1..0.9).contains(&share(140.0)), "{}", share(140.0));
    }

    #[test]
    fn a_lock_bows_out_to_keep_its_length_unless_its_weight_pulls_it_straight() {
        const RISE: f64 = 19.0;
        let kept = |front: f64, bows: f64| {
            let drape = drape(250.0, front).unwrap();
            let line = (90..=180).map(|y| {
                let p = dvec2(105.0, f64::from(y));
                let up = p - DVec2::Y * RISE * drape.share(p);
                up - DVec2::X * bows * drape.bow(p, RISE, false)
            });
            let line: Vec<_> = line.collect();
            line.windows(2).map(|p| p[0].distance(p[1])).sum::<f64>() / 90.0
        };
        let [pressed, bowed] = [0.0, 1.0].map(|bows| kept(230.0, bows));
        assert!(bowed > pressed + 0.02, "{bowed} after {pressed}");
        let [pressed, heavy] = [0.0, 1.0].map(|bows| kept(320.0, bows));
        assert!(heavy < pressed + 0.003, "{heavy} after {pressed}");
    }
}

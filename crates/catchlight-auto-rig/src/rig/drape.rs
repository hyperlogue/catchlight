//! How hair goes along with a shoulder that lifts. Hair does not shrink, so as
//! the body comes up under a lock, that slides over the clothes, is pressed
//! together no more than a little anywhere, and bows out to the side. One that
//! hangs far down is pulled straight by its weight, and the body slides up under
//! it.
//!
//! Lengths are in face heights unless they say otherwise.

use std::collections::BTreeMap;
use std::f64::consts::TAU;

use glam::{DVec2, DVec4, dvec2, dvec4};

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
const HEAVY: [f64; 2] = [0.75, 0.95];
/// How far hair has to go on before the body to lie there.
const LIES: f64 = 0.1;
/// How far beside a lock hair counts as part of it.
const WIDE: f64 = 0.12;

/// How straight its weight pulls a lock that hangs so far down the body.
fn taut(hangs: f64) -> f64 {
    smoothstep((hangs - HEAVY[0]) / (HEAVY[1] - HEAVY[0]))
}

/// What the body does to the hair above it, by columns of the drawing.
#[derive(Debug, Clone)]
struct Edge {
    step: f64,
    /// Where the body begins, in pixels; whether it does; how straight its
    /// weight pulls the hair there; and how far above the body that leaves the
    /// head.
    columns: Vec<DVec4>,
}

impl Edge {
    /// `hangs` tells how far down the body a strand hangs that a piece of hair is
    /// of, and `held` where the head holds hair. Nothing below `low`, in pixels,
    /// counts as the edge.
    fn of(
        hair: &[&Layer],
        hangs: &BTreeMap<String, f64>,
        clothes: &[&Layer],
        stack: &Stack,
        tall: f64,
        held: impl Fn(DVec2) -> bool + Sync,
        low: f64,
    ) -> Self {
        let step = tall / CELLS;
        let [wide, high] = [stack.world.x, stack.world.y].map(|size| (size / step).ceil() as usize);
        let place = |x: usize, y: usize| dvec2(x as f64 + 0.5, y as f64 + 0.5) * step;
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
        // A strand counts whole, as it can hang aslant over many columns.
        let hair = hair.iter().map(|layer| (*layer, hangs.get(&layer.name)));
        let hair: Vec<_> = hair.collect();
        let reach = par::map(&columns, |&x| {
            let top = near(x)?;
            // How far down the hair here hangs, before the clothes and behind.
            let mut ends = [0.0_f64; 2];
            for p in (0..high).map(|y| place(x, y)).filter(|p| p.y > top) {
                let over = clothes.iter().filter(|layer| shows(layer, p));
                let over = over.map(|layer| layer.rank).max();
                for &(layer, hangs) in hair.iter().filter(|(layer, _)| shows(layer, p)) {
                    let behind = over.is_none_or(|over| layer.rank < over);
                    let end = &mut ends[usize::from(behind)];
                    *end = end.max(hangs.copied().unwrap_or((p.y - top) / tall));
                }
            }
            let mut above = (0..high).rev().map(|y| place(x, y));
            let held = above.find(|&p| p.y <= top && held(p));
            let free = held.map_or(HANGS, |p| ((top - p.y) / tall).min(HANGS));
            Some((top, ends, free))
        });
        let about = (WIDE * CELLS) as usize;
        let columns = (0..wide).map(|x| {
            let top = reach[x].map_or(low, |(top, ..)| top);
            let beside = &reach[x.saturating_sub(about)..(x + about + 1).min(wide)];
            let [before, behind] = [0, 1].map(|side| {
                let ends = beside.iter().flatten().map(|(_, ends, _)| ends[side]);
                ends.fold(0.0, f64::max)
            });
            let free = beside.iter().flatten().map(|(.., free)| *free);
            // Where no lock lies before the body, it goes by the hair behind.
            let hangs = if before > LIES { before } else { behind };
            let begins = f64::from(u8::from(tops[x].is_some()));
            dvec4(top, begins, taut(hangs), free.fold(HANGS, f64::min))
        });
        Self {
            step,
            columns: softened(columns.collect()),
        }
    }

    fn at(&self, x: f64) -> DVec4 {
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
fn softened(mut columns: Vec<DVec4>) -> Vec<DVec4> {
    const REACH: isize = 4;
    for _ in 0..3 {
        let last = columns.len() as isize - 1;
        let evened = (0..=last).map(|x| {
            let near = (x - REACH..=x + REACH).map(|x| columns[x.clamp(0, last) as usize]);
            near.sum::<DVec4>() / (2 * REACH + 1) as f64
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
    /// How far down the body the strand hangs that each piece of hair is of.
    hangs: BTreeMap<String, f64>,
}

impl Drape {
    /// `strands` are the names of the pieces of `hair` that each strand has. None
    /// is long enough if all of it ends at the shoulders, of which the lower one
    /// is at `joint`, in pixels.
    #[must_use]
    pub fn of(
        hair: &[&Layer],
        strands: &[&[String]],
        stack: &Stack,
        a: &Anchors,
        joint: f64,
    ) -> Option<Self> {
        let tall = a.face.h();
        let low = a.shoulder_y + LOW * tall;
        let ends = hair.iter().filter_map(|layer| layer.bbox(SOLID));
        if ends.map(|bounds| bounds.y1).fold(low, f64::max) <= low {
            return None;
        }
        let hangs = strands.iter().flat_map(|pieces| {
            let ends = pieces
                .iter()
                .filter_map(|name| stack.piece(name)?.bbox(SOLID));
            let end = ends
                .map(|bounds| bounds.y1)
                .fold(f64::NEG_INFINITY, f64::max);
            let hangs = (end - a.shoulder_y) / tall;
            pieces.iter().map(move |name| (name.clone(), hangs))
        });
        let hangs = hangs.collect();
        let mut body = hair::body(stack);
        body.retain(|layer| layer.opacity > 0.0 && !passes(layer));
        let head = hair::face_and_ears(stack);
        let top = |of: &[&Layer], p: DVec2| {
            let shown = of.iter().filter(|layer| layer.sample(p) > 0.5);
            shown.map(|layer| layer.rank).max()
        };
        // Hair before the face does not lie on a collar that goes on behind that.
        let under = |p| top(&body, p).filter(|&rank| top(&head, p).is_none_or(|head| head < rank));
        let over = |p: DVec2, rank| {
            let mut over = hair.iter().filter(|layer| layer.rank > rank);
            over.any(|layer| layer.sample(p) > 0.5)
        };
        // A lock that goes behind a shoulder can be painted in front of it and
        // end at its edge.
        let around = [(0.0, 0.0), (0.0, 1.0), (0.0, 2.0), (-2.0, 0.0), (2.0, 0.0)];
        let lies = Far::of(hair, a, HANGS * tall, |p, cell| {
            let under = around.map(|(x, y)| under(p + dvec2(x, y) * cell));
            let under = under.into_iter().flatten().min();
            under.is_some_and(|under| over(p, under))
        });
        let off = Far::of(hair, a, INSIDE * tall, |p, _| under(p).is_none());
        let held = |p| top(&head, p).is_some_and(|head| over(p, head));
        let clothes: Vec<_> = body
            .iter()
            .copied()
            .filter(|layer| !is_neck(layer))
            .collect();
        let edge = joint.max(a.shoulder_y) + 0.05 * tall;
        Some(Self {
            tall,
            lies,
            off,
            edge: Edge::of(hair, &hangs, &clothes, stack, tall, held, edge),
            hangs,
        })
    }

    /// The piece of hair called `name`, which hangs before the head or `behind`
    /// it.
    #[must_use]
    pub fn lock(&self, name: &str, behind: bool) -> Lock<'_> {
        let hangs = self.hangs.get(name).filter(|&&hangs| hangs > LIES);
        Lock {
            drape: self,
            taut: hangs.map(|&hangs| taut(hangs)),
            behind,
        }
    }
}

/// How the body moves a piece of hair.
#[derive(Debug, Clone, Copy)]
pub struct Lock<'a> {
    drape: &'a Drape,
    /// How straight its weight pulls it. Hair that ends above the body, or was not
    /// cut into strands, goes by the hair around it.
    taut: Option<f64>,
    behind: bool,
}

impl Lock<'_> {
    /// How firmly the body holds a place on it, across and up: from 0 where it
    /// hangs from the head to 1 where it lies at the edge of the body. Nothing
    /// takes it aside where it lies on the head. The body slides up under hair
    /// that its weight pulls straight, which only goes aside with what it covers.
    #[must_use]
    pub fn share(&self, p: DVec2) -> DVec2 {
        let Drape {
            tall, lies, off, ..
        } = self.drape;
        let inside = off.as_ref().map_or(1.0, |off| smoothstep(off.at(p)));
        let near = lies.as_ref().map_or(0.0, |far| 1.0 - smoothstep(far.at(p)));
        let [edge, _, taut, free] = self.drape.edge.at(p.x).to_array();
        let loose = 1.0 - self.taut.unwrap_or(taut);
        let above = ((edge - p.y) / (free * tall).max(1.0)).max(0.0);
        let aside = near.min(1.0 - smoothstep(above)) * if self.behind { loose } else { 1.0 };
        dvec2(aside, near * loose) * (1.0 - SLIDES * inside)
    }

    /// How far a place on it bows out as the body there comes up by `rise`, in
    /// pixels. It bows no more than the hair around it.
    #[must_use]
    pub fn bow(&self, p: DVec2, rise: f64) -> f64 {
        let tall = self.drape.tall;
        let [edge, begins, taut, free] = self.drape.edge.at(p.x).to_array();
        let below = if self.behind { 0.0 } else { BELOW };
        let up = ((edge - p.y) / tall + below) / (free + below);
        // Bends no more in one place than in another, as a lock has few rows.
        let arch = 0.5 - 0.5 * (TAU * up.clamp(0.0, 1.0)).cos();
        let full = BOWS * (rise.max(0.0) * HANGS * tall).sqrt() * free / HANGS;
        full * arch * begins * (1.0 - self.taut.unwrap_or(taut).max(taut))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::build::tests::solid;
    use crate::rig::frame::measure;
    use crate::rig::frame::tests::portrait;
    use crate::rig::layers::HairPiece;

    const RISE: f64 = 19.0;

    /// The clothes of this figure begin at 180, and its chin ends at 160.
    fn draped(layers: Vec<Layer>, strands: &[&[&str]]) -> Option<Drape> {
        let strands = strands
            .iter()
            .map(|pieces| pieces.iter().map(|&name| name.to_owned()).collect());
        let strands: Vec<Vec<String>> = strands.collect();
        let strands: Vec<_> = strands.iter().map(Vec::as_slice).collect();
        let stack = Stack::new(portrait().world, layers);
        let hair = stack.layers.iter();
        let hair: Vec<_> = hair.filter(|l| HairPiece::of(l).is_some()).collect();
        Drape::of(&hair, &strands, &stack, &measure(&stack).unwrap(), 185.0)
    }

    /// A piece of a strand of front hair.
    fn piece(name: &str, place: [f64; 4]) -> Layer {
        Layer {
            tag: "front hair".to_owned(),
            ..solid(name, place)
        }
    }

    /// Hair behind the head, and a lock beside the face, down to these heights.
    fn drape(back: f64, front: f64) -> Option<Drape> {
        let mut layers = portrait().layers;
        layers.retain(|layer| !matches!(&*layer.tag, "back hair" | "torso"));
        layers.insert(0, solid("back hair", [70.0, 20.0, 160.0, back - 20.0]));
        layers.push(solid("torso", [60.0, 180.0, 180.0, 160.0]));
        layers.push(solid("front hair", [76.0, 20.0, 20.0, front - 20.0]));
        draped(layers, &[])
    }

    #[test]
    fn a_lock_that_ends_at_the_edge_of_the_clothes_rests_on_them() {
        assert!(drape(175.0, 179.0).is_none());
        let drape = drape(250.0, 179.0).unwrap();
        let lock = drape.lock("front hair", false);
        let share = |y| lock.share(dvec2(86.0, y)).y;
        assert!(share(177.0) > 0.9 && share(80.0) == 0.0);
        assert!((0.1..0.9).contains(&share(140.0)), "{}", share(140.0));
    }

    #[test]
    fn a_lock_bows_out_to_keep_its_length_unless_its_weight_pulls_it_straight() {
        let kept = |front: f64, bows: f64| {
            let drape = drape(250.0, front).unwrap();
            let lock = drape.lock("front hair", false);
            let line = (90..=180).map(|y| {
                let p = dvec2(86.0, f64::from(y));
                let up = p - DVec2::Y * RISE * lock.share(p).y;
                up - DVec2::X * bows * lock.bow(p, RISE)
            });
            let line: Vec<_> = line.collect();
            line.windows(2).map(|p| p[0].distance(p[1])).sum::<f64>() / 90.0
        };
        let [pressed, bowed] = [0.0, 1.0].map(|bows| kept(230.0, bows));
        assert!(bowed > pressed + 0.02, "{bowed} after {pressed}");
        let [pressed, bowed] = [0.0, 1.0].map(|bows| kept(320.0, bows));
        assert!(pressed > 0.95, "{pressed}");
        assert!(bowed < pressed + 0.003, "{bowed} after {pressed}");
    }

    #[test]
    fn nothing_moves_hair_aside_or_bows_it_where_it_lies_on_the_head() {
        let mut layers = portrait().layers;
        layers.push(solid("front hair", [95.0, 20.0, 20.0, 210.0]));
        let drape = draped(layers, &[]).unwrap();
        let lock = drape.lock("front hair", false);
        let cheek = dvec2(105.0, 130.0);
        let share = lock.share(cheek);
        assert!(share.x < 0.01 && share.y > 0.2, "{share}");
        assert!(lock.bow(cheek, RISE) < 0.1);
        let edge = dvec2(105.0, 177.0);
        assert!(lock.share(edge).x > 0.9 && lock.bow(edge, RISE) > 1.0);
    }

    #[test]
    fn hair_over_the_face_does_not_lie_on_a_collar_behind_that() {
        let mut layers = portrait().layers;
        layers.insert(1, solid("collar-back", [138.0, 70.0, 24.0, 120.0]));
        layers.push(solid("front hair", [140.0, 20.0, 12.0, 220.0]));
        let drape = draped(layers, &[]).unwrap();
        let lock = drape.lock("front hair", false);
        let share = |y| lock.share(dvec2(146.0, y)).y;
        assert!(share(80.0) < 0.05, "{}", share(80.0));
        assert!(share(170.0) > 0.8, "{}", share(170.0));
    }

    #[test]
    fn a_strand_weighs_as_much_as_it_is_long_however_aslant_it_hangs() {
        const STRAND: [&str; 2] = ["front hair strand 1", "front hair strand 1 under"];
        let edge = |end: f64| {
            let mut layers = portrait().layers;
            layers.push(piece(STRAND[0], [100.0, 20.0, 12.0, 170.0]));
            layers.push(piece(STRAND[1], [50.0, 190.0, 12.0, end - 190.0]));
            let drape = draped(layers, &[&STRAND]).unwrap();
            let p = dvec2(106.0, 177.0);
            let [lock, behind] = [false, true].map(|behind| drape.lock(STRAND[0], behind));
            (lock.share(p), behind.share(p), lock.bow(p, RISE))
        };
        let (share, _, bow) = edge(240.0);
        assert!(share.min_element() > 0.9 && bow > 1.0, "{share} {bow}");
        // It only goes aside with the clothes that it covers.
        let (share, behind, bow) = edge(320.0);
        assert!(share.x > 0.9 && share.y < 0.01, "{share}");
        assert!(behind.max_element() < 0.01 && bow < 0.1, "{behind} {bow}");
    }

    #[test]
    fn a_light_lock_beside_straight_hair_rises_but_does_not_bow() {
        const STRANDS: [&str; 2] = ["front hair strand 1", "front hair strand 2"];
        let light = |beside: f64| {
            let mut layers = portrait().layers;
            layers.push(piece(STRANDS[0], [100.0, 20.0, 12.0, beside - 20.0]));
            layers.push(piece(STRANDS[1], [110.0, 20.0, 8.0, 220.0]));
            let drape = draped(layers, &[&STRANDS[..1], &STRANDS[1..]]).unwrap();
            let p = dvec2(114.0, 177.0);
            let lock = drape.lock(STRANDS[1], false);
            (lock.share(p).y, lock.bow(p, RISE))
        };
        let [(share, bow), (still, straight)] = [240.0, 320.0].map(light);
        assert!(share > 0.9 && still > 0.9, "{share} {still}");
        assert!(straight < 0.3 * bow, "{straight} {bow}");
    }

    #[test]
    fn a_lock_that_ends_above_the_body_moves_like_the_hair_around_it() {
        let tip = |beside: f64| {
            let strand = ["front hair strand 1"];
            let mut layers = portrait().layers;
            layers.push(piece(strand[0], [100.0, 20.0, 12.0, beside - 20.0]));
            layers.push(piece("front hair strand 2", [110.0, 20.0, 8.0, 150.0]));
            let drape = draped(layers, &[&strand]).unwrap();
            let lock = drape.lock("front hair strand 2", false);
            lock.share(dvec2(114.0, 168.0)).y
        };
        let [light, heavy] = [240.0, 320.0].map(tip);
        assert!(light > 0.8 && heavy < 0.3, "{light} {heavy}");
    }
}

//! How firmly the clothes hold hair as the head tilts. What they hide stays
//! there, and the hair above that gives way. A strand in front of them that
//! touches such hair is held along with it, so that the two stay together.
//!
//! And how firmly the body holds the hair that lies on it as a shoulder lifts.

use std::collections::BTreeMap;
use std::sync::Arc;

use glam::{DVec2, dvec2};

use super::frame::Anchors;
use super::hair::{self, Seam, Share, Side};
use super::layers::{Layer, Rect, SOLID, Stack};
use crate::grid::{Grid, Mask};
use crate::ops::filter::Edge;
use crate::ops::math::smoothstep;
use crate::ops::sample;

/// How far above the clothes the hair behind them moves freely again, in face
/// heights, and how much sooner to the side, where it ends free.
const GIVE: f64 = 0.5;
const ASIDE: f64 = 2.0;
/// Cells to a face height.
const CELLS: f64 = 40.0;
/// How much nearer to the clothes a touch has to bring a strand to count.
const NEARER: f64 = 0.01;

/// How far above the body the hair that lies on it hangs freely again, in face
/// heights.
const HANGS: f64 = 0.35;
/// How far below the top of the clothes hair has to reach to rest on them, in
/// face heights. Hair that ends at the shoulders hangs clear of them.
const LOW: f64 = 0.25;

/// How far each place lies from hair that is held. At 1 nothing holds it.
#[derive(Debug, Clone)]
struct Far {
    origin: DVec2,
    cell: DVec2,
    far: Grid<f64>,
}

impl Far {
    /// `held` tells of a place on `hair`, and of the size of a cell there,
    /// whether hair is held. That lets go of it over `give`.
    fn of(
        hair: &[&Layer],
        a: &Anchors,
        give: f64,
        held: impl Fn(DVec2, DVec2) -> bool + Sync,
    ) -> Option<Self> {
        let place = Rect::union_all(hair.iter().map(|layer| layer.bbox(SOLID)))?;
        let step = a.face.h() / CELLS;
        let cell = dvec2(step / ASIDE, step);
        let origin = dvec2(place.x0, place.y0) - give;
        let size = (dvec2(place.w(), place.h()) + 2.0 * give) / cell;
        let held = Mask::from_fn(size.y.ceil() as usize, size.x.ceil() as usize, |y, x| {
            held(origin + dvec2(x as f64 + 0.5, y as f64 + 0.5) * cell, cell)
        });
        held.any().then(|| Self {
            origin,
            cell,
            far: sample::distance(&held.not()).map(|far| far * step / give),
        })
    }

    fn at(&self, p: DVec2) -> f64 {
        let at = (p - self.origin) / self.cell - 0.5;
        sample::at(&self.far, at.y, at.x, Edge::Nearest)
    }
}

/// Where long hair lies on the body or ends at it. The body takes it along.
#[derive(Debug, Clone)]
pub struct Rests(Option<Far>);

impl Rests {
    /// Where `hair` does. None is long enough if it all ends at the shoulders.
    #[must_use]
    pub fn of(hair: &[&Layer], stack: &Stack, a: &Anchors) -> Option<Self> {
        let low = a.shoulder_y + LOW * a.face.h();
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
        Some(Self(Far::of(hair, a, HANGS * a.face.h(), |p, cell| {
            let under = around.map(|(x, y)| under(p + dvec2(x, y) * cell));
            let under = under.into_iter().flatten().min();
            under.is_some_and(|under| {
                let mut over = hair.iter().filter(|layer| layer.rank > under);
                over.any(|layer| layer.sample(p) > 0.5)
            })
        })))
    }

    /// How firmly the body holds each place on hair, from 0 where it hangs from
    /// the head to 1 where it lies on the body.
    #[must_use]
    pub fn share(&self, p: DVec2) -> f64 {
        self.0
            .as_ref()
            .map_or(0.0, |far| 1.0 - smoothstep(far.at(p)))
    }
}

/// What the clothes hold.
#[derive(Debug, Clone)]
pub struct Tuck {
    /// From hair that the clothes hide.
    far: Far,
    give: f64,
    /// Where strands in front touch hair that is held, and how far that lies
    /// from what the clothes hide.
    touched: BTreeMap<String, Vec<(DVec2, f64)>>,
}

impl Tuck {
    /// `hair` is what hangs behind the head or goes behind the clothes.
    #[must_use]
    pub fn of(hair: &[&Layer], stack: &Stack, a: &Anchors) -> Option<Self> {
        let mut clothes = hair::body(stack);
        clothes.retain(|layer| !passes(layer));
        let give = GIVE * a.face.h();
        // Hair is often painted only just past the edge of a collar.
        let around = [DVec2::ZERO, DVec2::X, -DVec2::X, DVec2::Y, -DVec2::Y];
        let far = Far::of(hair, a, give, |p, cell| {
            let over = clothes.iter().filter(|layer| layer.sample(p) > 0.5);
            over.map(|layer| layer.rank).max().is_some_and(|rank| {
                let near =
                    |layer: &Layer| around.iter().any(|by| layer.sample(p + by * cell) > 0.5);
                hair.iter().any(|layer| layer.rank < rank && near(layer))
            })
        })?;
        Some(Self {
            far,
            give,
            touched: BTreeMap::new(),
        })
    }

    /// Holds strands in front where they touch hair that is held, and those that
    /// touch these. `behind` tells which strands hang behind.
    pub fn hold_touching(&mut self, seams: &[&Seam], behind: impl Fn(&str) -> bool) {
        let mut more = true;
        while std::mem::take(&mut more) {
            for Seam { at, sides, parted } in seams {
                for (from, to) in [(0, 1), (1, 0)] {
                    let known = |name| self.touched.get(name).map_or(&[][..], Vec::as_slice);
                    let far = match &sides[from] {
                        Side::Strand(name) if !behind(name) => self.far_on(known(name), *at),
                        Side::Rest { front: true } => continue,
                        Side::Strand(_) | Side::Rest { .. } => self.far.at(*at),
                    };
                    let far = far + parted;
                    let Side::Strand(name) = &sides[to] else {
                        continue;
                    };
                    if far < 1.0 && !behind(name) && far + NEARER < self.far_on(known(name), *at) {
                        let touched = self.touched.entry(name.clone()).or_default();
                        touched.push((*at, far));
                        more = true;
                    }
                }
            }
        }
    }

    /// The distance on a strand in front, by what it has `touched`.
    fn far_on(&self, touched: &[(DVec2, f64)], p: DVec2) -> f64 {
        let far =
            |&(at, far): &(DVec2, f64)| far + ((p - at) * dvec2(ASIDE, 1.0)).length() / self.give;
        touched.iter().map(far).fold(f64::INFINITY, f64::min)
    }

    /// How firmly each place on hair is held, from 0 where it goes along with
    /// the head to 1 where it stays: on the strand in front called `front`, if
    /// anything holds that, or else on what hangs behind.
    pub fn held(&self, front: Option<&str>) -> Option<Share<'_>> {
        let share = |far: f64| 1.0 - smoothstep(far);
        Some(match front {
            None => Arc::new(move |p| share(self.far.at(p))),
            Some(strand) => {
                let touched = self.touched.get(strand)?;
                Arc::new(move |p| share(self.far_on(touched, p)))
            }
        })
    }
}

/// Whether hair behind `layer` moves freely: a hand or a thing before it does
/// not hold it.
fn passes(layer: &Layer) -> bool {
    let tag = layer.motion_tag();
    tag.starts_with("handwear") || matches!(tag, "objects" | "tail" | "wings")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::build::tests::solid;
    use crate::rig::frame::measure;
    use crate::rig::frame::tests::portrait;

    fn stack(more: Layer) -> Stack {
        let mut layers = portrait().layers;
        layers[0] = solid("back hair", [85.0, 20.0, 130.0, 150.0]);
        layers.push(more);
        Stack::new(portrait().world, layers)
    }

    fn tuck(stack: &Stack) -> Option<Tuck> {
        let hair = [stack.get("back hair").unwrap()];
        Tuck::of(&hair, stack, &measure(stack).unwrap())
    }

    #[test]
    fn a_strand_is_held_by_the_hair_it_touches_unless_a_line_parts_them() {
        let clothes = solid("topwear", [80.0, 160.0, 140.0, 100.0]);
        let mut tuck = tuck(&stack(clothes)).unwrap();
        let strand = |name: &str| Side::Strand(name.to_owned());
        let seam = |x, y, sides, parted| Seam {
            at: dvec2(x, y),
            sides,
            parted,
        };
        let back = || Side::Rest { front: false };
        let [low, high] = [dvec2(100.0, 150.0), dvec2(96.0, 135.0)];
        let seams = [
            seam(high.x, high.y, [strand("next"), strand("near")], 0.0),
            seam(low.x, low.y, [strand("near"), back()], 0.0),
            seam(180.0, 150.0, [back(), strand("lined")], 1.0),
            seam(
                150.0,
                150.0,
                [Side::Rest { front: true }, strand("free")],
                0.0,
            ),
        ];
        tuck.hold_touching(&seams.each_ref(), |_| false);
        assert!(tuck.held(Some("lined")).is_none());
        assert!(tuck.held(Some("free")).is_none());
        let held = |strand: Option<&str>, p| tuck.held(strand).unwrap()(p);
        let [near, next] = ["near", "next"].map(Some);
        assert!(held(None, low) > 0.8);
        assert!((held(near, low) - held(None, low)).abs() < 1e-9);
        assert!((held(next, high) - held(near, high)).abs() < 1e-9);
        let above = low - DVec2::Y * 30.0;
        assert!(held(near, above) < held(near, low) - 0.2);
        assert_eq!(held(near, low + DVec2::X * 40.0), 0.0);
    }

    #[test]
    fn a_lock_that_ends_at_the_edge_of_the_clothes_rests_on_them() {
        let rests = |length: f64| {
            let mut layers = portrait().layers;
            layers[0] = solid("back hair", [85.0, 20.0, 130.0, length]);
            layers.push(solid("front hair", [95.0, 20.0, 20.0, 159.0]));
            let stack = Stack::new(portrait().world, layers);
            let hair = ["back hair", "front hair"].map(|tag| stack.get(tag).unwrap());
            Rests::of(&hair, &stack, &measure(&stack).unwrap())
        };
        assert!(rests(155.0).is_none());
        let rests = rests(230.0).unwrap();
        let share = |y| rests.share(dvec2(105.0, y));
        assert!(share(177.0) > 0.9 && share(100.0) == 0.0);
        assert!((0.1..0.9).contains(&share(155.0)), "{}", share(155.0));
    }

    #[test]
    fn only_clothes_hold_the_hair_behind_them() {
        for (tag, holds) in [("topwear", true), ("objects", false), ("handwear-l", false)] {
            let over = solid(tag, [100.0, 60.0, 40.0, 60.0]);
            assert_eq!(tuck(&stack(over)).is_some(), holds, "{tag}");
        }
    }
}

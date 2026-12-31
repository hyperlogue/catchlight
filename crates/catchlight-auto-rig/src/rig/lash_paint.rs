//! The lash of a shut eye, drawn in the colours of the open one: a stroke that
//! swells and runs out to both ends, with a fin for each flick that stands off the
//! open lash. They hang from it, and stand on it in a smile.

use glam::{DVec2, Vec2, dvec2, vec2};

use super::frame::{Anchors, Eye, Roll, SIDES};
use super::ink::{self, bend};
use super::lash::{Closure, Stroke};
use super::layers::{Layer, Rect, Stack};
use crate::grid::Grid;
use crate::ops::color::luma;
use crate::ops::filter::{Edge, gaussian_1d};
use crate::ops::math::{median_rgb, percentile_f32};
use crate::ops::sample::{self, spread};

/// The kind of the stroke, and those of the fins that hang from it and that stand
/// on it in a smile.
pub const SHUT: &str = "eyelash-shut";
pub const FINS: [&str; 2] = ["eyelash-shut-below", "eyelash-shut-above"];

/// How much of the open lash, by brightness and in percent, is paint of its own.
const PALEST: f64 = 98.0;
/// How far in from its edges it is free of what it borders on, in pixels of the
/// drawing, and the most that is of its thickness.
const RIM: [f64; 2] = [2.5, 0.25];
/// How far to the other side of grey than most of it paint is that came from the
/// iris behind it, in levels.
const OPPOSITE: f32 = 4.0;

/// How many times as fine as the drawing it is painted, and at least how many
/// texels go into half of its thickness. A smile bends it a lot.
const FINER: [f64; 2] = [2.0, 14.0];
/// Over how much of the lash its paint is evened out, and how much of what it has
/// in between is left.
const EVEN: f64 = 0.09;
const GRAIN: f64 = 0.35;
/// Which part of its paint is the light one, by brightness and in percent.
const LIGHT: [f64; 2] = [72.0, 92.0];
/// How much of that a line on the skin takes on: in the middle, and at the ends,
/// where it runs out over these shares of the lash.
const LIGHTER: [f64; 2] = [0.3, 0.75];
const ENDS: [f64; 2] = [0.22, 0.28];
/// How warm it is at least, as a share of how warm the skin is. A cold grey looks
/// blue there.
const WARMTH: f32 = 0.8;

/// Flicks of the open lash count that are rooted within this share of it. Its
/// ends are split where the first of them is.
const OUTER: [f64; 2] = [0.16, 0.56];
/// Where the first of them is at the latest. One alone farther in is a scrap.
const FIRST: f64 = 0.3;
/// Those that are not this far apart are one.
const APART: f64 = 0.06;
/// How long and how wide a fin is, at least and at most, in widths of the lash.
const LONG: [f64; 2] = [0.04, 0.085];
const WIDE: [f64; 2] = [0.014, 0.03];
/// How far to the outside it reaches for each step off the stroke.
const LEAN: f64 = 1.6;
/// The one that is always there, and splits the outer end above, and how it leans.
const SPLIT: Flick = Flick {
    inward: 0.15,
    long: 0.105,
    wide: 0.02,
};
const SPLIT_LEAN: f64 = 2.6;

/// What an eye with a lash shuts by.
pub fn shutting(stack: &Stack, eye: &Eye, side: &str, roll: &Roll) -> (Closure, Option<Stroke>) {
    let own = |kind: &str| stack.get(&format!("{kind}-{side}"));
    let shown = own("eye-aperture").or_else(|| own("eyewhite"));
    let stroke = own("eyelash")
        .zip(shown)
        .and_then(|(lash, shown)| Stroke::of(lash, shown, roll));
    (Closure::of(eye, stroke.as_ref(), side == "r"), stroke)
}

/// Lays the lash of the shut eye over that of the open one.
pub fn add(stack: &mut Stack, a: &Anchors) {
    let eyes = SIDES.map(|side| {
        let own = stack.get(&format!("{SHUT}-{side}"));
        let eye = a.eyes.get(side).filter(|_| own.is_none())?;
        let (closure, stroke) = shutting(stack, eye, side, &a.roll);
        Some((eye, closure, stroke?))
    });
    let flicks = {
        let drawn = eyes.iter().flatten();
        flicks(drawn.map(|(_, closure, stroke)| (closure, stroke)))
    };
    for (side, (eye, closure, stroke)) in SIDES
        .into_iter()
        .zip(eyes)
        .filter_map(|(side, eye)| Some((side, eye?)))
    {
        let Some(at) = stack.position(&format!("eyelash-{side}")) else {
            continue;
        };
        let skin = skin(stack, eye, &a.roll);
        let Some(paint) = Paint::of(&stack.layers[at], &stroke, skin, &a.roll) else {
            continue;
        };
        let shut = paint.pieces(&closure, &flicks, &a.roll, side);
        stack.edit(|layers| drop(layers.splice(at + 1..at + 1, shut)));
    }
}

/// The colour of the face below an eye.
fn skin(stack: &Stack, eye: &Eye, roll: &Roll) -> Option<[f32; 3]> {
    let face = stack.get("face")?;
    let Rect { x0, y1, .. } = eye.opening;
    let places = (0..24).map(|i| {
        let (across, down) = (f64::from(i % 8) / 7.0, 0.25 + 0.15 * f64::from(i / 8));
        dvec2(x0 + across * eye.opening.w(), y1 + down * eye.opening.h())
    });
    let pixels = places.filter_map(|p| face.pixel(roll.to_canvas(p)));
    let solid: Vec<[f32; 3]> = pixels
        .filter(|pixel| pixel[3] > 230)
        .map(|[r, g, b, _]| [r, g, b].map(f32::from))
        .collect();
    (!solid.is_empty()).then(|| median_rgb(&solid))
}

/// What stands off the lash of an open eye, in widths of the lash.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Flick {
    inward: f64,
    long: f64,
    wide: f64,
}

/// Those of the eye that shows the most of them, for both.
fn flicks<'a>(eyes: impl Iterator<Item = (&'a Closure, &'a Stroke)>) -> Vec<Flick> {
    let found = eyes.map(|(closure, stroke)| {
        let hairs = stroke.hairs.iter().map(|hair| Flick {
            inward: closure.inward(hair.root.x),
            long: hair.root.distance(hair.tip) / closure.width(),
            wide: hair.width / closure.width(),
        });
        let hairs = hairs.filter(|flick| flick.inward < OUTER[1] && flick.long >= LONG[0]);
        let mut flicks: Vec<Flick> = hairs.collect();
        flicks.sort_by(|a, b| a.inward.total_cmp(&b.inward));
        if flicks.first().is_none_or(|first| first.inward > FIRST) {
            flicks.clear();
        }
        for flick in &mut flicks {
            flick.inward = flick.inward.max(OUTER[0]);
            // The farther in, the shorter.
            let most = LONG[1] * (1.0 - 0.6 * (flick.inward - OUTER[0]));
            flick.long = flick.long.min(most);
            flick.wide = flick.wide.clamp(WIDE[0], WIDE[1]);
        }
        flicks.dedup_by(|next, kept| {
            let one = next.inward - kept.inward < APART;
            if one && next.long > kept.long {
                *kept = *next;
            }
            one
        });
        flicks
    });
    let much = |flicks: &Vec<Flick>| flicks.iter().map(|flick| 1.0 + flick.long).sum::<f64>();
    found
        .max_by(|a, b| much(a).total_cmp(&much(b)))
        .unwrap_or_default()
}

/// How far a place of the fins is above and below the stroke.
pub fn off(closure: &Closure, p: DVec2) -> [f64; 2] {
    let [top, bottom] = closure.edges(p.x);
    [(top - p.y).max(0.0), (p.y - bottom).max(0.0)]
}

/// Where a place of the fins is rooted, by which it follows the lids. A fin turns
/// half as far as they do.
pub fn root(closure: &Closure, p: DVec2) -> f64 {
    let [up, down] = off(closure, p);
    p.x - 0.5 * LEAN * closure.outward() * (up + down)
}

/// It leaves the edge of the stroke along it, runs out to a tip and comes back in a
/// hollow, `above` or below the lash of an eye that is `smiling` or not.
fn fin(closure: &Closure, flick: &Flick, lean: f64, [smiling, above]: [bool; 2]) -> Vec<DVec2> {
    let line = closure.line(smiling);
    let place = |inward: f64| line.at(inward.clamp(0.0, 1.0));
    let side = if above { -1.0 } else { 1.0 };
    let edge = |inward: f64| {
        let x = place(inward);
        let half = closure.half() * Closure::taper(inward);
        dvec2(x, line.y(x) + side * half * line.slope(x).hypot(1.0))
    };
    let Flick { inward, long, wide } = *flick;
    let size = long * closure.width();
    let along = DVec2::from_angle(line.slope(place(inward)).atan());
    let (out, off) = (closure.outward() * along, side * along.perp());
    let tip = edge(inward) + size * (lean * out + off) / lean.hypot(1.0);
    let [from, to] = [inward + 0.55 * long + 0.6 * wide, inward - 0.1 * long];
    let leaves = edge(inward - 0.1 * long) + 0.1 * size * off;
    let hollow = edge(to).lerp(tip, 0.4) - size * (0.1 * out + 0.03 * off);
    let within = [to, from].map(|inward| {
        let x = place(inward);
        dvec2(x, line.y(x))
    });
    let fin = bend([edge(from), leaves, tip])
        .chain(bend([tip, hollow, edge(to)]))
        .chain(within);
    // The layer has it where the smile takes it from.
    let from = |q: DVec2| {
        (0..6).fold(q, |p, _| {
            dvec2(q.x, q.y - closure.mood(root(closure, p), 1.0))
        })
    };
    fin.map(|p| if smiling { from(p) } else { p }).collect()
}

/// What the lash of an open eye is painted with, by how far along it from the left
/// and how far down across it, both from 0 to 1.
struct Paint {
    /// Its colours where it is its own paint, and those of the nearest such place
    /// elsewhere.
    tones: Grid<[f32; 3]>,
    /// Places in it, in its texels, from its upper to its lower edge.
    ribs: Vec<[DVec2; 2]>,
    /// The same, evened out along the lash.
    even: [Vec<[f64; 3]>; Self::ROWS],
    light: [f64; 3],
    skin: Option<[f32; 3]>,
    /// Its texels for each pixel of the drawing.
    density: f64,
}

impl Paint {
    const COLUMNS: usize = 81;
    const ROWS: usize = 5;

    fn of(lash: &Layer, stroke: &Stroke, skin: Option<[f32; 3]>, roll: &Roll) -> Option<Self> {
        let ink = lash.alpha.map(|&alpha| if alpha > 0.9 { 1.0 } else { 0.0 });
        let ink = if ink.data().contains(&1.0) {
            ink
        } else {
            lash.alpha.clone()
        };
        let rgb = lash.image.rgb();
        let inked = rgb.data().iter().zip(ink.data());
        let inked = inked.filter(|(_, ink)| **ink > 0.0);
        let inked: Vec<[f32; 3]> = inked.map(|(colour, _)| *colour).collect();
        let bright: Vec<f32> = inked.iter().map(|&colour| luma(colour)).collect();
        // The palest bits of it are of the white that it was cut from.
        let most = percentile_f32(&bright, PALEST);
        let tint = |colour: [f32; 3]| vec2(colour[0], colour[2]) - luma(colour);
        let main = [0, 1].map(|channel| {
            let tints: Vec<f32> = inked.iter().map(|&colour| tint(colour)[channel]).collect();
            percentile_f32(&tints, 50.0)
        });
        let main = Vec2::from(main);
        let main = if main.length() < OPPOSITE {
            Vec2::ZERO
        } else {
            main.normalize()
        };
        let strange = |colour: [f32; 3]| luma(colour) > most || tint(colour).dot(main) < -OPPOSITE;
        let own = rgb.zip(
            &ink,
            |&colour, &ink| {
                if strange(colour) { 0.0 } else { ink }
            },
        );
        let [from, to] = LIGHT.map(|percent| percentile_f32(&bright, percent));
        let light: Vec<[f32; 3]> = inked
            .iter()
            .copied()
            .filter(|&colour| (from..=to).contains(&luma(colour)) && !strange(colour))
            .collect();
        let light = if light.is_empty() { inked } else { light };

        let density = lash.texels_per_unit().max_element();
        let ribs = stroke.ribs(Self::COLUMNS).into_iter().map(|rib| {
            let [upper, lower] = rib.map(|p| lash.to_texel(roll.to_canvas(p)) - 0.5);
            let rim = (RIM[0] / upper.distance(lower).max(1e-6)).min(RIM[1]);
            [upper.lerp(lower, rim), lower.lerp(upper, rim)]
        });
        let mut paint = Self {
            tones: spread(&rgb, &own),
            ribs: ribs.collect(),
            even: Default::default(),
            light: (!light.is_empty())
                .then(|| median_rgb(&light))?
                .map(f64::from),
            skin,
            density,
        };
        paint.even = std::array::from_fn(|row| {
            let down = row as f64 / (Self::ROWS - 1) as f64;
            let columns = (0..Self::COLUMNS).map(|i| i as f64 / (Self::COLUMNS - 1) as f64);
            let drawn: Vec<[f64; 3]> = columns.map(|along| paint.tone(along, down)).collect();
            let channels = [0, 1, 2].map(|c| {
                let channel: Vec<f64> = drawn.iter().map(|tone| tone[c]).collect();
                gaussian_1d(&channel, EVEN * Self::COLUMNS as f64, Edge::Nearest)
            });
            let even = (0..Self::COLUMNS).map(|i| [0, 1, 2].map(|c| channels[c][i]));
            even.collect()
        });
        Some(paint)
    }

    /// As drawn.
    fn tone(&self, along: f64, down: f64) -> [f64; 3] {
        let (from, by) = between(along, Self::COLUMNS);
        let [upper, lower] =
            [0, 1].map(|edge| self.ribs[from][edge].lerp(self.ribs[from + 1][edge], by));
        let at = upper.lerp(lower, down);
        sample::at_rgb(&self.tones, at.y, at.x, Edge::Nearest)
    }

    /// As it is on the skin, where it is not as dark as before the eye and fades
    /// to its light tone at both ends. `outer_left` is where its outer end is.
    fn colour(&self, along: f64, down: f64, outer_left: bool) -> [f64; 3] {
        let (column, right) = between(along, Self::COLUMNS);
        let (row, lower) = between(down, Self::ROWS);
        let mix = |a: f64, b: f64, by: f64| a + (b - a) * by;
        let even = |c: usize| {
            let [a, b] = [row, row + 1].map(|row| {
                let row = &self.even[row];
                mix(row[column][c], row[column + 1][c], right)
            });
            mix(a, b, lower)
        };
        let own = self.tone(along, down);
        let inward = if outer_left { along } else { 1.0 - along };
        let end = (1.0 - inward / ENDS[0]).max(1.0 - (1.0 - inward) / ENDS[1]);
        let share = mix(LIGHTER[0], LIGHTER[1], end.max(0.0));
        let [r, g, b] = std::array::from_fn(|c| {
            let even = even(c);
            mix(even + GRAIN * (own[c] - even), self.light[c], share)
        });
        let Some(skin) = self.skin else {
            return [r, g, b];
        };
        let bright = |colour: [f32; 3]| luma(colour).max(1.0);
        let least = WARMTH * (skin[0] - skin[2]) / bright(skin);
        let bright = f64::from(bright([r, g, b].map(|v| v as f32)));
        let by = 0.5 * (f64::from(least) * bright - (r - b)).max(0.0);
        [r + by, g, b - by]
    }

    /// The pieces of the shut lash of one side: the fins of both kinds, and the
    /// stroke over them.
    fn pieces(&self, closure: &Closure, flicks: &[Flick], roll: &Roll, side: &str) -> Vec<Layer> {
        let line = closure.line(false);
        let [from, to] = [line.at(0.0), line.at(1.0)];
        let stroke = ink::band([from.min(to), from.max(to)], |x| closure.edges(x));
        let split = fin(closure, &SPLIT, SPLIT_LEAN, [false, true]);
        let fins = [false, true].map(|above| {
            let fins = flicks.iter();
            let fins = fins.map(|flick| fin(closure, flick, LEAN, [above; 2]));
            fins.collect::<Vec<_>>()
        });
        let pieces = FINS.into_iter().zip(fins);
        let pieces = pieces.chain([(SHUT, vec![stroke, split])]);
        let pieces = pieces.filter(|(_, outlines)| !outlines.is_empty());
        let filled = |(kind, outlines): (&str, Vec<Vec<DVec2>>)| {
            self.filled(&format!("{kind}-{side}"), &outlines, closure, roll)
        };
        pieces.filter_map(filled).collect()
    }

    fn filled(
        &self,
        name: &str,
        outlines: &[Vec<DVec2>],
        closure: &Closure,
        roll: &Roll,
    ) -> Option<Layer> {
        let line = closure.line(false);
        let outer_left = closure.outward() < 0.0;
        let left = line.at(if outer_left { 0.0 } else { 1.0 });
        let density = (FINER[0] * self.density).max(FINER[1] / closure.half().max(1e-6));
        ink::fill(name, outlines, roll, density, |p| {
            let along = (p.x - left) / closure.width();
            let down = 0.5 + 0.5 * (p.y - line.y(p.x)) / closure.half();
            let [r, g, b] = self.colour(along, down, outer_left);
            [r / 255.0, g / 255.0, b / 255.0, 1.0]
        })
    }
}

/// Which two of `count` places from 0 to 1 it lies between, and how near to the
/// second one.
fn between(share: f64, count: usize) -> (usize, f64) {
    let at = share.clamp(0.0, 1.0) * (count - 1) as f64;
    let from = (at as usize).min(count - 2);
    (from, at - from as f64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Rgba8;
    use crate::rig::lash::Hair;
    use crate::rig::lash::tests::{LEVEL, eye};

    fn shut(lash: &Layer, opening: &Layer, eye: &Eye, outer_left: bool) -> (Vec<Layer>, Closure) {
        let stroke = Stroke::of(lash, opening, &LEVEL).unwrap();
        let closure = Closure::of(eye, Some(&stroke), outer_left);
        let flicks = flicks(std::iter::once((&closure, &stroke)));
        let paint = Paint::of(lash, &stroke, None, &LEVEL).unwrap();
        (paint.pieces(&closure, &flicks, &LEVEL, "r"), closure)
    }

    fn painted(outer_left: bool) -> (Vec<Layer>, Closure) {
        let ([lash, opening], eye) = eye();
        shut(&lash, &opening, &eye, outer_left)
    }

    fn solid(layer: &Layer) -> Vec<DVec2> {
        layer.solid_points(0.5)
    }

    #[test]
    fn a_shut_lash_is_a_stroke_from_end_to_end_with_fins_on_its_outer_part() {
        let (pieces, closure) = painted(true);
        let names: Vec<&str> = pieces.iter().map(|piece| &*piece.tag).collect();
        let [below, above] = FINS.map(|kind| format!("{kind}-r"));
        assert_eq!(names, [&*below, &*above, "eyelash-shut-r"]);
        let [below, above, stroke] = &pieces[..] else {
            unreachable!()
        };
        for x in (105..=145).map(f64::from) {
            let [top, bottom] = closure.edges(x);
            assert!(stroke.sample(dvec2(x, closure.y(x))) > 0.95, "{x}");
            assert!(stroke.sample(dvec2(x, bottom + 0.3)) < 0.05, "{x}");
            // Only the split of its outer end stands off it.
            let split = closure.inward(x) < 0.2;
            assert!(split || stroke.sample(dvec2(x, top - 0.3)) < 0.05, "{x}");
        }
        let split = solid(stroke).into_iter();
        assert!(split.filter(|p| p.y < closure.edges(p.x)[0] - 0.4).count() > 20);
        for x in [102.5, 147.5] {
            assert!(stroke.sample(dvec2(x, closure.y(x))) < 0.05, "{x}");
        }

        let hangs = solid(below).into_iter();
        let hangs: Vec<DVec2> = hangs.filter(|p| p.y > closure.edges(p.x)[1]).collect();
        assert!(hangs.len() > 60);
        assert!(hangs.iter().all(|p| closure.inward(p.x) < 0.4));
        // In a smile the others stand on the arch, as far from it as these hang.
        let smile = |p: DVec2| dvec2(p.x, p.y + closure.mood(root(&closure, p), 1.0));
        let stands = solid(above).into_iter().map(smile);
        let stands = stands.map(|p| {
            let line = closure.line(true);
            let half = closure.edges(p.x);
            line.y(p.x) - 0.5 * (half[1] - half[0]) - p.y
        });
        let highest = stands.fold(0.0, f64::max);
        let lowest = hangs.iter().map(|p| p.y - closure.edges(p.x)[1]);
        let lowest = lowest.fold(0.0, f64::max);
        assert!((highest - lowest).abs() < 0.4, "{highest} {lowest}");
        assert!(lowest > 1.0, "{lowest}");
        for pixel in stroke.image.data().iter().filter(|pixel| pixel[3] > 0) {
            assert_eq!(pixel[..3], [60, 40, 30]);
        }
    }

    #[test]
    fn a_hair_near_the_nose_or_alone_in_the_middle_gives_no_fin() {
        assert_eq!(painted(false).0.len(), 1);
        let ([lash, opening], eye) = eye();
        let mut stroke = Stroke::of(&lash, &opening, &LEVEL).unwrap();
        let closure = Closure::of(&eye, Some(&stroke), true);
        let hair = stroke.hairs[0];
        let mut found = |places: &[f64]| {
            let hairs = places.iter().map(|share| {
                let by = dvec2(103.0 + 44.0 * share - hair.root.x, 0.0);
                Hair {
                    root: hair.root + by,
                    tip: hair.tip + by,
                    ..hair
                }
            });
            stroke.hairs = hairs.collect();
            let found = flicks(std::iter::once((&closure, &stroke)));
            found.iter().map(|flick| flick.inward).collect::<Vec<_>>()
        };
        assert_eq!(found(&[0.44]), [0.0; 0]);
        assert_eq!(found(&[0.44, 0.22]).len(), 2);
        assert_eq!(found(&[0.22, 0.25]).len(), 1);
        // There the end of the lash is split anyway.
        assert_eq!(found(&[0.05]), [OUTER[0]]);
    }

    #[test]
    fn both_eyes_get_the_fins_of_the_one_that_shows_more() {
        let ([lash, opening], eye) = eye();
        let stroke = Stroke::of(&lash, &opening, &LEVEL).unwrap();
        let mut bare = stroke.clone();
        bare.hairs.clear();
        let closure = Closure::of(&eye, Some(&stroke), true);
        let of = |eyes: [&Stroke; 2]| flicks(eyes.into_iter().map(|stroke| (&closure, stroke)));
        assert_eq!(of([&bare, &stroke]).len(), 1);
        assert_eq!(of([&bare, &stroke]), of([&stroke, &bare]));
        assert!(of([&bare, &bare]).is_empty());
    }

    #[test]
    fn a_grey_lash_is_warm_on_the_skin_and_as_dark_as_before() {
        let ([mut lash, opening], _) = eye();
        lash.repaint(lash.image.map(|&[.., a]| [50, 50, 52, a]));
        let stroke = Stroke::of(&lash, &opening, &LEVEL).unwrap();
        let tone = |skin| {
            let paint = Paint::of(&lash, &stroke, skin, &LEVEL).unwrap();
            paint.colour(0.5, 0.5, true)
        };
        let [plain, warm] = [None, Some([250.0, 220.0, 200.0])].map(tone);
        assert!(plain[2] >= plain[0] && warm[0] > warm[2] + 5.0, "{warm:?}");
        assert!((plain.iter().sum::<f64>() - warm.iter().sum::<f64>()).abs() < 0.5);
    }

    #[test]
    fn a_lash_gets_lighter_where_it_runs_out() {
        let ([mut lash, opening], _) = eye();
        // One stripe of it is light.
        lash.repaint(lash.image.like(|(y, x)| {
            let [r, g, b, a] = lash.image[(y, x)];
            if (80..160).contains(&x) {
                [130, 90, 80, a]
            } else {
                [r, g, b, a]
            }
        }));
        let stroke = Stroke::of(&lash, &opening, &LEVEL).unwrap();
        let paint = Paint::of(&lash, &stroke, None, &LEVEL).unwrap();
        let [end, inside] = [0.02, 0.75].map(|along| paint.colour(along, 0.5, true)[0]);
        assert!(end > inside + 15.0, "{end} {inside}");
    }

    #[test]
    fn a_speck_of_the_white_in_the_lash_does_not_show_when_the_eye_is_shut() {
        let ([mut lash, opening], eye) = eye();
        let place = lash.place;
        let speck = dvec2(138.0, 90.5);
        lash.repaint(Rgba8::from_fn(200, 280, |y, x| {
            let at = dvec2(place[0], place[1]) + 0.25 * dvec2(x as f64 + 0.5, y as f64 + 0.5);
            let [r, g, b, a] = lash.image[(y, x)];
            if a == 255 && at.distance(speck) < 0.7 {
                [230, 230, 235, a]
            } else {
                [r, g, b, a]
            }
        }));
        let pale = |layer: &Layer| {
            let pixels = layer.image.data().iter();
            pixels.filter(|p| p[3] > 0 && p[0] > 65).count()
        };
        assert!(pale(&lash) > 4);
        let (pieces, _) = shut(&lash, &opening, &eye, true);
        assert_eq!(pieces.iter().map(pale).sum::<usize>(), 0);
    }

    #[test]
    fn what_a_lash_took_from_the_iris_does_not_show_when_the_eye_is_shut() {
        let ([mut lash, opening], eye) = eye();
        let stroke = Stroke::of(&lash, &opening, &LEVEL).unwrap();
        // The lower half of its middle is as blue as the iris under it.
        let place = lash.place;
        lash.repaint(Rgba8::from_fn(200, 280, |y, x| {
            let at = dvec2(place[0], place[1]) + 0.25 * dvec2(x as f64 + 0.5, y as f64 + 0.5);
            let [r, g, b, a] = lash.image[(y, x)];
            let [crest, lid, _] = stroke.at(at.x);
            if (at.x - 125.0).abs() < 6.0 && at.y > 0.5 * (crest + lid) {
                [40, 48, 60, a]
            } else {
                [r, g, b, a]
            }
        }));
        let blue = |layer: &Layer| {
            let pixels = layer.image.data().iter();
            pixels.filter(|p| p[3] > 0 && p[2] > p[0]).count()
        };
        assert!(blue(&lash) > 40);
        let (pieces, _) = shut(&lash, &opening, &eye, true);
        assert_eq!(pieces.iter().map(blue).sum::<usize>(), 0);
    }
}

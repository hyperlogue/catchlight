//! The lash of a shut eye, painted with what the open one is drawn with.

use glam::{DVec2, Vec2, dvec2, vec2};

use super::frame::{Anchors, Eye, Roll, SIDES};
use super::lash::{Closure, Hair, Stroke};
use super::layers::{Layer, Rect, Stack};
use super::mouth_art::texels;
use crate::ops::color::luma;
use crate::ops::filter::Edge;
use crate::ops::math::{median, percentile_f32};
use crate::ops::sample::{self, spread};

/// The kind of the piece.
pub const SHUT: &str = "eyelash-shut";

/// How much of the open lash, by brightness and in percent, is paint of its own.
const PALEST: f64 = 98.0;
/// How far in from its edges it is free of what it borders on, in pixels of the
/// drawing, and the most that is of its thickness.
const RIM: [f64; 2] = [2.5, 0.25];
/// How far to the other side of grey than most of it paint is that came from the
/// iris behind it, in levels.
const OPPOSITE: f32 = 4.0;

/// How many times as fine as the drawing it is painted. A smile bends it a lot.
const FINER: f64 = 2.0;
/// Hairs farther in than this share of the lash stay folded.
const OUTER: f64 = 0.45;
/// How long a hair of the shut eye is, in lengths of the one it is made from, how
/// much of the angle at which that one stands off is left, and how long and how
/// wide it is at most, in widths of the lash.
const LONGER: f64 = 1.7;
const FLATTER: f64 = 0.7;
const LENGTH: f64 = 0.16;
const WIDTH: [f64; 2] = [0.014, 0.035];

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
    for side in SIDES {
        let name = format!("{SHUT}-{side}");
        let Some(eye) = a.eyes.get(side).filter(|_| stack.get(&name).is_none()) else {
            continue;
        };
        let (closure, Some(stroke)) = shutting(stack, eye, side, &a.roll) else {
            continue;
        };
        let Some(at) = stack.position(&format!("eyelash-{side}")) else {
            continue;
        };
        if let Some(shut) = paint(&stack.layers[at], &stroke, &closure, &a.roll, &name) {
            stack.edit(|layers| layers.insert(at + 1, shut));
        }
    }
}

/// Where a hair of the open lash hangs from the shut one, bent up toward its tip.
/// It lies to the line of the shut eye as it stood on that of the open one, on the
/// other side.
fn hangs(hair: &Hair, stroke: &Stroke, closure: &Closure) -> Option<[DVec2; 3]> {
    let (root, width) = (hair.root, stroke.ends[1].x - stroke.ends[0].x);
    if closure.inward(root.x) > OUTER {
        return None;
    }
    let own = DVec2::from_angle(-stroke.slope(root.x).atan()).rotate(hair.tip - root);
    let own = LONGER * own * dvec2(1.0, FLATTER);
    let own = own.clamp_length_max(LENGTH * width);
    let [top, bottom] = closure.edges(root.x);
    let shut = DVec2::from_angle(closure.slope(root.x).atan());
    let to = |along: f64, down: f64| {
        dvec2(root.x, bottom) + shut.rotate(dvec2(along * own.x, -down * own.y))
    };
    let within = dvec2(root.x, bottom - 0.4 * (bottom - top));
    Some([within, to(0.4, 0.6), to(1.0, 1.0)])
}

/// How far to the side the hairs of a shut lash reach for each step they go down.
pub fn lean(stroke: &Stroke, closure: &Closure) -> f64 {
    let hairs = stroke.hairs.iter();
    let hairs = hairs.filter_map(|hair| hangs(hair, stroke, closure));
    let leans: Vec<f64> = hairs
        .filter_map(|[root, _, tip]| {
            let down = tip.y - closure.edges(tip.x)[1];
            (down > 0.0).then(|| ((tip.x - root.x) / down).clamp(-4.0, 4.0))
        })
        .collect();
    if leans.is_empty() {
        0.0
    } else {
        median(&leans)
    }
}

/// A hair of the shut lash.
struct Hanging {
    path: [DVec2; 3],
    width: f64,
    colours: [[f64; 3]; 2],
}

impl Hanging {
    fn at(&self, t: f64) -> DVec2 {
        let [a, b, c] = self.path;
        a.lerp(b, t).lerp(b.lerp(c, t), t)
    }

    /// How far `p` lies within it, and how near to its tip, from 0 to 1.
    fn covers(&self, p: DVec2) -> (f64, f64) {
        const STEPS: usize = 12;
        let mut best = (f64::NEG_INFINITY, 0.0);
        for i in 0..STEPS {
            let [from, to] = [i, i + 1].map(|i| i as f64 / STEPS as f64);
            let (a, b) = (self.at(from), self.at(to));
            let along = (p - a).dot(b - a) / (b - a).length_squared().max(1e-12);
            let along = along.clamp(0.0, 1.0);
            let t = from + (to - from) * along;
            let inside = 0.5 * self.width * (1.0 - t).powf(0.85) - p.distance(a.lerp(b, along));
            if inside > best.0 {
                best = (inside, t);
            }
        }
        best
    }
}

fn paint(
    lash: &Layer,
    stroke: &Stroke,
    closure: &Closure,
    roll: &Roll,
    name: &str,
) -> Option<Layer> {
    let [left, right] = stroke.ends;
    let width = right.x - left.x;
    let ink = lash.alpha.map(|&alpha| if alpha > 0.9 { 1.0 } else { 0.0 });
    let ink = if ink.data().contains(&1.0) {
        ink
    } else {
        lash.alpha.clone()
    };
    // The palest bits of it are of the white that it was cut from.
    let rgb = lash.image.rgb();
    let inked = rgb.data().iter().zip(ink.data());
    let inked = inked.filter(|(_, ink)| **ink > 0.0);
    let inked: Vec<[f32; 3]> = inked.map(|(colour, _)| *colour).collect();
    let bright: Vec<f32> = inked.iter().map(|&colour| luma(colour)).collect();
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
    let own = rgb.zip(&ink, |&colour, &ink| {
        let strange = luma(colour) > most || tint(colour).dot(main) < -OPPOSITE;
        if strange { 0.0 } else { ink }
    });
    let tones = spread(&rgb, &own);
    let tone = |p: DVec2| {
        let at = lash.to_texel(roll.to_canvas(p)) - 0.5;
        sample::at_rgb(&tones, at.y, at.x, Edge::Nearest)
    };
    let hang = |hair: &Hair| {
        Some(Hanging {
            path: hangs(hair, stroke, closure)?,
            width: hair.width.clamp(WIDTH[0] * width, WIDTH[1] * width),
            colours: [tone(hair.root), tone(hair.root.lerp(hair.tip, 0.75))],
        })
    };
    let hairs: Vec<Hanging> = stroke.hairs.iter().filter_map(hang).collect();

    let drawn = lash.texels_per_unit().max_element();
    let density = FINER * drawn;
    let edges: Vec<DVec2> = (0..=64)
        .flat_map(|i| {
            let x = left.x + width * f64::from(i) / 64.0;
            closure.edges(x).map(|y| dvec2(x, y))
        })
        .chain(hairs.iter().flat_map(|hair| hair.path))
        .collect();
    let bounds = Rect::of(&edges).pad(0.0, 3.0 / drawn + WIDTH[1] * width);
    let (place, points) = texels(roll, &bounds, density).ok()?;
    let image = points.par_map(|&p| {
        // Its edge is as soft as that of the drawing.
        let cover = |inside: f64| (inside * drawn + 0.5).clamp(0.0, 1.0);
        let [top, bottom] = closure.edges(p.x);
        let across = (p.y - top).min(bottom - p.y) / closure.slope(p.x).hypot(1.0);
        let band = cover(across.min(p.x - left.x).min(right.x - p.x));
        let [crest, lid, _] = stroke.at(p.x);
        let rim = (RIM[0] / (drawn * (lid - crest).max(1e-6))).min(RIM[1]);
        let t = ((p.y - top) / (bottom - top).max(1e-6)).clamp(rim, 1.0 - rim);
        let mut colour = tone(dvec2(p.x, crest + t * (lid - crest)));
        let mut alpha = band;
        for hair in &hairs {
            let (inside, t) = hair.covers(p);
            let own = cover(inside);
            if own * (1.0 - band) > 0.0 {
                let [root, tip] = hair.colours;
                let share = own * (1.0 - band) / (alpha + own * (1.0 - alpha));
                for c in 0..3 {
                    let hair = root[c] + (tip[c] - root[c]) * t;
                    colour[c] += (hair - colour[c]) * share;
                }
                alpha += own * (1.0 - alpha);
            }
        }
        let [r, g, b] = colour.map(|v| v.round().clamp(0.0, 255.0) as u8);
        [r, g, b, (255.0 * alpha).round() as u8]
    });
    let layer = lash.showing(place, image);
    Some(Layer {
        name: name.to_owned(),
        tag: name.to_owned(),
        ..layer
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Rgba8;
    use crate::rig::lash::tests::{LEVEL, eye};

    fn painted(outer_left: bool) -> (Layer, Closure) {
        let ([lash, opening], eye) = eye();
        let stroke = Stroke::of(&lash, &opening, &LEVEL).unwrap();
        let closure = Closure::of(&eye, Some(&stroke), outer_left);
        let shut = paint(&lash, &stroke, &closure, &LEVEL, "eyelash-shut-r").unwrap();
        (shut, closure)
    }

    /// How much ink there is at `x` below the shut line, in pixels of the drawing.
    fn below(shut: &Layer, closure: &Closure, x: f64) -> f64 {
        let from = closure.edges(x)[1] + 0.5;
        let rows = (0..100).map(|i| shut.sample(dvec2(x, from + 0.1 * f64::from(i))));
        0.1 * rows.sum::<f64>()
    }

    #[test]
    fn a_shut_lash_is_solid_from_end_to_end_with_its_hairs_below() {
        let (shut, closure) = painted(true);
        assert_eq!(
            (&*shut.name, &*shut.tag),
            ("eyelash-shut-r", "eyelash-shut-r")
        );
        for x in (106..=144).map(f64::from) {
            let [top, bottom] = closure.edges(x);
            assert!(shut.sample(dvec2(x, closure.y(x))) > 0.95, "{x}");
            assert!(shut.sample(dvec2(x, top - 0.5)) < 0.05, "{x}");
            assert!(bottom - top > 0.5);
        }
        for x in [102.0, 148.0] {
            assert!(shut.sample(dvec2(x, closure.y(x))) < 0.05, "{x}");
        }
        let hair: Vec<f64> = (104..146)
            .map(|x| below(&shut, &closure, f64::from(x)))
            .collect();
        assert!(hair[..9].iter().sum::<f64>() > 0.8, "{hair:?}");
        assert!(hair[11..].iter().sum::<f64>() < 0.05, "{hair:?}");
        for pixel in shut.image.data().iter().filter(|pixel| pixel[3] > 0) {
            assert_eq!(pixel[..3], [60, 40, 30]);
        }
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
        let stroke = Stroke::of(&lash, &opening, &LEVEL).unwrap();
        let closure = Closure::of(&eye, Some(&stroke), true);
        let shut = paint(&lash, &stroke, &closure, &LEVEL, "eyelash-shut-r").unwrap();
        assert_eq!(pale(&shut), 0);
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
        let closure = Closure::of(&eye, Some(&stroke), true);
        let shut = paint(&lash, &stroke, &closure, &LEVEL, "eyelash-shut-r").unwrap();
        assert_eq!(blue(&shut), 0);
    }

    #[test]
    fn hairs_near_the_nose_stay_folded() {
        let (shut, closure) = painted(false);
        let hair = (104..146).map(|x| below(&shut, &closure, f64::from(x)));
        assert!(hair.sum::<f64>() < 0.05);
    }
}

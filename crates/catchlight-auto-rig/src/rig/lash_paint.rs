//! The lash of a shut eye, made of the paint of the open one: its stroke, laid along
//! the line that the lids meet in, with the strands that it runs out in toward the
//! nose, and the hairs that stand off it. They hang from it, and stand on it in a
//! smile.

use glam::{DVec2, DVec4, Vec2, Vec3, dvec2, vec2};

use super::frame::{Anchors, Eye, Roll, SIDES};
use super::lash::{Closure, Spine, Stroke};
use super::lash_hair::{Above, Hair};
use super::layers::{Layer, Rect, Stack};
use super::mouth_art::texels;
use crate::grid::Grid;
use crate::ops::color::{luma, straight};
use crate::ops::filter::Edge;
use crate::ops::math::{linspace, median_rgb, percentile_f32, smoothstep, smoothstep_f32};
use crate::ops::sample::{self, spread};

/// The kind of the stroke, and those of the hairs that hang from it and that stand
/// on it in a smile.
pub const SHUT: &str = "eyelash-shut";
pub const FINS: [&str; 2] = ["eyelash-shut-below", "eyelash-shut-above"];

/// How much of the open lash, by brightness and in percent, is paint of its own.
const PALEST: f64 = 98.0;
/// How far to the other side of grey than most of it paint is that came from the
/// iris behind it, in levels.
const OPPOSITE: f32 = 4.0;
/// How far in from its edges it is free of what it borders on, in pixels of the
/// drawing, and the most that is of half its thickness.
const RIM: [f64; 2] = [2.5, 0.5];
/// How far from the skin to its stroke the colour of a hair is at least, and how
/// much farther it counts in full.
const DARK: [f32; 2] = [0.45, 0.25];

/// How much of how far hairs and strands stand off it is left once it is shut. Strands
/// lie flat.
const LEFT: [f64; 2] = [0.85, 0.5];
/// How far past the end of the lash strands may go, in its widths.
const PAST: f64 = 0.05;
/// How far to the outside a hair reaches for each step off the stroke.
const LEAN: f64 = 1.6;

/// How many times as fine as the drawing it is painted, and at least how many
/// texels go into half of its thickness. A smile bends it a lot.
const FINER: [f64; 2] = [2.0, 14.0];
/// How soft its edge is at least, in widths of the lash and in pixels.
const SOFT: [f64; 2] = [0.006, 1.5];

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
        let own = stack.get(&format!("{SHUT}-{side}"));
        let eye = a.eyes.get(side).filter(|_| own.is_none());
        let at = stack.position(&format!("eyelash-{side}"));
        let Some((eye, at)) = eye.zip(at) else {
            continue;
        };
        let (closure, Some(stroke)) = shutting(stack, eye, side, &a.roll) else {
            continue;
        };
        let spine = stroke.spine(closure.outward() < 0.0);
        let skin = skin(stack, eye, &a.roll);
        let paint = Paint::of(&stack.layers[at], spine, skin, &a.roll);
        let shut = paint.map(|paint| paint.pieces(&closure, side));
        stack.edit(|layers| drop(layers.splice(at + 1..at + 1, shut.into_iter().flatten())));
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

/// How far a place of the hairs is off the stroke they are on, that of a smile or
/// not.
pub fn off(closure: &Closure, p: DVec2, smiling: bool) -> f64 {
    let [top, bottom] = closure.around(p.x, smiling, 0.0);
    p.y - p.y.clamp(top, bottom)
}

/// Where a place of the hairs is rooted, by which it follows the lids. A hair turns
/// half as far as they do.
pub fn root(closure: &Closure, p: DVec2, smiling: bool) -> f64 {
    p.x - 0.5 * LEAN * closure.outward() * off(closure, p, smiling).abs()
}

/// The lash of an open eye as it is laid along another line.
struct Paint<'a> {
    lash: &'a Layer,
    roll: &'a Roll,
    spine: Spine,
    /// Its colours where it is its own paint, and those of the nearest such place
    /// elsewhere.
    tones: Grid<[f32; 3]>,
    /// The hairs of its outer part and the strands of its inner end.
    hairs: [Vec<Hair>; 2],
    /// How large a pixel of the drawing is.
    pixel: f64,
}

impl<'a> Paint<'a> {
    fn of(lash: &'a Layer, spine: Spine, skin: Option<[f32; 3]>, roll: &'a Roll) -> Option<Self> {
        let pixel = lash.texels_per_unit().max_element().recip();
        let full = lash.alpha.data().iter().copied().fold(0.0, f32::max);
        // How far along the stroke a texel lies, and how far above its upper edge.
        let places = lash.alpha.par_like(|(y, x)| {
            if lash.alpha[(y, x)] == 0.0 {
                return [0.5, f64::NEG_INFINITY];
            }
            let [share, above] = spine.place(roll.to_aligned(lash.centre(y, x)));
            [share, above - spine.half(share)]
        });
        let solid = lash.alpha.map(|&alpha| alpha > 0.9 * full);
        let inside = places.zip(&solid, |&[share, above], &solid| {
            let deep = above + 2.0 * spine.half(share);
            solid && (0.0..=1.0).contains(&share) && above < 0.0 && deep > 0.0
        });
        let rgb = lash.image.rgb();
        let inked = rgb.select(&inside);
        if inked.is_empty() {
            return None;
        }

        let bright: Vec<f32> = inked.iter().map(|&colour| luma(colour)).collect();
        // The palest bits of it are of the white that it was cut from.
        let palest = percentile_f32(&bright, PALEST);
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
        let own = rgb.zip(&inside, |&colour, &inside| {
            let strange = luma(colour) > palest || tint(colour).dot(main) < -OPPOSITE;
            if inside && !strange { 1.0 } else { 0.0 }
        });
        let tones = spread(&rgb, &own);

        // What is nearer to the skin than to the stroke is no hair.
        let most = Vec3::from(median_rgb(&inked));
        let shown = rgb.zip(&lash.alpha, |&colour, &alpha| {
            let like = skin.map_or(1.0, |skin| {
                let (way, skin) = (most - Vec3::from(skin), Vec3::from(skin));
                (Vec3::from(colour) - skin).dot(way) / way.length_squared().max(1.0)
            });
            let alpha = alpha / full;
            let own = alpha * smoothstep_f32((like - DARK[0]) / DARK[1]);
            let [r, g, b] = colour;
            [own, alpha * like.clamp(0.0, 1.0), alpha, r, g, b]
        });
        let width = (spine.at(1.0, 0.0) - spine.at(0.0, 0.0)).x.abs();
        let above = Above::of([width, spine.long], pixel, |p| {
            let share = p.x / spine.long;
            let on = spine.at(share, spine.half(share) + p.y);
            // Where the stroke bends, other places of it may be nearer.
            if (spine.place(on)[0] - share).abs() * spine.long > 2.0 * pixel {
                return [0.0; 6];
            }
            let at = lash.to_texel(roll.to_canvas(on)) - 0.5;
            sample::at_rgb(&shown, at.y, at.x, Edge::Constant)
        });
        let hairs = above.hairs();
        Some(Self {
            lash,
            roll,
            spine,
            tones,
            hairs,
            pixel,
        })
    }

    /// The pieces of the shut lash of one side: the hairs as they hang from it and
    /// as they stand on it in a smile, and the stroke over them.
    fn pieces(&self, closure: &Closure, side: &str) -> Vec<Layer> {
        let pieces = [
            (FINS[0], self.laid(closure, [false, false])),
            (FINS[1], self.laid(closure, [false, true])),
            (SHUT, self.laid(closure, [true, false])),
        ];
        let pieces = pieces.into_iter().filter_map(|(kind, layer)| {
            let layer = layer?;
            let shown = layer.alpha.map(|&alpha| alpha > 0.0);
            layer.cut_out(&shown, &format!("{kind}-{side}"))
        });
        pieces.collect()
    }

    /// The `stroke` with its strands, or the hairs, which hang from it unless it is
    /// `smiling`.
    fn laid(&self, closure: &Closure, [stroke, smiling]: [bool; 2]) -> Option<Layer> {
        let hangs = !stroke && !smiling;
        let width = closure.width();
        let scale = dvec2(width / self.spine.long, LEFT[usize::from(stroke)]);
        // With the colour of the stroke where each is rooted.
        let hairs = self.hairs[usize::from(stroke)].iter().map(|hair| {
            let share = hair.root() / self.spine.long;
            let edge = self.within(self.spine.half(share));
            let root = self.sampled(&self.tones, [share, edge], Edge::Nearest);
            (hair.scaled(scale), Vec3::from(root.map(|v| v as f32)))
        });
        let hairs: Vec<(Hair, Vec3)> = hairs.collect();
        if hairs.is_empty() && !stroke {
            return None;
        }
        let high = hairs.iter().map(|(hair, _)| hair.high());
        let high = high.fold(0.0, f64::max);
        let (line, from) = if smiling {
            closure.arch()
        } else {
            (closure.line(false).clone(), 0.0)
        };
        let soft = (SOFT[0] * width).max(SOFT[1] * self.pixel);
        let around = linspace(-PAST, 1.0 + PAST, 129)
            .into_iter()
            .flat_map(|inward| {
                let x = line.at(inward);
                let [more, less] = [soft + high, soft].map(|more| closure.around(x, smiling, more));
                let [top, bottom] = if hangs {
                    [less[0], more[1]]
                } else {
                    [more[0], less[1]]
                };
                [dvec2(x, top), dvec2(x, bottom)]
            });
        let bounds = Rect::of(&around.collect::<Vec<_>>());
        let density = (FINER[0] / self.pixel).max(FINER[1] / closure.most().max(1e-6));
        let (place, points) = texels(self.roll, &bounds, density).ok()?;

        let image = points.par_map(|&p| {
            let (x, below) = line.foot(p);
            let inward = line.inward(x);
            let half = closure.half(inward.max(from), smiling);
            let own = self.spine.half(inward);
            let above = if hangs { below } else { -below };
            let on = above * own / half.max(1e-6);
            let mut off = [0.0; 4];
            if above > 0.0 {
                let p = dvec2(inward * width, above - half);
                for (hair, root) in &hairs {
                    let covers = hair.covers(p, soft);
                    let tone = root.lerp(hair.tone, smoothstep(2.0 * p.y / hair.high()) as f32);
                    let own = tone.extend(255.0).as_dvec4() / 255.0 * covers;
                    off = (own + (1.0 - covers) * DVec4::from(off)).to_array();
                }
            }
            if !stroke || !(0.0..=1.0).contains(&inward) {
                return straight(off.map(|v| v as f32));
            }
            let within = self.within(own);
            let level = on.clamp(-within, within);
            // Past that it runs along, or it would show in stripes across.
            let past = (on - level).abs().min(RIM[0] * self.pixel) / self.spine.long;
            let mut tone = [0.0; 3];
            for by in [-1.0, -0.5, 0.0, 0.5, 1.0] {
                let at = [inward + by * past, level];
                let own = self.sampled(&self.tones, at, Edge::Nearest);
                tone = std::array::from_fn(|i| tone[i] + 0.2 * own[i]);
            }
            let [r, g, b] = tone;
            let covers =
                smoothstep(0.5 + (half - above.abs()) / soft) * smoothstep(2.0 * half / soft);
            let tone = [r, g, b, 255.0].map(|v| v / 255.0 * covers);
            straight(std::array::from_fn(|i| {
                (tone[i] + off[i] * (1.0 - covers)) as f32
            }))
        });
        Some(Layer::new("", place, image))
    }

    /// How far from its middle it is free of what it borders on, where it is `half` as
    /// thick.
    fn within(&self, half: f64) -> f64 {
        half - (RIM[0] * self.pixel).min(RIM[1] * half)
    }

    /// What a picture of the open lash holds `above` its spine, that far along it.
    fn sampled<const N: usize>(
        &self,
        picture: &Grid<[f32; N]>,
        [share, above]: [f64; 2],
        edge: Edge,
    ) -> [f64; N] {
        let p = self.roll.to_canvas(self.spine.at(share, above));
        let at = self.lash.to_texel(p) - 0.5;
        sample::at_rgb(picture, at.y, at.x, edge)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::lash::tests::{HAIR_AT, LEVEL, eye};

    const SKIN: [f32; 3] = [250.0, 222.0, 208.0];

    fn shut(lash: &Layer, opening: &Layer, eye: &Eye, outer_left: bool) -> (Vec<Layer>, Closure) {
        let stroke = Stroke::of(lash, opening, &LEVEL).unwrap();
        let closure = Closure::of(eye, Some(&stroke), outer_left);
        let paint = Paint::of(lash, stroke.spine(outer_left), Some(SKIN), &LEVEL).unwrap();
        (paint.pieces(&closure, "r"), closure)
    }

    fn painted(outer_left: bool) -> (Vec<Layer>, Closure) {
        let ([lash, opening], eye) = eye();
        shut(&lash, &opening, &eye, outer_left)
    }

    /// The upper edge of the stroke of [`eye`].
    fn crest(x: f64) -> f64 {
        85.0 + 10.0 * ((x - 125.0) / 22.0).powi(2)
    }

    /// Whether `p` is on its hair, off the stroke.
    fn on_hair(p: DVec2) -> bool {
        let [root, tip] = HAIR_AT;
        let t = ((p - root).dot(tip - root) / (tip - root).length_squared()).clamp(0.0, 1.0);
        p.y < crest(p.x) && p.distance(root.lerp(tip, t)) < 1.0
    }

    /// Paints over what there is of a lash.
    fn repaint(lash: &mut Layer, with: impl Fn(DVec2, [u8; 4]) -> [u8; 4]) {
        let image = lash.image.like(|at| {
            let own = lash.image[at];
            if own[3] == 0 {
                own
            } else {
                with(lash.centre(at.0, at.1), own)
            }
        });
        lash.repaint(image);
    }

    /// The solid places of a piece that are off the stroke: how far inward they are and
    /// how far below it.
    fn standing(piece: &Layer, closure: &Closure, smiling: bool) -> Vec<[f64; 2]> {
        let places = piece.solid_points(0.5).into_iter();
        let places = places.map(|p| [closure.inward(p.x), off(closure, p, smiling)]);
        places.filter(|[_, off]| off.abs() > 0.3).collect()
    }

    fn farthest(places: &[[f64; 2]]) -> f64 {
        places.iter().map(|[_, off]| off.abs()).fold(0.0, f64::max)
    }

    #[test]
    fn a_shut_lash_is_its_stroke_from_end_to_end_and_its_hairs_hang_from_it() {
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
            assert!(stroke.sample(dvec2(x, top - 0.4)) < 0.05, "{x}");
            assert!(stroke.sample(dvec2(x, bottom + 0.4)) < 0.05, "{x}");
        }
        for x in [102.5, 147.5] {
            assert!(stroke.sample(dvec2(x, closure.y(x))) < 0.05, "{x}");
        }

        // In a smile they stand on it, as far out and at the same place.
        let [hang, stand] = [(below, false), (above, true)]
            .map(|(piece, smiling)| standing(piece, &closure, smiling));
        for (places, way) in [(&hang, 1.0), (&stand, -1.0)] {
            assert!(places.len() > 60);
            for [inward, off] in places {
                assert!(
                    way * off > 0.0 && (0.04..0.28).contains(inward),
                    "{inward} {off}"
                );
            }
        }
        let [hang, stand] = [hang, stand].map(|places| farthest(&places));
        assert!(hang > 2.5 && (hang - stand).abs() < 0.8, "{hang} {stand}");
        for pixel in pieces.iter().flat_map(|piece| piece.image.data()) {
            assert!(pixel[3] == 0 || pixel[..3] == [60, 40, 30], "{pixel:?}");
        }
    }

    #[test]
    fn a_hair_at_the_inner_end_stays_with_the_stroke_and_lies_flatter() {
        let (pieces, closure) = painted(false);
        let [stroke] = &pieces[..] else {
            panic!("{}", pieces.len())
        };
        let strand = standing(stroke, &closure, false);
        assert!(
            strand
                .iter()
                .all(|[inward, off]| *off < 0.0 && *inward > 0.7)
        );
        let (outer, closure) = painted(true);
        let hair = farthest(&standing(&outer[0], &closure, false));
        let strand = farthest(&strand);
        assert!(strand > 1.5 && strand < 0.8 * hair, "{strand} {hair}");
    }

    #[test]
    fn a_shut_lash_has_its_paint_where_the_open_one_has_it() {
        let ([mut lash, opening], eye) = eye();
        // A stretch of it is red, and its upper half is lighter.
        repaint(&mut lash, |p, [.., alpha]| {
            let red = if (114.0..122.0).contains(&p.x) {
                130
            } else {
                60
            };
            let light = if p.y < crest(p.x) + 1.5 { 20 } else { 0 };
            [red + light, 40 + light, 30 + light, alpha]
        });
        let stroke = Stroke::of(&lash, &opening, &LEVEL).unwrap();
        let spine = stroke.spine(true);
        let red = [114.0, 122.0].map(|x| spine.place(dvec2(x, crest(x) + 1.5))[0]);
        let (pieces, closure) = shut(&lash, &opening, &eye, true);
        let line = closure.line(false);
        for inward in linspace(0.1, 0.85, 31) {
            if red.iter().any(|end| (inward - end).abs() < 0.02) {
                continue;
            }
            let x = line.at(inward);
            let by = 0.5 * closure.half(inward, false);
            let [above, under] =
                [-by, by].map(|by| pieces[2].pixel(dvec2(x, line.y(x) + by)).unwrap());
            assert!(
                above[2] > 44 && under[2] < 36,
                "{inward}: {above:?} {under:?}"
            );
            let inside = red[0] < inward && inward < red[1];
            assert_eq!(under[0] > 110, inside, "{inward}: {under:?}");
        }
    }

    #[test]
    fn a_hair_runs_from_the_colour_of_the_stroke_into_its_own_and_is_as_solid_as_drawn() {
        let ([mut lash, opening], eye) = eye();
        repaint(
            &mut lash,
            |p, own| if on_hair(p) { [95, 62, 44, 180] } else { own },
        );
        let (pieces, closure) = shut(&lash, &opening, &eye, true);
        let high = farthest(&standing(&pieces[1], &closure, true));
        let (mut most, mut least) = (0, 255);
        for (y, x, pixel) in pieces[1].image.cells().filter(|(.., pixel)| pixel[3] > 60) {
            let up = -off(&closure, pieces[1].centre(y, x), true);
            if up > 0.65 * high {
                for (found, own) in pixel.iter().zip([95, 62, 44]) {
                    assert!(found.abs_diff(own) < 4, "{pixel:?}");
                }
                most = most.max(pixel[3]);
            } else if up > 0.0 {
                least = least.min(pixel[0]);
            }
        }
        assert!((165..=182).contains(&most), "{most}");
        assert!(least < 65, "{least}");
    }

    #[test]
    fn what_is_as_pale_as_the_skin_or_lies_apart_from_the_stroke_is_no_hair() {
        let pieces = |with: &dyn Fn(DVec2, [u8; 4]) -> [u8; 4]| {
            let ([mut lash, opening], eye) = eye();
            repaint(&mut lash, with);
            shut(&lash, &opening, &eye, true).0.len()
        };
        assert_eq!(pieces(&|_, own| own), 3);
        let pale = |p, own: [u8; 4]| {
            if on_hair(p) {
                [215, 180, 165, own[3]]
            } else {
                own
            }
        };
        assert_eq!(pieces(&pale), 1);
        let apart = |p: DVec2, own| {
            let gap = (0.0..1.2).contains(&(crest(p.x) - p.y));
            if gap { [0; 4] } else { own }
        };
        assert_eq!(pieces(&apart), 1);
    }

    #[test]
    fn a_hair_is_rooted_inward_of_where_it_ends() {
        for (outer_left, way) in [(true, 1.0), (false, -1.0)] {
            let closure = painted(outer_left).1;
            for smiling in [false, true] {
                let [top, bottom] = closure.around(120.0, smiling, 0.0);
                let root = |y: f64| root(&closure, dvec2(120.0, y), smiling) - 120.0;
                assert_eq!(root(f64::midpoint(top, bottom)), 0.0);
                for y in [top - 2.0, bottom + 2.0] {
                    assert!((root(y) - way * LEAN).abs() < 1e-9);
                }
            }
        }
    }

    #[test]
    fn a_speck_of_the_white_in_the_lash_does_not_show_when_the_eye_is_shut() {
        let ([mut lash, opening], eye) = eye();
        repaint(&mut lash, |p, own| {
            let speck = p.distance(dvec2(138.0, 90.5)) < 0.7;
            if speck { [230, 230, 235, own[3]] } else { own }
        });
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
        // The lower half of its middle is as blue as the iris under it.
        repaint(&mut lash, |p, own| {
            let blue = (p.x - 125.0).abs() < 6.0 && p.y > crest(p.x) + 1.5;
            if blue { [40, 48, 60, own[3]] } else { own }
        });
        let blue = |layer: &Layer| {
            let pixels = layer.image.data().iter();
            pixels.filter(|p| p[3] > 0 && p[2] > p[0]).count()
        };
        assert!(blue(&lash) > 40);
        let (pieces, _) = shut(&lash, &opening, &eye, true);
        assert_eq!(pieces.iter().map(blue).sum::<usize>(), 0);
    }
}

//! The lash of a shut eye, made of the paint of the open one: its stroke, laid along
//! the line that the lids meet in, with the strands that it runs out in toward the
//! nose, and the hairs that stand off it. They hang from it, and stand on it in a
//! smile.

use glam::{DVec2, Vec2, Vec3, dvec2, vec2};

use super::frame::{Anchors, Eye, Roll, SIDES};
use super::lash::{Closure, Spine, Stroke};
use super::layers::{Layer, Rect, Stack};
use super::mouth_art::texels;
use crate::grid::{Grid, Mask};
use crate::ops::color::{luma, straight};
use crate::ops::filter::Edge;
use crate::ops::label::label;
use crate::ops::math::{linspace, median_rgb, percentile_f32, smoothstep, smoothstep_f32};
use crate::ops::morph::{cross, dilate, square};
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

/// What is rooted this far in from its outer end is a strand, and not a hair.
const STRANDS: f64 = 0.56;
/// How long a hair is at least, and how long hairs and strands are at most, in widths
/// of the lash.
const LEAST: f64 = 0.04;
const MOST: [f64; 2] = [0.11, 0.25];
/// How long one is drawn at least, in pixels. What is shorter may be a bump of a
/// coarse edge.
const SEEN: f64 = 3.0;
/// How many times as long as it is wide a hair is, if it does not get narrower to its
/// tip. What is neither is a blot.
const SLENDER: f64 = 3.5;
/// How much of how far they stand off it is left once it is shut. Strands lie flat.
const LEFT: [f64; 2] = [0.85, 0.5];
/// How deep into the stroke they go, in pixels.
const ROOT: usize = 3;
/// How far past the end of the lash strands may go, in its widths.
const PAST: f64 = 0.05;
/// How far to the outside a hair reaches for each step off the stroke.
const LEAN: f64 = 1.6;

/// How many times as fine as the drawing it is painted, and at least how many
/// texels go into half of its thickness. A smile bends it a lot.
const FINER: [f64; 2] = [2.0, 14.0];
/// How soft its edge is at least, in widths of the lash.
const SOFT: f64 = 0.006;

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

/// What stands off the lash of an open eye.
struct Tuft {
    /// Its paint, times its opacity.
    paint: Grid<[f32; 4]>,
    /// How far it goes from the stroke at most.
    high: f64,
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
    tufts: [Option<Tuft>; 2],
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
        let ink = rgb.zip(&lash.alpha, |&colour, &alpha| {
            let like = skin.map_or(1.0, |skin| {
                let (way, skin) = (most - Vec3::from(skin), Vec3::from(skin));
                (Vec3::from(colour) - skin).dot(way) / way.length_squared().max(1.0)
            });
            alpha * smoothstep_f32((like - DARK[0]) / DARK[1])
        });
        let width = (spine.at(1.0, 0.0) - spine.at(0.0, 0.0)).x.abs();
        let tufts = tufts(&places, &ink, width / pixel, pixel).map(|kept| {
            let [near, rooted] = [1, ROOT].map(|by| dilate(&kept, &square(3), by));
            let high = kept.points().into_iter().map(|at| places[at][1]);
            let high = high.reduce(f64::max)?;
            let tints = spread(&rgb, &kept.to_gray());
            let paint = kept.like(|at| {
                let above = places[at][1];
                let other = !kept[at] && ink[at] > 0.5 * full;
                let shown = if above > 0.0 {
                    near[at] && !other
                } else {
                    rooted[at] && above > -(ROOT as f64) * pixel
                };
                let alpha = if shown { lash.alpha[at] } else { 0.0 };
                let [r, g, b] = if above > 0.0 { tints[at] } else { tones[at] };
                [r, g, b, 255.0].map(|v| v / 255.0 * alpha)
            });
            Some(Tuft { paint, high })
        });
        Some(Self {
            lash,
            roll,
            spine,
            tones,
            tufts,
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
        let (tuft, left) = (&self.tufts[usize::from(stroke)], LEFT[usize::from(stroke)]);
        let hangs = !stroke && !smiling;
        let high = match tuft {
            Some(tuft) => left * tuft.high + 2.0 * self.pixel,
            None if stroke => 0.0,
            None => return None,
        };
        let (line, from) = if smiling {
            closure.arch()
        } else {
            (closure.line(false).clone(), 0.0)
        };
        let width = closure.width();
        let soft = (SOFT * width).max(self.pixel);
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
            let near = (-PAST..=1.0 + PAST).contains(&inward) && above > -half;
            let off = tuft.as_ref().filter(|_| near);
            let off = off.map_or([0.0; 4], |tuft| {
                let from = if above > half {
                    own + (above - half) / left
                } else {
                    on
                };
                self.sampled(&tuft.paint, [inward, from], Edge::Constant)
            });
            if !stroke || !(0.0..=1.0).contains(&inward) {
                return straight(off.map(|v| v as f32));
            }
            let within = own - (RIM[0] * self.pixel).min(RIM[1] * own);
            let [r, g, b] = self.sampled(
                &self.tones,
                [inward, on.clamp(-within, within)],
                Edge::Nearest,
            );
            let covers =
                smoothstep(0.5 + (half - above.abs()) / soft) * smoothstep(2.0 * half / soft);
            let tone = [r, g, b, 255.0].map(|v| v / 255.0 * covers);
            straight(std::array::from_fn(|i| {
                (tone[i] + off[i] * (1.0 - covers)) as f32
            }))
        });
        Some(Layer::new("", place, image))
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

/// Which texels are of the hairs and which of the strands that stand off a lash,
/// `width` texels wide. `places` has how far along it each lies and how far above it.
fn tufts(places: &Grid<[f64; 2]>, ink: &Grid<f32>, width: f64, pixel: f64) -> [Mask; 2] {
    let full = ink.data().iter().copied().fold(0.0, f32::max);
    let off = ink.zip(places, |&ink, place| ink > 0.5 * full && place[1] > 0.0);
    let marks = label(&off, true);
    let mut kept = [(); 2].map(|()| off.map(|_| false));
    for (i, window) in marks.windows().into_iter().enumerate() {
        let piece = marks.map.crop(window).map(|&mark| mark as usize == i + 1);
        let places = places.crop(window);
        let low = piece.zip(
            &places,
            |&piece, place| if piece { place[1] } else { f64::MAX },
        );
        let low = low.data().iter().copied().fold(f64::MAX, f64::min);
        if low > 2.0 * pixel {
            continue;
        }
        let root = piece.zip(&places, |&piece, &[share, above]| {
            piece && above < low + pixel && (0.03..0.97).contains(&share)
        });
        let on: Vec<f64> = places.select(&root).iter().map(|place| place[0]).collect();
        let strand = on.iter().sum::<f64>() / on.len().max(1) as f64 > STRANDS;
        let most = MOST[usize::from(strand)] * width;
        if let Some(hair) = hair(&piece, root, [(LEAST * width).max(SEEN), most]) {
            let kept = &mut kept[usize::from(strand)];
            for (y, x) in hair.points() {
                kept[(window.y0 + y, window.x0 + x)] = true;
            }
        }
    }
    kept
}

/// What is a hair of a `piece`, from its `root` on, if it is `least` texels long and up
/// to `most`. It ends where it gets wider again. A blot does not get narrower.
fn hair(piece: &Mask, root: Mask, [least, most]: [f64; 2]) -> Option<Mask> {
    // Both together go two texels on, straight and aslant.
    let (steps, long) = ([cross(), square(3)], 2.0);
    let mut kept = root;
    let mut wide: Vec<f64> = Vec::new();
    while long * (wide.len() as f64) < most {
        let on = |kept: Mask, step: &Mask| dilate(&kept, step, 1).and(piece);
        let more = steps.iter().fold(kept.clone(), on);
        let new = (more.count() - kept.count()) as f64;
        let narrowest = wide.iter().copied().fold(f64::MAX, f64::min);
        if new == 0.0 || new > 1.25 * narrowest + 1.0 {
            break;
        }
        wide.push(new);
        kept = more;
    }
    let long = long * wide.len() as f64;
    let [near, far] = [0, wide.len().div_ceil(2)]
        .map(|from| wide.iter().skip(from).take(wide.len() / 2).sum::<f64>());
    let slender = long * long > SLENDER * wide.iter().sum::<f64>();
    (long >= least && (slender || far < 0.8 * near)).then_some(kept)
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
            assert!(stroke.sample(dvec2(x, top - 0.3)) < 0.05, "{x}");
            assert!(stroke.sample(dvec2(x, bottom + 0.3)) < 0.05, "{x}");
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
    fn a_hair_keeps_its_own_colour_and_how_solid_it_is() {
        let ([mut lash, opening], eye) = eye();
        repaint(
            &mut lash,
            |p, own| if on_hair(p) { [95, 62, 44, 180] } else { own },
        );
        let (pieces, closure) = shut(&lash, &opening, &eye, true);
        let mut most = 0;
        for (y, x, pixel) in pieces[1].image.cells().filter(|(.., pixel)| pixel[3] > 60) {
            if off(&closure, pieces[1].centre(y, x), true) < -1.0 {
                for (found, own) in pixel.iter().zip([95, 62, 44]) {
                    assert!(found.abs_diff(own) < 4, "{pixel:?}");
                }
                most = most.max(pixel[3]);
            }
        }
        assert!((165..=182).contains(&most), "{most}");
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
    fn a_hair_is_slender_or_narrows_and_ends_where_another_crosses_it() {
        // How long that is which is kept of what is drawn so far from the middle and so
        // far up.
        let long = |ink: &dyn Fn(f64, f64) -> bool| {
            let piece = Mask::from_fn(40, 41, |y, x| ink((x as f64 - 20.0).abs(), 39.0 - y as f64));
            let root = piece.like(|at| at.0 == 39 && piece[at]);
            hair(&piece, root, [6.0, 24.0]).map(|kept| kept.bounds().unwrap().h() - 1)
        };
        assert_eq!(long(&|across, up| across < 1.5 && up < 15.0), Some(14));
        // No longer than it may be.
        assert_eq!(long(&|across, _| across < 1.5), Some(24));
        assert_eq!(long(&|across, up| across < 1.5 && up < 4.0), None);
        let spike = long(&|across, up| across < 6.0 * (1.0 - up / 14.0));
        assert!(spike.is_some_and(|long| long > 10), "{spike:?}");
        assert_eq!(long(&|across, up| across < 6.0 && up < 12.0), None);
        let crossed =
            long(&|across, up| across < if (12.0..15.0).contains(&up) { 9.0 } else { 1.5 });
        assert!(
            crossed.is_some_and(|long| (10..=13).contains(&long)),
            "{crossed:?}"
        );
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

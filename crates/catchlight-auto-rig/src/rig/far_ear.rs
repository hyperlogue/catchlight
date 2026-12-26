//! The ear that a head drawn turned hides behind its cheek. It comes into view
//! as the head turns back, so it is made of the other one, mirrored.

use glam::{DVec2, dvec2};

use super::ear_pieces::{LINE, Paint, lines, over};
use super::frame::{Anchors, aligned_box};
use super::layers::{Layer, Rect, SOLID, Stack, premultiplied};
use super::skull::Skull;
use super::skull::twin::{HiddenEar, Twin};
use crate::grid::{Gray, Grid, Mask, Rgb8, Rgba8};
use crate::ops::filter::{Edge, gaussian_1d, grey_closing, maximum};
use crate::ops::label::{claim, label};
use crate::ops::math::{arange, argmax, interp, median_rgb, smoothstep, smoothstep_f32};
use crate::ops::resample::{self, gaussian};
use crate::ops::{morph, par, sample};

/// How far a head is turned at least for an ear to hide, in degrees.
const TURNED: f64 = 5.0;
/// An ear that shows less than this share of the other's is not all there.
const WHOLE: f64 = 0.7;
/// Cells to half a face width where the two are compared.
const FINE: f64 = 100.0;
/// How many of them it lies in from the edge of what hides it.
const SPARE: usize = 3;
/// Where drawn ears sit on a turned head, of the way behind it that a head has
/// them: the ones that show a part, and the ones that show none.
const SITS: [f64; 2] = [0.1, 1.0];
/// The least share of what shows of it that has to look like the other ear.
const LIKE: f64 = 0.2;
/// The most one side of the face is lighter than the other.
const SHADED: f32 = 1.35;
/// How far under what hides it the drawn part of an ear is good, in face
/// widths.
const SLACK: f64 = 0.04;
/// The farthest the two outlines of it lie apart, and how deep the rim of the
/// drawn one is, in face widths.
const OFF: f64 = 0.08;
const SOFT: f64 = 0.01;
/// The most it differs from the drawing where that shows it, in levels.
const ALIKE: f32 = 50.0;

/// Paints it into `stack` if there is one, beneath what hides it, so that the
/// drawing stays as it is.
pub fn paint(stack: &mut Stack, a: &mut Anchors, picture: &Rgb8) {
    if a.facing.to_degrees().abs() < TURNED {
        return;
    }
    let sides = if a.facing > 0.0 {
        ["r", "l"]
    } else {
        ["l", "r"]
    };
    let Some((at, layer, hidden)) = made(stack, a, sides, picture) else {
        return;
    };
    let tag = layer.tag.clone();
    match stack.position(&tag) {
        Some(at) => stack.layers[at] = layer,
        None => stack.layers.insert(at, layer),
    }
    *stack = Stack::new(stack.world, std::mem::take(&mut stack.layers));
    if let Some(bounds) = aligned_box(stack.get(&tag), &a.roll) {
        a.ears.insert(sides[1], bounds);
        a.hidden_ear = Some(hidden);
    }
}

/// The hidden ear, the index it goes to and how the drawing shows it, unless
/// the parts have it. The `sides` are those of the other ear and of this one.
fn made(
    stack: &Stack,
    a: &Anchors,
    sides: [&str; 2],
    picture: &Rgb8,
) -> Option<(usize, Layer, HiddenEar)> {
    let [near_tag, far_tag] = sides.map(|side| format!("ears-{side}"));
    let near_at = stack.position(&near_tag)?;
    let face_at = stack.position("face")?;
    let given = stack.position(&far_tag);
    let near = &stack.layers[near_at];
    let own = near.plain().then(|| whole(near, a))??;
    let bounds = aligned_box(Some(&own), &a.roll)?;
    let mut alone = a.clone();
    alone.ears.remove(sides[1]);
    let head = Skull::of(stack, &alone);
    let twin = Twin::of(&head, a.ears.get(sides[0])?, &bounds);
    let shown = |layer: &Layer| {
        let texels = layer.texels_per_unit();
        f64::from(layer.alpha.data().iter().sum::<f32>()) / (texels.x * texels.y)
    };
    let drawn = given.map_or(0.0, |at| shown(&stack.layers[at]) * twin.finer());
    if drawn > WHOLE * shown(&own) {
        return None;
    }
    let at = given.unwrap_or_else(|| face_at.min(near_at + 1));
    let above = stack.layers[at..].iter();
    let far = FarEar {
        a,
        picture,
        twin,
        own,
        bounds,
        face: &stack.layers[face_at],
        given: given.map(|at| &stack.layers[at]),
        above: above.filter(|l| l.plain() && l.tag != far_tag).collect(),
    };
    let set = match a.hidden_ear {
        Some(set) => set,
        None => far.set()?,
    };
    Some((at, far.painted(&far_tag, set), set))
}

struct FarEar<'a> {
    a: &'a Anchors,
    picture: &'a Rgb8,
    twin: Twin<'a>,
    /// The other ear, and the box it fills in the aligned frame.
    own: Layer,
    bounds: Rect,
    face: &'a Layer,
    /// What the parts have of this one, and what can hide it.
    given: Option<&'a Layer>,
    above: Vec<&'a Layer>,
}

impl FarEar<'_> {
    /// How much of what lies at `p` is hidden.
    fn cover(&self, p: DVec2) -> f64 {
        let above = self.above.iter().map(|layer| layer.sample(p));
        above.fold(0.0, f64::max)
    }

    /// Where it shows no more in the drawing than what the parts have of it.
    /// Missing if that does not look like an ear.
    fn set(&self) -> Option<HiddenEar> {
        let (least, downs, sits) = if self.given.is_some() {
            (2, 15, SITS[0])
        } else {
            (20, 0, SITS[1])
        };
        let sets = (least..=40).flat_map(|tuck| {
            (-downs..=downs).map(move |down| HiddenEar {
                tuck: 0.05 * f64::from(tuck),
                down: 0.02 * f64::from(down),
            })
        });
        let sets: Vec<_> = sets.collect();
        let given = self.given.and_then(|l| aligned_box(Some(l), &self.a.roll));
        let all = sets.iter().map(|&set| self.twin.bounds(&self.bounds, set));
        let all = Rect::union_all(all.chain(given).map(Some)).unwrap_or(self.bounds);
        let cell = self.a.unit / FINE;
        let (h, w) = ((all.h() / cell) as usize + 1, (all.w() / cell) as usize + 1);
        let place =
            |y: usize, x: usize| dvec2(all.x0, all.y0) + (dvec2(x as f64, y as f64) + 0.5) * cell;
        let on_canvas = |y: usize, x: usize| self.a.roll.to_canvas(place(y, x));
        let open = Gray::par_from_fn(h, w, |y, x| 1.0 - self.cover(on_canvas(y, x)) as f32);
        let open = maximum(&open, (2 * SPARE + 1, 2 * SPARE + 1));
        let open: Vec<_> = open
            .cells()
            .filter(|(_, _, open)| **open > 0.02)
            .map(|(y, x, &open)| {
                let at = on_canvas(y, x);
                let drawn = self.given.map_or(0.0, |l| l.sample(at));
                let ends = self.given.is_some() && self.cover(at) > 0.5;
                (place(y, x), f64::from(open), drawn, ends)
            })
            .collect();
        let made = |p, set| {
            let mirrors = self.twin.mirrors(p, set);
            self.own.sample(self.a.roll.to_canvas(mirrors))
        };
        let costs = par::map(&sets, |&set| {
            let off = open.iter().map(|&(p, open, drawn, ends)| {
                // The parts can end where it is hidden.
                let off = drawn - made(p, set);
                open * if ends { off.max(0.0) } else { off.abs() }
            });
            // Of what looks alike, the place where drawn ears sit.
            off.sum::<f64>() + 20.0 * (set.tuck - sits).abs() + 10.0 * set.down.abs()
        });
        let costs = costs.iter().zip(sets);
        let (_, set) = costs.min_by(|a, b| a.0.total_cmp(b.0))?;
        let shown = open.iter().filter(|(.., ends)| !ends);
        let shown = shown.map(|&(p, open, drawn, _)| [open * drawn, open * made(p, set)]);
        let both = shown.fold([0.0; 2], |[both, all], [a, b]| {
            [both + a.min(b), all + a.max(b)]
        });
        (self.given.is_none() || both[0] > LIKE * both[1]).then_some(set)
    }

    /// Where the texels go, as fine as those of the other one.
    fn sheet(&self, tag: &str, set: HiddenEar) -> Layer {
        const PAD: f64 = 2.0;
        let bounds = self
            .a
            .roll
            .box_to_canvas(&self.twin.bounds(&self.bounds, set));
        let mut all = bounds.pad(0.0, PAD);
        if let Some([x, y, w, h]) = self.given.map(|layer| layer.place) {
            all = all.union(&Rect::new(x, y, x + w, y + h));
        }
        let texels = self.own.texels_per_unit() * dvec2(self.twin.finer().clamp(1.0, 4.0), 1.0);
        let size = (dvec2(all.w(), all.h()) * texels).ceil();
        let image = Rgba8::new(size.y as usize, size.x as usize, [0; 4]);
        let place = [all.x0, all.y0, all.w(), all.h()];
        self.given.map_or_else(
            || Layer::new(tag, place, image.clone()),
            |layer| layer.showing(place, image.clone()),
        )
    }

    /// How far out the drawn outline of this ear lies from that of the mirrored
    /// one, by the rows of the aligned frame.
    fn beside(&self, set: HiddenEar) -> (Vec<f64>, Vec<f64>) {
        let roll = self.a.roll;
        let Some(given) = self.given else {
            return (vec![0.0], vec![0.0]);
        };
        let Some(bounds) = aligned_box(Some(given), &roll) else {
            return (vec![0.0], vec![0.0]);
        };
        let side = self.a.facing.signum();
        let reach = OFF * 2.0 * self.a.unit;
        let from = if side > 0.0 { bounds.x1 } else { bounds.x0 };
        let steps = arange(-reach, bounds.w() + reach, 0.1);
        let edge = |y: f64, on: &dyn Fn(DVec2) -> f64| {
            let across = steps.iter().map(|&step| dvec2(from - side * step, y));
            across.into_iter().find(|&p| on(p) > 0.5)
        };
        let off = |y: f64| {
            let drawn = edge(y, &|p| given.sample(roll.to_canvas(p)))?;
            // Its ends are soft where something covers the rest.
            let deep = roll.to_canvas(drawn - dvec2(side * SOFT * 2.0 * self.a.unit, 0.0));
            let shown = given.sample(deep) > 0.95 && self.cover(roll.to_canvas(drawn)) < 0.1;
            let mirrored = edge(y, &|p| {
                self.own.sample(roll.to_canvas(self.twin.mirrors(p, set)))
            })?;
            (shown && (drawn.x - mirrored.x).abs() < reach).then_some((y, drawn.x - mirrored.x))
        };
        let rows = arange(bounds.y0, bounds.y1, 0.5);
        let (rows, off): (Vec<_>, Vec<_>) = rows.into_iter().filter_map(off).unzip();
        if rows.is_empty() {
            return (vec![0.0], vec![0.0]);
        }
        (rows, gaussian_1d(&off, 3.0, Edge::Nearest))
    }

    fn painted(&self, tag: &str, set: HiddenEar) -> Layer {
        let mut layer = self.sheet(tag, set);
        let (h, w) = layer.image.shape();
        let place = |y: usize, x: usize| layer.to_canvas(dvec2(x as f64, y as f64) + 0.5);
        let hides = Gray::par_from_fn(h, w, |y, x| self.cover(place(y, x)) as f32);
        let paint = premultiplied(&self.own.image);
        let (rows, beside) = self.beside(set);
        let made = Grid::par_from_fn(h, w, |y, x| {
            let p = self.a.roll.to_aligned(place(y, x));
            let p = p - dvec2(interp(p.y, &rows, &beside), 0.0);
            read(
                &self.own,
                &paint,
                self.a.roll.to_canvas(self.twin.mirrors(p, set)),
            )
        });
        // What was drawn stays, and fades beneath what hides the rest.
        let within = sample::distance(&hides.map(|&hides| hides > 0.98));
        let slack = SLACK * 2.0 * self.a.unit * layer.texels_per_unit().x;
        let drawn = self.given.map_or_else(
            || Paint::new(h, w, [0.0; 4]),
            |given| {
                let paint = premultiplied(&given.image);
                Grid::par_from_fn(h, w, |y, x| {
                    let on = 1.0 - smoothstep(within[(y, x)] / slack - 0.2) as f32;
                    read(given, &paint, place(y, x)).map(|v| v * on)
                })
            },
        );
        let tone = tone(&drawn, &made, &hides).unwrap_or_else(|| self.tone());
        let ends = sample::distance(&drawn.map(|pixel| pixel[3] <= 0.5));
        let made = made.map(|&[r, g, b, alpha]| {
            let [r, g, b] = [r * tone[0], g * tone[1], b * tone[2]];
            [r.min(alpha), g.min(alpha), b.min(alpha), alpha]
        });
        // It may go on in view from what the parts have, where the drawing does.
        let goes_on = drawn.like(|at| {
            let near = self.given.is_some() && ends[at] < slack;
            f32::from(u8::from(near && self.shows(place(at.0, at.1), made[at])))
        });
        let goes_on = gaussian(&goes_on, 1.5);
        let paint = drawn.like(|at| {
            // The rest must not show in the drawing.
            let hidden = smoothstep_f32((hides[at] - 0.9) / 0.08);
            let shown = smoothstep_f32((goes_on[at] - 0.3) / 0.3);
            over(drawn[at], made[at].map(|v| v * hidden.max(shown)))
        });
        let paint = closed(&paint, &hides, (0.2 * slack) as usize);
        layer.repaint(paint.map(|&pixel| bytes(pixel)));
        layer
    }

    /// Whether the drawing shows what was `made` at `p`.
    fn shows(&self, p: DVec2, made: [f32; 4]) -> bool {
        let [y, x] = [p.y, p.x].map(|v| v.max(0.0) as usize);
        let (h, w) = self.picture.shape();
        if made[3] < 0.5 || y >= h || x >= w {
            return false;
        }
        let seen = self.picture[(y, x)].map(f32::from);
        let off = |c: usize| (255.0 * made[c] / made[3] - seen[c]).abs();
        (0..3).all(|c| off(c) < ALIKE)
    }

    /// How much lighter this side of the face is than the other.
    fn tone(&self) -> [f32; 3] {
        let far = self.a.facing.signum();
        let [near, far] = [-far, far].map(|side| cheek(self.face, self.a, &self.bounds, side));
        std::array::from_fn(|c| (far[c] / near[c]).clamp(1.0 / SHADED, SHADED))
    }
}

/// How much lighter what was `drawn` is than the same of what was `made`.
fn tone(drawn: &Paint, made: &Paint, hides: &Gray) -> Option<[f32; 3]> {
    let both = drawn.like(|at| hides[at] < 0.02 && drawn[at][3].min(made[at][3]) > 0.98);
    let both = both.points();
    if both.len() < 100 {
        return None;
    }
    let of = |paint: &Paint| {
        let colours = both.iter().map(|&at| [0, 1, 2].map(|c| paint[at][c]));
        median_rgb(&colours.collect::<Vec<_>>())
    };
    let [drawn, made] = [of(drawn), of(made)];
    Some(std::array::from_fn(|c| {
        (drawn[c] / made[c].max(0.01)).clamp(1.0 / SHADED, SHADED)
    }))
}

/// Fills the dip in coverage where the edge of what hides the ear runs, up to
/// twice `wide` across.
fn closed(paint: &Paint, hides: &Gray, wide: usize) -> Paint {
    let alpha = paint.map(|pixel| pixel[3]);
    // Nothing lies beyond the sheet.
    let by = 2 * wide;
    let full = grey_closing(&alpha.pad(by, by, by, by, 0.0), &morph::square(by + 1));
    let full = alpha.like(|(y, x)| full[(y + by, x + by)]);
    let nearest = sample::nearest_cell(&alpha.map(|&alpha| alpha <= 0.9));
    paint.like(|at| {
        if hides[at] < 0.3 || full[at] <= alpha[at] {
            return paint[at];
        }
        let [r, g, b, a] = paint[nearest[at]];
        let rest = full[at] - alpha[at];
        let [own_r, own_g, own_b, _] = paint[at];
        [
            own_r + r / a * rest,
            own_g + g / a * rest,
            own_b + b / a * rest,
            full[at],
        ]
    })
}

fn read(layer: &Layer, paint: &Paint, p: DVec2) -> [f32; 4] {
    let at = layer.to_texel(p) - 0.5;
    resample::bilinear(paint, at.x, at.y)
}

fn bytes([r, g, b, a]: [f32; 4]) -> [u8; 4] {
    let full = a.max(1e-4);
    [r / full, g / full, b / full, a].map(|v| (255.0 * v + 0.5).clamp(0.0, 255.0) as u8)
}

/// The colour of the cheek on one side, beside an ear in the rows of `ear`.
fn cheek(face: &Layer, a: &Anchors, ear: &Rect, side: f64) -> [f32; 3] {
    let rows = (0..40).map(|i| ear.y0 + (0.3 + 0.7 * f64::from(i) / 40.0) * ear.h());
    let mut found = Vec::new();
    for y in rows {
        let at = |x: f64| a.roll.to_canvas(dvec2(a.axis + side * x * a.unit, y));
        let steps = (0..150).map(|i| 1.5 - 0.01 * f64::from(i));
        let Some(edge) = steps.into_iter().find(|&x| face.sample(at(x)) > 0.9) else {
            continue;
        };
        for i in 0..10 {
            let texel = face.to_texel(at(edge - 0.1 - 0.02 * f64::from(i)));
            let (h, w) = face.image.shape();
            let within = texel.min_element() >= 0.0 && texel.x < w as f64 && texel.y < h as f64;
            if within {
                let [r, g, b, alpha] = face.image[(texel.y as usize, texel.x as usize)];
                if alpha > 250 {
                    found.push([r, g, b].map(f32::from));
                }
            }
        }
    }
    if found.is_empty() {
        return [255.0; 3];
    }
    median_rgb(&found).map(|v| v.max(1.0))
}

/// `ear` without the skin of the temple above it, which can be on its sheet, and
/// without scraps.
fn whole(ear: &Layer, a: &Anchors) -> Option<Layer> {
    let paint = premultiplied(&ear.image);
    let on = paint.map(|pixel| pixel[3] > 0.02);
    let found = label(&on, true);
    if found.count == 0 {
        return None;
    }
    let mut keep = found.mask(1 + argmax(&found.areas()));
    let line = LINE * 2.0 * a.unit * ear.texels_per_unit().x;
    let line = (line.round() as usize).max(2);
    let outward = (ear.bbox(SOLID)?.cx() - a.roll.to_canvas(dvec2(a.axis, a.eye_y)).x).signum();
    if let Some(temple) = temple(&paint, &keep, outward, line) {
        keep = keep.and_not(&temple);
    }
    let keep = morph::open(&keep, &morph::ellipse(2 * line), 1);
    let mut own = ear.clone();
    let image = ear
        .image
        .zip(&keep, |&pixel, &keep| if keep { pixel } else { [0; 4] });
    own.repaint(image);
    Some(own)
}

/// Follows the outer contour up from the lobe. An ear narrows toward its top.
/// Where the contour then goes outward again, there is a notch, and the outline
/// of the ear goes on inward from it.
fn temple(paint: &Paint, on: &Mask, outward: f64, line: usize) -> Option<Mask> {
    let (h, w) = on.shape();
    let reach = |y: usize| -> Option<f64> {
        let mut row = on.row(y).iter();
        let x = if outward < 0.0 {
            row.position(|&on| on)?
        } else {
            row.rposition(|&on| on)?
        };
        Some(outward * x as f64)
    };
    let deep = line as f64;
    let (mut most, mut notch) = (f64::NEG_INFINITY, None::<(f64, usize)>);
    let mut found = None;
    let mut low = 0;
    for y in (0..h).rev() {
        let Some(reach) = reach(y) else { continue };
        low = low.max(y);
        most = most.max(reach);
        if let Some((least, at)) = &mut notch {
            if reach < *least {
                (*least, *at) = (reach, y);
            } else if reach > *least + 1.5 * deep {
                found = Some(*at);
                break;
            }
        } else if reach < most - deep {
            notch = Some((reach, y));
        }
    }
    let notch = found?;
    let ink = lines(paint, line);
    let rise = (low - notch) / 6;
    let seeds = Grid::from_fn(h, w, |y, x| match on[(y, x)] {
        true if y + rise < notch => 2,
        true if y > notch + line => 1,
        _ => 0,
    });
    let toll = ink.map(|&dark| 1 + (400.0 * dark.max(0.0)) as u32);
    let parts = claim(&seeds, &toll, on);
    let ear = parts.map(|&part| part == 1);
    let rim = morph::dilate(&ear, &morph::ellipse(line), 1);
    let rim = rim.zip(&ink, |&near, &dark| near && dark > 0.12);
    Some(on.and_not(&ear.or(&rim)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::frame::measure;
    use crate::rig::frame::tests::portrait;
    use crate::rig::skull::{Look, On};

    const EAR: [u8; 4] = [225, 160, 140, 255];
    const INK: [u8; 4] = [60, 30, 25, 255];

    /// A head as if drawn turned by `yaw` degrees, with the ear that is nearer
    /// to the viewer beneath its face.
    fn head(yaw: f64) -> (Stack, Anchors) {
        let mut stack = portrait();
        stack.layers.retain(|layer| layer.tag != "ears-l");
        let image = Rgba8::from_fn(80, 64, |y, x| {
            let off = dvec2(x as f64 - 31.5, y as f64 - 39.5) / dvec2(30.0, 38.0);
            match off.length() {
                0.0..0.9 => EAR,
                0.9..1.0 => INK,
                _ => [0; 4],
            }
        });
        let (tag, x) = if yaw > 0.0 {
            ("ears-r", 86.0)
        } else {
            ("ears-l", 190.0)
        };
        let ear = Layer::new(tag, [x, 82.0, 24.0, 30.0], image);
        let face = stack.position("face").unwrap();
        stack.layers.insert(face, ear);
        let stack = Stack::new(stack.world, stack.layers);
        let mut anchors = measure(&stack).unwrap();
        anchors.facing = yaw.to_radians();
        (stack, anchors)
    }

    /// What shows of the ear that a head drawn turned by 25 degrees hides.
    fn half_hidden(stack: &Stack, a: &Anchors, set: HiddenEar) -> Layer {
        let skull = Skull::of(stack, a);
        let near = stack.get("ears-r").unwrap();
        let bounds = a.ears["r"];
        let twin = Twin::of(&skull, &bounds, &bounds);
        let paint_of = premultiplied(&near.image);
        let face = stack.get("face").unwrap();
        let place = [180.0, 76.0, 32.0, 40.0];
        let sheet = Layer::new("ears-l", place, Rgba8::new(160, 128, [0; 4]));
        let shown = Rgba8::from_fn(160, 128, |y, x| {
            let p = sheet.to_canvas(dvec2(x as f64, y as f64) + 0.5);
            if face.sample(p) > 0.02 {
                [0; 4]
            } else {
                bytes(read(near, &paint_of, twin.mirrors(p, set)))
            }
        });
        Layer::new("ears-l", place, shown)
    }

    /// `stack` with `ear` beneath its face.
    fn with(stack: &Stack, ear: &Layer) -> Stack {
        let mut layers = stack.layers.clone();
        layers.insert(stack.position("face").unwrap(), ear.clone());
        Stack::new(stack.world, layers)
    }

    /// The drawing of a stack without hair.
    fn drawing(stack: &Stack) -> Rgb8 {
        let (h, w) = (stack.world.y as usize, stack.world.x as usize);
        let layers = stack.layers.iter();
        let paint: Vec<_> = layers.map(|l| (l, premultiplied(&l.image))).collect();
        Rgb8::from_fn(h, w, |y, x| {
            let p = dvec2(x as f64, y as f64) + 0.5;
            let below = |sum, (layer, paint): &(&Layer, Paint)| over(read(layer, paint, p), sum);
            let [r, g, b, _] = paint.iter().fold([1.0; 4], below);
            [r, g, b].map(|v| (255.0 * v + 0.5) as u8)
        })
    }

    fn painted(yaw: f64) -> (Stack, Anchors) {
        let (mut stack, mut anchors) = head(yaw);
        let picture = drawing(&stack);
        paint(&mut stack, &mut anchors, &picture);
        (stack, anchors)
    }

    /// The boxes around both ears and the middle of the face beside them, as
    /// they show from the front.
    fn from_the_front(stack: &Stack, a: &Anchors) -> ([Rect; 2], f64) {
        let (skull, front) = (Skull::of(stack, a), Look::default());
        let ears = ["r", "l"].map(|side| {
            let to = skull.ear(&a.ears[side], front);
            let ear = stack.get(&format!("ears-{side}")).unwrap();
            let points = ear.solid_points(0.5).into_iter().map(to);
            Rect::of(&points.collect::<Vec<_>>())
        });
        let edges = [100.5, 199.5].map(|x| skull.turned(dvec2(x, 97.0), front, On::Skin).x);
        (ears, f64::midpoint(edges[0], edges[1]))
    }

    #[test]
    fn a_hidden_ear_shows_from_the_front_as_the_mirror_image_of_the_other() {
        for yaw in [-25.0, 25.0] {
            let (stack, anchors) = painted(yaw);
            let far = if yaw > 0.0 { "l" } else { "r" };
            let (ear, face) = (stack.get(&format!("ears-{far}")), stack.get("face"));
            let (ear, face) = (ear.unwrap(), face.unwrap());
            assert!(ear.rank < face.rank && anchors.hidden_ear.is_some());
            for p in ear.solid_points(0.02) {
                assert!(face.sample(p) > 0.85, "{yaw} {p}");
            }
            let ([left, right], middle) = from_the_front(&stack, &anchors);
            let off = [
                left.x0 + right.x1 - 2.0 * middle,
                left.x1 + right.x0 - 2.0 * middle,
                left.y0 - right.y0,
                left.y1 - right.y1,
            ];
            // The face is 100 wide.
            assert!(off.iter().all(|off| off.abs() < 5.0), "{yaw} {off:?}");
        }
    }

    #[test]
    fn what_is_drawn_of_a_hidden_ear_tells_where_it_lies() {
        for (tuck, down) in [(0.4, 0.1), (0.9, 0.1)] {
            lies_where_it_is_drawn(HiddenEar { tuck, down });
        }
    }

    fn lies_where_it_is_drawn(set: HiddenEar) {
        let (stack, mut anchors) = head(25.0);
        let drawn = half_hidden(&stack, &anchors, set);
        let shown = drawn.solid_points(0.5);
        assert!(shown.len() > 200, "{}", shown.len());
        let mut stack = with(&stack, &drawn);
        let picture = drawing(&stack);
        paint(&mut stack, &mut anchors, &picture);
        let found = anchors.hidden_ear.unwrap();
        assert!((found.tuck - set.tuck).abs() < 0.11, "{found:?}");
        assert!((found.down - set.down).abs() < 0.05, "{found:?}");
        let ear = stack.get("ears-l").unwrap();
        // Its rim is a bit softer on the new texels.
        let mut whole = shown.iter().filter(|&&p| drawn.sample(p) > 0.99);
        assert!(whole.all(|&p| ear.sample(p) > 0.5));
        let area = |layer: &Layer| {
            let texels = layer.texels_per_unit();
            layer.solid_points(0.5).len() as f64 / (texels.x * texels.y)
        };
        assert!(
            area(ear) > 1.7 * area(&drawn),
            "{} {}",
            area(ear),
            area(&drawn)
        );
    }

    #[test]
    fn a_scrap_that_does_not_look_like_an_ear_stays_as_it_is() {
        let (stack, mut anchors) = head(25.0);
        let scrap = Layer::new("ears-l", [186.0, 132.0, 12.0, 8.0], Rgba8::new(8, 12, EAR));
        let given = with(&stack, &scrap);
        let mut stack = given.clone();
        paint(&mut stack, &mut anchors, &drawing(&given));
        assert!(stack.layers == given.layers && anchors.hidden_ear.is_none());
    }

    #[test]
    fn a_hidden_ear_lies_where_a_caller_says() {
        let painted = |set| {
            let (mut stack, mut anchors) = head(25.0);
            anchors.hidden_ear = set;
            let picture = drawing(&stack);
            paint(&mut stack, &mut anchors, &picture);
            anchors
        };
        let set = HiddenEar {
            tuck: 0.4,
            down: 0.2,
        };
        let [found, given] = [None, Some(set)].map(painted);
        assert_eq!(given.hidden_ear, Some(set));
        let down = [&found, &given].map(|a| a.ears["l"].cy());
        assert!(down[1] > down[0] + 3.0, "{down:?}");
    }

    #[test]
    fn an_ear_whose_part_ends_early_goes_on_where_the_drawing_shows_it() {
        let (stack, anchors) = head(25.0);
        let set = HiddenEar {
            tuck: 0.4,
            down: 0.1,
        };
        let whole = half_hidden(&stack, &anchors, set);
        let low = whole.bbox(0.5).unwrap().y1 - 3.0;
        let mut part = whole.clone();
        for (y, x, pixel) in part.image.cells_mut() {
            if whole.to_canvas(dvec2(x as f64, y as f64) + 0.5).y > low {
                *pixel = [0; 4];
            }
        }
        let gone = whole.solid_points(0.99).into_iter();
        let gone: Vec<_> = gone.filter(|p| p.y > low + 0.5).collect();
        for (shown, goes_on) in [(&whole, true), (&part, false)] {
            let mut stack = with(&stack, &part);
            let picture = drawing(&with(&head(25.0).0, shown));
            paint(&mut stack, &mut anchors.clone(), &picture);
            let ear = stack.get("ears-l").unwrap();
            let there = gone.iter().filter(|&&p| ear.sample(p) > 0.5).count() as f64;
            let share = there / gone.len() as f64;
            assert!(if goes_on { share > 0.8 } else { share < 0.1 }, "{share}");
        }
    }

    #[test]
    fn an_ear_that_shows_and_a_head_that_faces_the_viewer_stay_as_they_are() {
        let (stack, mut anchors) = head(3.0);
        let mut after = stack.clone();
        paint(&mut after, &mut anchors, &drawing(&stack));
        assert!(after.layers == stack.layers && anchors.hidden_ear.is_none());

        let (stack, mut anchors) = head(25.0);
        let mut both = stack.clone();
        let image = stack.get("ears-r").unwrap().image.clone();
        let ear = Layer::new("ears-l", [190.0, 82.0, 24.0, 30.0], image);
        both.layers.insert(0, ear);
        let mut after = both.clone();
        paint(&mut after, &mut anchors, &drawing(&both));
        assert!(after.layers == both.layers && anchors.hidden_ear.is_none());
    }

    #[test]
    fn nothing_fills_the_gap_between_an_ear_and_the_border_of_its_sheet() {
        let paint = Paint::from_fn(40, 40, |y, _| [f32::from(u8::from(y > 2 && y < 37)); 4]);
        assert!(closed(&paint, &Gray::new(40, 40, 1.0), 3) == paint);
    }

    #[test]
    fn the_skin_of_the_temple_above_an_ear_is_not_part_of_it() {
        let (_, anchors) = head(25.0);
        let image = Rgba8::from_fn(200, 120, |y, x| {
            let off = dvec2(x as f64 - 60.0, y as f64 - 130.0) / dvec2(40.0, 60.0);
            match off.length() {
                0.0..0.9 => EAR,
                0.9..1.0 => INK,
                _ if (4..90).contains(&y) && (12..110).contains(&x) => EAR,
                _ => [0; 4],
            }
        });
        let ear = Layer::new("ears-r", [88.0, 60.0, 24.0, 40.0], image);
        let whole = whole(&ear, &anchors).unwrap();
        let shown = |y: usize, x: usize| whole.image[(y, x)][3] > 0;
        assert!(!shown(30, 60) && !shown(10, 40) && !shown(50, 100));
        assert!(shown(130, 60) && shown(80, 60) && shown(130, 21) && shown(188, 60));
    }
}

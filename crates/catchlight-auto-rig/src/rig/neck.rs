use std::sync::Arc;

use glam::{DVec2, dvec2};

use super::build::{HEAD_ROLL, ROLL_KEYS, Rig, turn_axes};
use super::jaw_shadow::light;
use super::layers::{Layer, SOLID};
use super::parts::painted_grid;
use super::tree::{Axis, Deform, Part};
use crate::ops::math::{arange, linspace, median, median_rgb, quantile, ramp, smoothstep};

/// How much of the jaw's motion the skin right under it takes along.
const SLIDE: f64 = 0.55;

/// The neck between the jaw and the clothes: half its width and the middle of
/// it.
#[derive(Debug, Clone, Copy)]
struct Throat {
    radius: f64,
    middle: f64,
}

impl Rig {
    fn neck_join(&self, chin_y: f64) -> f64 {
        let stack = &self.stack;
        let found = stack.get("neck").and_then(|neck| neck.bbox(SOLID));
        let Some(neck) = found.filter(|neck| neck.y1 > chin_y) else {
            return self.anchors.shoulder_y;
        };
        let Some(top) = stack.get("topwear") else {
            return self.anchors.shoulder_y.min(neck.y1);
        };
        let columns = linspace(-0.2, 0.2, 9);
        let rows = arange(chin_y.floor(), neck.y1, 1.0);
        let covered = |y: &f64| {
            let hits = columns
                .iter()
                .filter(|&&x| top.sample(dvec2(neck.cx() + x * neck.w(), y + 0.5)) >= SOLID);
            2 * hits.count() >= columns.len()
        };
        let covered: Vec<bool> = rows.iter().map(covered).collect();
        let run = (0.05 * neck.h()).round_ties_even().max(3.0) as usize;
        let start = covered.windows(run).position(|run| !run.contains(&false));
        start.map_or(neck.y1, |start| rows[start])
    }

    fn neck_jaw(&self, chin_y: f64) -> f64 {
        let stack = &self.stack;
        let found = stack.get("neck").and_then(|neck| neck.bbox(SOLID));
        let (Some(neck), Some(face)) = (found, stack.get("face")) else {
            return chin_y;
        };
        if neck.y0 >= chin_y {
            return chin_y;
        }
        // The layer can include shoulders wider than the face. Probe the
        // throat just above the chin so the contacts stay on the jaw.
        let start = chin_y - 0.1 * self.anchors.face.h();
        let Throat {
            radius, middle: x, ..
        } = self.neck_span(start, chin_y + 1.0);
        let rows = arange(neck.y0.floor(), chin_y.ceil(), 1.0);
        let meets = [x - 0.7 * radius, x + 0.7 * radius].map(|x| {
            let covered = |y: &&f64| face.sample(dvec2(x, **y + 0.5)) >= SOLID;
            rows.iter().rfind(covered).map_or(chin_y, |y| y + 0.5)
        });
        f64::midpoint(meets[0], meets[1]).min(chin_y)
    }

    /// The rows between which the neck bends as the head tilts. The collar
    /// stays vertical while the upper vertebrae carry the skull, so the head
    /// turns about the middle of that bend.
    pub(super) fn neck_bend(&self) -> Option<(f64, f64)> {
        self.stack.get("neck")?;
        let chin = self.chin().y;
        let reach = 0.12 * self.anchors.face.h();
        let top = self.neck_jaw(chin) - reach;
        Some((top, self.neck_join(chin).clamp(top + 1.0, chin + reach)))
    }

    /// What a tilt of the head does to the neck, and what a turn and nod do.
    pub(super) fn neck_motion(&self) -> Option<[Deform<'_>; 2]> {
        let bend = self.neck_bend()?;
        let chin = self.chin().y;
        let (jaw, collar) = (self.neck_jaw(chin), self.neck_join(chin));
        let throat = self.neck_span(jaw, collar);
        let bottom = self.stack.get("neck").and_then(|neck| neck.bbox(SOLID));
        let root = match (bottom, self.stack.get("topwear")) {
            (Some(neck), None) => neck.y1.min(collar + 0.06 * self.anchors.face.h()),
            _ => collar,
        };
        Some([
            self.neck_roll(bend, throat),
            self.neck_follow(throat, jaw, root),
        ])
    }

    fn neck_roll<'a>(
        &self,
        (top, root): (f64, f64),
        Throat { radius, middle }: Throat,
    ) -> Deform<'a> {
        let pivot = self.chin();
        let height = self.anchors.face.h();
        let degrees = self.tuning.roll_degrees;
        Deform::each([Axis::new(&HEAD_ROLL, ROLL_KEYS)], move |p, v| {
            let angle = v[0] / 30.0 * degrees.to_radians();
            let share = ((root - p.y) / (root - top)).clamp(0.0, 1.0);
            // Integrate a linearly growing tilt along the centre line.
            // Above the bend this agrees with the rigid head rotation.
            let arm = if p.y < top {
                f64::midpoint(root, top) - p.y
            } else {
                0.5 * share * (root - p.y)
            };
            let axis = dvec2(pivot.x, p.y) + arm * dvec2(-angle.sin(), 1.0 - angle.cos());
            let rise = (pivot.y - p.y) / height;
            // Keep the outside of the bend from following the axis
            // inwards under the ear. The inside is already opening.
            let lateral = p.x - pivot.x;
            let outer = ((p.x - middle) * angle.signum()).clamp(0.0, radius);
            let flare = 0.19
                * smoothstep((rise + 0.04) / 0.38)
                * smoothstep((0.46 - rise) / 0.20)
                * (v[0] / 30.0).abs();
            let width = lateral + outer * flare * angle.signum();
            axis + DVec2::from_angle(-angle * share) * width
        })
    }

    /// The throat, excluding flared shoulders.
    fn neck_span(&self, jaw_y: f64, join_y: f64) -> Throat {
        let chin = self.chin().x;
        let none = Throat {
            radius: 1.0,
            middle: chin,
        };
        let Some(neck) = self.stack.get("neck") else {
            return none;
        };
        let solid = |x: f64, y: f64| neck.sample(dvec2(x, y + 0.5)) >= SOLID;
        let away = arange(0.0, 0.8 * self.anchors.rx, 1.0);
        let span = |y: f64| {
            // The chin of a head turned in the drawing lies beside the neck.
            let aside = away.iter().flat_map(|&away| [chin - away, chin + away]);
            let x = aside.into_iter().find(|&x| solid(x, y))?;
            let reach = |step: f64| {
                let mut at = x;
                while solid(at + step, y) && (at - x).abs() < 4.0 * self.anchors.rx {
                    at += step;
                }
                at
            };
            Some((reach(-1.0), reach(1.0)))
        };
        let mut rows = arange(jaw_y.ceil(), join_y, 1.0).into_iter();
        rows.find_map(span).map_or(none, |(left, right)| Throat {
            radius: (0.5 * (right - left)).max(1.0),
            middle: f64::midpoint(left, right),
        })
    }

    /// The jaw slides over the neck. A strip of skin moves with the shadow on
    /// it, and only a small share of that reaches the neck's outline.
    fn neck_follow(&self, Throat { radius, middle }: Throat, jaw: f64, root: f64) -> Deform<'_> {
        let (chin, height) = (self.chin(), self.anchors.face.h());
        // A shadow that is not a sheet of its own is painted on the neck.
        let painted = self.stack.get("face-shadow").is_none();
        Deform::new(turn_axes(), move |points, v| {
            let look = self.look(v);
            let (yaw, nod) = (self.turned(look), self.nodded(look));
            let cast = self.skull.cast(look, light(nod).length);
            let moved = self.skull.chin(look);
            let least = dvec2(-0.24 * radius, -0.05 * height);
            let most = dvec2(0.24 * radius, 0.24 * (root - chin.y).max(0.0));
            let slide = |by: DVec2| (SLIDE * by).clamp(least, most);
            let crown = slide(moved);
            let follow = |&p: &DVec2| {
                let side = ((p.x - middle) / radius).clamp(-1.0, 1.0);
                let rise = (chin.y - p.y) / height;
                let travel = smoothstep((root - p.y) / (root - jaw).max(0.75 * radius));
                let (front, by) = if painted {
                    (1.0 - side * side, cast(p) - p)
                } else {
                    (1.0, moved * dvec2(0.18, 0.06))
                };
                // Widen the upper sides towards the mastoids as the jaw turns
                // away. Let the cast slide inside. The far side is covered by
                // the cheek. Leave room there for the outside of a
                // simultaneous roll.
                let far = smoothstep(yaw * side / 0.7);
                let flare =
                    0.24 * smoothstep((rise - 0.04) / 0.32) * yaw.hypot(nod).min(1.0) * (1.0 - far)
                        - 0.18 * smoothstep((rise + 0.04) / 0.38) * far;
                let share = dvec2(0.04 + 0.96 * front, 0.16 + 0.84 * front);
                let throat = slide(by) * share + dvec2(radius * side * flare, 0.0);
                // Blend to a single translation up inside the head.
                // Projecting each hidden texel onto the skull folds
                // the neck back on itself at the extremes.
                p + travel * throat.lerp(crown, smoothstep((rise - 0.25) / 0.32))
            };
            points.iter().map(follow).collect()
        })
    }
}

/// A neck layer can include the inside of a collar and even both
/// shoulders. The neck stays nearly upright above them. Measure that run
/// first, before the lapels have a chance to widen the silhouette.
struct Collar {
    sides: [f64; 2],
    outer: Vec<DVec2>,
    inner: Vec<DVec2>,
}

impl Collar {
    fn measure(neck: &Layer, face: Option<&Layer>, chin: DVec2, height: f64) -> Option<Self> {
        let at = neck.to_texel(chin);
        let scale = neck.texels_per_unit();
        let (h, w) = neck.image.shape();
        if !(0.0..w as f64).contains(&at.x) {
            return None;
        }
        let centre = at.x as usize;
        let row = |rise: f64| ((at.y - rise * height * scale.y) as usize).min(h);
        let solid = |y: usize, x: usize| neck.image[(y, x)][3] >= 128;
        let mut widths = [Vec::new(), Vec::new()];
        for y in row(0.145)..row(0.105) {
            if solid(y, centre) {
                let left = (0..centre).rev().take_while(|&x| solid(y, x)).count();
                let right = (centre..w).take_while(|&x| solid(y, x)).count();
                widths[0].push((centre - left) as f64);
                widths[1].push((centre + right) as f64);
            }
        }
        if widths[0].len() < 2 {
            return None;
        }
        let [left, right] = widths.each_ref().map(|v| median(v));
        let radius = (right - left) * 0.5;
        let mid = f64::midpoint(left, right);
        if radius < 6.0 || radius > 0.4 * height * scale.x {
            return None;
        }
        let start = row(0.105);
        let run = (0.06 * radius * scale.y / scale.x).ceil().max(2.0) as usize;
        let contact = |x: usize, marked: &dyn Fn(usize) -> bool| {
            let mut depth = 0;
            for y in start..h {
                if solid(y, x) && marked(y) {
                    depth += 1;
                    if depth == run {
                        return Some(neck.to_canvas(dvec2(x as f64 + 0.5, (y + 1 - run) as f64)));
                    }
                } else {
                    depth = 0;
                }
            }
            None
        };
        let mut outer = Vec::new();
        let mut inner = Vec::new();
        // A turn-down collar can be the same colour as the skin. Hold
        // the outside of the column wherever the paint flares out.
        for (edge, outward) in [(left, -1.), (right, 1.)] {
            let x = edge + outward * (0.04 * radius).max(1.0);
            if (0.0..w as f64).contains(&x)
                && let Some(mut p) = contact(x as usize, &|_| true)
            {
                p.x = neck.to_canvas(dvec2(edge, 0.)).x;
                outer.push(p);
            }
        }
        // Follow the lapels inward, including collars wholly inside the
        // silhouette. Learn the shaded and lit tones from the throat, with
        // less weight on lightness so a cast shadow need not be a seam.
        let lab = |y, x| {
            let [r, g, b, _] = neck.image[(y, x)];
            crate::ops::color::srgb_to_lab([r, g, b].map(f32::from))
        };
        let mut skin = Vec::new();
        for y in [row(0.13), start, row(0.06)] {
            for fraction in [-0.7, -0.35, 0., 0.35, 0.7] {
                let x = (mid + fraction * radius) as usize;
                if y < h && solid(y, x) {
                    skin.push(lab(y, x));
                }
            }
        }
        // The entire upper neck can be in shade. Sample unshadowed
        // skin on either side of the mouth so the light below the cast
        // stays mobile, even when the collar itself is nearly white.
        let lit = face.and_then(|face| {
            let mut cheeks = Vec::new();
            for rise in [0.16, 0.19, 0.22] {
                for side in [-0.9, -0.6, 0.6, 0.9] {
                    let p =
                        neck.to_canvas(dvec2(mid + side * radius, at.y - rise * height * scale.y));
                    let sample = face.to_texel(p);
                    if sample.min_element() >= 0. && sample.cmplt(face.size()).all() {
                        let [r, g, b, alpha] = face.image[(sample.y as usize, sample.x as usize)];
                        if alpha >= 240 {
                            cheeks.push([r, g, b].map(f32::from));
                        }
                    }
                }
            }
            (cheeks.len() >= 4).then(|| crate::ops::color::srgb_to_lab(median_rgb(&cheeks)))
        });
        if !skin.is_empty() {
            for i in -18..=18 {
                let x = (mid + f64::from(i) * 0.05 * radius) as usize;
                let changed = |y| {
                    let [l, a, b] = lab(y, x);
                    let difference = |[v, u, w]: [f32; 3]| {
                        (0.45 * (l - v)).powi(2) + (a - u).powi(2) + (b - w).powi(2)
                    };
                    skin.iter().all(|&tone| difference(tone) > 12.0_f32.powi(2))
                        && lit.is_none_or(|tone| difference(tone) > 8.0_f32.powi(2))
                };
                inner.extend(contact(x, &changed));
            }
        }
        let sides = [left, right].map(|x| neck.to_canvas(dvec2(x, 0.)).x);
        (!(outer.is_empty() && inner.is_empty())).then_some(Self {
            sides,
            outer,
            inner,
        })
    }

    /// Keep a whole cell diagonal still around every contact. Otherwise
    /// a moving vertex inside the skin pulls adjacent cloth along with it.
    fn follow(&self, mut p: DVec2, diagonal: f64) -> f64 {
        let [left, right] = self.sides;
        p.x = p.x.clamp(left, right);
        let radius = 0.5 * (right - left);
        let distance = |contacts: &[DVec2], vertical: f64| {
            contacts
                .iter()
                .map(|seam| {
                    let gap = *seam - p;
                    gap.x.powi(2) + (vertical * gap.y.max(0.)).powi(2)
                })
                .fold(f64::INFINITY, f64::min)
                .sqrt()
        };
        // Spread the bend up the upright sides but leave room for the
        // throat to move inside the narrower opening between the lapels.
        let outside =
            (distance(&self.outer, 0.6) - diagonal) / (radius - diagonal).max(0.5 * radius);
        let inside = (distance(&self.inner, 1.0) - diagonal) / (0.55 * radius);
        // A long linear section distributes strain evenly. Round off
        // both ends so the skin meets the collar with zero slope.
        ramp(outside.min(inside))
    }
}

pub(super) fn apply_head_motion<'a>(
    part: &mut Part<'a>,
    face: Option<&Layer>,
    chin: DVec2,
    height: f64,
    mut motion: [Deform<'a>; 2],
) {
    if let Some(collar) = Collar::measure(part.layer, face, chin, height) {
        // Only the head controls stop at the collar. The rest
        // of the torso motion still carries the entire layer.
        let [_, _, w, h] = part.layer.place;
        let cells = 56;
        part.mesh = painted_grid(part.layer, cells);
        let diagonal = std::f64::consts::SQRT_2 * w.max(h) / cells as f64;
        let collar = Arc::new(collar);
        motion = motion.map(|deform| {
            let collar = Arc::clone(&collar);
            Deform::new(deform.axes, move |points, keys| {
                let mut posed = (deform.field)(points, keys);
                for (&p, q) in points.iter().zip(&mut posed) {
                    *q = p.lerp(*q, collar.follow(p, diagonal));
                }
                posed
            })
        });
    }
    part.deforms.extend(motion);
}

/// Some separated necks end in two prongs tracing the jaw. Join the prongs
/// underneath opaque face paint before extending the neck toward the ears.
pub(super) fn fill_cut(neck: &Layer, face: &Layer) -> Option<Layer> {
    let head = face.bbox(SOLID)?;
    let (h, w) = neck.image.shape();
    if neck.rank >= face.rank || w < 6 || h < 3 {
        return None;
    }
    let chin: Vec<_> = face
        .solid_points(SOLID)
        .into_iter()
        .filter(|p| p.y > head.y1 - 0.05 * head.h())
        .map(|p| p.x)
        .collect();
    let at = neck.to_texel(dvec2(median(&chin), head.y1 + 0.015 * head.h()));
    if !(0.0..w as f64).contains(&at.x) || !(0.0..h as f64).contains(&at.y) {
        return None;
    }
    let solid = |y: usize, x: usize| neck.image[(y, x)][3] >= 150;
    let (cx, row) = (at.x as usize, at.y as usize);
    if !solid(row, cx) {
        return None;
    }
    let lo = (0..=cx).rev().take_while(|&x| solid(row, x)).last()?;
    let hi = (cx..w).take_while(|&x| solid(row, x)).last()?;
    let width = (hi - lo + 1) as f64;
    let tops: Vec<_> = (0..w).map(|x| (0..=row).find(|&y| solid(y, x))).collect();
    let heights = |l: usize, r: usize, q: f64| {
        let ys: Vec<_> = tops[l..=r].iter().flatten().map(|&y| y as f64).collect();
        quantile(&ys, q)
    };
    let wing = (0.3 * width) as usize;
    let middle = (0.13 * width) as usize;
    let sides = heights(lo, (lo + wing).min(hi), 0.2).max(heights(
        hi.saturating_sub(wing).max(lo),
        hi,
        0.2,
    ));
    let centre = heights(
        cx.saturating_sub(middle).max(lo),
        (cx + middle).min(hi),
        0.5,
    );
    let scale = neck.texels_per_unit();
    if centre - sides < (0.06 * head.h() * scale.y).max(2.0) {
        return None;
    }
    let band = (0.025 * head.h() * scale.y).round().max(2.0) as usize;
    let colours: Vec<_> = tops
        .iter()
        .enumerate()
        .map(|(x, top)| {
            let top = (*top)?;
            let samples: Vec<_> = ((top + band).min(h - 1)..=(top + 2 * band).min(h - 1))
                .filter(|&y| solid(y, x))
                .map(|y| neck.image[(y, x)].map(f32::from))
                .collect();
            (!samples.is_empty()).then(|| median_rgb(&samples))
        })
        .collect();
    let mut result = neck.clone();
    let mut changed = false;
    let pad = (0.08 * width) as usize;
    for y in 0..row {
        let cols = lo.saturating_sub(pad)..=(hi + pad).min(w - 1);
        let mut seen = cols.filter(|&x| solid(y, x));
        let Some(left) = seen.next() else { continue };
        let Some(right) = seen.next_back() else {
            continue;
        };
        if left as f64 > at.x - 0.22 * width || (right as f64) < at.x + 0.22 * width {
            continue;
        }
        for x in left + 1..right {
            let (Some(top), Some(colour)) = (tops[x], colours[x]) else {
                continue;
            };
            if y >= top {
                continue;
            }
            let point = neck.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5));
            if face.sample(point) < 0.99 {
                continue;
            }
            let pixel = &mut result.image[(y, x)];
            let alpha = f32::from(pixel[3]) / 255.0;
            for (c, ink) in pixel[..3].iter_mut().zip(colour) {
                *c = (f32::from(*c) * alpha + ink * (1.0 - alpha)).round() as u8;
            }
            pixel[3] = 255;
            result.alpha[(y, x)] = 1.0;
            changed = true;
        }
    }
    changed.then_some(result)
}

#[cfg(test)]
mod tests {
    use catchlight_core::{Model as Loaded, NodeId, ParamId};

    use super::*;
    use crate::grid::Rgba8;
    use crate::rig::build::document;
    use crate::rig::build::tests::{character, solid};
    use crate::rig::fields;
    use crate::rig::frame::tests::portrait;
    use crate::rig::layers::Stack;

    #[test]
    fn a_neck_cut_at_the_jaw_gains_backing_only_beneath_the_face() {
        let colour = [150, 110, 86, 255];
        let neck = Layer::new(
            "neck",
            [2.0, 8.0, 30.0, 32.0],
            Rgba8::from_fn(32, 30, |y, x| {
                let top = 12.0 - (x as f64 - 14.5).abs() * 0.8;
                if (y as f64) < top { [0; 4] } else { colour }
            }),
        );
        let face = Layer::new(
            "face",
            [0.0, 0.0, 34.0, 28.0],
            Rgba8::from_fn(28, 34, |y, x| {
                let chin = 27. - (x as f64 - 17.).abs() * 0.35;
                if y as f64 <= chin && (4..31).contains(&x) {
                    [216, 180, 150, 255]
                } else {
                    [0; 4]
                }
            }),
        );
        let stack = Stack::new(dvec2(34.0, 45.0), vec![neck, face]);
        let neck = &stack.layers[0];
        let face = &stack.layers[1];
        let filled = fill_cut(neck, face).unwrap();
        assert_eq!(neck.image[(6, 14)][3], 0);
        assert_eq!(filled.image[(6, 14)], colour);
        for (y, x, p) in neck.image.cells() {
            let point = neck.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5));
            if p[3] == 255 || face.sample(point) < 0.99 {
                assert_eq!(*p, filled.image[(y, x)]);
            }
        }
        assert!(fill_cut(&filled, face).is_none());
    }

    #[test]
    fn a_turn_slides_the_painted_cast_between_stable_neck_contours() {
        use crate::rig::material::bind;
        use crate::rigmeasure::{geometry, mesh};

        let mut stack = character();
        let index = stack.position("neck").unwrap();
        // Below the painted shadow the skin matches the cheeks. The
        // light edge of the cast must remain mobile on a bare neck.
        let painted = Rgba8::from_fn(65, 40, |y, _| {
            if y < 29 {
                [149, 91, 70, 255]
            } else {
                [230, 190, 170, 255]
            }
        });
        stack.layers[index] = Layer::new("neck", [130., 130., 40., 65.], painted);
        let rig = Rig::new(&stack, None).unwrap();
        let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
        let neck = NodeId::new("neck").unwrap();
        let neutral = geometry(&model, &[], [&neck]).unwrap();
        let at = [
            dvec2(-19.9, 37.),
            dvec2(0., 37.),
            dvec2(19.9, 37.),
            dvec2(0., 12.),
            dvec2(-19.9, 60.),
            dvec2(19.9, 60.),
        ];
        let tracked = bind(&neutral[&neck], &mesh(&model, &neck).unwrap().tris, &at);
        let [yaw, pitch, roll] =
            ["head_yaw", "head_pitch", "head_roll"].map(|name| ParamId::new(name).unwrap());
        for degrees in [-30., 30.] {
            for axis in [&yaw, &pitch, &roll] {
                let posed = geometry(&model, &[(axis, degrees)], [&neck]).unwrap();
                let probes = tracked.evaluate(&posed[&neck]);
                let d = std::array::from_fn::<_, 6, _>(|i| probes[i].unwrap() - at[i]);
                assert!(d[3].length() < 1.0, "{axis:?} {degrees} {d:?}");
                if axis == &yaw {
                    assert!(d[4].x.abs() < 2. && d[5].x.abs() < 2., "{degrees} {d:?}");
                    // The visible side flares towards the ear. The other
                    // side tucks in behind the cheek.
                    for (upper, lower) in [(4, 0), (5, 2)] {
                        let swing = (d[upper].x - d[lower].x) * degrees.signum();
                        assert!(swing < -0.5, "{degrees} {d:?}");
                    }
                    // The painted shadow can travel with the chin without
                    // crushing the narrow half of the throat.
                    for edge in [0, 2] {
                        let width = probes[edge].unwrap().distance(probes[1].unwrap());
                        assert!((15.0..25.0).contains(&width), "{degrees} {width}");
                    }
                }
                if axis == &roll {
                    assert!(d[0].y * d[2].y < 0.0);
                    assert!(d[1].x * degrees.signum() < -0.1);
                } else {
                    assert!(
                        d[0].length() < 2.0 && d[2].length() < 2.0,
                        "{axis:?} {degrees} {d:?}"
                    );
                    let swing = if axis == &yaw { d[1].x } else { d[1].y };
                    assert!(swing * degrees.signum() > 3.0);
                }
            }
        }
    }

    #[test]
    fn a_collar_painted_on_the_neck_moves_with_the_body_and_not_the_head() {
        use crate::rig::material::bind;
        use crate::rigmeasure::{geometry, mesh};

        let [yaw, pitch, roll, body] = ["head_yaw", "head_pitch", "head_roll", "body_move_x"]
            .map(|name| ParamId::new(name).unwrap());
        let neck = NodeId::new("neck").unwrap();
        // The first two collars cut into the throat without changing
        // the silhouette. The last is indistinguishable by colour.
        let light = [220, 170, 136, 255];
        let dark = [75, 48, 38, 255];
        for (skin, cloth, panel, edge) in [
            (light, [22, 20, 31, 255], 16..25, 16.5),
            (dark, [223, 225, 234, 255], 16..25, 16.5),
            (light, light, 25..50, 25.5),
        ] {
            let image = Rgba8::from_fn(105, 100, |y, x| {
                let side = (2 * x + 1).abs_diff(100) / 2;
                if y >= 68 && panel.contains(&side) {
                    cloth
                } else if side < 25 {
                    skin
                } else {
                    [0; 4]
                }
            });
            let mut stack = character();
            let at = stack.position("neck").unwrap();
            stack.layers[at] = Layer::new("neck", [100., 85., 100., 105.], image);
            let rig = Rig::new(&stack, None).unwrap();
            let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
            let neutral = geometry(&model, &[], [&neck]).unwrap();
            let points = [dvec2(-edge, 46.5), dvec2(edge, 46.5), dvec2(0., 49.)];
            let probes = bind(&neutral[&neck], &mesh(&model, &neck).unwrap().tris, &points);
            let pose = |keys: &[(&ParamId, f64)]| {
                let posed = geometry(&model, keys, [&neck]).unwrap();
                probes
                    .evaluate(&posed[&neck])
                    .into_iter()
                    .map(|p| p.unwrap())
                    .collect::<Vec<_>>()
            };
            for turn in [-30., 30.] {
                for tilt in [-30., 30.] {
                    let turned = pose(&[(&yaw, turn), (&roll, tilt), (&pitch, -turn)]);
                    for i in 0..2 {
                        assert!(
                            turned[i].distance(points[i]) < 0.01,
                            "{cloth:?} {turn} {tilt} {turned:?}"
                        );
                    }
                }
            }
            assert!(pose(&[(&yaw, 30.)])[2].distance(points[2]) > 1.);
            let moved = pose(&[(&body, 10.)]);
            let tilted = pose(&[(&body, 10.), (&yaw, -30.), (&roll, 30.)]);
            for i in 0..2 {
                assert!(moved[i].distance(points[i]) > 1.);
                assert!(tilted[i].distance(moved[i]) < 0.01);
            }
        }
    }

    #[test]
    fn a_short_neck_without_shoulders_bends_without_folding_or_dragging_its_base() {
        use crate::rig::layers::with_neck_under_face;
        use crate::rig::material::bind;
        use crate::rigmeasure::{geometry, mesh};

        let [yaw, pitch, roll] =
            ["head_yaw", "head_pitch", "head_roll"].map(|name| ParamId::new(name).unwrap());
        let neck = NodeId::new("neck").unwrap();
        for separate in [false, true] {
            let mut layers = portrait().layers;
            layers.retain(|l| !matches!(l.name.as_str(), "torso" | "pelvis" | "mouth"));
            layers.insert(1, solid("neck", [130., 125., 40., 47.]));
            if separate {
                let mut cast = solid("neck-shadow", [130., 140., 40., 25.]);
                cast.masks.push("neck".into());
                layers.insert(2, cast);
            }
            let stack = with_neck_under_face(Stack::new(portrait().world, layers));
            let rig = Rig::new(&stack, None).unwrap();
            let model = Loaded::from_clm_file(&document(&rig).unwrap()).unwrap();
            let neutral = geometry(&model, &[], [&neck]).unwrap();
            let tris = mesh(&model, &neck).unwrap().tris;
            let base = [dvec2(-15., 28.5), dvec2(15., 28.5)];
            let anchor = bind(&neutral[&neck], &tris, &base);
            for turn in [-30., 30.] {
                for nod in [-30., 30.] {
                    for tilt in [-30., 30.] {
                        let pose = [(&yaw, turn), (&pitch, nod), (&roll, tilt)];
                        let posed = geometry(&model, &pose, [&neck]).unwrap();
                        let moved = anchor.evaluate(&posed[&neck]);
                        for (at, to) in base.iter().zip(moved) {
                            assert!(
                                at.distance(to.unwrap()) < 1.,
                                "{separate} {pose:?} {at:?} {to:?}"
                            );
                        }
                        for &[i, j, k] in &tris {
                            let area = |points: &[DVec2]| {
                                (points[j] - points[i]).perp_dot(points[k] - points[i])
                            };
                            let ratio = area(&posed[&neck]) / area(&neutral[&neck]);
                            assert!(
                                ratio > 0.,
                                "{separate} {pose:?} {ratio} {:?}",
                                neutral[&neck][i]
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn above_its_bend_the_neck_tilts_with_the_head() {
        let rig = Rig::new(&character(), None).unwrap();
        let [tilt, _] = rig.neck_motion().unwrap();
        let (top, root) = rig.neck_bend().unwrap();
        let chin = rig.chin();
        let at = [
            dvec2(chin.x - 5.0, top - 2.0),
            dvec2(chin.x, top - 9.0),
            dvec2(chin.x + 5.0, root),
        ];
        let pivot = dvec2(chin.x, f64::midpoint(top, root));
        assert_eq!((tilt.field)(&at, &[0.0]), at);
        for roll in [-30.0, 30.0] {
            let degrees = rig.tuning.roll_degrees * roll / 30.0;
            let head = |p| fields::head_roll(p, pivot, chin.y, 30.0, degrees, 0.0);
            let posed = (tilt.field)(&at, &[roll]);
            assert!(posed[1].distance(head(at[1])) < 0.2, "{posed:?}");
            assert!(posed[0].distance(head(at[0])) < 1.2, "{posed:?}");
            assert!(posed[2].distance(at[2]) < 1e-9, "{posed:?}");
        }
    }

    #[test]
    fn raised_lapels_leave_the_exposed_throat_free_to_bend() {
        let mut stack = character();
        stack.layers.retain(|l| l.tag != "topwear");
        let collar = Rgba8::from_fn(80, 110, |y, x| {
            [
                66,
                60,
                62,
                if y >= 41 || !(20..90).contains(&x) {
                    255
                } else {
                    0
                },
            ]
        });
        stack
            .layers
            .push(Layer::new("topwear", [95., 145., 110., 80.], collar));
        let rig = Rig::new(&stack, None).unwrap();
        let chin = rig.chin();
        let (jaw, root) = (rig.neck_jaw(chin.y), rig.neck_join(chin.y));
        assert!(rig.anchors.shoulder_y < jaw && root > jaw + 5.0);
        let rows = [jaw, f64::midpoint(jaw, root), root].map(|y| dvec2(chin.x, y));
        let [_, turn] = rig.neck_motion().unwrap();
        let posed = (turn.field)(&rows, &[30.0, 0.0]);
        let travel = |i: usize| posed[i].x - rows[i].x;
        assert!(travel(0) > 1.0 && (0.2..0.8).contains(&(travel(1) / travel(0))));
        assert_eq!(posed[2], rows[2]);
    }
}

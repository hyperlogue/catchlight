use std::sync::Arc;

use glam::{DVec2, dvec2};

use super::build::{HEAD_ROLL, ROLL_KEYS, Rig, turn_axes};
use super::fields;
use super::layers::{Layer, SOLID};
use super::parts::painted_grid;
use super::tree::{Axis, Deform, Part};
use crate::ops::math::{arange, linspace, median, median_rgb, quantile, smoothstep};

pub(super) const NECK_RESPONSE: f64 = 0.5;
/// How much more the neck leans after a turn with the head lowered, and
/// less with it raised, at a full nod.
const NECK_NOD: f64 = 0.25;

/// The neck between the jaw and the clothes: the row it starts from, half its
/// width and the middle of it.
#[derive(Debug, Clone, Copy)]
struct Throat {
    base: f64,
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

    // The collar stays vertical while the upper vertebrae carry the skull.
    // The effective centre of rotation is halfway along that bend.
    pub(super) fn neck_bend(&self) -> Option<(f64, f64)> {
        self.track.as_ref()?;
        self.stack.get("neck")?;
        let chin = self.chin().y;
        let reach = 0.12 * self.anchors.face.h();
        let top = self.neck_jaw(chin) - reach;
        let root = self.neck_join(chin).min(chin + reach);
        (root > top + 1.0).then_some((top, root))
    }

    pub(super) fn neck_roll<'a>(&self) -> Deform<'a> {
        let pivot = self.chin();
        let bend = self.neck_bend();
        let jaw = self.neck_jaw(pivot.y);
        let Throat {
            base: join,
            radius,
            middle,
        } = self.neck_span(jaw, self.neck_join(pivot.y));
        let height = self.anchors.face.h();
        let degrees = self.tuning.roll_degrees;
        let socket = self.neck_socket(jaw);
        Deform::each([Axis::new(&HEAD_ROLL, ROLL_KEYS)], move |p, v| {
            if let Some((top, root)) = bend {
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
                return axis + DVec2::from_angle(-angle * share) * width;
            }
            let share = NECK_RESPONSE + (1.0 - NECK_RESPONSE) * socket(p);
            p.lerp(
                fields::neck_lean(p, pivot, jaw, join, v[0] / 30.0 * degrees),
                share,
            )
        })
    }

    // The paint hidden behind the cheeks must move with the skull. Otherwise
    // the top edge of a broad neck swings out from under the ear on a tilt.
    fn neck_socket(&self, jaw: f64) -> impl Fn(DVec2) -> f64 + use<> {
        let rise = (0.30 * self.anchors.face.h()).max(1.0);
        move |p| smoothstep((jaw - p.y) / rise)
    }

    /// The throat, excluding flared shoulders.
    fn neck_span(&self, jaw_y: f64, join_y: f64) -> Throat {
        let chin = self.chin().x;
        let none = Throat {
            base: join_y,
            radius: 0.0,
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
        let rows = arange(jaw_y.ceil(), join_y, 1.0);
        let mut rows = rows.into_iter();
        let Some((left, right)) = rows.find_map(span) else {
            return none;
        };
        let wide = |(l, r): (f64, f64)| r - l > 1.3 * (right - left);
        let base = rows.find(|&y| span(y).is_none_or(wide));
        Throat {
            base: base.unwrap_or(join_y),
            radius: 0.5 * (right - left),
            middle: f64::midpoint(left, right),
        }
    }

    pub(super) fn neck_follow(&self) -> Deform<'_> {
        let pivot = self.chin();
        let jaw = self.neck_jaw(pivot.y);
        let collar = self.neck_join(pivot.y);
        let Throat {
            base,
            radius,
            middle,
        } = self.neck_span(jaw, collar);
        let degrees = self.tuning.neck_follow_degrees;
        if self.neck_lean_override {
            return Deform::each(turn_axes(), move |p, v| {
                let (yaw, pitch) = self.angles(v);
                fields::neck_follow(p, base, yaw * (1.0 - NECK_NOD * pitch) * degrees)
            });
        }
        let (a, t) = (&self.anchors, &self.tuning);
        // A raised lapel or shoulder can reach the cheek beside a long open
        // neckline. Bend down to the measured opening in front of the neck.
        let base = base.max(jaw + 1.0);
        let socket = self.neck_socket(jaw);
        let shade = self.track.as_ref().and_then(|_| {
            if radius < 1.0 || self.stack.get("face-shadow").is_some() {
                return None;
            }
            super::jaw_shadow::Jaw::measure(self.stack.get("face")?, a)
        });
        let root = self
            .stack
            .get("neck")
            .and_then(|neck| neck.bbox(SOLID))
            .map_or(collar, |rect| {
                if self.stack.get("topwear").is_some() {
                    collar
                } else {
                    rect.y1.min(collar + 0.06 * a.face.h())
                }
            });
        Deform::new(turn_axes(), move |points, v| {
            let (yaw, pitch) = self.angles(v);
            let place = |at| {
                let turned = at + self.shell(at, yaw, pitch);
                turned
                    + fields::head_placement(a, turned, yaw, pitch, t)
                    + self.seat(turned, yaw, pitch)
            };
            let shadow = shade.as_ref().map(|shape| {
                let aligned: Vec<_> = points.iter().map(|&p| a.roll.to_aligned(p)).collect();
                shape.project(&aligned, place, self.cast.at(pitch).depth)
            });
            let placed = place(dvec2(a.cx, a.chin_y));
            let chin = a.roll.to_canvas(placed) - pivot;
            let delta = chin * dvec2(0.36, 0.12) * NECK_RESPONSE;
            let drift = |offset: DVec2| {
                dvec2(
                    (0.55 * offset.x).clamp(-0.24 * radius, 0.24 * radius),
                    (0.55 * offset.y).clamp(-0.05 * a.face.h(), 0.24 * (root - pivot.y).max(0.0)),
                )
            };
            let crown = drift(chin);
            let angle = (yaw * t.turn_degrees).to_radians();
            let stretch = (pitch * t.nod_degrees).to_radians();
            let taper = 0.24 * stretch.sin() + 0.35 * (1.0 - angle.cos());
            let twist = 0.12 * angle.sin();
            points
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let side = ((p.x - middle) / radius.max(1.0)).clamp(-1.0, 1.0);
                    if self.track.is_some() && radius >= 1.0 {
                        // The jaw slides over the neck. Move a strip of
                        // skin with the cast, with only a small fraction
                        // of that travel reaching the silhouette.
                        let rise = (pivot.y - p.y) / a.face.h();
                        let travel = smoothstep((root - p.y) / (root - jaw).max(0.75 * radius));
                        let (front, offset) = shadow.as_ref().map_or((1., delta), |cast| {
                            (1.0 - side * side, a.roll.to_canvas(cast[i]) - *p)
                        });
                        let [slide, lift] = drift(offset).to_array();
                        // Widen the upper sides towards the mastoids as
                        // the jaw turns away. Let the cast slide inside.
                        // The far side is covered by the cheek. Leave room
                        // there for the outside of a simultaneous roll.
                        let far = smoothstep(yaw * side / 0.7);
                        let flare = 0.24
                            * smoothstep((rise - 0.04) / 0.32)
                            * yaw.hypot(pitch).min(1.0)
                            * (1.0 - far)
                            - 0.18 * smoothstep((rise + 0.04) / 0.38) * far;
                        let throat = dvec2(
                            (0.04 + 0.96 * front) * slide + radius * side * flare,
                            (0.16 + 0.84 * front) * lift,
                        );
                        // Blend to a single translation up inside the head.
                        // Projecting each hidden texel onto the skull folds
                        // the neck back on itself at the extremes.
                        let cap = smoothstep((rise - 0.25) / 0.32);
                        return *p + travel * throat.lerp(crown, cap);
                    }
                    let follow = smoothstep((base - p.y) / (base - jaw));
                    // Keep both the collar and jaw widths.
                    let span = 4.0 * follow * (1.0 - follow) * radius.min(base - jaw);
                    let throat =
                        *p + follow * delta - dvec2(span * side * (taper + twist * side), 0.0);
                    let contact = socket(*p);
                    if contact == 0.0 {
                        return throat;
                    }
                    let placed = a.roll.to_canvas(place(a.roll.to_aligned(*p)));
                    throat.lerp(placed, contact)
                })
                .collect()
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
        let t = outside.min(inside).clamp(0.0, 1.0);
        let ease = 0.2;
        let end = |x: f64| x * x / (2.0 * ease * (1.0 - ease));
        if t < ease {
            end(t)
        } else if t > 1.0 - ease {
            1.0 - end(1.0 - t)
        } else {
            (t - 0.5 * ease) / (1.0 - ease)
        }
    }
}

pub(super) fn apply_head_motion<'a>(
    part: &mut Part<'a>,
    face: Option<&Layer>,
    chin: DVec2,
    height: f64,
    tracked: bool,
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
                    let mut follow = collar.follow(p, diagonal);
                    if !tracked {
                        // The single-image rig attaches the hidden neck
                        // rigidly to the cheeks. Restore that attachment
                        // above the band where the collar was measured.
                        let socket = smoothstep(((chin.y - p.y) / height - 0.12) / 0.18);
                        follow += (1.0 - follow) * socket;
                    }
                    *q = p.lerp(*q, follow);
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
    use crate::rig::fields::Override;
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
    fn a_fitted_turn_slides_the_painted_cast_between_stable_neck_contours() {
        use crate::rig::head_fit::tests::{rest, views};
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
        let mut rig = Rig::new(&stack, None).unwrap();
        let marks = rest(&rig.anchors);
        let poses = views(&rig.anchors, &marks, &rig.tuning);
        rig.track = crate::rig::head_track::track(&rig.anchors, &marks, &poses, None, &rig.tuning);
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
        // Compare actual playback against the upper middle drawing,
        // including the head placement applied outside the fitted surface.
        let face = NodeId::new("face").unwrap();
        let tip = dvec2(0., 40.);
        let neutral = geometry(&model, &[], [&face]).unwrap();
        let probe = bind(&neutral[&face], &mesh(&model, &face).unwrap().tris, &[tip]);
        let raised = geometry(&model, &[(&pitch, 30.)], [&face]).unwrap();
        let lift = probe.evaluate(&raised[&face])[0].unwrap().y - tip.y;
        let drawn = poses
            .iter()
            .find(|view| view.node.yaw == 0. && view.node.pitch == 1.)
            .unwrap();
        let rise = marks[2].y - drawn.points[2].unwrap().0.y;
        assert!((lift - rise).abs() < 1.0, "{lift} vs {rise}");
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
        use crate::rig::head_fit::tests::{rest, views};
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
            let mut rig = Rig::new(&stack, None).unwrap();
            let marks = rest(&rig.anchors);
            let poses = views(&rig.anchors, &marks, &rig.tuning);
            rig.track =
                crate::rig::head_track::track(&rig.anchors, &marks, &poses, None, &rig.tuning);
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
        use crate::rig::head_fit::tests::{rest, views};
        use crate::rig::layers::with_neck_under_face;
        use crate::rig::material::bind;
        use crate::rigmeasure::{geometry, mesh};

        let [yaw, pitch, roll] =
            ["head_yaw", "head_pitch", "head_roll"].map(|name| ParamId::new(name).unwrap());
        let neck = NodeId::new("neck").unwrap();
        for (guided, separate) in [(true, false), (true, true), (false, false)] {
            let mut layers = portrait().layers;
            layers.retain(|l| !matches!(l.name.as_str(), "torso" | "pelvis" | "mouth"));
            layers.insert(1, solid("neck", [130., 125., 40., 47.]));
            if separate {
                let mut cast = solid("neck-shadow", [130., 140., 40., 25.]);
                cast.masks.push("neck".into());
                layers.insert(2, cast);
            }
            let stack = with_neck_under_face(Stack::new(portrait().world, layers));
            let mut rig = Rig::new(&stack, None).unwrap();
            if guided {
                let marks = rest(&rig.anchors);
                let poses = views(&rig.anchors, &marks, &rig.tuning);
                rig.track =
                    crate::rig::head_track::track(&rig.anchors, &marks, &poses, None, &rig.tuning);
            }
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
                                "{guided} {separate} {pose:?} {at:?} {to:?}"
                            );
                        }
                        for &[i, j, k] in &tris {
                            let area = |points: &[DVec2]| {
                                (points[j] - points[i]).perp_dot(points[k] - points[i])
                            };
                            let ratio = area(&posed[&neck]) / area(&neutral[&neck]);
                            assert!(
                                ratio > 0.,
                                "{guided} {separate} {pose:?} {ratio} {:?}",
                                neutral[&neck][i]
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_neck_turn_carries_whole_rows_and_holds_the_collar() {
        let stack = character();
        let rig = Rig::new(&stack, None).unwrap();
        let pivot = rig.chin();
        let jaw = rig.neck_jaw(pivot.y);
        let collar = rig.neck_join(pivot.y);
        let at = [
            dvec2(pivot.x - 8.0, jaw),
            dvec2(pivot.x + 8.0, jaw),
            dvec2(pivot.x, collar),
        ];
        let follow = rig.neck_follow();
        assert_eq!((follow.field)(&at, &[0.0, 0.0]), at);
        for yaw in [-30.0, 30.0] {
            let posed = (follow.field)(&at, &[yaw, 15.0]);
            assert!((posed[0].x - at[0].x).abs() > 0.1);
            assert!((posed[1] - posed[0]).distance(at[1] - at[0]) < 1e-9);
            assert_eq!(posed[2], at[2]);
        }
        let tune = Override::of("neck_follow_degrees", 11.0).unwrap();
        let manual = Rig::tuned(&stack, None, &[tune]).unwrap();
        let base = manual.neck_span(jaw, collar).base;
        let posed = (manual.neck_follow().field)(&at, &[30.0, 0.0]);
        assert_eq!(posed, at.map(|p| fields::neck_follow(p, base, 11.0)));
    }

    #[test]
    fn the_throat_tapers_between_the_jaw_and_collar_on_a_nod() {
        let rig = Rig::new(&character(), None).unwrap();
        let chin = rig.chin();
        let jaw = rig.neck_jaw(chin.y);
        let Throat { base, radius, .. } = rig.neck_span(jaw, rig.neck_join(chin.y));
        let turn = rig.neck_follow();
        let row = |y| [chin.x - radius, chin.x + radius].map(|x| dvec2(x, y));
        let width = |y, pitch| {
            let posed = (turn.field)(&row(y), &[0.0, pitch]);
            posed[1].x - posed[0].x
        };
        let throat = f64::midpoint(jaw, base);
        assert!(width(throat, 30.0) < width(throat, 0.0));
        assert!(width(throat, 0.0) < width(throat, -30.0));
        assert_eq!(width(jaw, 30.0), width(jaw, 0.0));
        assert_eq!((turn.field)(&row(base), &[30.0, -30.0]), row(base));
    }

    #[test]
    fn neck_tilt_carries_half_the_head_displacement_at_the_jaw() {
        let stack = character();
        let rig = Rig::new(&stack, None).unwrap();
        let pivot = rig.chin();
        let jaw = rig.neck_jaw(pivot.y);
        let collar = rig.neck_join(pivot.y);
        let points = [dvec2(pivot.x + 8.0, jaw), dvec2(pivot.x + 8.0, collar)];
        let tilt = rig.neck_roll();
        for roll in [-30.0, 0.0, 30.0] {
            let degrees = rig.tuning.roll_degrees * roll / 30.0;
            let head = fields::head_roll(points[0], pivot, jaw, 1.0, degrees, 0.0);
            let posed = (tilt.field)(&points, &[roll]);
            assert!((posed[0] - points[0]).distance((head - points[0]) * 0.5) < 1e-9);
            assert_eq!(posed[1], points[1]);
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
        let pivot = rig.chin();
        let jaw = rig.neck_jaw(pivot.y);
        let base = rig.neck_span(jaw, rig.neck_join(pivot.y)).base;
        assert!(rig.anchors.shoulder_y < jaw && base > jaw + 5.0);
        let rows = [jaw, f64::midpoint(jaw, base), base].map(|y| dvec2(pivot.x, y));
        let posed = (rig.neck_follow().field)(&rows, &[30.0, 0.0]);
        let travel = posed[0] - rows[0];
        assert!(travel.length() > 0.1);
        assert!((posed[1] - rows[1]).distance(0.5 * travel) < 1e-9);
        assert_eq!(posed[2], rows[2]);
    }
}

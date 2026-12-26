use std::f64::consts::PI;

use glam::{DVec2, dvec2};

use super::frame::Anchors;
use super::layers::HairPiece;
use super::layers::{Layer, Stack};
use super::skull::Skull;
use crate::grid::Grid;
use crate::layers::Blend;
use crate::ops::color::luma;
use crate::ops::filter::{Edge, gaussian_1d};
use crate::ops::math::{interp, linspace, median, median_rgb, smoothstep};
use crate::ops::morph::close_1d;
use crate::ops::sample;

/// How far the painted skull keeps inside the outline of the hair over it.
const UNDER: f64 = 0.05;

/// The skull above the face as the drawing shows it. The ear is a separate
/// drawing: bridge from the skull across the ear's root to the outline drawn up
/// from the jaw.
struct Dome {
    centre: DVec2,
    angles: Vec<f64>,
    radii: [Vec<f64>; 2],
    /// The angle each side's outline is drawn below.
    drawn: [f64; 2],
}

impl Dome {
    fn measure(a: &Anchors, skull: &Skull, face: &Layer, hair: &[&Layer]) -> Option<Self> {
        let centre = dvec2(a.axis, a.eye_y - 0.32 * a.rx);
        if a.rx < 4.0 || face.sample(a.roll.to_canvas(centre)) < 0.8 {
            return None;
        }
        let angles = linspace(-0.5 * PI, 0.5 * PI, 97);
        let steps = linspace(0.0, 2.4 * a.rx, 220);
        let reach = |ray: DVec2, inside: &dyn Fn(DVec2) -> bool| {
            let covered = |r| inside(a.roll.to_canvas(centre + ray * r));
            let mut low = steps.iter().copied().rfind(|&r| covered(r))?;
            let mut high = low + steps[1];
            for _ in 0..6 {
                let mid = f64::midpoint(low, high);
                if covered(mid) {
                    low = mid;
                } else {
                    high = mid;
                }
            }
            Some(f64::midpoint(low, high))
        };
        // Paint ends in ink at an outline, and bare where hair hid the rest.
        let inked = |ray: DVec2, r: f64| {
            let tones = |from: f64, to: f64| -> Vec<f64> {
                let insets = linspace(from * a.rx, to * a.rx, 9);
                let texels = insets.iter().filter_map(|&inset| {
                    let at = face.to_texel(a.roll.to_canvas(centre + ray * (r - inset)));
                    let at = at.min(face.size() - 1.0);
                    let [r, g, b, alpha] = face.image[(at.y as usize, at.x as usize)];
                    (alpha >= 128).then(|| luma([r, g, b].map(f32::from)).into())
                });
                texels.collect()
            };
            let (rim, skin) = (tones(0.0, 0.04), tones(0.06, 0.12));
            let dark = rim.iter().copied().fold(f64::INFINITY, f64::min);
            !skin.is_empty() && dark < 0.75 * median(&skin)
        };
        let haired = |p| hair.iter().any(|layer| layer.sample(p) > 0.5);
        let mut extra: f64 = 0.0;
        let mut trace = |left| -> Option<(Vec<f64>, f64)> {
            let sign = if left { -1.0 } else { 1.0 };
            let mut radii = Vec::with_capacity(angles.len());
            for &angle in &angles {
                let (down, side) = angle.sin_cos();
                let ray = dvec2(sign * side, down);
                let source = reach(ray, &|p| face.sample(p) >= 0.5).unwrap_or(0.0);
                let r = if angle < -0.45 {
                    let whole = reach(ray, &|p| skull.covers(p))?;
                    let under = reach(ray, &haired).map_or(whole, |r| r - UNDER * a.rx);
                    let r = whole.min(under).max(source);
                    if !(0.44 * a.rx..1.9 * a.rx).contains(&r) {
                        return None;
                    }
                    extra = extra.max(r - source);
                    r
                } else {
                    source
                };
                radii.push(r);
            }
            let first = angles.partition_point(|&u| u < -0.61);
            let jaw = angles.partition_point(|&u| u < 0.77);
            let ink: Vec<_> = angles
                .iter()
                .zip(&radii)
                .map(|(angle, &r)| {
                    let (down, side) = angle.sin_cos();
                    inked(dvec2(sign * side, down), r)
                })
                .collect();
            let ink = close_1d(&ink, 3);
            // An ear left on the face steps out from the cheek.
            let cheek = (first + 8..=jaw).rev().take_while(|&i| {
                ink[i] && radii[i] >= 0.5 * a.rx && radii[i] - radii[i + 1] < 0.025 * a.rx
            });
            let drawn = cheek.last();
            let last = drawn.unwrap_or(jaw);
            let (start, end) = (radii[first], radii[last]);
            if end < 0.5 * a.rx {
                return None;
            }
            let slope = |low: usize, high: usize| {
                ((radii[high] - radii[low]) / (angles[high] - angles[low]))
                    .clamp(-0.45 * a.rx, 0.45 * a.rx)
            };
            let span = angles[last] - angles[first];
            let (m0, m1) = (span * slope(first - 4, first), span * slope(last, last + 4));
            for i in first + 1..last {
                let t = (angles[i] - angles[first]) / span;
                radii[i] = start
                    + (end - start) * smoothstep(t)
                    + t * (1.0 - t) * ((1.0 - t) * m0 - t * m1);
            }
            Some((radii, drawn.map_or(PI, |i| angles[i])))
        };
        let (right, below_right) = trace(false)?;
        let (left, below_left) = trace(true)?;
        // One continuous arc gives both sides the same position and
        // tangent at the top, including when the painted head is tilted.
        let arc: Vec<_> = left
            .iter()
            .rev()
            .chain(right.iter().skip(1))
            .copied()
            .collect();
        let arc = gaussian_1d(&arc, 1.15, Edge::Nearest);
        let top = angles.len() - 1;
        let radii = [
            arc[top..].to_vec(),
            arc[..=top].iter().rev().copied().collect(),
        ];
        (extra > 0.035 * a.rx).then_some(Self {
            centre,
            angles,
            radii,
            drawn: [below_right, below_left],
        })
    }

    fn radius(&self, ray: DVec2) -> f64 {
        let angle = ray.y.atan2(ray.x.abs());
        interp(angle, &self.angles, &self.radii[usize::from(ray.x < 0.0)])
    }

    /// How far a point is from where the outline is drawn, from 0 to 1.
    fn undrawn(&self, point: DVec2) -> f64 {
        let ray = point - self.centre;
        let drawn = self.drawn[usize::from(ray.x < 0.0)];
        smoothstep((drawn - ray.y.atan2(ray.x.abs())) / 0.1)
    }

    fn depth(&self, point: DVec2) -> f64 {
        let ray = point - self.centre;
        self.radius(ray) - ray.length()
    }
}

/// Complete only paint hidden by opaque foreground hair. The original
/// face still supplies the eyebrows, temples and facial landmarks.
pub(super) fn paint(stack: &Stack, a: &Anchors, skull: &Skull) -> Option<Layer> {
    let face = stack.get("face")?;
    let worn = stack.layers.iter().filter(|layer| {
        (HairPiece::of(layer).is_some() && !layer.tag.contains("shadow")) || layer.tag == "headwear"
    });
    let worn: Vec<_> = worn.collect();
    let hair: Vec<_> = stack
        .layers
        .iter()
        .filter(|p| {
            p.rank > face.rank
                && p.blend == Blend::Normal
                && p.opacity == 1.0
                && p.masks.is_empty()
                && matches!(
                    p.tag.as_str(),
                    "front hair" | "side hair" | "hair" | "headwear"
                )
        })
        .collect();
    if hair.is_empty() {
        return None;
    }
    let dome = Dome::measure(a, skull, face, &worn)?;
    let scale = face.texels_per_unit();
    let texel = scale.recip().max_element();
    let inside = sample::inset(&face.image.map(|p| p[3] >= 128));
    let mut colours = Vec::new();
    let mut stroke = Vec::new();
    let mut edge = Vec::new();
    for (y, x, &depth) in inside.cells() {
        let [r, g, b, alpha] = face.image[(y, x)];
        if alpha < 180 {
            continue;
        }
        let p = a
            .roll
            .to_aligned(face.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5)));
        let rgb = [r, g, b].map(f32::from);
        if p.y < a.eye_y && depth > 0.08 * a.rx * scale.x {
            colours.push(rgb);
        }
        if p.y > a.eye_y && p.y < a.chin_y && depth <= 0.032 * a.rx * scale.x + 1.0 {
            edge.push((depth, rgb));
        }
    }
    if colours.is_empty() {
        return None;
    }
    let tone = median_rgb(&colours);
    let dark = luma(tone) * 0.75;
    for &(_, rgb) in &edge {
        if luma(rgb) < dark {
            stroke.push(rgb);
        }
    }
    let ink = if stroke.len() > 8 {
        median_rgb(&stroke)
    } else {
        tone.map(|v| v * 0.72)
    };
    let width = if stroke.len() > 8 {
        let rim: Vec<_> = edge
            .iter()
            .filter(|(_, rgb)| luma(*rgb) < dark)
            .map(|(d, _)| *d)
            .collect();
        crate::ops::math::percentile(&rim, 65.0) / scale.x
    } else {
        texel
    };
    // Keep the source texel centres. Padding by one texel retains the
    // antialiased rim even after undoing the drawing's rest roll.
    let (mut low, mut high) = (DVec2::ZERO, face.size());
    for (side, radii) in dome.radii.iter().enumerate() {
        let sign = if side == 0 { 1.0 } else { -1.0 };
        for (&angle, &r) in dome.angles.iter().zip(radii) {
            let (down, across) = angle.sin_cos();
            let p = dome.centre + dvec2(sign * across, down) * r;
            let t = face.to_texel(a.roll.to_canvas(p));
            low = low.min((t - 1.0).floor());
            high = high.max((t + 1.0).ceil());
        }
    }
    let size = high - low;
    let origin = face.to_canvas(low);
    let place = [origin.x, origin.y, size.x / scale.x, size.y / scale.y];
    // Each texel and, for one of the head that nothing showed, whether hair
    // covers it.
    let cells = Grid::par_from_fn(size.y as usize, size.x as usize, |y, x| {
        let at = low + dvec2(x as f64 + 0.5, y as f64 + 0.5);
        let original = (at.x >= 0.0 && at.y >= 0.0 && at.x < face.size().x && at.y < face.size().y)
            .then_some((at.y as usize, at.x as usize));
        let old = original.map_or([0; 4], |index| face.image[index]);
        let world = face.to_canvas(at);
        let p = a.roll.to_aligned(world);
        let flank = smoothstep(((p.x - dome.centre.x).abs() / a.rx - 0.57) / 0.26);
        let end = dome.centre.y + (0.06 + 0.77 * flank) * a.rx;
        let fade = smoothstep((end - p.y) / (0.16 * a.rx)) * dome.undrawn(p);
        if fade == 0.0 {
            return (old, None);
        }
        let d = dome.depth(p);
        let cover = (d / texel + 0.5).clamp(0.0, 1.0);
        if cover == 0.0 && old[3] == 0 {
            return (old, None);
        }
        let new = cover > 0.8 && old[3] < 26;
        let covered = new.then(|| hair.iter().any(|l| l.sample(world) > 0.94));
        let old_depth = original.map_or(0.0, |i| inside[i] / scale.x);
        let repair = smoothstep((0.083 * a.rx - old_depth) / (0.06 * a.rx));
        let rim = ((width - d) / texel + 0.5).clamp(0.0, 1.0) as f32;
        let rgb: [u8; 3] = std::array::from_fn(|i| {
            let donor = f32::from(old[i]) + repair as f32 * (tone[i] - f32::from(old[i]));
            let paint = donor + rim * (ink[i] - donor);
            let value = if old[3] == 0 {
                paint
            } else {
                f32::from(old[i]) + fade as f32 * (paint - f32::from(old[i]))
            };
            value.round() as u8
        });
        let alpha = f64::from(old[3]) + fade * (cover * 255.0 - f64::from(old[3]));
        ([rgb[0], rgb[1], rgb[2], alpha.round() as u8], covered)
    });
    let added = cells.data().iter().filter(|cell| cell.1.is_some()).count();
    let covered = cells
        .data()
        .iter()
        .filter(|cell| cell.1 == Some(true))
        .count();
    if added < 5 || covered as f64 / (added as f64) < 0.80 {
        return None;
    }
    let image = cells.map(|cell| cell.0);
    Some(Layer {
        place,
        alpha: image.alpha_unit(),
        image,
        ..face.clone()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Rgba8;
    use crate::rig::frame::{measure, tests::portrait};

    fn cut() -> Stack {
        let mut stack = portrait();
        let i = stack.position("face").unwrap();
        let layer = &mut stack.layers[i];
        for row in 0..30 {
            for p in layer.image.row_mut(row) {
                p[3] = 0;
            }
        }
        layer.alpha = layer.image.alpha_unit();
        stack.layers.push(Layer::new(
            "front hair",
            [86.0, 15.0, 130.0, 75.0],
            Rgba8::new(75, 130, [30, 28, 24, 255]),
        ));
        Stack::new(stack.world, stack.layers)
    }

    #[test]
    fn the_skull_follows_a_hollow_cheek_only_where_its_outline_is_inked() {
        let completed = |ink: [u8; 4]| {
            let mut stack = cut();
            let at = stack.position("face").unwrap();
            let layer = &mut stack.layers[at];
            for row in 50..90 {
                layer.image.row_mut(row)[..12].fill([0; 4]);
                layer.image.row_mut(row)[12..14].fill(ink);
            }
            layer.alpha = layer.image.alpha_unit();
            let a = measure(&stack).unwrap();
            let skull = Skull::of(&stack, &a);
            let painted = paint(&stack, &a, &skull).unwrap();
            (painted, stack.layers.remove(at))
        };
        let (skull, face) = completed([60, 40, 35, 255]);
        for y in 97..130 {
            for x in 100..130 {
                let p = dvec2(f64::from(x) + 0.5, f64::from(y) + 0.5);
                let texel = |layer: &Layer| {
                    let at = layer.to_texel(p);
                    layer.image[(at.y as usize, at.x as usize)]
                };
                assert_eq!(texel(&skull), texel(&face), "{p}");
            }
        }
        // The crown is still there for the hair to slide over.
        assert!(skull.sample(dvec2(150.0, 50.0)) > 0.98);
        let (skull, face) = completed([230, 190, 170, 255]);
        let hollow = dvec2(109.5, 96.5);
        assert!(face.sample(hollow) < 0.01 && skull.sample(hollow) > 0.98);
    }

    #[test]
    fn the_crown_goes_on_under_the_hair_and_keeps_the_mouth_and_chin() {
        let stack = cut();
        let a = measure(&stack).unwrap();
        let original = stack.get("face").unwrap();
        let skull = Skull::of(&stack, &a);
        let result = paint(&stack, &a, &skull).unwrap();
        assert!(original.sample(dvec2(150.0, 43.0)) < 0.01);
        assert!(result.sample(dvec2(150.0, 43.0)) > 0.99);
        // Nowhere past the hair that hides it.
        for p in result.solid_points(0.5).into_iter().filter(|p| p.y < 70.0) {
            assert!((86.0..216.0).contains(&p.x) && p.y > 15.0, "{p}");
        }
        for (y, x, &pixel) in original.image.cells().filter(|(y, _, _)| *y >= 82) {
            let p = result.to_texel(original.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5)));
            assert_eq!(result.image[(p.y as usize, p.x as usize)], pixel);
        }
        let mut bare = stack;
        bare.layers.retain(|p| p.tag != "front hair");
        assert!(paint(&bare, &a, &skull).is_none());
    }
}

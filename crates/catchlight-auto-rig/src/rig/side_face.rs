//! What a turn of the head brings into view: the skull that the hair hid and
//! the skin beside the cheek, with the line of the face split between them.

use glam::{DVec2, dvec2};

use super::frame::{self, Anchors};
use super::layers::{FACE_COVER, FACE_LINE, FACE_OUT, HEADBACK, Layer, Rect, SOLID, Stack};
use super::skull::Skull;
use super::{ear, hair_backing, scalp};
use crate::grid::{Grid, Mask, Rgb, Rgba8};
use crate::layers::onto;
use crate::ops::color::luma;
use crate::ops::math::smoothstep;
use crate::ops::{morph, resample, sample};

/// How far below the ears' lobes the head behind the face closes, as a share of
/// the way from their middle down to the lobes.
const BELOW: f64 = 0.5;

/// The head behind the face, in the aligned frame: as wide as the skull down to
/// the middle of the ears, then rounded in to a little below their lobes.
struct Behind<'a> {
    a: &'a Anchors,
    /// How far it reaches to the left and right of the axis.
    width: [f64; 2],
    waist: f64,
    lobe: f64,
}

impl<'a> Behind<'a> {
    fn of(a: &'a Anchors) -> Self {
        let ears = a.ears.values();
        let count = ears.len() as f64;
        let mean = |row: fn(&Rect) -> f64| ears.clone().map(row).sum::<f64>() / count;
        let (top, lobe) = if a.ears.is_empty() {
            (a.eye_y, f64::midpoint(a.eye_y, a.mouth_y))
        } else {
            (mean(|ear| ear.y0), mean(|ear| ear.y1))
        };
        let widest = |left: bool| {
            let (rows, half) = (a.head_outline.ys.iter(), |y| a.head_outline.half(left, y));
            let above = rows.copied().filter(|y| (a.face.y0..=top).contains(y));
            above.map(half).fold(half(top), f64::max)
        };
        Self {
            a,
            width: [true, false].map(widest),
            waist: f64::midpoint(top, lobe),
            lobe,
        }
    }

    fn holds(&self, p: DVec2) -> bool {
        let bottom = self.lobe + BELOW * (self.lobe - self.waist);
        let down = (p.y - self.waist) / (bottom - self.waist).max(1.0);
        let out = p.x - self.a.axis;
        let width = self.width[usize::from(out >= 0.0)];
        p.y <= self.lobe || out.abs() <= width * (1.0 - down * down).max(0.0).sqrt()
    }

    /// How much of the line of the face stays behind at row `y` as the cheek
    /// turns away. It does so from the forehead down to just above the lobes,
    /// where the line of the jaw must meet them whole.
    fn leaves(&self, y: f64) -> f64 {
        let ease = (0.15 * (self.lobe - self.waist)).max(1.0);
        let (top, brows) = (self.a.face.y0, self.brows());
        let below = smoothstep((y - top - 0.35 * (brows - top)) / (0.09 * (brows - top)).max(1.0));
        below * (1.0 - smoothstep((y - self.lobe) / ease + 1.0))
    }

    fn brows(&self) -> f64 {
        let tops = self.a.brows.values().map(|brow| brow.y0);
        let above = self.a.eye_y - 0.3 * (self.a.eye_y - self.a.face.y0);
        tops.reduce(f64::min).unwrap_or(above)
    }
}

const fn byte(value: f32) -> u8 {
    value.clamp(0.0, 255.0) as u8
}

/// How far in from its outline each texel of `face` lies, in texels.
pub(super) fn depth(face: &Layer) -> Grid<f64> {
    sample::distance(&morph::fill_holes(&face.alpha.map(|&a| a >= 0.5)))
}

/// How much of a blush shows at each `depth` of a face `width` texels wide. It
/// thins out toward the outline.
pub(super) fn blush_shows(depth: &Grid<f64>, width: f64) -> Grid<f32> {
    let reach = (0.12 * width).max(1.0);
    depth.map(|&d| smoothstep(d / reach) as f32)
}

/// Whether `layer` is skin of the face, on which a blush can lie.
pub(super) fn is_skin(layer: &Layer) -> bool {
    let line = layer.name.starts_with(FACE_LINE) && !layer.name.contains(FACE_COVER);
    line || layer.name == "face" || layer.name == HEADBACK
}

/// `layer` with the alpha that `fade` makes of each texel's, 0 to 255.
pub(super) fn faded(mut layer: Layer, fade: impl Fn(usize, usize, f32) -> f32) -> Layer {
    for y in 0..layer.image.h() {
        for x in 0..layer.image.w() {
            let pixel = &mut layer.image[(y, x)];
            let alpha = fade(y, x, f32::from(pixel[3]));
            pixel[3] = byte(alpha);
            layer.alpha[(y, x)] = alpha / 255.0;
        }
    }
    layer
}

/// `stack` with the skull painted under the hair, the side of the head behind
/// the cheek and, with `back_hair`, the hair behind them. `drawn` is measured
/// on `stack`.
pub fn with_side_face(mut stack: Stack, drawn: &Anchors, back_hair: bool) -> Stack {
    let Some(face_at) = stack.position("face") else {
        return stack;
    };
    let mut a = drawn.clone();
    let skull = Skull::of(&stack, &a);
    if let Some(face) = scalp::paint(&stack, &a, &skull) {
        stack.layers[face_at] = face;
        if let Ok(whole) = frame::measure(&stack) {
            a = whole.facing_as(drawn);
        }
    }
    if !a.ears.is_empty() {
        ear::trim_double_line(&mut stack.layers[face_at]);
    }
    if back_hair {
        hair_backing::fit(&mut stack, &a);
    }
    let face_at = stack.position("face").unwrap_or(face_at);
    let kept = hair_backing::tuck(&mut stack, face_at, &a);
    let face = &stack.layers[face_at];
    let Some(bounds) = face.bbox(SOLID) else {
        return stack;
    };
    let sx = face.texels_per_unit().x;
    let face_alpha = face.image.alpha_unit();
    let inside = sample::distance(&morph::fill_holes(&face_alpha.map(|&a| a >= 0.5)));
    let depth = 3.2 * sx + 14.0 * sx;
    let lift = |y, x| ((depth - inside[(y, x)]) / (14.0 * sx)).clamp(0.0, 1.0);

    let behind = Behind::of(&a);
    let at = |y: usize, x: usize| {
        let p = face.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5));
        a.roll.to_aligned(p)
    };
    let (h, w) = face.image.shape();
    let held = Grid::par_from_fn(h, w, |y, x| behind.holds(at(y, x)));
    let left = Grid::par_from_fn(h, w, |y, x| behind.leaves(at(y, x).y) as f32);

    let skin_colours = flat_skin(&face.image, &inside, depth, sx);
    let side = side_face(&face.image, &skin_colours, &inside, depth, sx);
    let mut back = Layer {
        image: cut_to_ball(&side, &inside, &held, depth, sx),
        place: face.place,
        // The mesh keeps the whole outline.
        alpha: face_alpha,
        ..stack
            .get(HEADBACK)
            .cloned()
            .unwrap_or_else(|| Layer::new(HEADBACK, face.place, Rgba8::new(0, 0, [0; 4])))
    };
    let ease = 0.25 * bounds.w();
    let mut lines = Vec::new();
    let mut covers = Vec::new();
    for (side, sign) in [("r", -1.0), ("l", 1.0)] {
        let name = format!("{FACE_LINE}-{side}");
        let whole = Layer::new(name, face.place, face.image.clone());
        let mut line = faded(whole, |y, x, alpha| {
            let column = face.place[0] + (x as f64 + 0.5) / sx;
            let keep = ((sign * (column - bounds.cx()) + ease) / ease).clamp(0.0, 1.0);
            (f64::from(alpha) * (lift(y, x) * 10.0).clamp(0.0, 1.0) * keep) as f32
        });
        let mut cover = line.clone();
        cover.name = format!("{FACE_LINE}-{FACE_COVER}-{side}");
        cover.tag.clone_from(&cover.name);
        // One mesh keeps the two pieces registered. Solve
        // A = held + (1 - held) * cover so that neutral reconstructs the ink.
        for (y, x, &alpha) in line.alpha.cells() {
            let held = alpha * (1.0 - left[(y, x)]);
            line.image[(y, x)][3] = byte(held * 255.0);
            let loose = if held < 1.0 {
                (alpha - held) / (1.0 - held)
            } else {
                0.0
            };
            cover.image[(y, x)][3] = byte(loose * 255.0);
        }
        lines.push(line);
        covers.push(cover);
    }
    lines.append(&mut covers);
    let mut bare = face.clone();
    for (y, x, pixel) in face.image.cells() {
        let alpha = f64::from(pixel[3]) * (1.0 - lift(y, x));
        bare.image[(y, x)][3] = byte(alpha as f32);
    }
    // The meshes keep the whole outline.
    for part in [&mut back, &mut bare].into_iter().chain(&mut lines) {
        part.image.zip_apply(&kept, |pixel, &keep| {
            pixel[3] = byte(f32::from(pixel[3]) * keep);
        });
    }
    let cheek_fade = blush_shows(&inside, bounds.w() * sx);
    let skin: Vec<String> = std::iter::once(bare.name.clone())
        .chain(lines.iter().map(|line| line.name.clone()))
        .filter(|name| !name.contains(FACE_COVER))
        .chain([HEADBACK.to_owned()])
        .collect();
    let drawn = |layer: Layer| {
        if !layer.masks.contains(&skin[0]) {
            return layer;
        }
        let mut layer = if layer.tag.starts_with("blush-") {
            let fade = onto(&cheek_fade, bare.place, layer.place, layer.alpha.shape());
            faded(layer, |y, x, alpha| alpha * fade[(y, x)])
        } else {
            layer
        };
        let mut masks: Vec<String> = Vec::new();
        for mask in &layer.masks {
            let expanded = if *mask == skin[0] {
                &skin[..]
            } else {
                std::slice::from_ref(mask)
            };
            for mask in expanded {
                if !masks.contains(mask) {
                    masks.push(mask.clone());
                }
            }
        }
        layer.masks = masks;
        layer
    };

    let ring = outside_face(face, &bounds);
    for tag in ["ears-l", "ears-r"] {
        if let Some(at) = stack.position(tag)
            && let Some(ear) = ear::underlap(&stack.layers[at], &stack.layers[face_at])
        {
            stack.layers[at] = ear;
        }
    }
    let mut back = Some(back);
    let mut out = Vec::with_capacity(stack.layers.len() + 4);
    for (at, layer) in stack.layers.into_iter().enumerate() {
        if at == face_at || layer.tag.starts_with("ears-") || layer.tag.starts_with("earwear-") {
            out.extend(back.take());
        }
        if at == face_at {
            out.push(bare.clone());
            out.extend(lines.iter().chain([&ring]).cloned());
        } else if layer.tag != HEADBACK {
            out.push(drawn(layer));
        }
    }
    Stack::new(stack.world, out)
}

/// The side face cut to `ball`, its new edge drawn with the face's own
/// outline colour where it leaves the face's edge. Wherever the face shows
/// what lies behind it at rest, in its edge band, `band` deep, or where it
/// is not opaque, the side stays whole, with the band's own depth again to
/// spare for a filtered or mipmapped read across its inner edge.
fn cut_to_ball(side: &Rgba8, inside: &Grid<f64>, ball: &Mask, band: f64, sx: f64) -> Rgba8 {
    let within = Grid::from_fn(ball.h(), ball.w(), |y, x| {
        ball[(y, x)] && inside[(y, x)] > 0.0
    });
    let depth = sample::distance(&within);
    let stroke = inside.map(|&d| !(d > 0.0 && d <= 1.2 * sx));
    let nearest = sample::nearest_cell(&stroke);
    let mut image = side.clone();
    let (h, w) = (image.h(), image.w());
    for (y, x) in (0..h).flat_map(|y| (0..w).map(move |x| (y, x))) {
        let (d, own) = (depth[(y, x)], inside[(y, x)]);
        let pixel = &mut image[(y, x)];
        if own <= 2.0 * band || pixel[3] < u8::MAX {
            continue;
        }
        if d + 0.5 < own {
            let line = ((1.2 * sx + sx - d) / sx).clamp(0.0, 1.0);
            let ink = side[nearest[(y, x)]];
            for (value, ink) in pixel.iter_mut().zip(ink).take(3) {
                *value = byte((f64::from(*value) * (1.0 - line) + f64::from(ink) * line) as f32);
            }
        }
        let cover = (d.min(own) - 0.5).clamp(0.0, 1.0) as f32;
        let keep = if d > 0.0 {
            cover.max(f32::from(u8::from(d >= own)))
        } else {
            0.0
        };
        pixel[3] = byte(f32::from(pixel[3]) * keep);
    }
    image
}

/// The face's skin colours carried out over its edge band.
fn flat_skin(face: &Rgba8, inside: &Grid<f64>, depth: f64, sx: f64) -> Rgb {
    let nearest = sample::nearest_cell(&inside.map(|&d| d <= depth));
    let colours: Rgb = nearest.map(|&at| {
        let [r, g, b, _] = face[at];
        [r, g, b].map(f32::from)
    });
    resample::gaussian(&colours, 2.0 * sx)
}

fn side_face(face: &Rgba8, skin: &Rgb, inside: &Grid<f64>, depth: f64, sx: f64) -> Rgba8 {
    Grid::par_from_fn(face.h(), face.w(), |y, x| {
        let d = inside[(y, x)];
        let line = ((1.2 * sx + sx - d) / sx).clamp(0.0, 1.0);
        let mut pixel = face[(y, x)];
        let [r, g, b, _] = pixel;
        let base = luma(skin[(y, x)]).max(1.0);
        let contrast = 1.0 - luma([r, g, b].map(f32::from)) / base;
        // The same ink outlines the turning cranium. A fixed-width trim
        // breaks a broad painted stroke into a thin dotted edge.
        let rim = 1.0 - smoothstep((d - 0.32 * depth) / (0.30 * depth));
        let pigment = smoothstep(f64::from(contrast - 0.12) / 0.24) * rim;
        let flat = ((depth - d) / sx).clamp(0.0, 1.0) * (1.0 - line.max(pigment));
        for (value, &skin) in pixel.iter_mut().zip(&skin[(y, x)]) {
            *value = byte((f64::from(*value) * (1.0 - flat) + f64::from(skin) * flat) as f32);
        }
        pixel
    })
}

fn outside_face(face: &Layer, bounds: &Rect) -> Layer {
    let texels = face.texels_per_unit();
    let pad = 0.3 * bounds.w();
    let [x, y, w, h] = face.place;
    let place = [x - pad, y - pad, w + 2.0 * pad, h + 2.0 * pad];
    let size = (
        (place[3] * texels.y).round_ties_even() as usize,
        (place[2] * texels.x).round_ties_even() as usize,
    );
    let filled = morph::fill_holes(&face.alpha.map(|&alpha| alpha >= 0.5)).to_gray();
    let outside = onto(&filled, face.place, place, size).map(|&v| 1.0 - v);
    let image = outside.map(|&v| [0, 0, 0, (v * 255.0).round() as u8]);
    Layer {
        opacity: 0.0,
        alpha: outside,
        ..Layer::new(FACE_OUT, place, image)
    }
}

#[cfg(test)]
mod tests {
    use glam::dvec2;

    use super::*;
    use crate::layers::Place;

    fn layer(name: &str, place: Place, (h, w): (usize, usize), colour: [u8; 4]) -> Layer {
        Layer::new(name, place, Rgba8::new(h, w, colour))
    }

    #[test]
    fn the_head_side_goes_behind_the_ears_and_joins_the_face_masks() {
        let face = layer(
            "face",
            [0.0, 0.0, 60.0, 60.0],
            (60, 60),
            [200, 150, 120, 255],
        );
        let ear = layer(
            "ears-l",
            [58.0, 20.0, 8.0, 8.0],
            (8, 8),
            [200, 150, 120, 255],
        );
        let mut blush = layer(
            "blush-l",
            [30.0, 30.0, 10.0, 10.0],
            (10, 10),
            [255, 90, 90, 90],
        );
        blush.masks = vec!["face".to_owned()];
        let stack = Stack::new(dvec2(70.0, 70.0), vec![ear, face, blush]);
        let drawn = frame::measure(&stack).unwrap();
        let stack = with_side_face(stack, &drawn, true);
        let names: Vec<&str> = stack.layers.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "headback",
                "ears-l",
                "face",
                "face-line-r",
                "face-line-l",
                "face-line-cover-r",
                "face-line-cover-l",
                "face-out",
                "blush-l"
            ]
        );
        assert_eq!(
            stack.layers[8].masks,
            ["face", "face-line-r", "face-line-l", "headback"]
        );
        assert_eq!(stack.layers[2].image[(30, 30)][3], 255);
        assert_eq!(stack.layers[2].image[(0, 0)][3], 0);
        assert_eq!(stack.layers[2].image[(0, 4)][3], 16);
        assert_eq!(stack.layers[2].alpha[(0, 0)], 1.0);
        assert!(stack.layers.iter().enumerate().all(|(i, l)| l.rank == i));
        let (back, face) = (&stack.layers[0], &stack.layers[2]);
        assert!(back.alpha.cells().all(|(y, x, &a)| a <= face.alpha[(y, x)]));
        let (line, moving) = (&stack.layers[3], &stack.layers[5]);
        assert_eq!(line.alpha, moving.alpha);
        assert_eq!(line.place, moving.place);
        assert!(moving.image.data().iter().any(|p| p[3] > 0));
        for (y, x, &total) in line.alpha.cells() {
            let held = f32::from(line.image[(y, x)][3]) / 255.0;
            let released = f32::from(moving.image[(y, x)][3]) / 255.0;
            assert!((held + (1.0 - held) * released - total).abs() < 2.0 / 255.0);
        }
    }
}

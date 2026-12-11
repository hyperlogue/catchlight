use glam::Vec3;

use crate::grid::{Gray, Mask, Rgb, Rgb8, Window};
use crate::layers::{Blend, Layers, Part, Place};
use crate::ops::color::luma;
use crate::ops::filter::{gaussian_rgb, maximum};
use crate::ops::label::label;
use crate::ops::math::smoothstep_f32;
use crate::ops::sample::{distance_scaled, inset, nearest_scaled};
use crate::paint::page_colour;

fn ramp(value: f32, low: f32, high: f32) -> f32 {
    smoothstep_f32((value - low) / (high - low))
}

pub(super) fn head_tile(back: &Part, [x, y, w, h]: Place) -> Option<(Window, Part)> {
    let [left, top, _, _] = back.place;
    let (dx, dy) = back.texels_per_unit();
    let col = |x: f64| ((x - left) * dx).round().clamp(0.0, back.image.w() as f64) as usize;
    let row = |y: f64| ((y - top) * dy).round().clamp(0.0, back.image.h() as f64) as usize;
    let window = Window {
        x0: col(x - w),
        x1: col(x + 2.0 * w),
        y0: row(y - h),
        y1: row(y + 1.45 * h),
    };
    if window.w() < 3 || window.h() < 3 {
        return None;
    }
    let place = [
        left + window.x0 as f64 / dx,
        top + window.y0 as f64 / dy,
        window.w() as f64 / dx,
        window.h() as f64 / dy,
    ];
    Some((
        window,
        Part::new("back hair", place, back.image.crop(window)),
    ))
}

fn uniform_page(source: &Rgb8, page: Vec3) -> bool {
    let rim = source
        .cells()
        .filter(|&(y, x, _)| y == 0 || x == 0 || y + 1 == source.h() || x + 1 == source.w());
    let mut matching = 0;
    let mut count = 0;
    for (_, _, p) in rim {
        let colour = Vec3::from_array(p.map(f32::from));
        matching += usize::from((page - colour).abs().max_element() < 12.0);
        count += 1;
    }
    count > 0 && 4 * matching >= 3 * count
}

pub(super) fn coverage(layers: &Layers, tile: &Part, skip: impl Fn(&str) -> bool) -> Gray {
    let [x, y, w, h] = tile.place;
    let mut cover = Gray::new(tile.image.h(), tile.image.w(), 0.0);
    for other in &layers.parts {
        let [l, t, ow, oh] = other.place;
        if skip(&other.name)
            || other.opacity <= 0.0
            || other.blend != Blend::Normal
            || l >= x + w
            || t >= y + h
            || l + ow <= x
            || t + oh <= y
        {
            continue;
        }
        let alpha = tile.sample_alpha(other);
        cover.zip_apply(&alpha, |a, v| *a = a.max(*v * other.opacity as f32));
    }
    cover
}

/// A fine lock over the page can be much lighter than its actual pigment.
/// Fit its coverage against the registered drawing before meshing the hair.
pub fn restore(layers: &mut Layers) {
    let (Some(index), Some(face), Some(source)) = (
        layers.position("back hair"),
        layers.get("face"),
        &layers.source,
    ) else {
        return;
    };
    let back = &layers.parts[index];
    if back.opacity != 1.0 || back.blend != Blend::Normal || !back.masks.is_empty() {
        return;
    }
    let page = Vec3::from_array(page_colour(source));
    if !uniform_page(source, page) {
        return;
    }
    let Some((window, mut tile)) = head_tile(back, face.place) else {
        return;
    };
    let Some(portrait) = layers.sample_source(&tile) else {
        return;
    };
    let cover = coverage(layers, &tile, |tag| tag == "back hair");
    match_outline(&mut tile, face.place, &portrait, &cover, page);
    layers.parts[index]
        .image
        .paste(window.y0, window.x0, &tile.image);
}

fn match_outline(tile: &mut Part, face: Place, drawing: &Rgb, cover: &Gray, page: Vec3) {
    let [fx, fy, fw, fh] = face.map(|v| v as f32);
    let (dx, dy) = tile.texels_per_unit();
    let density = dx.min(dy);
    let solid = tile.image.map(|p| p[3] > 214);
    let depth = inset(&solid);
    let page_light = luma(page.to_array());
    let pigment = Mask::from_fn(solid.h(), solid.w(), |y, x| {
        let [r, g, b, _] = tile.image[(y, x)];
        depth[(y, x)] > 0.032 * f64::from(fw) * density
            && luma([r, g, b].map(f32::from)) < page_light - 60.0
    });
    if pigment.count() < 12 {
        return;
    }
    let (gap, donor) = nearest_scaled(&pigment.not(), (1.0 / dy, 1.0 / dx));
    let colour = gaussian_rgb(&tile.image.rgb(), 0.8 * density);
    let ink = drawing.map(|p| (page - Vec3::from_array(*p)).abs().max_element() > 10.0);
    let lines = label(&ink, true);
    let connected = lines.mask_of(&lines.touched(&solid));
    let paper = label(&ink.not(), true);
    let border = Mask::from_fn(ink.h(), ink.w(), |y, x| {
        y == 0 || x == 0 || y + 1 == ink.h() || x + 1 == ink.w()
    });
    let outside = paper.mask_of(&paper.touched(&border));
    if !outside.any() {
        return;
    }
    let from_page = distance_scaled(&outside.not(), (1.0 / dy, 1.0 / dx));
    let margin = (0.015 * f64::from(fw) * density).round() as usize | 1;
    let cover = maximum(cover, (margin, margin));
    for y in 0..tile.image.h() {
        let py = tile.texel_y(y) as f32;
        let above = ramp(py, fy - 0.86 * fh, fy - 0.65 * fh);
        let below = 1.0 - ramp(py, fy + 1.10 * fh, fy + 1.35 * fh);
        let forehead = 1.0 - ramp(py, fy - 0.12 * fh, fy + 0.02 * fh);
        for x in 0..tile.image.w() {
            let at = (y, x);
            let side = ((tile.texel_x(x) as f32 - fx) / fw - 0.5).abs();
            let unoccluded = 1.0 - ramp(cover[at], 0.10, 0.75);
            let nearby = 1.0 - ramp(gap[at] as f32 / fw, 0.16, 0.23);
            let shallow = 1.0 - ramp((depth[at] / density) as f32 / fw, 0.024, 0.05);
            let reach = above
                * below
                * forehead.max(ramp(side, 0.40, 0.55))
                * unoccluded
                * nearby
                * shallow;
            if reach <= 0.0 {
                continue;
            }
            let original = tile.image[at];
            let alpha = f32::from(original[3]) / 255.0;
            let hair = Vec3::from_array(colour[donor[at]]);
            let contrast = page - hair;
            let drawn = Vec3::from_array(drawing[at]);
            let target = ((page - drawn).dot(contrast) / contrast.length_squared().max(64.0))
                .clamp(0.0, 1.0);
            // Preserve enclosed paper-coloured highlights and strokes that belong to another part.
            let can_clear =
                (ink[at] || outside[at]) && from_page[at] < (0.03 * f64::from(fw)).max(1.5);
            if (target > alpha && !connected[at]) || (target < alpha && !can_clear) {
                continue;
            }
            let error = (drawn - (page - target * contrast)).abs().max_element();
            let trust = reach
                * ramp(luma(contrast.to_array()), 50.0, 95.0)
                * (1.0 - ramp(error, 12.0, 32.0))
                * ramp((target - alpha).abs(), 0.025, 0.14);
            if trust <= 0.0 {
                continue;
            }
            let a = alpha + (target - alpha) * trust;
            let own = Vec3::from_array([original[0], original[1], original[2]].map(f32::from));
            let rgb = (own * (alpha * (1.0 - trust)) + hair * (target * trust)) / a.max(1.0e-8);
            let [r, g, b] = rgb.to_array().map(|v| v.round() as u8);
            tile.image[at] = [r, g, b, (a * 255.0).round() as u8];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::{Rgb8, Rgba8};

    #[test]
    fn recovered_hair_keeps_its_pigment_and_partial_coverage() {
        let hair = [48, 42, 66];
        let mut image = Rgba8::new(100, 120, [0; 4]);
        let mut drawing = Rgb8::new(100, 120, [255; 3]);
        for y in 6..82 {
            for x in 40..81 {
                image[(y, x)] = [48, 42, 66, 255];
                drawing[(y, x)] = hair;
            }
        }
        for x in 28..40 {
            drawing[(18, x)] = hair.map(|v| ((255 + u16::from(v)) / 2) as u8);
        }
        image[(23, 38)] = [48, 42, 66, 180];
        drawing[(34, 34)] = hair;
        drawing[(39, 41)] = [255; 3];
        let mut cover = Gray::new(100, 120, 0.0);
        cover[(18, 38)] = 1.0;
        let mut part = Part::new("back hair", [0., 0., 120., 100.], image);
        match_outline(
            &mut part,
            [25., 39., 86., 62.],
            &drawing.to_rgb(),
            &cover,
            Vec3::splat(255.),
        );
        let [r, g, b, a] = part.image[(18, 35)];
        assert_eq!([r, g, b], hair);
        assert!((110..145).contains(&a));
        assert_eq!(part.image[(18, 38)][3], 0);
        assert_eq!(part.image[(34, 34)][3], 0);
        assert_eq!(part.image[(39, 41)], [48, 42, 66, 255]);
        assert_eq!(part.image[(23, 38)][3], 0);
    }

    #[test]
    fn a_patterned_page_cannot_supply_the_backdrop_for_flyaways() {
        let source = Rgb8::from_fn(
            48,
            55,
            |_, x| if x % 2 == 0 { [18, 67, 82] } else { [248; 3] },
        );
        assert!(!uniform_page(&source, Vec3::splat(248.0)));
    }
}

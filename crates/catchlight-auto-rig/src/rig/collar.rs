use glam::dvec2;

use super::layers::{Layer, Stack};
use crate::grid::Rgba8;
use crate::layers::Blend;
use crate::ops::filter::Edge;
use crate::ops::label::runs;
use crate::ops::math::smoothstep;
use crate::ops::sample;

const FACING: &str = "collar-back";

pub(super) fn with_facing(mut stack: Stack, centre_x: f64) -> Stack {
    if let Some(neck) = stack.position("neck")
        && !stack.layers.iter().any(|l| {
            l.name == FACING
                || matches!(
                    l.tag.as_str(),
                    FACING | "collar back" | "back collar" | "collar lining"
                )
        })
        && let Some(shirt) = stack.get("topwear")
        && let Some(back) = facing(&stack.layers[neck], shirt, centre_x)
    {
        stack.layers.insert(neck, back);
        return Stack::new(stack.world, stack.layers);
    }
    stack
}

/// Continue the facing of a standing collar behind the neck. When the head
/// turns, the fabric revealed inside the opening stays with the shoulders.
fn facing(neck: &Layer, shirt: &Layer, cx: f64) -> Option<Layer> {
    if neck.rank >= shirt.rank
        || [neck, shirt]
            .iter()
            .any(|l| l.opacity != 1.0 || !l.masks.is_empty() || l.blend != Blend::Normal)
    {
        return None;
    }
    let (h, w) = neck.alpha.shape();
    let centre = neck.to_texel(dvec2(cx, neck.place[1])).x.floor();
    if !(1.0..w as f64 - 1.0).contains(&centre) {
        return None;
    }
    let cx = centre as usize;
    let scale = neck.texels_per_unit();
    let rows: Vec<_> = (0..h)
        .map(|y| {
            let row = neck.alpha.row(y);
            let point = |x: f64| neck.to_canvas(dvec2(x + 0.5, y as f64 + 0.5));
            if row[cx] < 0.9 || shirt.sample(point(centre)) > 0.1 {
                return None;
            }
            let left = row[..=cx]
                .iter()
                .rposition(|&a| a < 0.9)
                .map_or(0, |i| i + 1);
            let right = cx + row[cx..].iter().take_while(|&&a| a >= 0.9).count() - 1;
            let width = (right - left + 1) as f64;
            if width < 6.0 {
                return None;
            }
            let edge = |side: f64, skin: usize| {
                let margin = (0.09 * width).ceil() as isize;
                (-margin..=margin)
                    .map(|i| skin as f64 + side * i as f64)
                    .find(|&x| {
                        shirt.sample(point(x)) >= 0.7
                            && shirt.sample(point(x + side * 0.055 * width)) >= 0.85
                    })
            };
            Some((width, [edge(-1.0, left)?, edge(1.0, right)?]))
        })
        .collect();
    let contact: Vec<_> = rows.iter().map(Option::is_some).collect();
    let mut paint = Rgba8::new(h, w, [0; 4]);
    for band in runs(&contact) {
        let (width, _) = rows[band.start]?;
        if (band.len() as f64) < (0.065 * width * scale.y / scale.x).max(2.0) {
            continue;
        }
        for y in band {
            let (width, edges) = rows[y]?;
            for (side, edge) in [-1.0, 1.0].into_iter().zip(edges) {
                let inside = edge - side * 0.32 * width;
                let outside = edge + side * 0.065 * width;
                let bounds = |x: f64| x.round().clamp(0.0, w as f64) as usize;
                for x in bounds(inside.min(outside))..bounds(inside.max(outside)) {
                    let depth = (edge - x as f64) * side;
                    let donor = edge + side * (0.032 * width + 0.28 * depth.max(0.0));
                    let p = neck.to_canvas(dvec2(donor + 0.5, y as f64 + 0.5));
                    let texel = shirt.to_texel(p) - 0.5;
                    let rgba = sample::at_rgb(&shirt.image, texel.y, texel.x, Edge::Constant);
                    // Keep the outer antialiasing of the character at rest.
                    let here = neck.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5));
                    let covered = f64::from(neck.alpha[(y, x)]).max(shirt.sample(here));
                    let alpha = rgba[3] * smoothstep((covered - 0.3) / 0.65);
                    paint[(y, x)] = [rgba[0], rgba[1], rgba[2], alpha].map(|v| v.round() as u8);
                }
            }
        }
    }
    let bounds = paint.bounds_where(|p| p[3] > 0)?;
    let origin = neck.to_canvas(dvec2(bounds.x0 as f64, bounds.y0 as f64));
    let place = [
        origin.x,
        origin.y,
        bounds.w() as f64 / scale.x,
        bounds.h() as f64 / scale.y,
    ];
    Some(Layer::new(FACING, place, paint.crop(bounds)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_standing_collar_has_its_own_facing_behind_the_turning_neck() {
        let place = [0., 0., 80., 60.];
        let neck = Layer::new(
            "neck",
            place,
            Rgba8::from_fn(60, 80, |_, x| {
                if (25..55).contains(&x) {
                    [237, 180, 134, 255]
                } else {
                    [0; 4]
                }
            }),
        );
        let coat = Layer::new(
            "topwear",
            place,
            Rgba8::from_fn(60, 80, |y, x| {
                if y >= 47 || (y >= 26 && !(25..55).contains(&x)) {
                    [40, 61, 150, 255]
                } else {
                    [0; 4]
                }
            }),
        );
        let original = Stack::new(dvec2(80., 60.), vec![neck, coat]);
        let rig = with_facing(original.clone(), 40.);
        let lining = rig.get(FACING).unwrap();
        assert!(lining.rank < rig.get("neck").unwrap().rank);
        assert!(lining.image.data().contains(&[40, 61, 150, 255]));
        assert!(lining.sample(dvec2(28.5, 35.5)) > 0.99);
        assert_eq!(lining.sample(dvec2(28.5, 20.5)), 0.);
        assert_eq!(lining.sample(dvec2(40.5, 35.5)), 0.);
        assert_eq!(with_facing(rig.clone(), 40.), rig);
        let artist = Layer::new(
            crate::tags::norm("Collar_Back"),
            place,
            Rgba8::new(60, 80, [12, 84, 77, 255]),
        );
        let drawn = Stack::new(
            original.world,
            vec![
                artist,
                original.layers[0].clone(),
                original.layers[1].clone(),
            ],
        );
        assert_eq!(with_facing(drawn.clone(), 40.), drawn);
        let flat = Layer::new(
            "topwear",
            place,
            Rgba8::from_fn(
                60,
                80,
                |y, _| {
                    if y >= 47 { [40, 61, 150, 255] } else { [0; 4] }
                },
            ),
        );
        let open = Stack::new(original.world, vec![original.layers[0].clone(), flat]);
        assert!(with_facing(open, 40.).get(FACING).is_none());
    }
}

//! Hair over a cheek that was cut along it has no outline there: the line
//! between them is the face's, and would stay behind as the two part. The
//! hair takes a copy of it along.

use super::far_from;
use super::sheet::{FACE, Sheet};
use crate::grid::{Grid, Mask};
use crate::layers::Blend;
use crate::ops::color::luma;
use crate::ops::filter;
use crate::ops::math::smoothstep;
use crate::ops::{par, sample};
use crate::rig::layers::{FACE_LINE, HEADBACK, Layer, Stack, onto, premultiplied};

/// How far from the hair the line may lie, in face widths.
const REACH: f64 = 0.025;
/// The darkest shade against the skin beside it that no line has, and how much
/// of the skin's light may be left in the line, between its own shade and that,
/// for all and for any of it to come along.
const DARK: f64 = 0.64;
const LIGHT: [f64; 2] = [0.15, 0.8];

/// `layer` with the line of the skin under it along `edge`, cells of its
/// `sheet`. The drawing looks as before.
pub fn with_line(
    stack: &Stack,
    layer: &Layer,
    rank: usize,
    sheet: &Sheet,
    edge: &Mask,
) -> Option<Layer> {
    let reach = REACH * FACE;
    let cells = edge.bounds()?.grown(reach.ceil() as usize, edge.shape());
    let near = far_from(&edge.crop(cells));
    let corner = sheet.origin + glam::dvec2(cells.x0 as f64, cells.y0 as f64) / sheet.scale;
    let [w, h] = [cells.w(), cells.h()].map(|n| n as f64 / sheet.scale);
    let (window, place) = layer.window([corner.x, corner.y, w, h])?;
    let size = (window.h(), window.w());

    let below = stack.layers.iter().filter(|other| other.rank < rank);
    let skin = |other: &Layer| {
        let tag = other.tag.as_str();
        tag == "face" || tag == HEADBACK || tag.starts_with(FACE_LINE)
    };
    let from = below.clone().find(|other| skin(other))?.rank;
    let below: Vec<_> = below.filter(|other| other.rank >= from).collect();
    let read = par::map(&below, |other| {
        let (texels, from) = other.window(place)?;
        let paint = premultiplied(&other.image.crop(texels));
        Some(onto(&paint, from, place, size))
    });
    let mut skins = Grid::new(size.0, size.1, [0.0_f32; 4]);
    let mut free = Grid::new(size.0, size.1, 1.0_f32);
    for (other, paint) in below.iter().zip(&read) {
        let Some(paint) = paint else { continue };
        let opacity = other.opacity as f32;
        let tints = other.blend == Blend::Multiply;
        let is_skin = skin(other) && other.masks.is_empty();
        for ((under, free), over) in skins
            .data_mut()
            .iter_mut()
            .zip(free.data_mut())
            .zip(paint.data())
        {
            let over = over.map(|v| v * opacity);
            if tints {
                for (under, over_c) in under.iter_mut().zip(over).take(3) {
                    *under *= 1.0 - over[3] + over_c;
                }
            } else if is_skin {
                for (under, over_c) in under.iter_mut().zip(over) {
                    *under = *under * (1.0 - over[3]) + over_c;
                }
            } else {
                *free *= 1.0 - over[3];
            }
        }
    }
    let shade = |none: f64| {
        skins.map(|&[r, g, b, a]| {
            if a > 0.9 {
                f64::from(luma([r, g, b]) / a)
            } else {
                none
            }
        })
    };
    let texels = layer.texels_per_unit().x / sheet.scale;
    let around = (2.0 * reach * texels).ceil() as usize | 1;
    let (lightest, darkest) = par::join(
        || filter::maximum(&shade(0.0), (around, around)),
        || filter::minimum(&shade(1.0), (around, around)),
    );

    let mut lined = layer.clone();
    let mut any = false;
    for (y, x, under) in skins.cells() {
        let at = (window.y0 + y, window.x0 + x);
        let [r, g, b, a] = lined.image[at].map(|v| f32::from(v) / 255.0);
        let (light, dark) = (lightest[(y, x)], darkest[(y, x)]);
        if a > 0.998 || under[3] < 0.02 || dark > DARK * light {
            continue;
        }
        let cell = |i: usize, n: usize, all: usize| (i as f64 + 0.5) / n as f64 * all as f64 - 0.5;
        let far = sample::at(
            &near,
            cell(y, size.0, near.h()),
            cell(x, size.1, near.w()),
            filter::Edge::Nearest,
        );
        let own = under.map(|v| v / under[3]);
        // What light is in it would shine once it has left the skin.
        let left = (f64::from(luma([own[0], own[1], own[2]])) - dark) / (light - dark);
        let share = ((LIGHT[1] - left) / (LIGHT[1] - LIGHT[0]))
            .clamp(0.0, 1.0)
            .powi(2)
            * smoothstep((reach - far) / (0.3 * reach))
            * smoothstep((f64::from(free[(y, x)]) - 0.9) / 0.1);
        let add = (1.0 - a) * under[3] * share as f32;
        if add < 0.004 {
            continue;
        }
        let alpha = a + add;
        let [r, g, b] = [(r, own[0]), (g, own[1]), (b, own[2])]
            .map(|(hair, line)| (a * hair + add * line) / alpha);
        lined.image[at] = [r, g, b, alpha].map(|v| (255.0 * v + 0.5).clamp(0.0, 255.0) as u8);
        lined.alpha[at] = alpha;
        any = true;
    }
    any.then_some(lined)
}

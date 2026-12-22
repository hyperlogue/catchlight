use std::collections::BTreeMap;
use std::f64::consts::{PI, TAU};

use glam::{DMat2, DVec2, dvec2};

use super::expr::{Curve, Hole, Lip};
use super::expression_guides::{ClosedEye, MouthArtwork, MouthGuide, MouthName};
use super::eyelid;
use super::frame::{Anchors, Eye, Roll};
use super::layers::{Layer, Rect, SOLID, Stack, floats};
use super::mouth::closed_lip;
use super::mouth_art::{self, DENSITY};
use crate::error::{Result, RigError};
use crate::grid::{Grid, Mask, Rgb, Rgba8};
use crate::lashsplit::eyelash_split;
use crate::layers::{Layers, Part, Place};
use crate::ops::cv;
use crate::ops::filter::{blur, gaussian_rgb};
use crate::ops::label::largest;
use crate::ops::math::{Polynomial, linspace, median_f32, quantile_f32, smoothstep};
use crate::ops::mesh::KdTree;
use crate::ops::{morph, sample as distances};
use crate::paint::{column_span, nc_fill};

const MOUTH_SMOOTHING: f64 = 0.004;
pub const RIM_UNDER_TONGUE: f64 = 0.8;
pub const RIM_LOWER: &str = "mouth-rim-lower";
const LIPS: [&str; 2] = ["mouth-upper", "mouth-lower"];
const DRAWN: [&str; 7] = [
    "mouth-cavity",
    "mouth-tongue",
    "mouth-teeth",
    "mouth-rim",
    RIM_LOWER,
    LIPS[0],
    LIPS[1],
];
const TEETH_FADE: f64 = 0.08;
const ARC_STEPS: usize = 2049;
const SKIRT: f64 = 5.0;

type Paint = Grid<[f32; 4]>;

fn unit(image: &Rgba8) -> Paint {
    floats(image).map(|p| p.map(|v| v / 255.0))
}

fn premultiplied(rgba: &Paint) -> Paint {
    rgba.map(|&[r, g, b, a]| [r * a, g * a, b * a, a])
}

fn unmultiplied(mut rgba: Paint) -> Paint {
    for pixel in rgba.data_mut() {
        let [r, g, b, a] = *pixel;
        let by = a.max(1e-8);
        *pixel = [r / by, g / by, b / by, a].map(|v| v.clamp(0.0, 1.0));
    }
    rgba
}

fn smooth_mouth(image: &Rgba8, reference_width: f64) -> Paint {
    let sigma = (reference_width * MOUTH_SMOOTHING).max(0.6);
    unmultiplied(gaussian_rgb(&premultiplied(&unit(image)), sigma))
}

fn layer(template: &Layer, rgba: &Paint, place: Place, name: &str, masks: &[&str]) -> Layer {
    let image = rgba.map(|p| p.map(|v| (v * 255.0).round_ties_even().clamp(0.0, 255.0) as u8));
    Layer {
        blend: template.blend,
        masks: masks.iter().map(|&mask| mask.to_owned()).collect(),
        ..Layer::new(name, place, image)
    }
}

fn sample(rgba: &Paint, at: &Grid<DVec2>) -> Paint {
    let axis = |axis: usize| at.map(|p| p[axis] as f32);
    unmultiplied(cv::remap(&premultiplied(rgba), &axis(0), &axis(1)))
}

fn colours(rgba: &Paint) -> Rgb {
    rgba.map(|&[r, g, b, _]| [r, g, b])
}

fn fill(rgb: &Rgb, valid: &Mask, sigma: f64, alpha: impl Fn(usize, usize) -> f64) -> Paint {
    let filled = nc_fill(rgb, valid, sigma.max(2.0));
    Grid::from_fn(rgb.h(), rgb.w(), |y, x| {
        let [r, g, b] = filled[(y, x)];
        [r, g, b, alpha(y, x) as f32]
    })
}

fn fade(rgba: &mut Paint, by: impl Fn(usize, usize) -> f64) {
    let (h, w) = rgba.shape();
    for y in 0..h {
        for x in 0..w {
            let alpha = &mut rgba[(y, x)][3];
            *alpha = (f64::from(*alpha) * by(y, x)) as f32;
        }
    }
}

fn arc() -> impl Iterator<Item = f64> {
    let angles = linspace(0.0, PI, ARC_STEPS);
    angles.into_iter().map(|angle| 0.5 - 0.5 * angle.cos())
}

fn feather(art: &MouthArtwork) -> f64 {
    (art.reference_width * MOUTH_SMOOTHING).max(1.0)
}

// How far a drawn mouth's rim is painted outside and inside its outline, in
// the sheet's pixels.
#[must_use]
pub fn rim_reach(art: &MouthArtwork) -> [f64; 2] {
    let feather = feather(art);
    [SKIRT * feather, art.line_width + feather]
}

#[derive(Clone, Copy)]
struct Line {
    start: DVec2,
    run: DVec2,
    width: f64,
}

impl Line {
    fn new([start, end]: [DVec2; 2], width: f64) -> Self {
        let run = end - start;
        Self { start, run, width }
    }

    fn at(&self, t: f64, depth: f64) -> DVec2 {
        self.start + t * self.run + dvec2(0.0, self.width * depth)
    }
}

struct Column {
    u: f64,
    upper: f64,
    lower: f64,
}

struct OpenMouth {
    cavity: Paint,
    rim: Paint,
    rim_lower: Paint,
    teeth: Paint,
    tongue: Paint,
}

pub(crate) fn tooth_mask(image: &Rgba8) -> Mask {
    largest(&image.map(|&[r, g, b, a]| {
        let low = r.min(g).min(b);
        a > 100 && low > 185 && r.max(g).max(b) - low < 24
    }))
}

// A full smile shows tooth divisions and sometimes a second row. Sample
// that paint between the outer edges, preserving the open mouth's alpha
// and incisor line so the same teeth still slide behind the lips.
fn smile_teeth(
    image: &Rgba8,
    line: Line,
    inner: &Grid<DVec2>,
    edge: f64,
    depth: f64,
    teeth: &mut Paint,
) {
    let mask = tooth_mask(image);
    let Some(bounds) = mask.bounds() else {
        return;
    };
    let columns = column_span(&mask);
    let positions = inner.map(|p| {
        let u = ((p.x - line.start.x) / line.run.x).clamp(0.0, 1.0);
        let x = bounds.x0 as f64 + (bounds.w() - 1) as f64 * u;
        let (top, bottom) = columns[x.round() as usize].unwrap_or((bounds.y0, bounds.y1 - 1));
        let v = ((edge - p.y) / depth.max(1.0)).clamp(0.0, 1.0);
        dvec2(x, bottom as f64 - (bottom - top) as f64 * v)
    });
    let smile = sample(&unit(image), &positions);
    teeth.zip_apply(&smile, |pixel, colour| {
        if colour[3] > 0.9 {
            pixel[..3].copy_from_slice(&colour[..3]);
        }
    });
}

fn teeth_paint(rgb: &Rgb, teeth: &Mask) -> Paint {
    let clean = morph::erode(teeth, &morph::cross(), 1);
    let clean = if clean.any() { &clean } else { teeth };
    let (columns, edge): (Vec<f64>, Vec<f64>) = column_span(teeth)
        .into_iter()
        .enumerate()
        .filter_map(|(x, span)| Some((x as f64, span?.1 as f64 + 0.5)))
        .unzip();
    let bottom = if columns.len() >= 3 {
        Polynomial::fit(&columns, &edge, 2)
    } else {
        Polynomial::new(vec![edge.iter().sum::<f64>() / edge.len() as f64])
    };
    let bottom: Vec<f64> = (0..rgb.w()).map(|x| bottom.at(x as f64)).collect();
    fill(rgb, clean, rgb.w() as f64 * 0.015, |y, x| {
        (bottom[x] - y as f64 + 0.5).clamp(0.0, 1.0)
    })
}

// The tongue in its own colours, over everything under its upper outline:
// the lower lip may leave it. Past its ends the outline runs on down, as
// steeply as it ends, and past its drawn edge its colours run on blurred.
fn tongue_paint(rgb: &Rgb, tongue: &Mask, feather: f64, sigma: f64) -> Paint {
    let depth = distances::distance(tongue);
    let deepest = depth.data().iter().copied().fold(0.0, f64::max);
    let edge = (2.0 * feather).min(deepest / 2.0);
    let own = depth.map(|&depth| depth > edge);
    let tops: Vec<f64> = column_span(tongue)
        .into_iter()
        .filter_map(|span| Some(span?.0 as f64))
        .collect();
    let (first, last) = (tongue.bounds().map_or(0, |found| found.x0), tops.len() - 1);
    let run = (tops.len() / 16).max(2).min(last);
    let fall = |end: usize, near: usize| ((tops[end] - tops[near]) / run as f64).max(1.0);
    let (left, right) = (fall(0, run), fall(last, last - run));
    let under = Mask::from_fn(rgb.h(), rgb.w(), |y, x| {
        let top = match x.checked_sub(first) {
            None => tops[0] + left * (first - x) as f64,
            Some(x) if x > last => tops[last] + right * (x - last) as f64,
            Some(x) => tops[x],
        };
        y as f64 >= top
    });
    let soft = blur(&under.to_gray(), 2.0 * feather);
    let sharp = 2.0 * feather * TAU.sqrt();
    let (near, far) = (nc_fill(rgb, &own, feather), nc_fill(rgb, &own, sigma));
    let beyond = distances::distance(&own.not());
    Grid::from_fn(rgb.h(), rgb.w(), |y, x| {
        let at = (y, x);
        let far = [0, 1, 2].map(|c| far[at][c] - near[at][c]);
        let fade = smoothstep(beyond[at] / sigma) as f32;
        let [r, g, b] = [0, 1, 2].map(|c| near[at][c] + fade * far[c]);
        let alpha = (f64::from(soft[at]) - 0.5) * sharp + 0.5;
        [r, g, b, alpha.clamp(0.0, 1.0) as f32]
    })
}

fn open_mouth(guides: &MouthGuide) -> Result<OpenMouth> {
    let art = &guides.art;
    let shape = &guides[MouthName::Open];
    let source = smooth_mouth(&art.open_image, art.reference_width);
    let (h, w) = source.shape();
    let line = Line::new(art.open_corners, art.reference_width);
    let (upper, lower) = (Curve::new(&shape.upper), Curve::new(&shape.lower));
    let columns: Vec<Column> = (0..w)
        .map(|x| {
            let u = (x as f64 - line.start.x) / line.run.x;
            Column {
                u,
                upper: line.at(u, upper.at(u)).y,
                lower: line.at(u, lower.at(u)).y,
            }
        })
        .collect();
    let rgb = colours(&source);
    let inside = Mask::from_fn(h, w, |y, x| {
        let Column { u, upper, lower } = columns[x];
        (0.0..=1.0).contains(&u) && (upper..=lower).contains(&(y as f64))
    });
    let teeth = largest(&Mask::from_fn(h, w, |y, x| {
        let Column { upper, lower, .. } = columns[x];
        let [r, g, b] = rgb[(y, x)];
        let least = r.min(g).min(b);
        inside[(y, x)]
            && (y as f64) < upper + 0.45 * (lower - upper)
            && least > 0.7
            && r.max(g).max(b) - least < 0.12
    }));
    let feather = feather(art);
    let within = distances::distance(&inside);
    let light = rgb.map(|[r, g, b]| (r + g + b) / 3.0);
    // A light cavity is as pink as the tongue. What tells them apart is that
    // the tongue is lighter than the upper half of the mouth, where the
    // cavity is.
    let deep = Mask::from_fn(h, w, |y, x| {
        !teeth[(y, x)] && within[(y, x)] > art.line_width + feather
    });
    let pink = largest(&deep.zip(&rgb, |&deep, &[r, g, _]| deep && r > 0.58 && g > 0.27));
    let back = Mask::from_fn(h, w, |y, x| {
        let Column { upper, lower, .. } = columns[x];
        deep[(y, x)] && (y as f64) < (upper + lower) / 2.0
    });
    let back = median_f32(&light.select(&back));
    let split = back + 0.25 * (quantile_f32(&light.select(&pink), 0.9) - back);
    let tongue = largest(&pink.zip(&light, |&pink, &light| pink && light > split));
    let bare = inside.and_not(&teeth).and_not(&tongue);
    if !bare.any() {
        return Err(RigError::Expression(
            "mouth artwork needs a visible cavity behind teeth and tongue".to_owned(),
        ));
    }
    let contour: Vec<DVec2> = [&upper, &lower]
        .into_iter()
        .flat_map(|edge| arc().map(move |u| (u, edge)))
        .map(|(u, edge)| line.at(u, edge.at(u)))
        .collect();
    let contour = KdTree::new(&contour);
    let distance = Grid::from_fn(h, w, |y, x| contour.nearest(dvec2(x as f64, y as f64)).0);

    let mut clean = bare.zip(&within, |&bare, &depth| bare && depth > 3.0);
    if !clean.any() {
        clean = bare;
    }
    let limit = quantile_f32(&light.select(&clean), 0.75);
    clean.zip_apply(&light, |clean, &light| *clean &= light <= limit);
    // The rim is sampled from the same painting as the incisors. Remove
    // tooth paint including the antialiased boundary, so only the rigid
    // row can expose it as the lips change shape.
    let has_teeth = teeth.any();
    let rim = |lower: bool| {
        let texel = 1.5 / line.run.x;
        let mut rim = source.clone();
        fade(&mut rim, |y, x| {
            let Column {
                u,
                upper: top,
                lower: bottom,
            } = columns[x];
            let side = (2.0 * u - 1.0).abs();
            let below = y as f64 > (top + bottom) / 2.0;
            let kept = if lower {
                below && side < RIM_UNDER_TONGUE + texel
            } else {
                !(below && side < RIM_UNDER_TONGUE - texel)
            };
            if !kept {
                return 0.0;
            }
            let depth = if inside[(y, x)] { 1.0 } else { -1.0 } * distance[(y, x)];
            let line = if has_teeth && !below {
                -0.5 * feather
            } else {
                art.line_width
            };
            let inner = 1.0 - smoothstep(0.5 + (depth - line) / (2.0 * feather));
            inner * (1.0 - smoothstep((-depth - feather) / ((SKIRT - 1.0) * feather)))
        });
        rim
    };
    let blank = || Grid::new(h, w, [0.0; 4]);
    Ok(OpenMouth {
        cavity: fill(&rgb, &clean, w as f64 * 0.025, |_, _| 1.0),
        rim: rim(false),
        rim_lower: rim(true),
        teeth: if has_teeth {
            teeth_paint(&rgb, &teeth)
        } else {
            blank()
        },
        tongue: if tongue.any() {
            tongue_paint(&rgb, &tongue, feather, art.reference_width * 0.04)
        } else {
            blank()
        },
    })
}

pub fn mouth(
    stack: Stack,
    roll: &Roll,
    hole: &Hole,
    guides: &MouthGuide,
    rest_lip: Option<&Layer>,
) -> Result<Stack> {
    let art = &guides.art;
    let shape = &guides[MouthName::Open];
    let template = stack
        .get("mouth-cavity")
        .or_else(|| stack.get("mouth"))
        .ok_or_else(|| RigError::Expression("mouth artwork needs a mouth layer".to_owned()))?;
    let open = open_mouth(guides)?;
    let span = hole.span();
    let margin = span * 0.4;
    let least = hole.top().iter().copied().fold(f64::INFINITY, f64::min);
    let most = hole
        .bottom()
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max);
    let canvas = roll.box_to_canvas(&Rect::new(
        hole.x0 - margin,
        least - margin,
        hole.x1 + margin,
        most + margin,
    ));
    let place = [canvas.x0, canvas.y0, canvas.w(), canvas.h()];
    let texels = |canvas: &Rect| {
        let cols = (canvas.w() * DENSITY).ceil() as usize;
        let rows = (canvas.h() * DENSITY).ceil() as usize;
        Grid::from_fn(rows, cols, |y, x| {
            roll.to_aligned(dvec2(
                canvas.x0 + (x as f64 + 0.5) * canvas.w() / cols as f64,
                canvas.y0 + (y as f64 + 0.5) * canvas.h() / rows as f64,
            ))
        })
    };
    let points = texels(&canvas);
    let (rows, cols) = points.shape();
    let texel = (canvas.w() / cols as f64).max(canvas.h() / rows as f64);
    let along = |p: &DVec2| (p.x - hole.x0) / span;

    let line = Line::new(art.open_corners, art.reference_width);
    let (upper, lower) = (Curve::new(&shape.upper), Curve::new(&shape.lower));
    let shell = points.par_map(|p| {
        let (top, bottom, _) = hole.edges(p.x);
        let t = along(p);
        let v = ((p.y - top) / (bottom - top).max(1e-6)).clamp(0.0, 1.0);
        let depth = upper.at(t) * (1.0 - v) + lower.at(t) * v;
        let beyond = (p.y - top).min(0.0) + (p.y - bottom).max(0.0);
        line.at(t, depth + beyond / span)
    });
    let fit = mouth_art::guides_within_reach(guides, hole);
    let factor = fit[MouthName::Open].width / shape.width;
    let [seam_left, seam_right] = hole.seam;
    let size = span * factor * dvec2(shape.width, 1.0);
    let seam = |u: f64| seam_left.y + u * (seam_right.y - seam_left.y);
    let drawn = |p: &DVec2| {
        let u = 0.5 + (p.x - hole.centre()) / size.x;
        line.at(u, (p.y - seam(u)) / size.y)
    };
    let inner = points.map(drawn);
    let fully_open = |sheet: DVec2| {
        let u = (sheet.x - line.start.x) / line.run.x;
        let depth = (sheet.y - line.start.y - u * line.run.y) / line.width;
        dvec2(hole.centre() + (u - 0.5) * size.x, seam(u) + depth * size.y)
    };
    let (h, w) = open.rim.shape();
    let rimmed = Mask::from_fn(h, w, |y, x| {
        open.rim[(y, x)][3] > 0.0 || open.rim_lower[(y, x)][3] > 0.0
    });
    let rimmed = rimmed.bounds().map_or(canvas, |found| {
        let [x0, y0] = [found.x0, found.y0].map(|start| start as f64 - 1.0);
        let [x1, y1] = [found.x1, found.y1].map(|end| end as f64);
        let sheet = Rect::new(x0, y0, x1, y1);
        roll.box_to_canvas(&Rect::of(&sheet.corners().map(fully_open)))
    });
    let around = texels(&rimmed).map(drawn);
    let rim = |paint: &Paint, name: &str| {
        let place = [rimmed.x0, rimmed.y0, rimmed.w(), rimmed.h()];
        layer(template, &sample(paint, &around), place, name, &[])
    };

    let mut cavity = sample(&open.cavity, &shell);
    let contour: Vec<DVec2> = [Lip::Upper, Lip::Lower]
        .into_iter()
        .flat_map(|lip| arc().map(move |u| (u, lip)))
        .map(|(u, lip)| {
            let x = hole.x0 + u * span;
            dvec2(x, hole.edge(x, lip))
        })
        .collect();
    let contour = KdTree::new(&contour);
    let cover = points.par_map(|p| {
        let (top, bottom, _) = hole.edges(p.x);
        let inside = (0.0..=1.0).contains(&along(p)) && (top..=bottom).contains(&p.y);
        if inside {
            1.0
        } else {
            1.0 - smoothstep(contour.nearest(*p).0 / texel) as f32
        }
    });
    cavity.zip_apply(&cover, |pixel, &cover| pixel[3] = cover);
    let [left, right] = [line.start.x, line.start.x + line.run.x];
    // The sheet can end just above the upper teeth. Continue their paint
    // upwards so a broad grin never uncovers the top of that crop.
    let depth =
        |s: &super::expression_guides::MouthShape| (s.lower[16] - s.upper[16]) * s.teeth_fraction;
    let edge = line.at(0.5, shape.upper[16] + depth(shape)).y;
    let deepest = guides.shapes.iter().map(depth).fold(0.0, f64::max);
    let extend = (line.width * deepest + feather(art) - edge).max(0.0);
    let held = inner.map(|p| {
        let y = p.y.max(0.0) + (p.y + extend).min(0.0);
        dvec2(p.x.clamp(left, right), y)
    });
    let mut teeth = sample(&open.teeth, &held);
    if let Some(smile) = &art.smile_image {
        let height =
            depth(&fit[MouthName::Wide]) * line.width * shape.width / fit[MouthName::Half].width;
        smile_teeth(smile, line, &inner, edge, height, &mut teeth);
    }
    fade(&mut teeth, |y, x| {
        let x = inner[(y, x)].x;
        let beyond = (left - x).max(x - right) / (TEETH_FADE * line.run.x) + 0.5;
        1.0 - smoothstep(beyond)
    });
    let tongue = sample(&open.tongue, &inner);
    let lips = rest_lip.map_or_else(
        || drawn_lips(hole, guides, &points),
        |lip| rest_lips(hole, guides, &points, roll, lip),
    );
    let half = |name: &str, sign: f64| {
        let mut lips = lips.clone();
        fade(&mut lips, |y, x| {
            let p = points[(y, x)];
            (1.0 + sign * (hole.seam_y(p.x) - p.y) / texel).clamp(0.0, 1.0)
        });
        layer(template, &lips, place, name, &[])
    };
    let inside = ["mouth-cavity"];
    let mut replacements = Some([
        layer(template, &cavity, place, "mouth-cavity", &[]),
        layer(template, &tongue, place, "mouth-tongue", &inside),
        layer(template, &teeth, place, "mouth-teeth", &inside),
        rim(&open.rim, "mouth-rim"),
        Layer {
            tag: "mouth-rim".to_owned(),
            ..rim(&open.rim_lower, RIM_LOWER)
        },
        half("mouth-upper", 1.0),
        half("mouth-lower", -1.0),
    ]);
    let mut out = Vec::with_capacity(stack.layers.len() + 7);
    let replaced = |tag: &str| tag == "mouth" || tag.starts_with("mouth-");
    let removed: Vec<String> = stack
        .layers
        .iter()
        .filter(|layer| replaced(&layer.tag) && !DRAWN.contains(&layer.name.as_str()))
        .map(|layer| layer.name.clone())
        .collect();
    for mut layer in stack.layers {
        if replaced(&layer.tag) {
            out.extend(replacements.take().into_iter().flatten());
        } else {
            if layer.masks.iter().any(|mask| removed.contains(mask)) {
                let mut masks: Vec<String> = Vec::new();
                for mask in std::mem::take(&mut layer.masks) {
                    let onto = if removed.contains(&mask) {
                        LIPS.map(str::to_owned).to_vec()
                    } else {
                        vec![mask]
                    };
                    for mask in onto {
                        if !masks.contains(&mask) {
                            masks.push(mask);
                        }
                    }
                }
                layer.masks = masks;
            }
            out.push(layer);
        }
    }
    let line = hole.seam_y(hole.centre()) - span * guides[MouthName::Closed].upper[16];
    let [top, bottom] = [shape.upper[16], shape.lower[16]].map(|edge| line + span * factor * edge);
    let stack = Stack::new(stack.world, out);
    mouth_art::tongue_front(stack, roll, hole, Some((top, bottom)))
}

fn drawn_lips(hole: &Hole, guides: &MouthGuide, points: &Grid<DVec2>) -> Paint {
    let art = &guides.art;
    let span = hole.span();
    let closed = smooth_mouth(&art.closed_image, art.reference_width);
    let line = Line::new(art.closed_corners, art.reference_width);
    let curve = Curve::new(&guides[MouthName::Closed].upper);
    let along = |p: &DVec2| (p.x - hole.x0) / span;
    let away = |p: &DVec2| (p.y - hole.seam_y(p.x)) / span;
    let at = points.map(|p| line.at(along(p), curve.at(along(p)) + away(p)));
    let mut lips = sample(&closed, &at);
    fade(&mut lips, |y, x| {
        let p = &points[(y, x)];
        let side = (2.0 * along(p) - 1.0).abs();
        let away = away(p).abs();
        let corner = smoothstep((1.0 - side) / 0.15);
        let reach = 0.004 + 0.3 * corner;
        (1.0 - smoothstep((side - 1.1) / 0.7))
            * (1.0 - smoothstep((away - 0.08) / 0.3))
            * corner
            * (1.0 - smoothstep((away - reach) / 0.01))
    });
    lips
}

fn rest_lips(
    hole: &Hole,
    guides: &MouthGuide,
    points: &Grid<DVec2>,
    roll: &Roll,
    lip: &Layer,
) -> Paint {
    let closed: Vec<DVec2> = points
        .data()
        .iter()
        .map(|&p| closed_lip(p, hole, 0.0, Lip::Upper))
        .collect();
    let mut neutral = guides.mouth_pose(&closed, hole, 0.0, 0.0, 0.0, Some(Lip::Upper));
    let (left, right) = lip
        .solid_points(SOLID)
        .into_iter()
        .map(|p| roll.to_aligned(p).x)
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), x| {
            (lo.min(x), hi.max(x))
        });
    let ink = right - left;
    if ink > 0.0 && ink < hole.span() {
        for p in &mut neutral {
            p.x = f64::midpoint(left, right) + (p.x - hole.centre()) * ink / hole.span();
        }
    }
    let at = Grid::from_fn(points.h(), points.w(), |y, x| {
        lip.to_texel(roll.to_canvas(neutral[y * points.w() + x])) - 0.5
    });
    sample(&unit(&lip.image), &at)
}

#[must_use]
pub fn eye_layer(
    template: &Layer,
    image: &Rgba8,
    art: &ClosedEye,
    eye: &Eye,
    roll: &Roll,
    name: &str,
) -> Layer {
    let [from, to] = [art.corners, eye.corners].map(|[left, right]| right - left);
    let scale = dvec2(to.x / from.x, eye.opening.h() / art.reference_height);
    let slope = (to.y - from.y * scale.y) / from.x;
    let matrix = DMat2::from_cols(dvec2(scale.x, slope), dvec2(0.0, scale.y));
    let origin = eye.corners[0] - matrix * art.corners[0];
    let page = Rect::new(0.0, 0.0, image.w() as f64, image.h() as f64);
    let corners = page.corners().map(|p| roll.to_canvas(matrix * p + origin));
    let bounds = Rect::of(&corners);
    let density = scale.recip().max_element();
    let cols = (bounds.w() * density).ceil() as usize;
    let rows = (bounds.h() * density).ceil() as usize;
    let back = matrix.inverse();
    let at = Grid::from_fn(rows, cols, |y, x| {
        let canvas = dvec2(
            bounds.x0 + (x as f64 + 0.5) * bounds.w() / cols as f64,
            bounds.y0 + (y as f64 + 0.5) * bounds.h() / rows as f64,
        );
        back * (roll.to_aligned(canvas) - origin) - 0.5
    });
    let place = [bounds.x0, bounds.y0, bounds.w(), bounds.h()];
    layer(template, &sample(&unit(image), &at), place, name, &[])
}

fn repainted(layer: &Layer, place: Place, image: Rgba8) -> Layer {
    Layer {
        place,
        opacity: 1.0,
        alpha: image.alpha_unit(),
        image,
        ..layer.clone()
    }
}

fn rejoined_lashes(upper: &Layer, lower: &Layer) -> Rgba8 {
    let at = Grid::from_fn(upper.image.h(), upper.image.w(), |y, x| {
        let canvas = upper.to_canvas(dvec2(x as f64 + 0.5, y as f64 + 0.5));
        lower.to_texel(canvas) - 0.5
    });
    let below = sample(&unit(&lower.image), &at);
    unit(&upper.image).zip(&below, |top, under| {
        let show = under[3] * (1.0 - top[3]);
        let alpha = top[3] + show;
        let [r, g, b] = [0, 1, 2].map(|c| (top[c] * top[3] + under[c] * show) / alpha.max(1e-8));
        [r, g, b, alpha].map(|v| (v * 255.0).round_ties_even() as u8)
    })
}

pub fn eyes(
    mut stack: Stack,
    anchors: &Anchors,
    closed: &BTreeMap<&'static str, ClosedEye>,
) -> Result<Stack> {
    for side in closed.keys() {
        let find = |tag: &str| stack.position(&format!("{tag}-{side}"));
        let aperture = find("eye-aperture").or_else(|| find("eyewhite"));
        let (Some(upper), Some(lower), Some(aperture)) =
            (find("eyelash"), find("eyelash-bottom"), aperture)
        else {
            continue;
        };
        let [top, bottom, opening] = [upper, lower, aperture].map(|at| &stack.layers[at]);
        let mut parts = vec![
            Part::new(&top.tag, top.place, rejoined_lashes(top, bottom)),
            Part::new(&opening.tag, opening.place, opening.image.clone()),
        ];
        let face = stack.position("face").map(|at| &stack.layers[at]);
        parts.extend(face.map(|face| Part::new(&face.tag, face.place, face.image.clone())));
        let mut view = Layers {
            width: stack.world.x as usize,
            height: stack.world.y as usize,
            parts,
            source: None,
            mattes: BTreeMap::new(),
            head: None,
        };
        eyelash_split(&mut view);
        let place = top.place;
        for index in [upper, lower] {
            let old = &stack.layers[index];
            if let Some(part) = view.get(&old.tag) {
                stack.layers[index] = repainted(old, place, part.image.clone());
            }
        }
    }
    let mut out = Vec::with_capacity(stack.layers.len() + 4);
    for layer in stack.layers {
        let side = layer.tag.strip_prefix("eyelash-").unwrap_or_default();
        let found = closed.get(side).zip(anchors.eyes.get(side));
        let drawn = found.map(|(art, eye)| {
            let drawn = |image: &Rgba8, kind: &str| {
                let name = format!("{kind}-closed-{side}");
                eye_layer(&layer, image, art, eye, &anchors.roll, &name)
            };
            let fold = art.fold_image.as_ref();
            let fold = fold.map(|image| drawn(image, "eyelid-fold"));
            (fold, drawn(&art.lash_image, "eyelash"))
        });
        out.push(layer);
        if let Some((fold, lash)) = drawn {
            out.extend(fold);
            out.push(lash);
        }
    }
    eyelid::with_lower_edges(Stack::new(stack.world, out), anchors)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expressions::{enhance, tests::setting};
    use crate::mouthsheet::tests::{assert_ink, assert_near, atlas, ink};
    use crate::rig::expression_guides::MouthName;
    use crate::rig::expression_guides::tests::hole;
    use glam::dvec2;

    const TURNED: Place = [-10.10641, 36.21299, 38.216152, 27.474103];

    fn names(stack: &Stack) -> Vec<&str> {
        stack.layers.iter().map(|l| l.name.as_str()).collect()
    }

    #[test]
    fn the_mouth_is_built_around_the_drawn_shapes() {
        let guides = crate::mouthsheet::read(&atlas()).unwrap().mouth;
        let mut hole = hole();
        hole.reach = Some(8.0);
        hole.seam_curve = Some(Curve::new(&guides[MouthName::Closed].upper));
        let roll = Roll {
            angle: 0.1,
            pivot: dvec2(10.0, 40.0),
        };
        let lip = Rgba8::new(2, 14, [90, 40, 40, 255]);
        let lip = Layer::new("mouth", [3.0, 49.0, 14.0, 2.0], lip);
        let own = [22738.2, 9744.9, 9744.9, 82832.0];
        let lower = [51141.5, 22729.6, 22729.6, 144_901.0];
        let upper = [55830.4, 24813.5, 24813.5, 158_186.0];
        for (rest, lower, upper) in [(None, own, own), (Some(&lip), lower, upper)] {
            let stack = Stack::new(dvec2(40.0, 80.0), vec![lip.clone()]);
            let drawn = mouth(stack, &roll, &hole, &guides, rest).unwrap();
            let wanted: [(&str, [f64; 4]); 8] = [
                ("mouth-cavity", [227_484.1, 97493.2, 97493.2, 828_692.0]),
                ("mouth-tongue", [127_910.7, 65748.5, 65748.5, 152_417.0]),
                ("mouth-teeth", [122_645.9, 122_438.0, 122_438.0, 123_521.0]),
                ("mouth-rim", [6232.6, 3134.8, 3087.8, 20147.0]),
                ("mouth-rim-lower", [11541.8, 6285.7, 6180.5, 27509.0]),
                ("mouth-lower", lower),
                (
                    "mouth-tongue-front",
                    [423_711.7, 218_752.5, 218_594.5, 527_613.0],
                ),
                ("mouth-upper", upper),
            ];
            assert_eq!(names(&drawn), wanted.map(|(name, _)| name));
            // The white row in this drawing should disappear completely
            // when the rig hides the teeth behind the upper lip.
            let white = |name| {
                let layer = drawn.get(name).unwrap();
                layer
                    .image
                    .data()
                    .iter()
                    .any(|&[r, g, b, a]| r.min(g).min(b) > 235 && a > 12)
            };
            assert!(white("mouth-teeth") && !white("mouth-rim"));
            for (layer, (name, ink)) in drawn.layers.iter().zip(wanted) {
                let (shape, place) = match name {
                    "mouth-tongue-front" => ((51, 70), [1.618743, 48.844214, 13.967213, 10.171339]),
                    "mouth-rim" | RIM_LOWER => {
                        ((50, 46), [4.446971, 45.026307, 9.109390, 9.847469])
                    }
                    _ => ((138, 192), TURNED),
                };
                assert_ink(&layer.image, shape, ink);
                assert_near(&layer.place, &place, 1e-5);
                let inside = matches!(name, "mouth-tongue" | "mouth-teeth");
                let masks = if inside { vec!["mouth-cavity"] } else { vec![] };
                assert_eq!(layer.masks, masks);
                let tag = if name == RIM_LOWER { "mouth-rim" } else { name };
                assert_eq!(layer.tag, tag);
            }
        }
    }

    #[test]
    fn a_layer_masked_by_the_old_mouth_follows_the_drawn_lips() {
        let guides = crate::mouthsheet::read(&atlas()).unwrap().mouth;
        let mut hole = hole();
        hole.seam_curve = Some(Curve::new(&guides[MouthName::Closed].upper));
        let roll = Roll {
            angle: 0.0,
            pivot: dvec2(10.0, 40.0),
        };
        let place = [3.0, 49.0, 14.0, 2.0];
        let image = Rgba8::new(2, 14, [90, 40, 40, 255]);
        let masks = ["face", "mouth", "mouth-cavity"].map(str::to_owned);
        let shadow = Layer {
            masks: masks.to_vec(),
            ..Layer::new("shadow", place, image.clone())
        };
        let mouth_layer = Layer::new("mouth", place, image.clone());
        let cavity = Layer::new("mouth-cavity", place, image);
        let stack = Stack::new(dvec2(40.0, 80.0), vec![mouth_layer, cavity, shadow]);
        let drawn = mouth(stack, &roll, &hole, &guides, None).unwrap();
        assert_eq!(
            drawn.get("shadow").unwrap().masks,
            ["face", "mouth-upper", "mouth-lower", "mouth-cavity"]
        );
    }

    fn top(paint: &Paint, x: usize) -> Option<usize> {
        (0..paint.h()).find(|&y| paint[(y, x)][3] > 0.5)
    }

    #[test]
    fn a_tongue_is_told_from_a_cavity_as_pink_by_being_lighter() {
        let mut guides = crate::mouthsheet::read(&atlas()).unwrap().mouth;
        for pixel in guides.art.open_image.data_mut() {
            if pixel[0] < 120 {
                *pixel = [166, 97, 92, pixel[3]];
            }
        }
        let tongue = open_mouth(&guides).unwrap().tongue;
        assert_eq!(
            [10, 19, 28].map(|x| top(&tongue, x)),
            [Some(26), Some(24), Some(26)]
        );
        assert_eq!([7, 31].map(|x| tongue[(25, x)][3]), [0.0; 2]);
    }

    #[test]
    fn a_tongue_keeps_its_drawn_colours_and_runs_on_down_past_its_ends() {
        let mut guides = crate::mouthsheet::read(&atlas()).unwrap().mouth;
        for y in 31..=34 {
            for x in 16..=22 {
                guides.art.open_image[(y, x)] = [250, 190, 190, 255];
            }
        }
        let tongue = open_mouth(&guides).unwrap().tongue;
        let green = [(27, 19), (32, 19)].map(|at| f64::from(tongue[at][1]));
        assert_near(&green, &[0.431, 0.708], 0.01);
        assert_eq!(
            [29, 30, 31].map(|x| top(&tongue, x)),
            [Some(28), Some(29), Some(30)]
        );
    }

    #[test]
    fn a_tongue_front_takes_the_colours_of_the_drawn_tongues_body() {
        let mut guides = crate::mouthsheet::read(&atlas()).unwrap().mouth;
        let xs: Vec<f64> = (0..=20).map(f64::from).collect();
        let seam = [dvec2(0.0, 50.0), dvec2(20.0, 50.0)];
        let mut hole = Hole::new(xs, vec![49.5; 21], vec![50.5; 21], seam);
        hole.seam_curve = Some(Curve::new(&guides[MouthName::Closed].upper));
        let roll = Roll {
            angle: 0.0,
            pivot: dvec2(10.0, 40.0),
        };
        let lip = Rgba8::new(2, 14, [90, 40, 40, 255]);
        let lip = Layer::new("mouth", [3.0, 49.0, 14.0, 2.0], lip);
        let art = &mut guides.art.open_image;
        for y in 24..=29 {
            for x in 0..art.w() {
                if art[(y, x)][0] == 214 {
                    art[(y, x)] = [170, 85, 85, 255];
                }
            }
        }
        let stack = Stack::new(dvec2(40.0, 80.0), vec![lip]);
        let drawn = mouth(stack, &roll, &hole, &guides, None).unwrap();
        let [red, _, _, alpha] = ink(&drawn.get("mouth-tongue-front").unwrap().image);
        assert_near(&[red / alpha], &[0.743], 0.01);
    }

    #[test]
    fn closed_eyes_are_drawn_over_the_open_lashes() {
        let (stack, anchors, picture, pages) = setting(0.12);
        let shut = crate::ops::pil::encode_rgb_png(&pages.shut).unwrap();
        let guides = enhance(&stack, &anchors, &picture, None, Some(&shut)).unwrap();
        let drawn = eyes(stack, &anchors, &guides.closed_eyes.unwrap()).unwrap();
        assert_eq!(
            names(&drawn)[11..],
            [
                "eye-aperture-r",
                "eyelid-edge-r",
                "eyelash-bottom-r",
                "eyelash-r",
                "eyelid-fold-closed-r",
                "eyelash-closed-r",
                "eye-aperture-l",
                "eyelid-edge-l",
                "eyelash-bottom-l",
                "eyelash-l",
                "eyelid-fold-closed-l",
                "eyelash-closed-l",
                "front hair",
            ]
        );
        for (name, place, ink) in [
            (
                "eyelid-fold-closed-r",
                [104.31576, 86.07404, 39.29812, 18.63469],
                [58205.6, 44420.0, 39824.9, 78118.0],
            ),
            (
                "eyelash-closed-r",
                [104.31576, 86.07404, 39.29812, 18.63469],
                [193_310.5, 95168.3, 95168.3, 758_372.0],
            ),
            (
                "eyelid-fold-closed-l",
                [156.28003, 86.05875, 39.29812, 18.64691],
                [49557.2, 37820.0, 33907.6, 66511.0],
            ),
            (
                "eyelash-closed-l",
                [156.28003, 86.05875, 39.29812, 18.64691],
                [154_685.7, 76153.0, 76153.0, 606_844.0],
            ),
        ] {
            let layer = &drawn.layers[drawn.position(name).unwrap()];
            assert_near(&layer.place, &place, 2e-5);
            assert_ink(&layer.image, (173, 364), ink);
        }
        for (name, x) in [("eyelid-edge-r", 110.54333), ("eyelid-edge-l", 162.54333)] {
            let edge = &drawn.layers[drawn.position(name).unwrap()];
            assert_near(&edge.place, &[x, 101.07975, 26.91333, 1.67025], 2e-5);
            let ink = [7_105_798.6, 5_870_007.5, 5_252_112.0, 7_878_168.0];
            assert_ink(&edge.image, (81, 1292), ink);
        }
    }
}

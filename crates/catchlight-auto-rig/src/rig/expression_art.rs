use std::collections::BTreeMap;
use std::f64::consts::PI;

use glam::{DMat2, DVec2, dvec2};

use super::expr::{Curve, Hole, Lip};
use super::expression_guides::{ClosedEye, MouthArtwork, MouthGuide, MouthName};
use super::eyelid;
use super::frame::{Anchors, Eye, Roll};
use super::layers::{Layer, Rect, SOLID, Stack, floats};
use super::mouth::closed_lip;
use super::mouth_art::{self, DENSITY};
use crate::error::{Result, RigError};
use crate::grid::{Gray, Grid, Mask, Rgb, Rgba8};
use crate::lashsplit::eyelash_split;
use crate::layers::{Layers, Part, Place};
use crate::ops::cv;
use crate::ops::filter::gaussian_rgb;
use crate::ops::label::largest;
use crate::ops::math::{Polynomial, interp, linspace, median_f32, quantile_f32, smoothstep};
use crate::ops::mesh::KdTree;
use crate::ops::{morph, sample as distances};
use crate::paint::{column_span, nc_fill};

const MOUTH_SMOOTHING: f64 = 0.004;
const RIM_UNDER_TONGUE: f64 = 0.8;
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
// An open mouth stretches its rows several times over, so they are painted
// finer than its columns.
const ROW_DENSITY: f64 = 4.0 * DENSITY;
const SKIRT: f64 = 5.0;
const SKIRT_STEPS: usize = 129;
const SKIRT_ROWS: f64 = 4.0;
const TIP: f64 = 1.0 / 256.0;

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

fn arc(steps: usize) -> impl Iterator<Item = f64> {
    let angles = linspace(0.0, PI, steps);
    angles.into_iter().map(|angle| 0.5 - 0.5 * angle.cos())
}

fn feather(art: &MouthArtwork) -> f64 {
    (art.reference_width * MOUTH_SMOOTHING).max(1.0)
}

// The soft paint around a drawn open mouth's outline, measured from the
// mouth's left corner in the units of the hole it is fitted to.
#[derive(Debug, Clone, PartialEq)]
pub struct Skirt {
    span: f64,
    reach: f64,
    run: DVec2,
    edges: [Curve; 2],
    outline: [Vec<DVec2>; 2],
}

impl Skirt {
    #[must_use]
    pub fn new(hole: &Hole, guides: &MouthGuide) -> Self {
        let art = &guides.art;
        let span = hole.span();
        let scale = span / art.reference_width;
        let [left, right] = art.open_corners;
        let run = (right - left) * scale;
        let shape = &guides[MouthName::Open];
        let edges = [&shape.upper, &shape.lower].map(|edge| Curve::new(edge));
        let drawn = |edge: &Curve| {
            let at = |u: f64| u * run + dvec2(0.0, span * edge.at(u));
            Self::steps().map(at).collect()
        };
        Self {
            span,
            reach: SKIRT * feather(art) * scale,
            run,
            outline: edges.each_ref().map(drawn),
            edges,
        }
    }

    pub fn steps() -> impl Iterator<Item = f64> {
        arc(SKIRT_STEPS)
    }

    #[must_use]
    pub const fn reach(&self) -> f64 {
        self.reach
    }

    #[must_use]
    pub fn stride(&self) -> f64 {
        self.run.x / self.span
    }

    #[must_use]
    pub fn past(&self, outline: &[DVec2], at: DVec2, lip: Lip) -> f64 {
        let side = match lip {
            Lip::Upper => 1.0,
            Lip::Lower => -1.0,
        };
        let over = |q: &DVec2| {
            let across = q.x - at.x;
            let rise = (self.reach * self.reach - across * across).sqrt();
            (across.abs() <= self.reach).then_some(side * (at.y - q.y) + rise)
        };
        outline.iter().filter_map(over).fold(self.reach, f64::max)
    }

    // The canvas holds the paint past the outline as short as it holds the
    // mouth inside it, so a column of the drawing stays in one piece, down to
    // a few rows of texels.
    fn squeeze(&self, hole: &Hole, u: f64) -> f64 {
        let u = u.clamp(TIP, 1.0 - TIP);
        let (top, bottom, _) = hole.edges(hole.x0 + u * self.span);
        let drawn = self.span * (self.edges[1].at(u) - self.edges[0].at(u));
        let least = SKIRT_ROWS / (ROW_DENSITY * self.reach);
        ((bottom - top) / drawn.max(1e-9)).max(least)
    }

    #[must_use]
    pub fn painted(&self, hole: &Hole, u: f64, lip: Lip) -> f64 {
        let u = u.clamp(0.0, 1.0);
        let lower = usize::from(lip == Lip::Lower);
        let at = u * self.run + dvec2(0.0, self.span * self.edges[lower].at(u));
        self.squeeze(hole, u) * self.past(&self.outline[lower], at, lip)
    }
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

fn tongue_paint(
    rgb: &Rgb,
    light: &Gray,
    tongue: &Mask,
    depth: &Grid<f64>,
    clear: f64,
    sigma: f64,
) -> Paint {
    let mut samples = tongue.zip(depth, |&on, &depth| on && depth > clear);
    if !samples.any() {
        let deepest = tongue
            .zip(depth, |&on, &depth| if on { depth } else { 0.0 })
            .into_data()
            .into_iter()
            .fold(0.0, f64::max);
        samples = tongue.zip(depth, |&on, &depth| on && depth >= deepest);
    }
    let middle = median_f32(&light.select(&samples));
    let flesh = samples.zip(light, |&on, &light| on && light >= middle);
    let (columns, edge): (Vec<f64>, Vec<f64>) = column_span(tongue)
        .into_iter()
        .enumerate()
        .filter_map(|(x, span)| Some((x as f64, span?.0 as f64 - 0.5)))
        .unzip();
    let fit = (columns.len() >= 5).then(|| Polynomial::fit(&columns, &edge, 4));
    let top: Vec<f64> = (0..rgb.w())
        .map(|x| x as f64)
        .map(|x| {
            fit.as_ref()
                .map_or_else(|| interp(x, &columns, &edge), |fit| fit.at(x))
        })
        .collect();
    let ends = columns[0]..=columns[columns.len() - 1];
    fill(rgb, &flesh, sigma, |y, x| {
        if ends.contains(&(x as f64)) {
            (y as f64 - top[x] + 0.5).clamp(0.0, 1.0)
        } else {
            0.0
        }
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
    let tongue = largest(&Mask::from_fn(h, w, |y, x| {
        let Column { upper, lower, .. } = columns[x];
        let [r, g, _] = rgb[(y, x)];
        inside[(y, x)] && !teeth[(y, x)] && y as f64 > (upper + lower) / 2.0 && r > 0.58 && g > 0.27
    }));
    let bare = inside.and_not(&teeth).and_not(&tongue);
    if !bare.any() {
        return Err(RigError::Expression(
            "mouth artwork needs a visible cavity behind teeth and tongue".to_owned(),
        ));
    }
    let contour: Vec<DVec2> = [&upper, &lower]
        .into_iter()
        .flat_map(|edge| arc(ARC_STEPS).map(move |u| (u, edge)))
        .map(|(u, edge)| line.at(u, edge.at(u)))
        .collect();
    let contour = KdTree::new(&contour);
    let distance = Grid::from_fn(h, w, |y, x| contour.nearest(dvec2(x as f64, y as f64)).0);
    let feather = feather(art);

    let within = distances::distance(&inside);
    let mut clean = bare.zip(&within, |&bare, &depth| bare && depth > 3.0);
    if !clean.any() {
        clean = bare;
    }
    let light = rgb.map(|[r, g, b]| (r + g + b) / 3.0);
    let limit = quantile_f32(&light.select(&clean), 0.75);
    clean.zip_apply(&light, |clean, &light| *clean &= light <= limit);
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
            let inner = 1.0 - smoothstep(0.5 + (depth - art.line_width) / (2.0 * feather));
            inner * (1.0 - smoothstep((-depth - feather) / ((SKIRT - 1.0) * feather)))
        });
        rim
    };
    let blank = || Grid::new(h, w, [0.0; 4]);
    Ok(OpenMouth {
        cavity: fill(&rgb, &clean, w as f64 * 0.025, |_, _| 1.0),
        rim: rim(false),
        rim_lower: rim(true),
        teeth: if teeth.any() {
            teeth_paint(&rgb, &teeth)
        } else {
            blank()
        },
        tongue: if tongue.any() {
            let clear = art.line_width + 2.0 * feather;
            let sigma = art.reference_width * 0.08;
            tongue_paint(&rgb, &light, &tongue, &distance, clear, sigma)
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
    let cols = (canvas.w() * DENSITY).ceil() as usize;
    let rows = (canvas.h() * ROW_DENSITY).ceil() as usize;
    let texel = (canvas.w() / cols as f64).max(canvas.h() / rows as f64);
    let points = Grid::from_fn(rows, cols, |y, x| {
        roll.to_aligned(dvec2(
            canvas.x0 + (x as f64 + 0.5) * canvas.w() / cols as f64,
            canvas.y0 + (y as f64 + 0.5) * canvas.h() / rows as f64,
        ))
    });
    let along = |p: &DVec2| (p.x - hole.x0) / span;

    let line = Line::new(art.open_corners, art.reference_width);
    let skirt = Skirt::new(hole, guides);
    let [upper, lower] = &skirt.edges;
    let shell = points.map(|p| {
        let (top, bottom, _) = hole.edges(p.x);
        let t = along(p);
        let v = ((p.y - top) / (bottom - top).max(1e-6)).clamp(0.0, 1.0);
        let depth = upper.at(t) * (1.0 - v) + lower.at(t) * v;
        let beyond = (p.y - top).min(0.0) + (p.y - bottom).max(0.0);
        line.at(t, depth + beyond / (span * skirt.squeeze(hole, t)))
    });
    let fit = mouth_art::guides_within_reach(guides, hole);
    let factor = fit[MouthName::Open].width / shape.width;
    let [seam_left, seam_right] = hole.seam;
    let inner = points.map(|p| {
        let u = 0.5 + (p.x - hole.centre()) / (span * (shape.width * factor));
        let seam = seam_left.y + u * (seam_right.y - seam_left.y);
        line.at(u, (p.y - seam) / (span * factor))
    });
    let part =
        |paint: &Paint, name: &str| layer(template, &sample(paint, &shell), place, name, &[]);

    let mut cavity = sample(&open.cavity, &shell);
    let contour: Vec<DVec2> = [Lip::Upper, Lip::Lower]
        .into_iter()
        .flat_map(|lip| arc(ARC_STEPS).map(move |u| (u, lip)))
        .map(|(u, lip)| {
            let x = hole.x0 + u * span;
            dvec2(x, hole.edge(x, lip))
        })
        .collect();
    let contour = KdTree::new(&contour);
    for (pixel, p) in cavity.data_mut().iter_mut().zip(points.data()) {
        let (top, bottom, _) = hole.edges(p.x);
        let inside = (0.0..=1.0).contains(&along(p)) && (top..=bottom).contains(&p.y);
        pixel[3] = if inside {
            smoothstep(contour.nearest(*p).0 / texel) as f32
        } else {
            0.0
        };
    }
    let [left, right] = [line.start.x, line.start.x + line.run.x];
    let held = inner.map(|p| dvec2(p.x.clamp(left, right), p.y));
    let mut teeth = sample(&open.teeth, &held);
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
        part(&open.rim, "mouth-rim"),
        Layer {
            tag: "mouth-rim".to_owned(),
            ..part(&open.rim_lower, RIM_LOWER)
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
    use crate::mouthsheet::tests::{assert_ink, assert_near, atlas};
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
        let own = [90631.3, 38842.0, 38842.0, 330_157.0];
        let lower = [203_785.4, 90571.3, 90571.3, 577_392.0];
        let upper = [222_533.3, 98903.7, 98903.7, 630_511.0];
        for (rest, lower, upper) in [(None, own, own), (Some(&lip), lower, upper)] {
            let stack = Stack::new(dvec2(40.0, 80.0), vec![lip.clone()]);
            let drawn = mouth(stack, &roll, &hole, &guides, rest).unwrap();
            let wanted: [(&str, [f64; 4]); 8] = [
                (
                    "mouth-cavity",
                    [842_524.4, 361_081.9, 361_081.9, 3_069_196.0],
                ),
                ("mouth-tongue", [344_758.2, 177_212.2, 177_212.2, 410_810.0]),
                ("mouth-teeth", [488_829.5, 488_014.4, 488_014.4, 492_322.0]),
                ("mouth-rim", [194_446.6, 118_540.9, 117_441.5, 535_721.0]),
                ("mouth-rim-lower", [122_727.4, 66853.4, 65745.2, 291_686.0]),
                ("mouth-lower", lower),
                (
                    "mouth-tongue-front",
                    [423_711.7, 218_752.5, 218_594.5, 527_613.0],
                ),
                ("mouth-upper", upper),
            ];
            assert_eq!(names(&drawn), wanted.map(|(name, _)| name));
            for (layer, (name, ink)) in drawn.layers.iter().zip(wanted) {
                let front = name == "mouth-tongue-front";
                let shape = if front { (51, 70) } else { (550, 192) };
                assert_ink(&layer.image, shape, ink);
                let place = if front {
                    [1.618743, 48.844214, 13.967213, 10.171339]
                } else {
                    TURNED
                };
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

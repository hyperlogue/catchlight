use std::collections::BTreeMap;
use std::f64::consts::{PI, TAU};

use glam::{DMat2, DVec2, dvec2};

use super::expr::{Curve, Hole, Lip};
use super::expression_guides::{ClosedEye, MouthArtwork, MouthGuide, MouthName, MouthShape};
use super::eyelid;
use super::frame::{Anchors, Eye, Roll};
use super::layers::{Layer, Rect, SOLID, Stack, floats};
use super::mouth::closed_lip;
use super::mouth_art::{self, DENSITY};
use crate::error::{Result, RigError};
use crate::eye_pieces::run_under;
use crate::grid::{Gray, Grid, Mask, Rgb, Rgba8};
use crate::lashsplit::eyelash_split;
use crate::layers::{Layers, Part, Place};
use crate::ops::cv;
use crate::ops::filter::{blur, gaussian_rgb};
use crate::ops::label::largest;
use crate::ops::math::{
    Polynomial, interp, linspace, median_f32, median_rgb, quantile_f32, range, smoothstep,
};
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
/// How much of the width of a half-open smile the teeth fill.
const TEETH_SHOWN: f64 = 0.85;
const ARC_STEPS: usize = 2049;
const LAST: usize = 32;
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
    rgb.like(|(y, x)| {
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

pub fn tooth_mask(image: &Rgba8) -> Mask {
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
    // The row ends in round corners, which a wide mouth shows.
    let (first, last) = (columns[0] - 0.5, columns[columns.len() - 1] + 0.5);
    let round = 0.5 * teeth.bounds().map_or(1, |row| row.h()) as f64;
    let bottom: Vec<f64> = (0..rgb.w())
        .map(|x| {
            let x = x as f64;
            let inside = (x - first).min(last - x);
            let missing = (1.0 - inside / round).clamp(0.0, 1.0);
            if inside < 0.0 {
                return f64::NEG_INFINITY;
            }
            bottom.at(x) - round * (1.0 - (1.0 - missing * missing).sqrt())
        })
        .collect();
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
    let under = rgb.like(|(y, x)| {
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
    rgb.like(|at| {
        let far = [0, 1, 2].map(|c| far[at][c] - near[at][c]);
        let fade = smoothstep(beyond[at] / sigma) as f32;
        let [r, g, b] = [0, 1, 2].map(|c| near[at][c] + fade * far[c]);
        let alpha = (f64::from(soft[at]) - 0.5) * sharp + 0.5;
        [r, g, b, alpha.clamp(0.0, 1.0) as f32]
    })
}

/// The sheet's open mouth, taken apart.
struct Sheet<'a> {
    art: &'a MouthArtwork,
    line: Line,
    columns: Vec<Column>,
    source: Paint,
    rgb: Rgb,
    light: Gray,
    inside: Mask,
    /// How far inside the lips' line each pixel lies, negative outside.
    deep: Grid<f64>,
}

/// A line drawn on `paper`, which is as `dark` as it gets where it covers all.
#[derive(Clone, Copy)]
struct Ink {
    colour: [f32; 3],
    paper: f32,
    dark: f32,
}

impl<'a> Sheet<'a> {
    fn read(guides: &'a MouthGuide) -> Self {
        let (art, shape) = (&guides.art, &guides[MouthName::Open]);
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
        let inside = Mask::from_fn(h, w, |y, x| {
            let Column { u, upper, lower } = columns[x];
            (0.0..=1.0).contains(&u) && (upper..=lower).contains(&(y as f64))
        });
        let contour: Vec<DVec2> = [&upper, &lower]
            .into_iter()
            .flat_map(|edge| arc().map(move |u| (u, edge)))
            .map(|(u, edge)| line.at(u, edge.at(u)))
            .collect();
        let contour = KdTree::new(&contour);
        let deep = Grid::from_fn(h, w, |y, x| {
            let distance = contour.nearest(dvec2(x as f64, y as f64)).0;
            distance * if inside[(y, x)] { 1.0 } else { -1.0 }
        });
        let rgb = colours(&source);
        Self {
            art,
            line,
            columns,
            light: rgb.map(|[r, g, b]| (r + g + b) / 3.0),
            source,
            rgb,
            inside,
            deep,
        }
    }

    fn teeth(&self) -> Mask {
        let (h, w) = self.inside.shape();
        largest(&Mask::from_fn(h, w, |y, x| {
            let Column { upper, lower, .. } = self.columns[x];
            let [r, g, b] = self.rgb[(y, x)];
            let least = r.min(g).min(b);
            self.inside[(y, x)]
                && (y as f64) < upper + 0.45 * (lower - upper)
                && least > 0.7
                && r.max(g).max(b) - least < 0.12
        }))
    }

    /// A light cavity is as pink as the tongue. What tells them apart is that
    /// the tongue is lighter than the upper half of the mouth, where the
    /// cavity is.
    fn tongue(&self, teeth: &Mask) -> Mask {
        let least = self.art.line_width + feather(self.art);
        let within = distances::distance(&self.inside);
        let deep = teeth.zip(&within, |&tooth, &within| !tooth && within > least);
        let pink = deep.zip(&self.rgb, |&deep, &[r, g, _]| deep && r > 0.58 && g > 0.27);
        let pink = largest(&pink);
        let back = deep.like(|(y, x)| {
            let Column { upper, lower, .. } = self.columns[x];
            deep[(y, x)] && (y as f64) < (upper + lower) / 2.0
        });
        let back = median_f32(&self.light.select(&back));
        let split = back + 0.25 * (quantile_f32(&self.light.select(&pink), 0.9) - back);
        largest(&pink.zip(&self.light, |&pink, &light| pink && light > split))
    }

    /// The paint of the cavity, carried on behind the teeth and the tongue.
    fn cavity(&self, teeth: &Mask, tongue: &Mask) -> Result<Paint> {
        let bare = self.inside.and_not(teeth).and_not(tongue);
        if !bare.any() {
            return Err(RigError::Expression(
                "mouth artwork needs a visible cavity behind teeth and tongue".to_owned(),
            ));
        }
        let within = distances::distance(&self.inside);
        let mut clean = bare.zip(&within, |&bare, &depth| bare && depth > 3.0);
        if !clean.any() {
            clean = bare;
        }
        let limit = quantile_f32(&self.light.select(&clean), 0.75);
        clean.zip_apply(&self.light, |clean, &light| *clean &= light <= limit);
        let sigma = clean.w() as f64 * 0.025;
        Ok(fill(&self.rgb, &clean, sigma, |_, _| 1.0))
    }

    /// The line of the lips against `inner`, above or `under` it.
    fn line_against(&self, inner: &Mask, under: bool) -> Option<Ink> {
        let spans = column_span(inner);
        let near = inner.like(|(y, x)| {
            let beyond = |(top, bottom)| if under { y > bottom } else { y < top };
            self.deep[(y, x)].abs() < self.art.line_width + feather(self.art)
                && spans[x].is_some_and(beyond)
        });
        near.any().then(|| {
            let paper = median_f32(&self.light.select(inner));
            let dark = quantile_f32(&self.light.select(&near), 0.1);
            let inked = near.zip(&self.light, |&near, &light| near && light <= dark);
            Ink {
                colour: median_rgb(&self.rgb.select(&inked)),
                paper,
                dark: dark.min(paper - 0.05),
            }
        })
    }

    /// The rim, without its part under the tongue or that part alone. It is
    /// sampled from the same painting as the teeth and the tongue, which move
    /// apart from it. The line against them is hardly thicker than its
    /// antialiasing, so it is lifted off as ink.
    fn rims(&self, teeth: &Mask, tongue: &Mask) -> [Paint; 2] {
        let over_teeth = self.line_against(teeth, false);
        let under_tongue = self.line_against(tongue, true);
        let (feather, line_width) = (feather(self.art), self.art.line_width);
        let texel = 1.5 / self.line.run.x;
        [false, true].map(|lower| {
            self.inside.like(|(y, x)| {
                let column = &self.columns[x];
                let side = (2.0 * column.u - 1.0).abs();
                let below = y as f64 > (column.upper + column.lower) / 2.0;
                let kept = if lower {
                    below && side < RIM_UNDER_TONGUE + texel
                } else {
                    !(below && side < RIM_UNDER_TONGUE - texel)
                };
                let [r, g, b, alpha] = self.source[(y, x)];
                if !kept {
                    return [r, g, b, 0.0];
                }
                let depth = self.deep[(y, x)];
                let within = |line: f64| 1.0 - smoothstep(0.5 + (depth - line) / (2.0 * feather));
                let skirt = 1.0 - smoothstep((-depth - feather) / ((SKIRT - 1.0) * feather));
                let shown = |line: f64| (f64::from(alpha) * within(line) * skirt) as f32;
                let Some(ink) = (if below { under_tongue } else { over_teeth }) else {
                    return [r, g, b, shown(line_width)];
                };
                let cover = (ink.paper - self.light[(y, x)]) / (ink.paper - ink.dark);
                let cover = cover.clamp(0.0, 1.0) * (alpha * within(line_width) as f32);
                let skin = shown(-0.5 * feather) * (1.0 - cover);
                let whole = cover + skin;
                let mix = |ink: f32, own: f32| (ink * cover + own * skin) / whole.max(1e-6);
                let [ink_r, ink_g, ink_b] = ink.colour;
                [mix(ink_r, r), mix(ink_g, g), mix(ink_b, b), whole]
            })
        })
    }
}

fn open_mouth(guides: &MouthGuide) -> Result<OpenMouth> {
    let sheet = Sheet::read(guides);
    let teeth = sheet.teeth();
    let tongue = sheet.tongue(&teeth);
    let cavity = sheet.cavity(&teeth, &tongue)?;
    let [rim, rim_lower] = sheet.rims(&teeth, &tongue);
    let paint = |mask: &Mask, paint: &dyn Fn() -> Paint| {
        if mask.any() {
            paint()
        } else {
            mask.map(|_| [0.0; 4])
        }
    };
    let (rgb, art) = (&sheet.rgb, sheet.art);
    Ok(OpenMouth {
        cavity,
        rim,
        rim_lower,
        teeth: paint(&teeth, &|| teeth_paint(rgb, &teeth)),
        tongue: paint(&tongue, &|| {
            tongue_paint(rgb, &tongue, feather(art), art.reference_width * 0.04)
        }),
    })
}

/// How the sheet's open mouth lies on the drawing's.
struct Fit<'a> {
    hole: &'a Hole,
    guides: &'a MouthGuide,
    /// The guides as wide as the hole lets them.
    within: MouthGuide,
    line: Line,
    /// How much narrower that makes the wide open one, and its size then.
    factor: f64,
    size: DVec2,
}

impl<'a> Fit<'a> {
    fn new(guides: &'a MouthGuide, hole: &'a Hole) -> Self {
        let within = mouth_art::guides_within_reach(guides, hole);
        let width = guides[MouthName::Open].width;
        let factor = within[MouthName::Open].width / width;
        Self {
            hole,
            guides,
            within,
            line: Line::new(guides.art.open_corners, guides.art.reference_width),
            factor,
            size: hole.span() * factor * dvec2(width, 1.0),
        }
    }

    fn shape(&self) -> &MouthShape {
        &self.guides[MouthName::Open]
    }

    fn seam(&self, u: f64) -> f64 {
        let [left, right] = self.hole.seam;
        left.y + u * (right.y - left.y)
    }

    /// Where on the sheet a point of the wide open mouth is drawn.
    fn drawn(&self, p: &DVec2) -> DVec2 {
        let u = 0.5 + (p.x - self.hole.centre()) / self.size.x;
        self.line.at(u, (p.y - self.seam(u)) / self.size.y)
    }

    /// The point of the wide open mouth that is drawn there on the sheet.
    fn opened(&self, sheet: DVec2) -> DVec2 {
        let Line { start, run, width } = self.line;
        let u = (sheet.x - start.x) / run.x;
        let depth = (sheet.y - start.y - u * run.y) / width;
        dvec2(
            self.hole.centre() + (u - 0.5) * self.size.x,
            self.seam(u) + depth * self.size.y,
        )
    }

    /// The box on the drawing of what `paints` show.
    fn reach(&self, paints: [&Paint; 2]) -> Option<Rect> {
        let [first, second] = paints;
        let shown = first.zip(second, |a, b| a[3] > 0.0 || b[3] > 0.0);
        let found = shown.bounds()?;
        let [x0, y0] = [found.x0, found.y0].map(|start| start as f64 - 1.0);
        let [x1, y1] = [found.x1, found.y1].map(|end| end as f64);
        let sheet = Rect::new(x0, y0, x1, y1);
        Some(Rect::of(&sheet.corners().map(|p| self.opened(p))))
    }

    /// The cavity, stretched to fill the hole as wide as its lips open.
    fn cavity(&self, paint: &Paint, points: &Grid<DVec2>, texel: f64) -> Paint {
        let (hole, span, shape) = (self.hole, self.hole.span(), self.shape());
        let along = |p: &DVec2| (p.x - hole.x0) / span;
        let (upper, lower) = (Curve::new(&shape.upper), Curve::new(&shape.lower));
        let shell = points.par_map(|p| {
            let (top, bottom, _) = hole.edges(p.x);
            let t = along(p);
            let v = ((p.y - top) / (bottom - top).max(1e-6)).clamp(0.0, 1.0);
            let depth = upper.at(t) * (1.0 - v) + lower.at(t) * v;
            let beyond = (p.y - top).min(0.0) + (p.y - bottom).max(0.0);
            self.line.at(t, depth + beyond / span)
        });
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
        let mut cavity = sample(paint, &shell);
        cavity.zip_apply(&cover, |pixel, &cover| pixel[3] = cover);
        cavity
    }

    /// The teeth, where `inner` says that the open mouth is drawn.
    fn teeth(&self, paint: &Paint, inner: &Grid<DVec2>) -> Paint {
        let (art, line, shape) = (&self.guides.art, self.line, self.shape());
        let [left, right] = [line.start.x, line.start.x + line.run.x];
        // The sheet can end just above the upper teeth. Continue their paint
        // upwards so a broad grin never uncovers the top of that crop.
        let depth = |s: &MouthShape| (s.lower[16] - s.upper[16]) * s.teeth_fraction;
        let edge = line.at(0.5, shape.upper[16] + depth(shape)).y;
        let deepest = self.guides.shapes.iter().map(depth).fold(0.0, f64::max);
        let extend = (line.width * deepest + feather(art) - edge).max(0.0);
        // The row keeps its shape in every mouth, so it is as wide as a
        // half-open smile shows it. Narrower mouths cover its ends.
        let row = column_span(&paint.map(|p| p[3] > 0.5));
        let row = row.iter().filter(|span| span.is_some()).count() as f64 / line.run.x;
        let shown = TEETH_SHOWN * self.within.mouth_bounds(0.5, 0.0, 1.0).0;
        let widen = shown / (row.max(0.1) * self.within[MouthName::Open].width);
        let widen = widen.clamp(1.0, 2.0);
        let middle = f64::midpoint(left, right);
        let inner = inner.map(|p| dvec2(middle + (p.x - middle) / widen, p.y));
        let held = inner.map(|p| {
            let y = p.y.max(0.0) + (p.y + extend).min(0.0);
            dvec2(p.x.clamp(left, right), y)
        });
        let mut teeth = sample(paint, &held);
        if let Some(smile) = &art.smile_image {
            let height = depth(&self.within[MouthName::Wide]) * line.width * shape.width
                / self.within[MouthName::Half].width;
            smile_teeth(smile, line, &inner, edge, height, &mut teeth);
        }
        fade(&mut teeth, |y, x| {
            let x = inner[(y, x)].x;
            let beyond = (left - x).max(x - right) / (TEETH_FADE * line.run.x) + 0.5;
            1.0 - smoothstep(beyond)
        });
        teeth
    }
}

/// `lips` above and below the line they part along.
fn parted(
    lips: &Paint,
    hole: &Hole,
    art: &MouthArtwork,
    points: &Grid<DVec2>,
    texel: f64,
) -> [Paint; 2] {
    let (span, across) = (hole.span(), linspace(0.0, 1.0, LAST + 1));
    // The line goes with the upper lip, which fades as the rim comes in.
    let ink = |p: &DVec2| match &hole.seam_ink {
        Some(below) => interp((p.x - hole.x0) / span, &across, below),
        None => 0.5 * art.line_width / art.reference_width * span,
    };
    [1.0, -1.0].map(|sign| {
        let mut lips = lips.clone();
        fade(&mut lips, |y, x| {
            let p = points[(y, x)];
            let parts = hole.seam_y(p.x) + ink(&p) + texel;
            (1.0 + sign * (parts - p.y) / texel).clamp(0.0, 1.0)
        });
        lips
    })
}

/// The stack with `pieces` in place of its mouth. What was clipped to the
/// mouth is clipped to its lips.
fn with_mouth(stack: Stack, pieces: Vec<Layer>) -> Stack {
    let replaced = |tag: &str| tag == "mouth" || tag.starts_with("mouth-");
    let removed: Vec<String> = stack
        .layers
        .iter()
        .filter(|layer| replaced(&layer.tag) && !DRAWN.contains(&layer.name.as_str()))
        .map(|layer| layer.name.clone())
        .collect();
    let mut out = Vec::with_capacity(stack.layers.len() + pieces.len());
    let mut pieces = Some(pieces);
    for mut layer in stack.layers {
        if replaced(&layer.tag) {
            out.extend(pieces.take().into_iter().flatten());
            continue;
        }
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
    Stack::new(stack.world, out)
}

pub fn mouth(
    stack: Stack,
    roll: &Roll,
    hole: &Hole,
    guides: &MouthGuide,
    rest_lip: Option<&Layer>,
) -> Result<Stack> {
    let template = stack
        .get("mouth-cavity")
        .or_else(|| stack.get("mouth"))
        .ok_or_else(|| RigError::Expression("mouth artwork needs a mouth layer".to_owned()))?;
    let open = open_mouth(guides)?;
    let fit = Fit::new(guides, hole);
    let span = hole.span();
    let margin = span * 0.4;
    let [top, bottom] = [hole.top(), hole.bottom()];
    let least = top.iter().copied().fold(f64::INFINITY, f64::min);
    let most = bottom.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let canvas = roll.box_to_canvas(&Rect::new(
        hole.x0 - margin,
        least - margin,
        hole.x1 + margin,
        most + margin,
    ));
    let place = |canvas: &Rect| [canvas.x0, canvas.y0, canvas.w(), canvas.h()];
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
    let inner = points.map(|p| fit.drawn(p));

    let rimmed = fit.reach([&open.rim, &open.rim_lower]);
    let rimmed = rimmed.map_or(canvas, |rimmed| roll.box_to_canvas(&rimmed));
    let around = texels(&rimmed).map(|p| fit.drawn(p));
    let rim = |paint: &Paint, name: &str| Layer {
        tag: "mouth-rim".to_owned(),
        ..layer(template, &sample(paint, &around), place(&rimmed), name, &[])
    };
    let lips = rest_lip.map_or_else(
        || drawn_lips(hole, guides, &points),
        |lip| rest_lips(hole, guides, &points, roll, lip),
    );
    let [upper, lower] = parted(&lips, hole, &guides.art, &points, texel);
    let piece = |paint: &Paint, name: &str, masks: &[&str]| {
        layer(template, paint, place(&canvas), name, masks)
    };
    let inside = ["mouth-cavity"];
    let pieces = vec![
        piece(
            &fit.cavity(&open.cavity, &points, texel),
            "mouth-cavity",
            &[],
        ),
        piece(&sample(&open.tongue, &inner), "mouth-tongue", &inside),
        piece(&fit.teeth(&open.teeth, &inner), "mouth-teeth", &inside),
        rim(&open.rim, "mouth-rim"),
        rim(&open.rim_lower, RIM_LOWER),
        piece(&upper, "mouth-upper", &[]),
        piece(&lower, "mouth-lower", &[]),
    ];
    let level = hole.chord_y(hole.centre());
    let shape = fit.shape();
    let tongue = [shape.upper[16], shape.lower[16]].map(|edge| level + span * fit.factor * edge);
    let stack = with_mouth(stack, pieces);
    mouth_art::tongue_front(stack, roll, hole, Some(tongue.into()))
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
    let ink = lip.solid_points(SOLID).into_iter();
    let (left, right) = range(ink.map(|p| roll.to_aligned(p).x));
    let ink = right - left;
    if ink > 0.0 && ink < hole.span() {
        for p in &mut neutral {
            p.x = f64::midpoint(left, right) + (p.x - hole.centre()) * ink / hole.span();
        }
    }
    let at = points.like(|(y, x)| lip.to_texel(roll.to_canvas(neutral[y * points.w() + x])) - 0.5);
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
        opacity: 1.0,
        ..layer.showing(place, image)
    }
}

fn rejoined_lashes(upper: &Layer, lower: &Layer) -> Rgba8 {
    let at = upper
        .image
        .like(|(y, x)| lower.to_texel(upper.centre(y, x)) - 0.5);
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
        let whole = rejoined_lashes(top, bottom);
        let mut parts = vec![
            Part::new(&top.tag, top.place, whole.clone()),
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
                let image = if index == lower {
                    run_under(&part.image, &whole)
                } else {
                    part.image.clone()
                };
                stack.layers[index] = repainted(old, place, image);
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
        let own_lower = [3747.1, 1605.9, 1605.9, 13650.0];
        let own_upper = [37851.6, 16222.1, 16222.1, 137_888.0];
        let lower = [21369.2, 9497.4, 9497.4, 60546.0];
        let upper = [82900.6, 36844.7, 36844.7, 234_885.0];
        for (rest, lower, upper) in [(None, own_lower, own_upper), (Some(&lip), lower, upper)] {
            let stack = Stack::new(dvec2(40.0, 80.0), vec![lip.clone()]);
            let drawn = mouth(stack, &roll, &hole, &guides, rest).unwrap();
            let wanted: [(&str, [f64; 4]); 8] = [
                ("mouth-cavity", [227_484.1, 97493.2, 97493.2, 828_692.0]),
                ("mouth-tongue", [127_910.7, 65748.5, 65748.5, 152_417.0]),
                ("mouth-teeth", [172_279.5, 172_081.8, 172_081.8, 173_187.0]),
                ("mouth-rim", [16077.9, 7263.1, 7226.5, 56508.0]),
                ("mouth-rim-lower", [6624.8, 3295.5, 3248.4, 21624.0]),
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
            // The line above them stays.
            let rim = &drawn.get("mouth-rim").unwrap().image;
            let line = (0..rim.h() / 2).map(|y| rim[(y, rim.w() / 2)]);
            assert!(line.clone().any(|[r, .., a]| r < 120 && a > 128));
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
    fn the_halves_of_a_lash_leave_no_gap_when_they_part() {
        let (mut stack, anchors, picture, pages) = setting(0.12);
        let ring = |half: std::ops::Range<usize>| {
            Rgba8::from_fn(240, 260, |y, x| {
                let (across, down) = ((x as f64 - 129.5) / 130.0, (y as f64 - 119.5) / 120.0);
                let ink = (0.8..1.0).contains(&across.hypot(down)) && half.contains(&y);
                [60, 40, 40, if ink { 255 } else { 0 }]
            })
        };
        for (tag, half) in [("eyelash-l", 0..120), ("eyelash-bottom-l", 120..240)] {
            let at = stack.position(tag).unwrap();
            stack.layers[at] = Layer::new(tag, [163.0, 84.0, 26.0, 24.0], ring(half));
        }
        let shut = crate::ops::pil::encode_rgb_png(&pages.shut).unwrap();
        let guides = enhance(&stack, &anchors, &picture, None, Some(&shut)).unwrap();
        let drawn = eyes(stack, &anchors, &guides.closed_eyes.unwrap()).unwrap();
        let image = |tag: &str| drawn.get(tag).unwrap().image.map(|pixel| pixel[3]);
        let (upper, lower) = (image("eyelash-l"), image("eyelash-bottom-l"));
        let whole = ring(0..240).map(|pixel| pixel[3]);
        assert_eq!(upper.zip(&lower, |a, b| *a.max(b)), whole);
        // The upper half moves up by two texels.
        for (y, x) in (0..238).flat_map(|y| (0..260).map(move |x| (y, x))) {
            let solid = whole[(y, x)].min(whole[(y + 2, x)]);
            assert!(lower[(y, x)].max(upper[(y + 2, x)]) >= solid, "{y} {x}");
        }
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

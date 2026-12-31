use std::f64::consts::{PI, TAU};

use glam::{DVec2, DVec3, DVec4, dvec2};

use super::expr::{Curve, Hole, Lip};
use super::expression_guides::{
    Contour, MouthArtwork, MouthGuide, MouthName, MouthShape, TeethArt,
};
use super::frame::Roll;
use super::layers::{Layer, Rect, SOLID, Stack, floats};
use super::lip_line::{LipLine, Look};
use super::mouth::closed_lip;
use super::mouth_art::{self, DENSITY};
use crate::error::{Result, RigError};
use crate::grid::{Gray, Grid, Mask, Rgb, Rgba8};
use crate::layers::Place;
use crate::opening::Row;
use crate::ops::color::{linear, srgb};
use crate::ops::filter::{Edge, gaussian_1d};
use crate::ops::label::largest;
use crate::ops::math::{
    interp, linspace, median, median_f32, median_rgb, quantile_f32, range, smoothstep,
};
use crate::ops::mesh::KdTree;
use crate::ops::resample::{bilinear, gaussian};
use crate::ops::{morph, sample};
use crate::paint::{column_span, nc_fill};

const MOUTH_SMOOTHING: f64 = 0.004;
pub const RIM_UNDER_TONGUE: f64 = 0.8;
pub const RIM_LOWER: &str = "mouth-rim-lower";
/// The upper row of teeth and the lower one.
pub const TEETH: [&str; 2] = ["mouth-teeth", "mouth-teeth-lower"];
/// What closed lips show below the lower one, which an open mouth has not.
pub const LIP_SHADOW: &str = "mouth-lower-shadow";
const LIPS: [&str; 3] = ["mouth-upper", "mouth-lower", LIP_SHADOW];
const DRAWN: [&str; 9] = [
    "mouth-cavity",
    "mouth-tongue",
    TEETH[1],
    TEETH[0],
    "mouth-rim",
    RIM_LOWER,
    LIPS[0],
    LIPS[1],
    LIPS[2],
];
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
    unmultiplied(gaussian(&premultiplied(&unit(image)), sigma))
}

fn bytes(rgba: &Paint) -> Rgba8 {
    rgba.map(|p| p.map(|v| (v * 255.0).round_ties_even().clamp(0.0, 255.0) as u8))
}

fn layer(template: &Layer, rgba: &Paint, place: Place, name: &str, masks: &[&str]) -> Layer {
    Layer {
        blend: template.blend,
        masks: masks.iter().map(|&mask| mask.to_owned()).collect(),
        ..Layer::new(name, place, bytes(rgba))
    }
}

fn sample(rgba: &Paint, at: &Grid<DVec2>) -> Paint {
    let paint = premultiplied(rgba);
    unmultiplied(at.par_map(|at| bilinear(&paint, at.x, at.y)))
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
    tongue: Paint,
}

/// A picture of an open mouth: its shape, where its corners are and the rows of
/// teeth it shows.
type Drawn<'a> = (MouthName, &'a Rgba8, [DVec2; 2], &'a [Option<Row>; 2]);

/// The rows of teeth, each from the first of `pictures` that shows it.
pub fn teeth_art<'a>(
    guides: &MouthGuide,
    pictures: impl Iterator<Item = Drawn<'a>> + Clone,
) -> [Option<TeethArt>; 2] {
    [0, 1].map(|row| {
        let (shape, image, corners, rows) =
            pictures.clone().find(|(.., rows)| rows[row].is_some())?;
        let image = smooth_mouth(image, guides.art.reference_width);
        teeth_row(shape, &colours(&image), corners, rows, row == 1)
    })
}

/// A row in its own colours. The other one, where the two meet, is no edge of
/// its paint: the line between them stays as it is drawn, on the upper row,
/// which covers the edge of the lower one.
fn teeth_row(
    shape: MouthName,
    rgb: &Rgb,
    corners: [DVec2; 2],
    rows: &[Option<Row>; 2],
    lower: bool,
) -> Option<TeethArt> {
    /// How far the lower row goes on behind the upper one, and how far from its
    /// ends a row is round, by the width of the picture.
    const BEHIND: f64 = 0.015;
    const ROUND: f64 = 0.05;
    /// How far in from its edge a row has only its own colours.
    const SOFT: f64 = 0.007;
    let teeth = &rows[usize::from(lower)].as_ref()?.paint;
    let shown = || rows.iter().flatten();
    let both = shown().fold(teeth.clone(), |both, row| both.or(&row.paint));
    let width = rgb.w() as f64;
    let soft = (SOFT * width).round().max(1.0) as usize;
    let clean = morph::erode(&both, &morph::cross(), soft).and(teeth);
    let clean = if clean.any() { &clean } else { teeth };
    let meet = shown().map(|row| row.share).sum::<f64>() > 0.99;
    let down = if lower { -1.0 } else { 1.0 };
    let past = if lower && meet { BEHIND * width } else { 0.0 };
    let bow = &rows[usize::from(lower)].as_ref()?.edge;
    let (columns, own): (Vec<f64>, Vec<f64>) = column_span(teeth)
        .into_iter()
        .enumerate()
        .filter_map(|(x, span)| {
            let (first, last) = span?;
            let edge = if lower { first } else { last };
            Some((x as f64, edge as f64 + down * 0.5))
        })
        .unzip();
    let own = gaussian_1d(&own, (0.015 * width).max(0.5), Edge::Nearest);
    // Where the lip hides its ends, how they round off is not drawn.
    let centre = columns[columns.len() / 2];
    let tall = (0..rgb.h())
        .filter(|&y| teeth[(y, centre as usize)])
        .count() as f64;
    let ends = |x: f64| {
        let within = (x - columns[0]).min(columns[columns.len() - 1] - x) + 0.5;
        let off = (1.0 - within / (ROUND * width)).max(0.0);
        0.6 * tall * (1.0 - (1.0 - off * off).max(0.0).sqrt())
    };
    let edge = columns.iter().zip(&own).map(|(&x, &own)| {
        // Less than a texel off the bow is how a picture draws one.
        let bow = bow.at(x);
        let short = (down * (bow - own) - 1.0).max(ends(x));
        bow + down * (past - short)
    });
    let mut image = fill(rgb, clean, 0.015 * width, |_, _| 1.0);
    for (y, x) in clean.points() {
        let [r, g, b] = rgb[(y, x)];
        image[(y, x)] = [r, g, b, 1.0];
    }
    Some(TeethArt {
        shape,
        corners,
        edge: edge.collect(),
        image: bytes(&image),
        columns,
    })
}

// The tongue in its own colours, over everything under its upper outline:
// the lower lip may leave it. Past its ends the outline runs on down, as
// steeply as it ends, and past its drawn edge its colours run on blurred.
fn tongue_paint(rgb: &Rgb, tongue: &Mask, feather: f64, sigma: f64) -> Paint {
    let depth = sample::distance(tongue);
    let deepest = depth.data().iter().copied().fold(0.0, f64::max);
    let edge = (2.0 * feather).min(deepest / 2.0);
    let own = depth.map(|&depth| depth > edge);
    let tops: Vec<f64> = column_span(tongue)
        .into_iter()
        .filter_map(|span| Some(span?.0 as f64))
        .collect();
    let tops = gaussian_1d(&tops, 0.015 * tops.len() as f64, Edge::Nearest);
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
    let soft = gaussian(&under.to_gray(), 2.0 * feather);
    let sharp = 2.0 * feather * TAU.sqrt();
    let (near, far) = (nc_fill(rgb, &own, feather), nc_fill(rgb, &own, sigma));
    let beyond = sample::distance(&own.not());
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
    teeth: Mask,
    /// The teeth and what is between them and their lips.
    behind: Mask,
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
        let mut teeth = inside.map(|_| false);
        let mut behind = teeth.clone();
        for (i, row) in art.open_teeth.iter().enumerate() {
            let Some(row) = row else { continue };
            let spans = column_span(row);
            let edge = feather(art).ceil() as usize;
            let hides = |y: usize, (first, last): (usize, usize)| match i {
                0 => y <= last + edge,
                _ => y + edge >= first,
            };
            teeth = teeth.or(row);
            behind =
                behind.like(|(y, x)| behind[(y, x)] || spans[x].is_some_and(|span| hides(y, span)));
        }
        let rgb = colours(&source);
        Self {
            art,
            line,
            columns,
            light: rgb.map(|[r, g, b]| (r + g + b) / 3.0),
            source,
            rgb,
            teeth: teeth.and(&inside),
            behind,
            inside,
            deep,
        }
    }

    /// A light cavity is as pink as the tongue. What tells them apart is that
    /// the tongue is lighter than the upper half of the mouth, where the
    /// cavity is.
    fn tongue(&self) -> Mask {
        let least = self.art.line_width + feather(self.art);
        let within = sample::distance(&self.inside);
        let deep = self
            .teeth
            .zip(&within, |&tooth, &within| !tooth && within > least);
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
    fn cavity(&self, tongue: &Mask) -> Result<Paint> {
        let bare = self.inside.and_not(&self.teeth).and_not(tongue);
        if !bare.any() {
            return Err(RigError::Expression(
                "mouth artwork needs a visible cavity behind teeth and tongue".to_owned(),
            ));
        }
        let within = sample::distance(&self.inside);
        let mut clean = bare
            .and_not(&self.behind)
            .zip(&within, |&bare, &depth| bare && depth > 3.0);
        if !clean.any() {
            clean = bare;
        }
        let limit = quantile_f32(&self.light.select(&clean), 0.75);
        clean.zip_apply(&self.light, |clean, &light| *clean &= light <= limit);
        let sigma = clean.w() as f64 * 0.025;
        Ok(fill(&self.rgb, &clean, sigma, |_, _| 1.0))
    }

    /// The linear light of the lips' line where it is darkest, all round the
    /// mouth.
    fn ink(&self) -> [f32; 3] {
        let line = self
            .deep
            .map(|deep| (0.0..=self.art.line_width).contains(deep));
        let dark = quantile_f32(&self.light.select(&line), 0.1);
        let inked = line.zip(&self.light, |&line, &light| line && light <= dark);
        median_rgb(&self.rgb.select(&inked)).map(linear)
    }

    /// What the lips' line covers where it runs along `inner`.
    fn paper(&self, inner: &Mask) -> Option<Paper> {
        let found = inner.bounds()?;
        Some(Paper {
            glow: median_rgb(&self.rgb.select(inner)).map(linear),
            columns: (found.x0 as f64, found.x1 as f64 - 1.0),
        })
    }

    /// How thick the lips' line is where it lies on `papers`. On the dark of the
    /// mouth no one can tell.
    fn thickness(&self, papers: &[Option<Paper>; 2], dark: [f32; 3]) -> f64 {
        let (feather, most) = (feather(self.art), self.art.line_width);
        let mut ink = vec![[0.0; 2]; self.columns.len()];
        for (y, x, &[r, g, b, _]) in self.source.cells() {
            let below = usize::from(self.below(y, x));
            let across = (0.0..=most + feather).contains(&self.deep[(y, x)]);
            if let Some(paper) = &papers[below]
                && across
                && paper.away(x) <= 0.0
            {
                ink[x][below] += f64::from(lifted(paper.glow, [r, g, b], dark, 1.0)[3]);
            }
        }
        let ink: Vec<f64> = ink.into_iter().flatten().filter(|&ink| ink > 0.0).collect();
        if ink.is_empty() {
            most
        } else {
            median(&ink).min(most)
        }
    }

    fn below(&self, y: usize, x: usize) -> bool {
        let Column { upper, lower, .. } = self.columns[x];
        y as f64 > (upper + lower) / 2.0
    }

    /// The rim, without its part under the tongue or that part alone. It is
    /// sampled from the same painting as the teeth and the tongue, which move
    /// apart from it. The line against them is hardly thicker than its
    /// antialiasing and paler than against the cavity, so it is lifted off as
    /// dark ink that covers a part of them.
    /// Round the mouth it is only what the picture shades the skin with. The two
    /// parts meet as one line.
    fn rims(&self, tongue: &Mask, skin: [f32; 3]) -> [Paint; 2] {
        let papers = [self.paper(&self.teeth), self.paper(tongue)];
        let (dark, skin) = (self.ink(), skin.map(linear));
        let (feather, line_width) = (feather(self.art), self.art.line_width);
        let thickness = self.thickness(&papers, dark);
        let texel = 1.5 / self.line.run.x;
        [false, true].map(|lower| {
            self.inside.like(|(y, x)| {
                let side = (2.0 * self.columns[x].u - 1.0).abs();
                let below = self.below(y, x);
                let under = 0.5 + (RIM_UNDER_TONGUE - side) / (2.0 * texel);
                let under = if below { under.clamp(0.0, 1.0) } else { 0.0 } as f32;
                let [r, g, b, alpha] = self.source[(y, x)];
                let depth = self.deep[(y, x)];
                let within = |line: f64| 1.0 - smoothstep(0.5 + (depth - line) / (2.0 * feather));
                let skirt = 1.0 - smoothstep((-depth - feather) / ((SKIRT - 1.0) * feather));
                // The tip of a pointed corner would stick out of a round mouth.
                let tip = smoothstep((side - 0.94) / 0.06) * smoothstep(-depth / feather);
                let skirt = skirt * (1.0 - tip);
                let (mut line, mut inner) = ([r, g, b, 1.0], thickness);
                if let Some(paper) = &papers[usize::from(below)] {
                    let away = paper.away(x);
                    let near = 1.0 - smoothstep(away / (2.0 * feather));
                    line = lifted(paper.glow, [r, g, b], dark, near as f32);
                    // Beside the paper it would be a hook in the dark of the mouth.
                    let shaded = smoothstep(-away / (0.12 * self.art.reference_width));
                    inner += shaded * (line_width - thickness);
                }
                let inside = within(inner) * (1.0 - within(0.5 * feather));
                let outside = within(0.5 * feather) * skirt;
                let shade = lifted(skin, [r, g, b], dark, 1.0);
                let cover = line[3] * alpha * inside as f32;
                let shaded = shade[3] * alpha * outside as f32;
                let whole = cover + shaded;
                let mix = |c: usize| (line[c] * cover + shade[c] * shaded) / whole.max(1e-6);
                let part = if lower {
                    whole * under
                } else {
                    whole * (1.0 - under) / (1.0 - whole * under).max(1e-3)
                };
                [mix(0), mix(1), mix(2), part]
            })
        })
    }
}

/// What a line is drawn on.
struct Paper {
    glow: [f32; 3],
    /// The first column where it is and the last.
    columns: (f64, f64),
}

impl Paper {
    /// How far beyond its ends a column is, negative between them.
    fn away(&self, x: usize) -> f64 {
        let (first, last) = self.columns;
        (first - x as f64).max(x as f64 - last)
    }
}

/// Ink no darker than `dark` that looks like `own` once a player lays it on
/// paper of this `glow`, which it does in linear light. That holds for the share
/// of the line that is `on` the paper; the rest keeps its own colour.
fn lifted(paper: [f32; 3], own: [f32; 3], dark: [f32; 3], on: f32) -> [f32; 4] {
    let glow = own.map(linear);
    let covers = [0, 1, 2].map(|c| {
        let whole = (paper[c] - dark[c]).max(0.05);
        (paper[c] - glow[c]) / whole
    });
    let cover = covers.into_iter().fold(0.0, f32::max).min(1.0);
    let ink = [0, 1, 2].map(|c| {
        let ink = paper[c] + (glow[c] - paper[c]) / cover.max(1e-3);
        // Where the ink is thin its colour is a guess, which the paper
        // hides but the cavity beside it would not.
        srgb(dark[c] + (ink.clamp(0.0, 1.0) - dark[c]) * cover)
    });
    let (on, off) = (cover * on, 1.0 - on);
    let whole = on + off;
    let [r, g, b] = [0, 1, 2].map(|c| (ink[c] * on + own[c] * off) / whole.max(1e-6));
    [r, g, b, whole]
}

fn open_mouth(guides: &MouthGuide, skin: [f32; 3]) -> Result<OpenMouth> {
    let sheet = Sheet::read(guides);
    let tongue = sheet.tongue();
    let cavity = sheet.cavity(&tongue)?;
    let [rim, rim_lower] = sheet.rims(&tongue, skin);
    let (rgb, art) = (&sheet.rgb, sheet.art);
    Ok(OpenMouth {
        cavity,
        rim,
        rim_lower,
        tongue: if tongue.any() {
            tongue_paint(rgb, &tongue, feather(art), art.reference_width * 0.04)
        } else {
            tongue.map(|_| [0.0; 4])
        },
    })
}

/// How a picture of an open mouth lies on the drawing's.
struct Fit<'a> {
    hole: &'a Hole,
    shape: &'a MouthShape,
    line: Line,
    /// How much wider and taller the hole makes it, and its size then.
    factor: DVec2,
    size: DVec2,
}

impl<'a> Fit<'a> {
    /// `within` has the guides as wide as the hole lets them.
    fn new(
        guides: &'a MouthGuide,
        within: &MouthGuide,
        hole: &'a Hole,
        shape: MouthName,
        corners: [DVec2; 2],
    ) -> Self {
        let factor = within[shape].against(&guides[shape]);
        let shape = &guides[shape];
        Self {
            hole,
            shape,
            line: Line::new(corners, (corners[1].x - corners[0].x) / shape.width),
            factor,
            size: hole.span() * factor * dvec2(shape.width, 1.0),
        }
    }

    fn seam(&self, u: f64) -> f64 {
        let [left, right] = self.hole.seam;
        left.y + u * (right.y - left.y)
    }

    /// Where on the picture a point of the mouth in its shape is drawn.
    fn drawn(&self, p: &DVec2) -> DVec2 {
        let u = 0.5 + (p.x - self.hole.centre()) / self.size.x;
        self.line.at(u, (p.y - self.seam(u)) / self.size.y)
    }

    /// The point of the mouth that is drawn there on the picture.
    fn opened(&self, picture: DVec2) -> DVec2 {
        let Line { start, run, width } = self.line;
        let u = (picture.x - start.x) / run.x;
        let depth = (picture.y - start.y - u * run.y) / width;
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
        let picture = Rect::new(x0, y0, x1, y1);
        Some(Rect::of(&picture.corners().map(|p| self.opened(p))))
    }

    /// The cavity, stretched to fill the hole as wide as its lips open.
    fn cavity(&self, paint: &Paint, points: &Grid<DVec2>, texel: f64) -> Paint {
        let (hole, span, shape) = (self.hole, self.hole.span(), self.shape);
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
                1.0 - smoothstep(contour.distance(*p, texel) / texel) as f32
            }
        });
        let mut cavity = sample(paint, &shell);
        cavity.zip_apply(&cover, |pixel, &cover| pixel[3] = cover);
        cavity
    }

    /// A row of teeth where its picture has it, over everything on its lip's
    /// side of its edge. `texel` is how large the texels of `points` are.
    fn teeth(&self, row: &TeethArt, lower: bool, points: &Grid<DVec2>, texel: f64) -> Paint {
        let at = points.map(|p| self.drawn(p));
        // The picture can end just beyond the row.
        let size = dvec2(row.image.w() as f64, row.image.h() as f64);
        let held = at.map(|p| p.clamp(DVec2::ZERO, size - 1.0));
        let mut paint = sample(&unit(&row.image), &held);
        let step = texel * dvec2(self.line.run.x / self.size.x, self.line.width / self.size.y);
        let [first, last] = [0, row.columns.len() - 1].map(|end| row.columns[end]);
        fade(&mut paint, |y, x| {
            let p = at[(y, x)];
            let edge = interp(p.x, &row.columns, &row.edge);
            let inside = if lower { p.y - edge } else { edge - p.y } / step.y;
            let ends = (p.x - first).min(last - p.x) / step.x;
            (inside + 0.5).clamp(0.0, 1.0) * (ends + 0.5).clamp(0.0, 1.0)
        });
        paint
    }
}

/// The lips above and below the line they part along, and what is drawn below the
/// lower one. That lip is clean of the line and of the pale edge that drawings have
/// round it, and ends where the closed picture's does. The upper one, which fades as
/// the mouth opens, holds what the closed lips show over that.
/// `read` paints the closed lips at some points, and `under` the face there.
/// `ink` tells how far below the seam a line reaches that is drawn again. There is
/// no pale edge round it, and the lower lip goes on under it.
fn parted(
    read: impl Fn(&Grid<DVec2>) -> Paint,
    under: impl Fn(&Grid<DVec2>) -> Face,
    hole: &Hole,
    ink: Option<Contour>,
    art: &MouthArtwork,
    points: &Grid<DVec2>,
    texel: f64,
) -> [Paint; 3] {
    /// Over how much of the mouth's width the lower lip ends.
    const SOFT: f64 = 0.03;
    let span = hole.span();
    let line = |x: f64| hole.seam_y(x) + hole.ink(x);
    let lip = art.lip.as_ref().map(|below| Curve::new(below));
    let ends = |x: f64| {
        let lip = lip.as_ref();
        lip.map_or(f64::INFINITY, |lip| lip.at((x - hole.x0) / span))
    };
    let edge = pale_edge(&read, &under, hole, line);
    let clean = |x: f64| {
        let past = line(x) + edge(x) * span;
        let Some(ink) = &ink else {
            return past;
        };
        // What is pale further down is a gloss.
        let gloss = ((edge(x) / PALE_EDGE - 1.0) / 0.1).clamp(0.0, 1.0);
        let line = hole.seam_y(x) + hole.along(ink, x);
        line + gloss * (past - line)
    };
    let start = |x: f64| {
        if ink.is_some() {
            hole.seam_y(x)
        } else {
            line(x)
        }
    };
    let below = points.map(|p| dvec2(p.x, p.y.max(clean(p.x))));
    let face = under(points);
    let mut lower = face.under(&read(&below), None);
    let paler = lower.zip(&face.paint, |&[r, g, b, _], &face| {
        light([r, g, b]) > light(face)
    });
    fade(&mut lower, |y, x| {
        let p = &points[(y, x)];
        let (depth, edge) = ((p.y - line(p.x)) / span, edge(p.x));
        if paler[(y, x)] && edge > 1.1 * PALE_EDGE && depth < edge {
            return 0.0;
        }
        // What is drawn beside the mouth does not move with the lip.
        let beside = (2.0 * (p.x - hole.centre()) / span).abs() - 1.0;
        let starts = ((p.y - start(p.x)) / texel).clamp(0.0, 1.0);
        let inside = 1.0 - smoothstep((depth - ends(p.x)) / SOFT + 0.5);
        starts * (1.0 - smoothstep(beside / 0.2)) * inside
    });
    let mut upper = face.under(&read(points), Some(&lower));
    let mut shadow = upper.clone();
    let below = points.map(|p| {
        let depth = (p.y - line(p.x)) / span;
        depth > edge(p.x).max(ends(p.x) - SOFT / 2.0)
    });
    fade(&mut upper, |y, x| f64::from(!below[(y, x)]));
    fade(&mut shadow, |y, x| f64::from(below[(y, x)]));
    [upper, lower, shadow]
}

fn light([r, g, b]: [f32; 3]) -> f32 {
    (r + g + b) / 3.0
}

/// Makes the paint of the lower lip as dense as it gets where the opening mouth
/// presses it together, and gives how much denser that is than it was drawn.
pub fn condense_lip(stack: &mut Stack) -> f64 {
    const DENSEST: f64 = 2.0;
    let Some(lip) = stack.layers.iter_mut().find(|layer| layer.name == LIPS[1]) else {
        return 1.0;
    };
    let most = lip.image.data().iter().map(|p| p[3]).max().unwrap_or(0);
    let gain = DENSEST.min(255.0 / f64::from(most.max(1)));
    let denser = |alpha: u8| (f64::from(alpha) * gain).round() as u8;
    lip.image = lip.image.map(|&[r, g, b, alpha]| [r, g, b, denser(alpha)]);
    gain
}

/// How far below their line the closed lips are drawn paler than the face at
/// least, by the width of the mouth.
const PALE_EDGE: f64 = 0.035;

/// How far below their `line` the closed lips are drawn paler than the face, by
/// the width of the mouth, at each place along them. Lips that are pale all the
/// way down have no such edge.
fn pale_edge(
    read: impl Fn(&Grid<DVec2>) -> Paint,
    under: impl Fn(&Grid<DVec2>) -> Face,
    hole: &Hole,
    line: impl Fn(f64) -> f64,
) -> impl Fn(f64) -> f64 {
    const MOST: f64 = 0.12;
    const STEPS: usize = 24;
    /// How much paler it is at least.
    const PALER: f32 = 0.012;
    let span = hole.span();
    let xs = linspace(hole.x0 - 0.1 * span, hole.x1 + 0.1 * span, 2 * LAST + 1);
    let depth = |step: usize| MOST * step as f64 / STEPS as f64;
    let points = Grid::from_fn(STEPS, xs.len(), |step, x| {
        dvec2(xs[x], line(xs[x]) + depth(step + 1) * span)
    });
    let (lips, face) = (read(&points), under(&points));
    let ends: Vec<f64> = (0..xs.len())
        .map(|x| {
            let paler = |step: &usize| {
                let ([r, g, b, alpha], face) = (lips[(*step, x)], face.paint[(*step, x)]);
                alpha * (light([r, g, b]) - light(face)) > PALER
            };
            let near = (PALE_EDGE / MOST * STEPS as f64) as usize;
            let mut end = 0;
            for step in (0..STEPS).filter(paler) {
                if step > end + near {
                    break;
                }
                end = step + 1;
            }
            if end == STEPS {
                PALE_EDGE
            } else {
                depth(end + 1).max(PALE_EDGE)
            }
        })
        .collect();
    let widest = |x: usize| {
        let near = &ends[x.saturating_sub(1)..(x + 2).min(ends.len())];
        near.iter().copied().fold(0.0, f64::max)
    };
    let ends: Vec<f64> = (0..ends.len()).map(widest).collect();
    let ends = gaussian_1d(&ends, 1.0, Edge::Nearest);
    move |x| interp(x, &xs, &ends)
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
    let mut lips = LIPS.map(str::to_owned).to_vec();
    lips.retain(|lip| pieces.iter().any(|piece| piece.name == *lip));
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
                    lips.clone()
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

/// The closed mouth of the drawing.
#[derive(Clone, Copy)]
pub struct RestLip<'a> {
    pub layer: &'a Layer,
    /// Whether the hole's seam follows the line on it.
    pub lined: bool,
}

pub fn mouth(
    stack: Stack,
    roll: &Roll,
    hole: &Hole,
    guides: &MouthGuide,
    rest_lip: Option<RestLip<'_>>,
) -> Result<Stack> {
    let template = stack
        .get("mouth-cavity")
        .or_else(|| stack.get("mouth"))
        .ok_or_else(|| RigError::Expression("mouth artwork needs a mouth layer".to_owned()))?;
    let within = mouth_art::guides_within_reach(guides, hole);
    let fitted = |shape, corners| Fit::new(guides, &within, hole, shape, corners);
    let fit = fitted(MouthName::Open, guides.art.open_corners);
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
    let open = open_mouth(guides, Face::read(&stack, roll, &points).skin)?;
    let (rows, cols) = points.shape();
    let texel = (canvas.w() / cols as f64).max(canvas.h() / rows as f64);
    // A picture ends at the lower lip, which can arch away from the tongue.
    let lowest = (open.tongue.h() - 1) as f64;
    let inner = points
        .map(|p| fit.drawn(p))
        .map(|p| p.min(dvec2(p.x, lowest)));

    let rimmed = fit.reach([&open.rim, &open.rim_lower]);
    let rimmed = rimmed.map_or(canvas, |rimmed| roll.box_to_canvas(&rimmed));
    let around = texels(&rimmed).map(|p| fit.drawn(p));
    let rim = |paint: &Paint, name: &str| Layer {
        tag: "mouth-rim".to_owned(),
        ..layer(template, &sample(paint, &around), place(&rimmed), name, &[])
    };
    let under = |points: &Grid<DVec2>| Face::read(&stack, roll, points);
    let own = rest_lip.map(|lip| (lip.layer, unit(&lip.layer.image)));
    let look = |points: &Grid<DVec2>| {
        let face = under(points);
        let lips = match &own {
            Some((lip, image)) => own_lips(lip, image, roll, points, &face),
            None => drawn_lips(hole, guides, points, &face),
        };
        face.look(&lips)
    };
    let closed = match rest_lip {
        Some(RestLip { lined: false, .. }) => ClosedLips { look, line: None },
        _ => ClosedLips::new(look, hole, guides),
    };
    let on_closed = |points: &Grid<DVec2>| match rest_lip {
        Some(lip) => rest_points(hole, guides, points, roll, lip.layer),
        None => points.clone(),
    };
    let lips = |points: &Grid<DVec2>| closed.at(&on_closed(points));
    let ink = closed.ink(hole, on_closed);
    let [upper, lower, shadow] = parted(lips, under, hole, ink, &guides.art, &points, texel);
    let piece = |paint: &Paint, name: &str, masks: &[&str]| {
        layer(template, paint, place(&canvas), name, masks)
    };
    // The inside of the mouth covers where the lower lip starts.
    let mut pieces = vec![piece(&lower, LIPS[1], &[])];
    if shadow.data().iter().any(|paint| paint[3] > 0.0) {
        pieces.push(Layer {
            tag: LIPS[1].to_owned(),
            ..piece(&shadow, LIP_SHADOW, &[])
        });
    }
    let inside = ["mouth-cavity"];
    pieces.extend([
        piece(
            &fit.cavity(&open.cavity, &points, texel),
            "mouth-cavity",
            &[],
        ),
        piece(&sample(&open.tongue, &inner), "mouth-tongue", &inside),
    ]);
    for (row, name) in guides.art.teeth.iter().zip(TEETH).rev() {
        let Some(row) = row else { continue };
        let fit = fitted(row.shape, row.corners);
        let paint = fit.teeth(row, name == TEETH[1], &points, texel);
        pieces.push(Layer {
            tag: TEETH[0].to_owned(),
            ..piece(&paint, name, &inside)
        });
    }
    pieces.extend([
        rim(&open.rim, "mouth-rim"),
        rim(&open.rim_lower, RIM_LOWER),
        piece(&upper, LIPS[0], &[]),
    ]);
    let level = hole.chord_y(hole.centre());
    let shape = fit.shape;
    let tongue = [shape.upper[16], shape.lower[16]].map(|edge| level + span * fit.factor.y * edge);
    let stack = with_mouth(stack, pieces);
    mouth_art::tongue_front(stack, roll, hole, Some(tongue.into()))
}

/// The face under the mouth.
struct Face {
    paint: Rgb,
    skin: [f32; 3],
}

impl Face {
    fn read(stack: &Stack, roll: &Roll, points: &Grid<DVec2>) -> Self {
        let Some(face) = stack.get("face") else {
            let skin = [1.0; 3];
            let paint = points.map(|_| skin);
            return Self { paint, skin };
        };
        let at = points.map(|&p| face.to_texel(roll.to_canvas(p)) - 0.5);
        let paint = sample(&unit(&face.image), &at);
        let solid = paint.map(|p| p[3] > 0.99);
        let paint = colours(&paint);
        let skin = if solid.any() {
            median_rgb(&paint.select(&solid))
        } else {
            [1.0; 3]
        };
        let paint = paint.zip(&solid, |&own, &solid| if solid { own } else { skin });
        Self { paint, skin }
    }

    /// What `lips` drawn on the face show.
    fn look(&self, lips: &Paint) -> Grid<Look> {
        premultiplied(lips).zip(&self.paint, |&lips, &face| {
            (
                DVec4::from_array(lips.map(f64::from)),
                DVec3::from_array(face.map(f64::from)),
            )
        })
    }

    /// `laid` as it has to be drawn on the face to show what a player shows of it.
    fn drawn(&self, laid: &Paint) -> Paint {
        laid.zip(&self.paint, |&[r, g, b, alpha], &face| {
            if alpha == 0.0 {
                return [r, g, b, alpha];
            }
            let own = |c: usize| {
                let light = linear([r, g, b][c]) * alpha + linear(face[c]) * (1.0 - alpha);
                (srgb(light) - face[c] * (1.0 - alpha)) / alpha
            };
            [own(0), own(1), own(2), alpha]
        })
    }

    /// `drawn` so that a player shows it as it was drawn on the face, though
    /// it lays it over `first`. A drawing mixes colours by their values and a
    /// player by their light, in which thin paint comes out paler.
    fn under(&self, drawn: &Paint, first: Option<&Paint>) -> Paint {
        drawn.like(|at| {
            let (lay, face) = (|[r, g, b, _]: [f32; 4]| [r, g, b], self.paint[at]);
            let (own, alpha) = (lay(drawn[at]), drawn[at][3]);
            let seen = [0, 1, 2].map(|c| linear(own[c] * alpha + face[c] * (1.0 - alpha)));
            let mut base = face.map(linear);
            let mut least = alpha;
            if let Some(first) = first {
                let (own, alpha) = (lay(first[at]), first[at][3]);
                base = [0, 1, 2].map(|c| linear(own[c]) * alpha + base[c] * (1.0 - alpha));
                least = 0.0;
            }
            // The least paint that takes away or adds so much light.
            let covers = [0, 1, 2].map(|c| {
                let (seen, base) = (seen[c], base[c]);
                let most = if seen < base { base } else { 1.0 - base };
                (seen - base).abs() / most.max(1e-3)
            });
            let cover = covers.into_iter().fold(least, f32::max).min(1.0);
            if cover < 0.5 / 255.0 {
                return [own[0], own[1], own[2], 0.0];
            }
            let [r, g, b] =
                [0, 1, 2].map(|c| srgb((base[c] + (seen[c] - base[c]) / cover).clamp(0.0, 1.0)));
            [r, g, b, cover]
        })
    }
}

fn drawn_lips(hole: &Hole, guides: &MouthGuide, points: &Grid<DVec2>, face: &Face) -> Paint {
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
    // A picture for the rig can have paler skin round its lips.
    if !art.closed_own {
        let paler = lips.zip(&face.paint, |&[r, g, b, _], &face| {
            light([r, g, b]) - light(face)
        });
        fade(&mut lips, |y, x| {
            1.0 - smoothstep(f64::from(paler[(y, x)]) / 0.02)
        });
    }
    lips
}

/// Where on the closed lips the points of the parted ones are.
fn rest_points(
    hole: &Hole,
    guides: &MouthGuide,
    points: &Grid<DVec2>,
    roll: &Roll,
    lip: &Layer,
) -> Grid<DVec2> {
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
    points.like(|(y, x)| neutral[y * points.w() + x])
}

/// The closed lips of the drawing, whose layer has that `image`, to be drawn on the
/// face so that they show what a player shows of them.
fn own_lips(lip: &Layer, image: &Paint, roll: &Roll, points: &Grid<DVec2>, face: &Face) -> Paint {
    let at = points.map(|&p| lip.to_texel(roll.to_canvas(p)) - 0.5);
    face.drawn(&sample(image, &at))
}

/// Closed lips as `look` shows them, but with their line as sharp as those of an
/// open mouth.
struct ClosedLips<F> {
    look: F,
    /// The line, where it is more blurred than that, and how blurred it is to be.
    line: Option<(LipLine, f64)>,
}

impl<F: Fn(&Grid<DVec2>) -> Grid<Look>> ClosedLips<F> {
    fn new(look: F, hole: &Hole, guides: &MouthGuide) -> Self {
        // An open mouth is as sharp as the pixels of its picture and our texels
        // allow.
        let pixel = hole.span() / guides.art.reference_width;
        let blur = (0.4 * pixel).max(0.5 / DENSITY);
        let line = LipLine::measure(&look, |x| hole.seam_y(x), [hole.x0, hole.x1]);
        let line = line.filter(|line| line.blur > 1.25 * blur);
        Self {
            look,
            line: line.map(|line| (line, blur)),
        }
    }

    /// How far below the seam their line reaches, if it is drawn again. `on_closed`
    /// finds points of the seam on them.
    fn ink(&self, hole: &Hole, on_closed: impl Fn(&Grid<DVec2>) -> Grid<DVec2>) -> Option<Contour> {
        /// How many places are looked at for each value.
        const EACH: usize = 4;
        let (line, blur) = self.line.as_ref()?;
        let xs = linspace(hole.x0, hole.x1, 32 * EACH + 1);
        let seam = Grid::from_fn(1, xs.len(), |_, i| dvec2(xs[i], hole.seam_y(xs[i])));
        let seam = on_closed(&seam);
        let below: Vec<f64> = seam.data().iter().map(|&p| line.below(p, *blur)).collect();
        // Between two values, the line is never deeper than they say.
        Some(std::array::from_fn(|i| {
            let near = (EACH * i).saturating_sub(EACH)..(EACH * i + EACH + 1).min(below.len());
            below[near].iter().copied().fold(0.0, f64::max)
        }))
    }

    fn at(&self, points: &Grid<DVec2>) -> Paint {
        let (look, line) = ((self.look)(points), self.line.as_ref());
        unmultiplied(points.par_like(|at| {
            let lips = line.map_or(look[at].0, |(line, blur)| {
                line.redrawn(points[at], look[at], *blur)
            });
            lips.as_vec4().to_array()
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        hole.seam_ink = Some([0.4796; 33]);
        let roll = Roll {
            angle: 0.1,
            pivot: dvec2(10.0, 40.0),
        };
        let lip = Rgba8::new(2, 14, [90, 40, 40, 255]);
        let lip = Layer::new("mouth", [3.0, 49.0, 14.0, 2.0], lip);
        let rest = RestLip {
            layer: &lip,
            lined: false,
        };
        let own_lower = [0.0; 4];
        let own_upper = [40987.7, 0.0, 0.0, 150_700.0];
        let lower = [14802.4, 6578.8, 6578.8, 41940.0];
        let upper = [78173.6, 0.0, 0.0, 246_102.0];
        for (rest, lower, upper) in [(None, own_lower, own_upper), (Some(rest), lower, upper)] {
            let stack = Stack::new(dvec2(40.0, 80.0), vec![lip.clone()]);
            let drawn = mouth(stack, &roll, &hole, &guides, rest).unwrap();
            let wanted: [(&str, [f64; 4]); 8] = [
                ("mouth-lower", lower),
                ("mouth-cavity", [227_484.1, 97493.2, 97493.2, 828_692.0]),
                ("mouth-tongue", [533_955.2, 274_462.9, 274_462.9, 636_255.0]),
                (
                    "mouth-teeth",
                    [1_178_388.5, 1_136_630.5, 1_136_630.5, 1_383_455.0],
                ),
                ("mouth-rim", [15243.1, 6316.3, 6185.7, 52314.0]),
                ("mouth-rim-lower", [6017.3, 2624.5, 2496.1, 20604.0]),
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
                    .any(|&[r, g, b, a]| r.min(g).min(b) > 210 && a > 12)
            };
            assert!(white("mouth-teeth") && !white("mouth-rim"));
            // The tongue goes on below the picture, where corners can hang.
            let tongue = &drawn.get("mouth-tongue").unwrap().image;
            assert_eq!(tongue[(tongue.h() - 1, tongue.w() / 2)][3], 255);
            // The line above them stays.
            let rim = &drawn.get("mouth-rim").unwrap().image;
            let line = (0..rim.h() / 2).map(|y| rim[(y, rim.w() / 2)]);
            assert!(line.clone().any(|[r, .., a]| r < 120 && a > 128));
            for (layer, (name, ink)) in drawn.layers.iter().zip(wanted) {
                let (shape, place) = match name {
                    "mouth-tongue-front" => ((51, 70), [1.618743, 48.844214, 13.967213, 10.171339]),
                    "mouth-rim" | RIM_LOWER => {
                        ((50, 44), [4.652069, 45.046886, 8.699193, 9.806312])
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

    const SKIN: [f32; 3] = [0.96, 0.84, 0.77];

    /// Closed lips on the seam at 50 between 0 and 20: a line, thin gloss as
    /// `pale` as the skin and more just below it, thin pink on both sides and a
    /// shadow under that.
    fn closed(p: &DVec2, pale: bool) -> [f32; 4] {
        let across = (p.x - 10.0) / 10.0;
        let off = p.y - 50.0;
        match off {
            _ if across.abs() > 1.0 => [0.0; 4],
            7.0..=9.0 if across.abs() < 0.4 => [0.78, 0.55, 0.48, 0.5],
            -1.0..=1.0 => [0.35, 0.15, 0.12, 1.0],
            1.0..=2.4 if pale => [1.0, 0.95, 0.92, 0.6],
            -3.0..=7.0 => [
                0.93,
                0.62,
                0.58,
                0.4 * (1.0 - across as f32 * across as f32),
            ],
            _ => [0.0; 4],
        }
    }

    /// Those lips parted, where an open mouth keeps the lower one to `ends`.
    fn lips(pale: bool, ends: Option<f64>) -> (Grid<DVec2>, [Paint; 3]) {
        let mut guides = crate::rig::expression_guides::tests::guide();
        guides.art.lip = ends.map(|depth| [depth; 33]);
        let mut hole = hole();
        hole.seam_ink = Some([1.0; 33]);
        let points = Grid::from_fn(160, 240, |y, x| {
            dvec2(x as f64 * 0.1 - 1.95, 42.05 + y as f64 * 0.1)
        });
        let read = |points: &Grid<DVec2>| points.map(|p| closed(p, pale));
        let under = |points: &Grid<DVec2>| Face {
            paint: points.map(|_| SKIN),
            skin: SKIN,
        };
        let parts = parted(read, under, &hole, None, &guides.art, &points, 0.1);
        (points, parts)
    }

    #[test]
    fn a_line_that_is_drawn_again_leaves_nothing_pale_below_it_on_the_upper_lip() {
        let art = &crate::rig::expression_guides::tests::guide().art;
        let mut hole = hole();
        hole.seam_ink = Some([1.0; 33]);
        let points = Grid::from_fn(100, 200, |y, x| {
            dvec2(x as f64 * 0.1 + 0.05, 45.05 + y as f64 * 0.1)
        });
        // The lip gets denser further down.
        let read = |points: &Grid<DVec2>| {
            points.map(|p| match p.y - 50.0 {
                -0.6..=0.6 => [0.35, 0.15, 0.12, 1.0],
                off if off > 0.0 => [0.93, 0.62, 0.58, 0.25 * off.min(4.0) as f32],
                _ => [0.0; 4],
            })
        };
        let left = |ink: Option<Contour>| {
            let [upper, ..] = parted(read, bare, &hole, ink, art, &points, 0.1);
            let below = points.cells().filter(|(_, _, p)| p.y > 50.7);
            let left = below.map(|(y, x, _)| upper[(y, x)][3]);
            left.fold(0.0, f32::max)
        };
        assert!(left(None) > 0.05, "{}", left(None));
        assert_eq!(left(Some([0.65; 33])), 0.0);
    }

    /// `paint` over `base` as a player lays it, in linear light.
    fn laid(base: [f32; 3], [r, g, b, a]: [f32; 4]) -> [f32; 3] {
        let own = [r, g, b].map(linear);
        [0, 1, 2].map(|c| own[c] * a + base[c] * (1.0 - a))
    }

    #[test]
    fn parted_lips_laid_back_on_the_face_look_as_they_were_drawn() {
        for (pale, ends) in [
            (false, None),
            (true, None),
            (false, Some(0.3)),
            (true, Some(0.3)),
        ] {
            let (points, [upper, lower, shadow]) = lips(pale, ends);
            for (y, x, p) in points.cells() {
                let [r, g, b, a] = closed(p, pale);
                let drawn = [0, 1, 2].map(|c| [r, g, b][c] * a + SKIN[c] * (1.0 - a));
                let parts = [&lower, &shadow, &upper].map(|part| part[(y, x)]);
                let seen = parts.into_iter().fold(SKIN.map(linear), laid);
                let off = [0, 1, 2].map(|c| (srgb(seen[c]) - drawn[c]).abs());
                assert!(off.iter().all(|&off| off < 0.01), "{pale} {p} {off:?}");
            }
        }
    }

    /// The closed lips as a layer, blurred by so many units.
    fn closed_layer(blur: f64) -> Layer {
        let place = |i: usize, from: f64| from + 0.125 + 0.25 * i as f64;
        let drawn = Grid::from_fn(56, 96, |y, x| {
            closed(&dvec2(place(x, -2.0), place(y, 46.0)), false)
        });
        let soft = unmultiplied(gaussian(&premultiplied(&drawn), 4.0 * blur));
        let image = soft.map(|paint| paint.map(|v| (v * 255.0).round() as u8));
        Layer::new("mouth", [-2.0, 46.0, 24.0, 14.0], image)
    }

    fn bare(points: &Grid<DVec2>) -> Face {
        Face {
            paint: points.map(|_| SKIN),
            skin: SKIN,
        }
    }

    const LEVEL: Roll = Roll {
        angle: 0.0,
        pivot: DVec2::ZERO,
    };

    #[test]
    fn a_player_shows_the_drawings_own_lips_alike_in_parts_and_whole() {
        let layer = closed_layer(0.0);
        let image = unit(&layer.image);
        let guides = crate::rig::expression_guides::tests::guide();
        let mut hole = hole();
        hole.seam_ink = Some([1.0; 33]);
        let points = Grid::from_fn(56, 96, |y, x| {
            dvec2(x as f64 * 0.25 - 1.875, 46.125 + y as f64 * 0.25)
        });
        let read = |points: &Grid<DVec2>| own_lips(&layer, &image, &LEVEL, points, &bare(points));
        let [upper, lower, shadow] = parted(read, bare, &hole, None, &guides.art, &points, 0.25);
        for (y, x, p) in points.cells() {
            let parts = [&lower, &shadow, &upper].map(|part| part[(y, x)]);
            let seen = parts.into_iter().fold(SKIN.map(linear), laid);
            let whole = layer.image[(y, x)].map(|v| f32::from(v) / 255.0);
            let whole = laid(SKIN.map(linear), whole);
            let off = [0, 1, 2].map(|c| (srgb(seen[c]) - srgb(whole[c])).abs());
            assert!(off.iter().all(|&off| off < 0.01), "{p} {off:?}");
        }
    }

    #[test]
    fn a_blurred_line_gets_as_sharp_as_the_pictures_of_the_open_mouth() {
        let hole = hole();
        let mut guides = crate::rig::expression_guides::tests::guide();
        let mut sharper = |blur: f64, width: f64| {
            guides.art.reference_width = width;
            let layer = closed_layer(blur);
            let image = unit(&layer.image);
            let look = |points: &Grid<DVec2>| {
                let face = bare(points);
                face.look(&own_lips(&layer, &image, &LEVEL, points, &face))
            };
            let lips = ClosedLips::new(look, &hole, &guides);
            lips.line.map(|(_, blur)| blur)
        };
        let blur = sharper(0.6, 60.0).unwrap();
        assert!((blur - 0.4 * hole.span() / 60.0).abs() < 1e-9, "{blur}");
        // Our own texels are no sharper than this.
        assert_eq!(sharper(0.6, 900.0), Some(0.5 / DENSITY));
        assert_eq!(sharper(0.6, 15.0), None);
    }

    #[test]
    fn a_lower_lip_has_neither_the_line_nor_the_pale_strip_below_it() {
        let (points, [_, lower, _]) = lips(true, None);
        let mut shown = 0.0_f32;
        for (y, x, p) in points.cells() {
            let [r, g, b, alpha] = lower[(y, x)];
            if p.y < 50.95 {
                assert_eq!(alpha, 0.0, "{p}");
            }
            if alpha > 0.02 && (p.x - 10.0).abs() < 9.0 {
                assert!(light([r, g, b]) < light(SKIN), "{p}");
                assert!(light([r, g, b]) > 0.5, "{p}");
            }
            if p.y > 51.0 && p.y < 52.4 && (p.x - 10.0).abs() < 2.0 {
                shown = shown.max(alpha);
            }
        }
        // The lip goes on up to the line instead.
        assert!(shown > 0.2, "{shown}");
    }

    #[test]
    fn what_is_drawn_below_the_lower_lip_is_a_part_of_its_own() {
        // The lip ends at 57 and the shadow under it at 59.
        let most = |paint: &Paint, points: &Grid<DVec2>, from: f64, to: f64| {
            let inside = |p: &DVec2| (from..to).contains(&p.y) && (p.x - 10.0).abs() < 3.0;
            let cells = points.cells().filter(|(.., p)| inside(p));
            cells.fold(0.0_f32, |most, (y, x, _)| most.max(paint[(y, x)][3]))
        };
        let (points, [upper, lower, shadow]) = lips(false, Some(0.3));
        assert!(
            most(&lower, &points, 52.0, 56.5) > 0.3 && most(&shadow, &points, 57.5, 58.9) > 0.3
        );
        assert_eq!(most(&lower, &points, 57.5, 60.0), 0.0);
        assert_eq!(most(&shadow, &points, 42.0, 56.5), 0.0);
        assert_eq!(most(&upper, &points, 57.0, 60.0), 0.0);
        // Where an open mouth keeps that too, it stays on the lip.
        let (points, [_, lower, shadow]) = lips(false, None);
        assert!(most(&lower, &points, 57.5, 58.9) > 0.3);
        assert_eq!(most(&shadow, &points, 42.0, 60.0), 0.0);
    }

    #[test]
    fn a_lower_lip_is_painted_denser_as_far_as_its_paint_allows() {
        let condensed = |alphas: [u8; 2]| {
            let image = Grid::from_fn(1, 2, |_, x| [200, 80, 70, alphas[x]]);
            let lip = Layer::new(LIPS[1], [0.0, 50.0, 20.0, 5.0], image);
            let mut stack = Stack::new(dvec2(40.0, 80.0), vec![lip]);
            let gain = condense_lip(&mut stack);
            let image = &stack.get(LIPS[1]).unwrap().image;
            (gain, [0, 1].map(|x| image[(0, x)][3]))
        };
        assert_eq!(condensed([30, 60]), (2.0, [60, 120]));
        assert_eq!(condensed([51, 204]), (1.25, [64, 255]));
        assert_eq!(condensed([90, 255]), (1.0, [90, 255]));
    }

    #[test]
    fn the_two_parts_of_the_lips_line_meet_without_a_gap() {
        let guides = crate::mouthsheet::read(&atlas()).unwrap().mouth;
        let art = open_mouth(&guides, SKIN).unwrap();
        let [first, last] = guides.art.open_corners.map(|corner| corner.x);
        let thick: Vec<f32> = (0..art.rim.w())
            .filter(|&x| (2.0 * (x as f64 - first) / (last - first) - 1.0).abs() < 0.93)
            .map(|x| {
                let covers = (art.rim.h() / 2..art.rim.h()).map(|y| {
                    let [upper, lower] = [&art.rim, &art.rim_lower].map(|rim| rim[(y, x)][3]);
                    lower + upper * (1.0 - lower)
                });
                covers.fold(0.0, f32::max)
            })
            .collect();
        assert!(thick.iter().all(|&cover| cover > 0.9), "{thick:?}");
        assert!(art.rim_lower.data().iter().any(|paint| paint[3] > 0.9));
    }

    #[test]
    fn the_lips_line_has_no_hook_where_the_teeth_begin() {
        use crate::opening::tests::mouth;

        let mut guides = crate::mouthsheet::read(&atlas()).unwrap().mouth;
        let tooth = |dx: f64, down: f64| dx.abs() < 24.0 && down < 0.3;
        let picture = mouth(40.0, |dx, down| match tooth(dx, down) {
            true if down < 0.14 => [225, 212, 205, 255],
            true => [252, 246, 236, 255],
            false => [110, 45, 45, 255],
        });
        let shape = &mut guides[MouthName::Open];
        shape.upper = [0.0; 33];
        shape.lower = std::array::from_fn(|i| 0.5 * (1.0 - (i as f64 / 16.0 - 1.0).powi(2)));
        let teeth = picture.map(|p| p[1] > 180 && p[2] > 200);
        let art = &mut guides.art;
        art.open_teeth = [Some(teeth), None];
        art.open_image = picture;
        art.open_corners = [dvec2(4.0, 8.0), dvec2(86.0, 8.0)];
        (art.reference_width, art.line_width) = (82.0, 5.0);
        let rim = open_mouth(&guides, SKIN).unwrap().rim;
        let ends = |x: usize| (0..20).rposition(|y| rim[(y, x)][3] > 0.1).unwrap();
        let ends: Vec<usize> = (12..46).map(ends).collect();
        let steps = ends.windows(2).skip(1).map(|x| x[0].abs_diff(x[1]));
        assert!(steps.max() <= Some(1), "{ends:?}");
    }

    #[test]
    fn a_mouth_keeps_the_pale_paint_that_its_own_drawing_has() {
        let mut guides = crate::mouthsheet::read(&atlas()).unwrap().mouth;
        let mut hole = hole();
        hole.seam_curve = Some(Curve::new(&guides[MouthName::Closed].upper));
        let art = &mut guides.art;
        art.closed_image = Rgba8::new(40, 60, [255, 250, 246, 255]);
        art.closed_corners = [dvec2(10.0, 10.0), dvec2(50.0, 10.0)];
        art.reference_width = 40.0;
        let roll = Roll {
            angle: 0.0,
            pivot: DVec2::ZERO,
        };
        let face = Rgba8::new(80, 40, [240, 200, 180, 255]);
        let face = Layer::new("face", [0.0, 0.0, 40.0, 80.0], face);
        let lip = Layer::new(
            "mouth",
            [3.0, 49.0, 14.0, 2.0],
            Rgba8::new(2, 14, [90, 40, 40, 255]),
        );
        let mut lower = |own: bool| {
            guides.art.closed_own = own;
            let stack = Stack::new(dvec2(40.0, 80.0), vec![face.clone(), lip.clone()]);
            let drawn = mouth(stack, &roll, &hole, &guides, None).unwrap();
            let lower = &drawn.get("mouth-lower").unwrap().image;
            lower.data().iter().filter(|p| p[3] > 200).count()
        };
        let [rigs, own] = [false, true].map(&mut lower);
        assert!(rigs == 0 && own > 100, "{rigs} {own}");
    }

    #[test]
    fn a_row_of_teeth_has_only_its_own_colours_and_the_upper_one_the_line() {
        use crate::opening::Opening;
        use crate::opening::tests::{BITE, grin, mouth};

        let guides = crate::mouthsheet::read(&atlas()).unwrap().mouth;
        let corners = [dvec2(4.0, 8.0), dvec2(86.0, 8.0)];
        let (grin, open) = (
            grin(),
            mouth(40.0, |_, down| {
                if down < 0.2 {
                    [252, 246, 236, 255]
                } else {
                    [110, 45, 45, 255]
                }
            }),
        );
        let [wide, wider] = [&grin, &open].map(|picture| Opening::read(picture).unwrap().teeth);
        let pictures = [
            (MouthName::Wide, &grin, corners, &wide),
            (MouthName::Open, &open, corners, &wider),
        ];
        let [upper, lower] = teeth_art(&guides, pictures.into_iter()).map(Option::unwrap);
        assert_eq!([upper.shape, lower.shape], [MouthName::Wide; 2]);
        let dark = |row: &TeethArt| row.image.data().iter().filter(|p| p[1] < 226).count();
        assert!(BITE[1] < 226 && dark(&upper) > 20 && dark(&lower) < 4);
        // The lower one goes on behind the upper one.
        for x in [25.0, 45.0, 65.0] {
            let [above, below] = [&upper, &lower].map(|row| interp(x, &row.columns, &row.edge));
            assert!(below < above - 0.5, "{x} {above} {below}");
        }
        let [upper, lower] = teeth_art(&guides, pictures.into_iter().rev());
        let shapes = [upper, lower].map(|row| row.unwrap().shape);
        assert_eq!(shapes, [MouthName::Open, MouthName::Wide]);
    }

    #[test]
    fn a_line_lifted_off_the_teeth_looks_as_drawn_when_laid_back_on_them() {
        let paper = [0.95, 0.90, 0.88].map(linear::<f32>);
        let (drawn, dark) = ([0.53_f32, 0.35, 0.31], [0.37, 0.16, 0.15].map(linear));
        let [r, g, b, cover] = lifted(paper, drawn, dark, 1.0);
        let ink = [r, g, b].map(linear);
        let laid = [0, 1, 2].map(|c| ink[c] * cover + paper[c] * (1.0 - cover));
        assert_near(
            &laid.map(|v| f64::from(srgb(v))),
            &drawn.map(f64::from),
            0.02,
        );
        assert!(ink.iter().zip(dark).all(|(&ink, dark)| ink >= dark - 1e-4));
        assert!(cover < 0.95, "{cover}");
        let [r, g, b, cover] = lifted(paper, drawn, dark, 0.0);
        assert_eq!(([r, g, b], cover), (drawn, 1.0));
    }

    #[test]
    fn a_layer_masked_by_the_old_mouth_follows_the_drawn_lips() {
        let mut guides = crate::mouthsheet::read(&atlas()).unwrap().mouth;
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
        let layers = vec![mouth_layer.clone(), cavity, shadow];
        let stack = Stack::new(dvec2(40.0, 80.0), layers);
        let rest = RestLip {
            layer: &mouth_layer,
            lined: false,
        };
        let mut masks = |lip: Option<[f64; 33]>| {
            guides.art.lip = lip;
            let drawn = mouth(stack.clone(), &roll, &hole, &guides, Some(rest));
            drawn.unwrap().get("shadow").unwrap().masks.clone()
        };
        assert_eq!(
            masks(None),
            ["face", "mouth-upper", "mouth-lower", "mouth-cavity"]
        );
        assert_eq!(
            masks(Some([0.0; 33])),
            [
                "face",
                "mouth-upper",
                "mouth-lower",
                LIP_SHADOW,
                "mouth-cavity"
            ]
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
        let tongue = open_mouth(&guides, [1.0; 3]).unwrap().tongue;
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
        let tongue = open_mouth(&guides, [1.0; 3]).unwrap().tongue;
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
}

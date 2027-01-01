use std::f64::consts::FRAC_PI_2;

use glam::{DVec2, dvec2};

use super::expr::{self, Hole};
use super::expression_guides::{MouthGuide, MouthName, MouthShape};
use super::frame::{Anchors, Roll};
use super::layers::{Layer, Rect, SOLID, Stack};
use crate::error::{Result, RigError};
use crate::grid::{Grid, Rgba8};
use crate::layers::Place;
use crate::ops::math::{interp, linspace, lstsq, median, quantile, smoothstep};
use crate::ops::mesh::KdTree;
use crate::ops::sample::{self, Cubic};

pub const CONTACT: &str = "mouth-contact-stroke";
/// What of the tongue comes out over the lower lip.
pub const TONGUE_FRONT: &str = "mouth-tongue-front";
/// How far it lies over the edge of that lip and hangs below it, in gaps of the
/// open mouth.
pub const TONGUE_OUT: [f64; 2] = [0.35, 0.5];
pub const DENSITY: f64 = 5.0;
const OPEN_REACH: f64 = 0.33;
/// The width of a closed mouth that takes its shapes as they are drawn, in widths
/// of the face. One drawn smaller opens and smiles as far as this.
const OPEN_WIDTH: f64 = 0.19;
const FAINT: f32 = 0.02;
const MOST_TEXELS: f64 = 67_108_864.0;

pub fn texels(roll: &Roll, bounds: &Rect, density: f64) -> Result<(Place, Grid<DVec2>)> {
    let canvas = roll.box_to_canvas(bounds);
    let extent = dvec2(canvas.w(), canvas.h());
    let size = (extent * density).ceil();
    let count = size.x * size.y;
    if !size.cmpge(DVec2::ONE).all() || count.is_nan() || count > MOST_TEXELS {
        let message = format!("cannot paint a feature {} by {} texels", size.x, size.y);
        return Err(RigError::Rig(message));
    }
    let corner = dvec2(canvas.x0, canvas.y0);
    let points = Grid::par_from_fn(size.y as usize, size.x as usize, |y, x| {
        roll.to_aligned(corner + (dvec2(x as f64, y as f64) + 0.5) * extent / size)
    });
    Ok(([corner.x, corner.y, extent.x, extent.y], points))
}

fn bytes(paint: &Grid<[f64; 4]>) -> Rgba8 {
    paint.map(|pixel| pixel.map(|v| (v.clamp(0.0, 1.0) * 255.0).round_ties_even() as u8))
}

#[must_use]
pub fn is_mouth(layer: &Layer) -> bool {
    layer.tag == "mouth" || layer.tag.starts_with("mouth-")
}

fn painted(layer: &Layer) -> bool {
    layer.alpha.data().iter().any(|&alpha| alpha > FAINT)
}

/// Adds the part of the tongue that comes out of the mouth. `open` has the top and
/// the bottom of the open mouth in its middle, and its width in spans.
pub fn tongue_front(
    stack: Stack,
    roll: &Roll,
    hole: &Hole,
    open: Option<[f64; 3]>,
) -> Result<Stack> {
    let shown = |layer: &&Layer| layer.opacity > 0.0 && painted(layer);
    let Some(source) = stack.get("mouth-tongue").filter(shown) else {
        return Ok(stack);
    };
    let (span, centre) = (hole.span(), hole.centre());
    let edges = |x: f64| {
        open.unwrap_or_else(|| {
            let (top, bottom, _) = hole.edges(x);
            [top, bottom, 1.0]
        })
    };
    let [top, bottom, wide] = edges(centre);
    let [over, out] = TONGUE_OUT.map(|share| share * (bottom - top));
    let (width, height, root) = (span * wide * 0.62, over + out, bottom - over);
    let edge = over / height;
    let frame = Rect::new(
        centre - width * 0.53,
        root - height * 0.03,
        centre + width * 0.53,
        root + height * 1.03,
    );
    let (place, points) = texels(roll, &frame, DENSITY)?;
    let sampler = Sampler::new(source, true);
    // It has one colour, that of the tongue along the lip: a pattern from there
    // would show twice.
    let along = linspace(-0.25, 0.25, 9).into_iter().flat_map(|u| {
        let x = centre + u * span * wide;
        let [top, bottom, _] = edges(x);
        [0.05, 0.1, 0.15, 0.2].map(|up| dvec2(x, bottom - up * (bottom - top)))
    });
    let along: Vec<[f64; 4]> = along.map(|p| sampler.at(roll.to_canvas(p))).collect();
    let own = [0, 1, 2].map(|c| median(&along.iter().map(|paint| paint[c]).collect::<Vec<_>>()));
    let bump = |u: f64, at: f64, width: f64| ((u - at) / width).powi(2);
    let paint = points.map(|p| {
        let u = (p.x - centre) / (width / 2.0);
        let v = (p.y - root) / height;
        let inside = v < edge;
        let oval = 1.0 - u * u - bump(v, edge, if inside { edge } else { 1.0 - edge });
        let distance = oval * (width / 2.0).min(out) / 2.0;
        let shine = 0.18 * (-bump(u, -0.18, 0.22) - bump(v, 0.84, 0.055)).exp()
            + 0.1 * (-bump(u, 0.2, 0.08) - bump(v, 0.82, 0.035)).exp();
        let [r, g, b] = [(own[0], 1.0), (own[1], 0.88), (own[2], 0.82)]
            .map(|(own, light)| own * (1.0 - shine) + light * shine);
        let alpha = if inside {
            smoothstep(oval / 0.4)
        } else {
            (0.5 + distance * DENSITY).clamp(0.0, 1.0)
        };
        [r, g, b, alpha]
    });
    let front = Layer {
        opacity: source.opacity,
        blend: source.blend,
        ..Layer::new(TONGUE_FRONT, place, bytes(&paint))
    };
    let mut out = stack.layers;
    out.retain(|layer| layer.tag != TONGUE_FRONT);
    let position = |out: &[Layer], tag: &str| out.iter().position(|layer| layer.tag == tag);
    let after = if let Some(upper) = position(&out, "mouth-upper")
        && position(&out, "mouth-lower").is_some()
    {
        let upper = out.remove(upper);
        let under = ["mouth-lower", "mouth-rim"];
        let under = out.iter().rposition(|l| under.contains(&l.tag.as_str()));
        out.insert(under.map_or(0, |under| under + 1), upper);
        under
    } else {
        out.iter().rposition(|l| l.tag.starts_with("mouth"))
    };
    out.insert(after.map_or(0, |after| after + 1), front);
    Ok(Stack::new(stack.world, out))
}

struct Sampler<'a> {
    layer: &'a Layer,
    planes: [Cubic; 4],
}

impl<'a> Sampler<'a> {
    fn new(layer: &'a Layer, solid: bool) -> Self {
        let mut image = layer.image.map(|p| p.map(|v| f64::from(v) / 255.0));
        let clear = image.map(|pixel| pixel[3] <= 0.5);
        if solid && clear.data().contains(&false) {
            let nearest = sample::nearest_cell(&clear);
            image = nearest.map(|&at| image[at]);
        }
        let plane = |c: usize| {
            let share = |p: &[f64; 4]| if c == 3 { p[3] } else { p[c] * p[3] };
            Cubic::new(&image.map(share))
        };
        Self {
            layer,
            planes: [0, 1, 2, 3].map(plane),
        }
    }

    fn at(&self, p: DVec2) -> [f64; 4] {
        let at = self.layer.to_texel(p) - 0.5;
        let [r, g, b, alpha] = self.planes.each_ref().map(|plane| plane.at(at.y, at.x));
        let own = |v: f64| (v / alpha.max(1e-6)).clamp(0.0, 1.0);
        [own(r), own(g), own(b), alpha.clamp(0.0, 1.0)]
    }
}

fn ink(layer: &Layer) -> [f64; 3] {
    let solid = layer.image.data().iter().filter(|pixel| pixel[3] > 128);
    let colours: Vec<[f64; 3]> = solid
        .map(|&[r, g, b, _]| [r, g, b].map(|v| f64::from(v) / 255.0))
        .collect();
    if colours.is_empty() {
        return [109.0, 50.0, 43.0].map(|v| v / 255.0);
    }
    let light = |[r, g, b]: &[f64; 3]| (r + g + b) / 3.0;
    let dark = quantile(&colours.iter().map(light).collect::<Vec<_>>(), 0.02);
    let darkest: Vec<&[f64; 3]> = colours.iter().filter(|c| light(c) <= dark).collect();
    [0, 1, 2].map(|c| median(&darkest.iter().map(|colour| colour[c]).collect::<Vec<_>>()))
}

fn highest(hole: &Hole) -> f64 {
    hole.top().iter().copied().fold(f64::INFINITY, f64::min)
}

fn lowest(hole: &Hole) -> f64 {
    let bottom = hole.bottom().iter().copied();
    bottom.fold(f64::NEG_INFINITY, f64::max)
}

fn line(hole: &Hole, x: f64) -> f64 {
    let [a, b] = hole.seam;
    interp(x, &[hole.x0, hole.x1], &[a.y, b.y])
}

const fn middle(hole: &Hole) -> DVec2 {
    dvec2(hole.centre(), f64::midpoint(hole.seam[0].y, hole.seam[1].y))
}

fn nose_y(anchors: &Anchors) -> f64 {
    anchors.nose.map_or(anchors.eye_y, |nose| nose.y1)
}

fn scale_for_face(hole: &Hole, anchors: &Anchors, least: f64) -> f64 {
    let eyes: Vec<f64> = anchors.eyes.values().map(|eye| eye.opening.w()).collect();
    let face = anchors.face.w();
    let target = if eyes.is_empty() {
        0.18 * face
    } else {
        (0.7 * median(&eyes)).max(0.16 * face).min(0.22 * face)
    };
    let cy = middle(hole).y;
    let above = 0.8 * (cy - nose_y(anchors)).max(0.0) / (cy - highest(hole)).max(1e-6);
    let below = 0.8 * (anchors.chin_y - cy).max(0.0) / (lowest(hole) - cy).max(1e-6);
    let most = (target / hole.span()).min(2.4).min(above).min(below);
    most.max(1.2).max(least)
}

fn reach(anchors: &Anchors) -> f64 {
    OPEN_REACH * (anchors.chin_y - nose_y(anchors)).max(0.0)
}

fn within_reach(hole: Hole, reach: f64) -> Hole {
    if hole.height() <= reach {
        return hole;
    }
    let k = reach / hole.height();
    let flat = |edge: &[f64]| {
        let points = hole.xs().iter().zip(edge);
        let y = |(&x, y): (&f64, &f64)| line(&hole, x) + (y - line(&hole, x)) * k;
        points.map(y).collect()
    };
    let (top, bottom) = (flat(hole.top()), flat(hole.bottom()));
    Hole::new(hole.xs().to_vec(), top, bottom, hole.seam)
}

/// The guide with its shapes as large as a small mouth has to make them to show
/// on the face, and its open ones no larger than there is room above the chin.
#[must_use]
pub fn guides_within_reach(guide: &MouthGuide, hole: &Hole) -> MouthGuide {
    let mut out = guide.clone();
    let Some(reach) = hole.reach else {
        return out;
    };
    let line = guide[MouthName::Closed].upper;
    for name in MouthName::ALL
        .into_iter()
        .filter(|&name| name != MouthName::Closed)
    {
        let shape = &mut out[name];
        let gaps = shape.lower.iter().zip(&shape.upper).map(|(b, a)| b - a);
        let k = hole.opens(reach / (hole.span() * gaps.fold(1e-9, f64::max)));
        // Lips that stay closed bend away from their own line.
        let from = if name.is_closed() { line } else { [0.0; 33] };
        shape.width *= k.x;
        for edge in [&mut shape.upper, &mut shape.lower] {
            for (value, from) in edge.iter_mut().zip(from) {
                *value = from + (*value - from) * k.y;
            }
        }
    }
    out
}

fn contour(hole: &Hole, scale: f64) -> Hole {
    let basis = |u: f64| {
        let arch = (1.0 - u * u).max(0.0).sqrt();
        [arch, arch * u, arch * u * u]
    };
    let mut rows = Vec::with_capacity(hole.xs().len());
    let mut lips = Vec::with_capacity(hole.xs().len());
    for ((&x, top), bottom) in hole.xs().iter().zip(hole.top()).zip(hole.bottom()) {
        rows.push(basis((2.0 * x - hole.x0 - hole.x1) / hole.span()));
        lips.push([line(hole, x) - top, bottom - line(hole, x)]);
    }
    let fit = lstsq(&rows, &lips);
    let at = linspace(-1.0, 1.0, 4097);
    let fitted = |&u: &f64| {
        let row = basis(u);
        [0, 1].map(|lip| row.iter().zip(&fit).map(|(b, f)| b * f[lip]).sum::<f64>())
    };
    let lips: Vec<[f64; 2]> = at.iter().map(fitted).collect();
    let tallest = lips.iter().map(|[up, down]| up + down).fold(1e-6, f64::max);
    let gain = hole.height() / tallest;
    let cy = middle(hole).y;
    let ends = hole.seam.map(|end| end.y);
    let seam = |u: f64| cy + (interp(u, &[-1.0, 1.0], &ends) - cy) * scale;
    let x = |u: &f64| hole.centre() + u * hole.span() * scale / 2.0;
    let edge = |lip: usize, side: f64| {
        let points = at.iter().zip(&lips);
        let y = |(&u, lips): (&f64, &[f64; 2])| seam(u) + side * (lips[lip] * gain).max(0.0);
        points.map(y).collect()
    };
    let (top, bottom) = (edge(0, -scale), edge(1, scale));
    let ends = [-1.0, 1.0].map(|u| dvec2(x(&u), seam(u)));
    Hole::new(at.iter().map(x).collect(), top, bottom, ends)
}

fn scaled(hole: &Hole, scale: f64) -> Hole {
    let centre = middle(hole);
    let grown = |values: &[f64], centre: f64| {
        let values = values.iter().map(|v| centre + (v - centre) * scale);
        values.collect()
    };
    Hole::new(
        grown(hole.xs(), centre.x),
        grown(hole.top(), centre.y),
        grown(hole.bottom(), centre.y),
        hole.seam.map(|end| centre + (end - centre) * scale),
    )
}

/// A mouth's opening as the rig opens it and as it was measured, and how much
/// larger the first is.
struct Opening {
    full: Hole,
    measured: Hole,
    scale: f64,
}

impl Opening {
    fn find(
        stack: &Stack,
        anchors: &Anchors,
        open_shape: Option<&MouthShape>,
        own_ends: Option<[DVec2; 2]>,
    ) -> Option<Self> {
        let (roll, bounds) = (anchors.roll, anchors.mouth?);
        let (lips, cavity) = (stack.get("mouth"), stack.get("mouth-cavity"));
        if let Some(measured) = expr::mouth_hole(lips, cavity, &roll, &bounds) {
            let scale = scale_for_face(&measured, anchors, 0.0);
            return Some(Self {
                full: contour(&measured, scale),
                measured,
                scale,
            });
        }
        let shape = open_shape?;
        // The opening is as wide as the drawn line, so that closing it leaves
        // the drawing as it was.
        let (measured, scale) = if let Some(ends) = own_ends {
            (expr::sheet_hole(ends, shape), 1.0 / shape.width)
        } else {
            let hole = expr::sheet_hole(expr::lip_ends(lips?, &roll, &bounds)?, shape);
            let scale = scale_for_face(&hole, anchors, 1.0 / shape.width);
            (hole, scale)
        };
        Some(Self {
            full: scaled(&measured, scale),
            measured,
            scale,
        })
    }
}

pub fn prepare(
    stack: &Stack,
    anchors: &Anchors,
    open_shape: Option<&MouthShape>,
    own_ends: Option<[DVec2; 2]>,
) -> Result<(Stack, Option<Hole>)> {
    let roll = anchors.roll;
    let Some(opening) = Opening::find(stack, anchors, open_shape, own_ends) else {
        return Ok((stack.clone(), None));
    };
    let Opening {
        full,
        measured,
        scale,
    } = opening;
    let (mouth, cavity) = (stack.get("mouth"), stack.get("mouth-cavity"));
    let split = stack.get("mouth-upper").is_some() && stack.get("mouth-lower").is_some();
    let (reach, height) = (reach(anchors), full.height());
    let mut hole = if open_shape.is_none() {
        within_reach(full, reach)
    } else {
        full
    };
    hole.reach = Some(reach);
    hole.grown = (OPEN_WIDTH * anchors.face.w() / hole.span()).max(1.0);
    let sheet = Sheet::new(roll, &hole, &measured, scale, height)?;

    let paint = |layer: &Layer| {
        if !is_mouth(layer) {
            return layer.clone();
        }
        let mut painted = layer.showing(sheet.place, sheet.paint(layer));
        if layer.tag == "mouth" && split {
            painted.opacity = 0.0;
        }
        if let Some(cavity) = cavity
            && matches!(&*layer.tag, "mouth-teeth" | "mouth-tongue")
            && !painted.masks.contains(&cavity.name)
        {
            painted.masks.push(cavity.name.clone());
        }
        painted
    };
    let mut out: Vec<Layer> = stack.layers.iter().map(paint).collect();
    if let Some(ring) = stack.get("mouth-upper").or(mouth) {
        let [r, g, b] = ink(ring);
        let stroke = sheet.texels.map(|t| [r, g, b, t.contact]);
        let stroke = Layer::new(CONTACT, sheet.place, bytes(&stroke));
        out.insert(out.iter().position(is_mouth).unwrap_or(0), stroke);
    }
    let out = tongue_front(Stack::new(stack.world, out), &roll, &hole, None)?;
    Ok((out, Some(hole)))
}

struct Texel {
    p: DVec2,
    u: f64,
    v: f64,
    top: f64,
    distance: f64,
    cavity: f64,
    upper: f64,
    lower: f64,
    contact: f64,
    source: DVec2,
}

struct Sheet {
    roll: Roll,
    place: Place,
    texel: f64,
    texels: Grid<Texel>,
    centre: f64,
    width: f64,
    height: f64,
    tongue_y: f64,
}

impl Sheet {
    fn new(roll: Roll, hole: &Hole, measured: &Hole, scale: f64, height: f64) -> Result<Self> {
        let (centre, width) = (hole.centre(), hole.span());
        let margin = (height * 0.6).max(1.0);
        let bounds = Rect::new(hole.x0, highest(hole), hole.x1, lowest(hole));
        let (place, points) = texels(&roll, &bounds.pad(0.0, margin), DENSITY / 0.75)?;
        let texel = place[2] / points.w() as f64;
        let cover = |distance: f64| coverage(distance, texel);
        let (tops, bottoms): (Vec<DVec2>, Vec<DVec2>) = linspace(-FRAC_PI_2, FRAC_PI_2, 2049)
            .into_iter()
            .map(|angle| {
                let x = centre + width / 2.0 * angle.sin();
                let (top, bottom, _) = hole.edges(x);
                (dvec2(x, top), dvec2(x, bottom))
            })
            .unzip();
        let (tops, bottoms) = (KdTree::new(&tops), KdTree::new(&bottoms));
        let ink = (height * 0.022).max(0.28);
        let shade = |&p: &DVec2| {
            let (top, bottom, seam) = hole.edges(p.x);
            let u = (p.x - centre) / (width / 2.0);
            // No farther than straight up and down.
            let [to_top, to_bottom] = [(&tops, top), (&bottoms, bottom)].map(|(edge, y)| {
                let most = if u.abs() < 1.0 {
                    (p.y - y).abs()
                } else {
                    f64::INFINITY
                };
                edge.distance(p, most)
            });
            let distance = to_top.min(to_bottom);
            let inside = p.y >= top && p.y <= bottom && u.abs() <= 1.0;
            let taper = (1.0 - u * u).clamp(0.0, 1.0).sqrt();
            let stroke = 1.5 * ink * (1.0 - u * u).max(0.0).powf(0.35);
            let contact = cover(stroke - (p.y - seam).abs());
            let v = ((p.y - top) / (bottom - top).max(1e-6)).clamp(0.0, 1.0);
            let x = measured.centre() + (p.x - centre) / scale;
            let (mut from, mut to, _) = measured.edges(x);
            if x > measured.x0 && x < measured.x1 {
                from -= measured.inset;
                to += measured.inset;
            }
            let y = if p.y < top {
                from + (p.y - top) / scale
            } else if p.y > bottom {
                to + (p.y - bottom) / scale
            } else {
                from + v * (to - from)
            };
            Texel {
                p,
                u,
                v,
                top,
                distance,
                cavity: cover(if inside { distance } else { -distance }),
                upper: cover(ink / 2.0 * (0.35 + 0.75 * taper) - to_top),
                lower: cover(ink * 0.3 * (0.35 + 0.65 * taper) - to_bottom),
                contact: if u.abs() < 1.0 { contact } else { 0.0 },
                source: roll.to_canvas(dvec2(x, y)),
            }
        };
        let sunk = (1.0 - hole.height() / height) * 0.4 * height;
        Ok(Self {
            roll,
            place,
            texel,
            texels: points.par_map(shade),
            centre,
            width,
            height,
            tongue_y: interp(centre, hole.xs(), hole.bottom()) + 0.1 * height + sunk,
        })
    }

    fn teeth(&self, t: &Texel) -> [f64; 4] {
        let cover = |distance| coverage(distance, self.texel);
        let depth = self.height * 0.16 * (1.0 - (t.u / 0.96).powi(8)).max(0.0).sqrt();
        let below = t.p.y - t.top;
        let alpha = cover(0.96 * self.width / 2.0 - (t.p.x - self.centre).abs())
            * cover(t.top + depth - t.p.y)
            * cover(below + self.height * 0.25);
        let light = (below / (self.height * 0.025).max(self.texel)).clamp(0.0, 1.0);
        let dim = 1.0 - 0.22 * smoothstep((t.u.abs() - 0.45) / 0.55);
        let tone = |dark: f64, more: f64| (dark + light * more) * dim / 255.0;
        [
            tone(221.0, 31.0),
            tone(210.0, 39.0),
            tone(204.0, 38.0),
            alpha,
        ]
    }

    fn tongue(&self, layer: &Layer, region: &Rect) -> Grid<[f64; 4]> {
        let region = self.roll.box_to_aligned(region);
        let source = Sampler::new(layer, true);
        self.texels.par_map(|t| {
            let (dx, dy) = (t.p.x - self.centre, t.p.y - self.tongue_y);
            let x = region.cx() + dx / (0.72 * self.width) * region.w();
            let y = region.cy() + dy / self.height * region.h();
            let distance =
                1.0 - (dx / (0.36 * self.width)).powi(2) - (dy / (0.5 * self.height)).powi(2);
            let alpha = coverage(distance * self.width.min(self.height) / 4.0, self.texel);
            recessed(t, source.at(self.roll.to_canvas(dvec2(x, y))), alpha)
        })
    }

    fn lips(&self, layer: &Layer, line: fn(&Texel) -> f64) -> Grid<[f64; 4]> {
        let source = Sampler::new(layer, false);
        let [red, green, blue] = ink(layer);
        self.texels.par_map(|t| {
            let [r, g, b, alpha] = source.at(t.source);
            let skin = alpha
                * (1.0 - t.cavity)
                * smoothstep(((r + g + b) / 3.0 - 0.25) / 0.35)
                * smoothstep((t.distance / self.height - 0.08) / 0.04)
                * (-(t.distance / (self.height * 0.15)).powi(2)).exp();
            let line = line(t);
            let skin = skin * (1.0 - line);
            let alpha = line + skin;
            let mix = |ink: f64, own: f64| (line * ink + own * skin) / alpha.max(1e-6);
            [mix(red, r), mix(green, g), mix(blue, b), alpha]
        })
    }

    fn paint(&self, layer: &Layer) -> Rgba8 {
        let region = || layer.bbox(SOLID).filter(|_| layer.tag == "mouth-tongue");
        let mut paint = match &*layer.tag {
            "mouth-teeth" => self.texels.map(|t| self.teeth(t)),
            "mouth-cavity" => {
                let source = Sampler::new(layer, true);
                let texels = &self.texels;
                texels.par_map(|t| recessed(t, source.at(t.source), t.cavity))
            }
            "mouth" => self.lips(layer, |t| t.upper.max(t.lower)),
            "mouth-upper" => self.lips(layer, |t| t.upper),
            "mouth-lower" => self.lips(layer, |t| t.lower),
            "mouth-rim" => self.lips(layer, |_| 0.0),
            _ => region().map_or_else(
                || {
                    let source = Sampler::new(layer, false);
                    self.texels.par_map(|t| source.at(t.source))
                },
                |region| self.tongue(layer, &region),
            ),
        };
        if !painted(layer) {
            paint = paint.map(|&[r, g, b, _]| [r, g, b, 0.0]);
        }
        bytes(&paint)
    }
}

fn coverage(distance: f64, texel: f64) -> f64 {
    (distance / texel + 0.5).clamp(0.0, 1.0)
}

fn recessed(t: &Texel, [r, g, b, _]: [f64; 4], alpha: f64) -> [f64; 4] {
    let side = 0.35 * smoothstep((t.u.abs() - 0.35) / 0.65);
    let recess = 1.0 - side - 0.2 * (1.0 - smoothstep(t.v / 0.4));
    [r * recess, g * recess, b * recess, alpha]
}

#[cfg(test)]
mod tests {
    use super::super::expression_guides::{MouthName, tests as guides};
    use super::super::frame::{measure, tests::portrait};
    use super::*;

    #[test]
    fn texels_cover_their_bounds_and_refuse_impossible_sizes() {
        let roll = measure(&portrait()).unwrap().roll;
        let (place, points) = texels(&roll, &Rect::new(1.0, 2.0, 5.0, 4.0), 5.0).unwrap();
        assert_eq!((place, points.shape()), ([1.0, 2.0, 4.0, 2.0], (10, 20)));
        assert!(points[(0, 0)].distance(dvec2(1.1, 2.1)) < 1e-9);
        for x1 in [1.0, 1e9, f64::INFINITY, f64::NAN] {
            assert!(texels(&roll, &Rect::new(1.0, 2.0, x1, 4.0), 5.0).is_err());
        }
    }

    #[test]
    fn a_drawn_line_becomes_a_mouth_only_when_a_guide_can_open_it() {
        let stack = portrait();
        let anchors = measure(&stack).unwrap();
        assert!(prepare(&stack, &anchors, None, None).unwrap().1.is_none());
        let guide = guides::guide();
        let (_, hole) = prepare(&stack, &anchors, Some(&guide[MouthName::Open]), None).unwrap();
        assert!(hole.unwrap().span() > 10.0);
    }

    #[test]
    fn a_guide_is_left_alone_when_nothing_limits_the_mouth() {
        let (guide, mut hole) = (guides::guide(), guides::hole());
        hole.reach = None;
        assert_eq!(guides_within_reach(&guide, &hole), guide);
    }

    #[test]
    fn a_small_mouth_moves_farther_than_drawn_as_far_as_there_is_room() {
        let (guide, mut hole) = (guides::guide(), guides::hole());
        hole.grown = 1.69;
        let grown = |hole: &Hole| {
            let fitted = guides_within_reach(&guide, hole);
            assert_eq!(fitted[MouthName::Closed], guide[MouthName::Closed]);
            // Closed lips need no room, and keep to their own line.
            for name in [MouthName::ClosedHappy, MouthName::ClosedSad] {
                let [drawn, fitted] = [&guide[name], &fitted[name]];
                assert!((fitted.width / drawn.width - 1.3).abs() < 1e-9);
                assert_eq!(fitted.upper, fitted.lower);
                assert!((fitted.upper[16] / drawn.upper[16] - 1.69).abs() < 1e-9);
                assert_eq!(fitted.upper[0], drawn.upper[0]);
            }
            let open = MouthName::ALL.into_iter().filter(|name| !name.is_closed());
            open.map(|name| fitted[name].against(&guide[name]))
                .collect::<Vec<_>>()
        };
        hole.reach = Some(100.0);
        for k in grown(&hole) {
            assert!(k.distance(dvec2(1.3, 1.69)) < 1e-9, "{k}");
        }
        // The wide open one is 0.7 of the closed one's width in height.
        for (most, wanted) in [(1.21, dvec2(1.1, 1.21)), (0.5, dvec2(0.5, 0.5))] {
            hole.reach = Some(most * 0.7 * hole.span());
            let k = grown(&hole).pop().unwrap();
            assert!(k.distance(wanted) < 1e-6, "{k}");
        }
    }

    #[test]
    fn only_a_mouth_small_for_its_face_opens_larger_than_it_is_drawn() {
        let stack = portrait();
        let anchors = measure(&stack).unwrap();
        let open = &guides::guide()[MouthName::Open];
        let grown = |anchors: &Anchors| {
            let (_, hole) = prepare(&stack, anchors, Some(open), None).unwrap();
            let hole = hole.unwrap();
            (hole.grown, hole.span() / anchors.face.w())
        };
        let (own, share) = grown(&anchors);
        assert!((own - (OPEN_WIDTH / share).max(1.0)).abs() < 1e-9);
        let mut wide = anchors.clone();
        (wide.face.x0, wide.face.x1) = (wide.face.x0 - 200.0, wide.face.x1 + 200.0);
        let (more, share) = grown(&wide);
        assert!(more > 1.5 && (more * share - OPEN_WIDTH).abs() < 1e-9);
        let mut narrow = anchors;
        (narrow.face.x0, narrow.face.x1) = (narrow.cx - 5.0, narrow.cx + 5.0);
        assert_eq!(grown(&narrow).0, 1.0);
    }
}

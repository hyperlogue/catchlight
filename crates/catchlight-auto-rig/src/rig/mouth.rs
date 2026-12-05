use glam::{DVec2, dvec2};

use super::expr::{self, Curve, Hole, Lip, mouth_expression_strength};
use super::expression_art::Skirt;
use super::expression_guides::{MouthGuide, MouthName, transfer_y};
use super::frame::Roll;
use super::layers::Rect;
use super::meshing::curve_indices;
use super::mouth_art::{CONTACT, DENSITY, TONGUE_FRONT, guides_within_reach};
use super::parts::{COVER, PartMesh, band_mesh, columns_within, row_mesh};
use super::tree::{Axis, Deform, Fade, Group, Node, Param, Part};
use crate::ops::math::{linspace, smoothstep};

pub const OPEN: Param = Param::new("mouth_open", 0.0, 1.0, 0.0);
pub const FORM: Param = Param::new("mouth_expression", -1.0, 1.0, 0.0);
const WIDTH: Param = Param::new("mouth_width", -1.0, 1.0, 0.0);
const SPEECH_WEIGHT: Param = Param::new("speech_weight", 0.0, 1.0, 0.0);
const PRESS: Param = Param::new("mouth_press", -1.0, 1.0, 0.0);
const TEETH: Param = Param::new("teeth_upper_height", -1.0, 1.0, 0.0);
const FUNNEL: Param = Param::new("mouth_funnel", 0.0, 2.0, 0.0);
const LOWER: Param = Param::new("lip_lower_height", -1.0, 1.0, 0.0);
const TONGUE: Param = Param::new("tongue_out", -1.0, 1.0, 0.0);

const FORM_KEYS: [f64; 9] = [-1.0, -0.75, -0.5, -0.25, 0.0, 0.25, 0.5, 0.75, 1.0];
const OPEN_KEYS: [f64; 7] = [0.0, 0.08, 0.2, 0.3, 0.5, 0.75, 1.0];
const LOWER_KEYS: [f64; 5] = [-1.0, 0.0, 0.25, 0.5, 1.0];
const FUNNEL_KEYS: [f64; 3] = [0.0, 1.0, 2.0];
const ENDS: [f64; 3] = [-1.0, 0.0, 1.0];
const PRESS_REACH: f64 = 0.11;
const LOWER_SLOPE: f64 = 0.6;
const LOWER_REACH: f64 = 0.3;
pub const LIP_LIFT: f64 = 0.88;
pub const RIM_ROOM: f64 = 0.4;
const RIM_FADE: f64 = 0.1;

fn with_opening(param: &Param, keys: &[f64]) -> [Axis; 2] {
    [Axis::new(param, keys), Axis::new(&OPEN, OPEN_KEYS)]
}

fn speech() -> [Axis; 2] {
    with_opening(&FORM, &FORM_KEYS)
}

fn wide() -> [Axis; 2] {
    with_opening(&WIDTH, &ENDS)
}

fn appear<'a>(by: f64) -> Fade<'a> {
    let axis = Axis::new(&OPEN, [0.0, by, 1.0]);
    Fade::new([axis], move |v| (v[0] / by).min(1.0))
}

fn across(x: f64, hole: &Hole) -> f64 {
    (2.0 * x - hole.x0 - hole.x1) / hole.span()
}

#[must_use]
pub fn pose(p: DVec2, hole: &Hole, form: f64, opening: f64) -> DVec2 {
    let form = form * mouth_expression_strength(opening);
    let (top, bottom, seam) = hole.edges(p.x);
    let nx = across(p.x, hole).abs();
    let closed = expr::mouth_closed(p, hole);
    let x = p.x * opening + p.x.clamp(hole.x0, hole.x1) * (1.0 - opening);
    let taper = 1.0 - (1.0 - opening) * smoothstep((nx - 0.92) / 0.1);
    let y = seam + (closed.y + (p.y - closed.y) * opening - seam) * taper;
    let [a, b] = hole.seam.map(|end| end.y);
    let line = a + (b - a) * ((p.x - hole.x0) / hole.span()).clamp(0.0, 1.0);
    let (up, down) = ((line - top) * opening, (bottom - line) * opening);
    let (smile, frown) = (form.max(0.0), (-form).max(0.0));
    let edge = nx.min(1.0);
    let corner = smoothstep((edge - 0.2) / 0.8) * (1.0 - (1.0 - edge).powf(0.3));
    let pinch = 1.0 - form.abs() * corner;
    let shift_top = up * (1.0 - (1.0 - 0.55 * smile - 0.1 * frown) * pinch);
    let shift_bottom = -down * (1.0 - (1.0 + 0.25 * smile - 0.55 * frown) * pinch);
    let (flatten, widen) = if form > 0.0 { (0.4, 0.06) } else { (0.6, 0.03) };
    let bend = -form * hole.height() * 0.25 * (1.0 - flatten * opening);
    let v = ((p.y - top) / (bottom - top).max(1e-5)).clamp(0.0, 1.0);
    dvec2(
        hole.centre() + (x - hole.centre()) * (1.0 + widen * form),
        y + bend * (edge.powf(1.7) - 0.2) + shift_top * (1.0 - v) + shift_bottom * v,
    )
}

fn contact(p: DVec2, hole: &Hole, form: f64, opening: f64) -> DVec2 {
    let x = p.x.clamp(hole.x0, hole.x1);
    let (top, _, seam) = hole.edges(x);
    let lift = (p.y - seam) * 0.75 * smoothstep(opening / 0.3);
    p + pose(dvec2(x, top), hole, form, opening) - dvec2(x, seam + lift)
}

#[must_use]
pub fn closed_lip(p: DVec2, hole: &Hole, opening: f64, lip: Lip) -> DVec2 {
    let x = p.x.clamp(hole.x0, hole.x1);
    let edge = dvec2(x, hole.edge(x, lip));
    p + pose(edge, hole, 0.0, opening) - dvec2(x, hole.seam_y(x))
}

type Probe = [[DVec2; 2]; 3];

fn painted_rim(
    points: &[DVec2],
    hole: &Hole,
    skirt: &Skirt,
    posed_edges: impl Fn(&[DVec2]) -> Vec<DVec2>,
) -> Vec<DVec2> {
    let span = hole.span();
    let step = span * 0.01;
    let edges = |x: f64| {
        let (top, bottom, _) = hole.edges(x);
        [dvec2(x, top), dvec2(x, bottom)]
    };
    let probe = |p: &DVec2| {
        let near = p.x.clamp(hole.x0 + step, hole.x1 - step);
        [p.x.clamp(hole.x0, hole.x1), near - step, near + step].map(edges)
    };
    let probes: Vec<Probe> = points.iter().map(probe).collect();
    let posed = posed_edges(probes.as_flattened().as_flattened());
    let posed = posed.as_chunks::<2>().0.as_chunks::<3>().0;
    let outline = [0, 1].map(|lower| {
        let edge = |u: f64| edges(hole.x0 + u * span)[lower];
        posed_edges(&Skirt::steps().map(edge).collect::<Vec<_>>())
    });
    let shift = |((p, rest), posed): ((&DVec2, &Probe), &Probe)| {
        let [[top, bottom], ..] = *rest;
        let lower = usize::from(p.y > f64::midpoint(top.y, bottom.y));
        let secant = |points: &Probe| {
            let d = points[2][lower] - points[1][lower];
            d.length() / d.x.abs().max(1e-9)
        };
        let (own, side, lip) = [
            (p.y - top.y, 1.0, Lip::Upper),
            (bottom.y - p.y, -1.0, Lip::Lower),
        ][lower];
        let inward = own.max(0.0) * secant(posed) / secant(rest);
        let room = (posed[0][1].y - posed[0][0].y).max(0.0) * RIM_ROOM;
        let inside = room * (inward / room.max(1e-9)).tanh();
        let edge = posed[0][lower];
        let painted = skirt.painted(hole, (top.x - hole.x0) / span, lip);
        let outside = own.min(0.0) * skirt.past(&outline[lower], edge, lip) / painted;
        let beyond = (p.x - top.x) * skirt.stride();
        dvec2(
            edge.x + beyond,
            edge.y + side * (inside + outside - 1.0 / DENSITY),
        )
    };
    let rims = points.iter().zip(&probes).zip(posed);
    rims.map(shift).collect()
}

fn shape(p: DVec2, hole: &Hole, width: f64, press: f64) -> DVec2 {
    let x = p.x - hole.centre();
    let scale = 1.0 + width * if width < 0.0 { 0.48 } else { 0.5 };
    let tilt = (x / (hole.span() / 2.0)).clamp(-1.3, 1.3);
    let lift = press * hole.height() * PRESS_REACH * tilt;
    dvec2(hole.centre() + x * scale, p.y + lift)
}

#[must_use]
pub fn funnel_width(side: f64, value: f64, gate: f64) -> f64 {
    (1.0 + value.min(1.0) * gate * (0.08 - 0.42 * side))
        * (1.0 - 0.42 * (value - 1.0).max(0.0) * gate)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mouth {
    roll: Roll,
    pub hole: Hole,
    drawn: Option<MouthGuide>,
    guide: Option<MouthGuide>,
    skirt: Option<Skirt>,
}

impl Mouth {
    #[must_use]
    pub fn new(roll: Roll, hole: Hole, drawn: Option<MouthGuide>) -> Self {
        Self {
            roll,
            guide: drawn
                .as_ref()
                .map(|drawn| guides_within_reach(drawn, &hole)),
            skirt: drawn.as_ref().map(|drawn| Skirt::new(&hole, drawn)),
            hole,
            drawn,
        }
    }

    fn deform<'a>(
        &self,
        axes: impl Into<Vec<Axis>>,
        field: impl Fn(&[DVec2], &[f64]) -> Vec<DVec2> + 'a,
    ) -> Deform<'a> {
        Deform::aligned(self.roll, axes, field)
    }

    fn shift<'a>(
        &self,
        axes: impl Into<Vec<Axis>>,
        shift: impl Fn(&[f64]) -> DVec2 + 'a,
    ) -> Deform<'a> {
        self.deform(axes, move |points, v| {
            let shift = shift(v);
            points.iter().map(|&p| p + shift).collect()
        })
    }

    fn neutral_edges(&self, opening: f64) -> impl Fn(f64) -> (f64, f64, f64) + '_ {
        let hole = &self.hole;
        let drawn = self.guide.as_ref().map(|guide| {
            let (scale, upper, lower) = guide.mouth_bounds(opening, 0.0, 0.0);
            let closed = guide[MouthName::Closed].upper;
            let curves = [upper, lower, closed].map(|samples| Curve::new(&samples));
            (scale, curves)
        });
        move |x| {
            let Some((scale, [upper, lower, closed])) = &drawn else {
                let (top, bottom, _) = hole.edges(x);
                let [top, bottom] = [top, bottom].map(|y| pose(dvec2(x, y), hole, 0.0, opening).y);
                return (top, bottom, across(x, hole));
            };
            let span = hole.span();
            let u = 0.5 + (x - hole.centre()) / (span * scale);
            let line = hole.seam_y(hole.x0 + u * span) - span * closed.at(u);
            let [top, bottom] = [upper, lower].map(|edge| line + span * edge.at(u));
            (top, bottom, 2.0 * u - 1.0)
        }
    }

    fn funnel_limit(&self) -> f64 {
        let round = self.guide.as_ref().map(|guide| &guide[MouthName::Round]);
        let gap = round.map(|round| round.lower[16] - round.upper[16]);
        self.hole.span() * gap.filter(|&gap| gap != 0.0).unwrap_or(0.5)
    }

    fn funnel_open_keys(&self) -> Vec<f64> {
        let heights = [0.0, 0.5, 1.0].map(|opening| {
            let (upper, lower, _) = self.neutral_edges(opening)(self.hole.centre());
            lower - upper
        });
        let target = self.funnel_limit() / 1.45;
        let mut keys = OPEN_KEYS.to_vec();
        for (start, pair) in [0.0, 0.5].into_iter().zip(heights.windows(2)) {
            if (target - pair[0]) * (target - pair[1]) < 0.0 {
                keys.push(start + 0.5 * (target - pair[0]) / (pair[1] - pair[0]));
            }
        }
        keys.sort_by(f64::total_cmp);
        keys.dedup();
        keys
    }

    fn funnel_axes(&self) -> [Axis; 2] {
        let keys = self.funnel_open_keys();
        [Axis::new(&FUNNEL, FUNNEL_KEYS), Axis::new(&OPEN, keys)]
    }

    fn funnel(&self, points: &[DVec2], value: f64, opening: f64) -> Vec<DVec2> {
        if value == 0.0 || opening == 0.0 {
            return points.to_vec();
        }
        let centre = self.hole.centre();
        let edges = self.neutral_edges(opening);
        let gate = smoothstep(opening / 0.18);
        let strength = value.min(1.0);
        if self.guide.is_some() {
            let pucker = |p: &DVec2| {
                let (upper, lower, u) = edges(p.x);
                let side = smoothstep(u.abs());
                let off = p.y - f64::midpoint(upper, lower);
                dvec2(
                    centre + (p.x - centre) * funnel_width(side, value, gate),
                    p.y + strength * gate * (0.12 - 0.44 * side) * off,
                )
            };
            return points.iter().map(pucker).collect();
        }
        let narrow = 1.0 - 0.42 * (value - 1.0).max(0.0) * gate;
        let (upper, lower, _) = edges(centre);
        let radius = ((lower - upper) * 1.45).min(self.funnel_limit()) / 2.0;
        let [left, right] = [self.hole.x0, self.hole.x1].map(|x| edges(x).0);
        let pucker = |p: &DVec2| {
            let (upper, lower, u) = edges(p.x);
            let line = left + (right - left) * f64::midpoint(u, 1.0).clamp(0.0, 1.0);
            let arch = radius * (1.0 - u * u).max(0.0).sqrt();
            let target = transfer_y(p.y, (upper, lower), (line - arch, line + arch));
            let weight = strength * smoothstep((1.2 - u.abs()) / 0.2);
            dvec2(
                centre + (p.x - centre) * (1.0 - 0.18 * weight) * narrow,
                p.y + weight * (target - p.y),
            )
        };
        points.iter().map(pucker).collect()
    }

    fn lower_lip(&self, points: &[DVec2], value: f64, opening: f64) -> Vec<DVec2> {
        let edges = self.neutral_edges(opening);
        let gate = smoothstep(opening / 0.18);
        let (pivot, _, _) = edges(self.hole.centre());
        let drop = LOWER_REACH * (1.0 - (1.0 - value).powf(LOWER_SLOPE / LOWER_REACH));
        let lowered = |p: &DVec2| {
            let shift = if value < 0.0 {
                LIP_LIFT * value * (p.y - pivot)
            } else {
                let (upper, lower, _) = edges(p.x);
                let weight = smoothstep((p.y - upper) / (lower - upper).max(1e-6));
                drop * self.hole.height() * weight
            };
            dvec2(p.x, p.y + shift * gate)
        };
        points.iter().map(lowered).collect()
    }

    fn interior_bounds(&self, opening: f64, form: f64, width: f64) -> [DVec2; 2] {
        let hole = &self.hole;
        let centre = hole.centre();
        let Some(guide) = &self.guide else {
            let (top, bottom, _) = hole.edges(centre);
            return [top, bottom].map(|y| pose(dvec2(centre, y), hole, form, opening));
        };
        let span = hole.span();
        let (_, upper, lower) = guide.mouth_bounds(opening, width, form);
        let line = hole.seam_y(centre) - span * guide[MouthName::Closed].upper[16];
        [upper, lower].map(|edge| dvec2(centre, line + span * edge[16]))
    }

    fn rig_interior<'a>(&'a self, part: &mut Part<'a>) {
        let hole = &self.hole;
        let layer = part.layer;
        let teeth = layer.tag == "mouth-teeth";
        let mut alpha = layer.alpha.data().iter();
        let painted = layer.opacity > 0.0 && alpha.any(|&alpha| alpha > COVER as f32);
        if self.guide.is_none() {
            let bounds = part.bounds(&self.roll);
            let xs = linspace(bounds.x0, bounds.x1, 65);
            let edges = |x| {
                let (top, bottom, _) = hole.edges(x);
                (top, bottom)
            };
            part.mesh = band_mesh(layer, &self.roll, &bounds, &xs, edges, [2, 8, 2]);
        }
        let [top, bottom] = self.interior_bounds(1.0, 0.0, 0.0);
        let gap = (bottom.y - top.y).max(1e-6);
        let mut interior = Interior {
            mouth: self,
            teeth,
            share: 0.5,
        };
        let region = layer.bbox(0.2).filter(|_| !teeth);
        if let Some(profile) = region.and_then(|region| {
            let region = self.roll.box_to_aligned(&region);
            expr::profile(layer, &self.roll, &region, hole.span() / 96.0, 0.2)
        }) {
            let tip = profile.top_at(hole.centre());
            interior.share = ((bottom.y - tip) / gap).clamp(0.0, 1.0);
        }

        let at = move |opening| interior.anchor(opening, 0.0, 0.0);
        let reference = at(1.0);
        part.deforms.push(self.deform(speech(), move |points, v| {
            let (anchor, size) = (interior.anchor(v[1], v[0], 0.0), self.size(v[1]));
            let moved = points.iter().map(|&p| anchor + (p - reference) * size);
            moved.collect()
        }));
        if let Some(guide) = &self.guide {
            part.deforms.push(self.deform(wide(), move |points, v| {
                let shift = interior.anchor(v[1], 0.0, v[0]) - at(v[1]);
                let widen = self.widen(guide, v[0], v[1], self.size(v[1]));
                points.iter().map(|&p| p + widen(p) + shift).collect()
            }));
        }
        part.deforms.push(self.shift(self.funnel_axes(), move |v| {
            self.funnel(&[at(v[1])], v[0], v[1])[0] - at(v[1])
        }));
        if !teeth {
            let axes = with_opening(&LOWER, &LOWER_KEYS);
            part.deforms.push(self.shift(axes, move |v| {
                self.lower_lip(&[at(v[1])], v[0], v[1])[0] - at(v[1])
            }));
        }
        if teeth && painted {
            let lift = move |v: &[f64]| dvec2(0.0, -v[0] * gap * 0.28);
            part.deforms
                .push(self.shift([Axis::new(&TEETH, ENDS)], lift));
        } else if painted {
            let axes = [Axis::new(&OPEN, [0.0, 1.0]), Axis::new(&TONGUE, ENDS)];
            part.deforms.push(self.shift(axes, move |v| {
                let reach = if v[1] < 0.0 { 0.8 } else { 0.2 };
                dvec2(0.0, -gap * reach * v[0] * v[1])
            }));
        }
        part.fades.push(appear(0.06));
    }

    fn size(&self, opening: f64) -> f64 {
        self.guide.as_ref().map_or(1.0, |guide| {
            guide.mouth_bounds(opening, 0.0, 0.0).0 / guide[MouthName::Open].width
        })
    }

    fn widen(
        &self,
        guide: &MouthGuide,
        width: f64,
        opening: f64,
        size: f64,
    ) -> impl Fn(DVec2) -> DVec2 + use<> {
        let shown = guide.mouth_bounds(opening, 0.0, 0.0).0;
        let shown = shown.min(guide[MouthName::Open].width * size);
        let target = guide.mouth_bounds(opening, width.signum(), 0.0).0;
        let scale = size * width.abs() * (target / shown - 1.0);
        let centre = self.hole.centre();
        move |p| dvec2((p.x - centre) * scale, 0.0)
    }

    fn tongue_tip<'a>(&'a self, part: &mut Part<'a>) {
        let centre = self.hole.centre();
        let [top, bottom] = self.interior_bounds(1.0, 0.0, 0.0);
        let gap = bottom.y - top.y;
        let height = gap * 1.05;
        let root = bottom.y - height / 2.0;
        let axes = [
            Axis::new(&OPEN, OPEN_KEYS),
            Axis::new(&TONGUE, [0.0, 0.2, 0.21, 0.29, 0.55, 1.0]),
        ];
        part.deforms.push(self.deform(axes, move |points, v| {
            let edges = self.neutral_edges(v[0]);
            let gate = (v[0] / 0.2).min(1.0);
            let out = ((v[1] - 0.2) / 0.8).max(0.0);
            let project = |p: &DVec2| {
                let x = centre + (p.x - centre) * (0.9 + 0.1 * v[1]) * gate;
                let (upper, lower, _) = edges(x);
                let start = lower - 0.65 * (lower - upper);
                let tuck = 0.015 * (lower - upper) * (1.0 - out);
                let end = lower + gap * 0.5 * out * gate - tuck;
                dvec2(x, start + (p.y - root) / height * (end - start))
            };
            points.iter().map(project).collect()
        }));
        let lower = move |opening, form, width| self.interior_bounds(opening, form, width)[1];
        part.deforms.push(self.shift(speech(), move |v| {
            lower(v[1], v[0], 0.0) - lower(v[1], 0.0, 0.0)
        }));
        if let Some(guide) = &self.guide {
            part.deforms.push(self.deform(wide(), move |points, v| {
                let shift = lower(v[1], 0.0, v[0]) - lower(v[1], 0.0, 0.0);
                let widen = self.widen(guide, v[0], v[1], 1.0);
                points.iter().map(|&p| p + widen(p) + shift).collect()
            }));
        }
        let axes = [
            Axis::new(&OPEN, [0.0, 0.02, 1.0]),
            Axis::new(&TONGUE, [0.0, 0.1, 0.2, 1.0]),
        ];
        part.fades.push(Fade::new(axes, |v| {
            (v[0] / 0.02).min(1.0) * smoothstep(v[1] / 0.2)
        }));
    }

    fn columns(&self, edge_error: f64) -> Vec<f64> {
        let hole = &self.hole;
        let span = hole.span();
        let x = linspace(hole.x0, hole.x1, 129);
        let edges = [Lip::Upper, Lip::Lower];
        let flat = |xs: &[f64]| xs.iter().map(|&x| dvec2(x, 0.0)).collect();
        let along = |xs: &[f64], lip| -> Vec<DVec2> {
            xs.iter().map(|&x| dvec2(x, hole.edge(x, lip))).collect()
        };
        let mut curves: Vec<Vec<DVec2>> = vec![flat(&x)];
        let forms: &[f64] = if self.drawn.is_some() { &[0.0] } else { &ENDS };
        for edge in edges.map(|lip| along(&x, lip)) {
            for &form in forms {
                for opening in OPEN_KEYS {
                    curves.push(edge.iter().map(|&p| pose(p, hole, form, opening)).collect());
                }
            }
        }
        for shape in self.drawn.iter().flat_map(|drawn| &drawn.shapes) {
            for edge in [&shape.upper, &shape.lower] {
                let edge = Curve::new(edge);
                let y = |x: f64| span * edge.at((x - hole.x0) / span);
                curves.push(x.iter().map(|&x| dvec2(x, y(x))).collect());
            }
        }
        let [upper, lower] = edges.map(|lip| along(hole.xs(), lip));
        let outline = [flat(hole.xs()), upper, lower];
        let knots = [0.0, 0.04, 0.125, 0.5, 0.875, 0.96, 1.0];
        let mut columns: Vec<f64> = knots.iter().map(|u| hole.x0 + span * u).collect();
        columns.extend(curve_indices(&curves, 0.12).into_iter().map(|i| x[i]));
        let kept = curve_indices(&outline, edge_error).into_iter();
        columns.extend(kept.map(|i| hole.xs()[i]));
        columns
    }

    fn rim_mesh(
        &self,
        part: &Part<'_>,
        bounds: &Rect,
        xs: &[f64],
        line: f64,
        skirt: &Skirt,
    ) -> PartMesh {
        let hole = &self.hole;
        let held = |y: f64| y.max(bounds.y0).min(bounds.y1);
        let mut ys = vec![Vec::new(); 7];
        for &x in xs {
            let (top, bottom, _) = hole.edges(x);
            let u = (x - hole.x0) / hole.span();
            let [over, under] = [Lip::Upper, Lip::Lower].map(|lip| skirt.painted(hole, u, lip));
            let (above, below) = (held(top - over), held(bottom + under));
            let [top, bottom] = [top, bottom].map(held);
            let depth = line.min((bottom - top) / 3.0);
            let middle = f64::midpoint(top, bottom);
            let column = [
                above,
                top,
                top + depth,
                middle,
                bottom - depth,
                bottom,
                below,
            ];
            for (row, y) in ys.iter_mut().zip(column) {
                row.push(y);
            }
        }
        row_mesh(part.layer, &self.roll, xs, &ys)
    }

    fn rig_lip<'a>(&'a self, part: &mut Part<'a>, columns: &[f64]) {
        let hole = &self.hole;
        let layer = part.layer;
        let bounds = part.bounds(&self.roll);
        let xs = columns_within(&bounds, columns);
        let lip = self.guide.as_ref().and_then(|_| match &*layer.tag {
            "mouth-upper" => Some(Lip::Upper),
            "mouth-lower" => Some(Lip::Lower),
            _ => None,
        });
        let meets = layer.tag == CONTACT;
        let field = move |p: DVec2, form: f64, opening: f64| match lip {
            Some(lip) => closed_lip(p, hole, opening, lip),
            None if meets => contact(p, hole, form, opening),
            None => pose(p, hole, form, opening),
        };
        let edges = |x| {
            let (top, bottom, seam) = hole.edges(x);
            if lip.is_some() {
                (seam, seam)
            } else {
                (top, bottom)
            }
        };
        let rows = if lip.is_some() { [1, 0, 1] } else { [1, 1, 1] };
        match &self.guide {
            None => {
                part.deforms.push(self.deform(speech(), move |points, v| {
                    points.iter().map(|&p| field(p, v[0], v[1])).collect()
                }));
                part.mesh = band_mesh(layer, &self.roll, &bounds, &xs, edges, rows);
            }
            Some(guide) => {
                let posed = move |points: &[DVec2], opening, width, form| {
                    let closed: Vec<DVec2> =
                        points.iter().map(|&p| field(p, 0.0, opening)).collect();
                    guide.mouth_pose(&closed, hole, opening, width, form, lip)
                };
                let skirt = self.skirt.as_ref().filter(|_| layer.tag == "mouth-rim");
                let drawn = move |points: &[DVec2], opening, width, form| match skirt {
                    Some(skirt) => {
                        let posed = |edges: &[DVec2]| posed(edges, opening, width, form);
                        painted_rim(points, hole, skirt, posed)
                    }
                    None => posed(points, opening, width, form),
                };
                let spoken = self.deform(speech(), move |points, v| drawn(points, v[1], 0.0, v[0]));
                let widened = self.deform(wide(), move |points, v| {
                    let wide = drawn(points, v[1], v[0], 0.0);
                    let still = drawn(points, v[1], 0.0, 0.0);
                    let pairs = wide.iter().zip(&still).zip(points);
                    pairs.map(|((wide, still), p)| p + wide - still).collect()
                });
                if let Some(skirt) = skirt {
                    let line = guide.art.line_width * hole.span() / guide.art.reference_width;
                    part.mesh = self.rim_mesh(part, &bounds, &xs, line, skirt);
                    part.deforms.extend([widened, spoken]);
                } else {
                    part.mesh = band_mesh(layer, &self.roll, &bounds, &xs, edges, rows);
                    part.deforms.extend([spoken, widened]);
                }
            }
        }
        match &*layer.tag {
            "mouth-cavity" => part.fades.push(appear(0.06)),
            "mouth-under-shadow" => part
                .fades
                .push(Fade::new([Axis::new(&OPEN, [0.0, 0.25, 1.0])], |v| {
                    0.75 + 0.25 * (v[0] / 0.25).min(1.0)
                })),
            "mouth-rim" if self.guide.is_some() => part.fades.push(appear(RIM_FADE)),
            "mouth-rim" => part.fades.push(appear(0.25)),
            _ => {}
        }
    }

    #[must_use]
    pub fn rig<'a>(&'a self, members: Vec<Part<'a>>) -> Group<'a> {
        let texels = members.iter().map(|p| p.layer.texels_per_unit());
        let finest = texels.map(DVec2::max_element).fold(0.0, f64::max);
        let columns = self.columns(0.5 / finest);
        let highest = members.iter().map(|p| p.layer.rank).max().unwrap_or(0);
        let sticks_out = members.iter().any(|p| p.layer.tag == TONGUE_FRONT);
        let (mut lips, mut interiors, mut front) = (Vec::new(), Vec::new(), None);
        for mut part in members {
            let above = match &*part.layer.name {
                "mouth-teeth" => Some(0.1),
                "mouth-rim" => Some(0.2),
                "mouth-upper" => Some(0.3),
                _ => None,
            };
            part.draw_rank = above
                .filter(|_| sticks_out)
                .map(|above| highest as f64 + above);
            match &*part.layer.tag {
                "mouth-teeth" | "mouth-tongue" => {
                    self.rig_interior(&mut part);
                    interiors.push(part.into());
                }
                TONGUE_FRONT => {
                    self.tongue_tip(&mut part);
                    front.get_or_insert_with(|| part.into());
                }
                _ => {
                    self.rig_lip(&mut part, &columns);
                    lips.push(part.into());
                }
            }
        }
        lips.extend(front);
        self.group(&columns, lips, interiors)
    }

    fn group<'a>(
        &'a self,
        columns: &[f64],
        lips: Vec<Node<'a>>,
        interiors: Vec<Node<'a>>,
    ) -> Group<'a> {
        let hole = &self.hole;
        let centre = hole.centre();
        let mut guides = Vec::new();
        for opening in self.funnel_open_keys() {
            let guide = self.guide.as_ref();
            let scale = guide.map_or(1.0, |guide| guide.mouth_bounds(opening, 0.0, 0.0).0);
            let edges = self.neutral_edges(opening);
            for x in columns.iter().map(|x| centre + (x - centre) * scale) {
                let (top, bottom, _) = edges(x);
                guides.extend([top, bottom].map(|y| {
                    let p = self.roll.to_canvas(dvec2(x, y)) * 4.0;
                    p.map(f64::round_ties_even) / 4.0
                }));
            }
        }
        let funnel = self.deform(self.funnel_axes(), |points, v| {
            self.funnel(points, v[0], v[1])
        });
        let rounded = Group {
            guide_points: Some(guides),
            mesh_error: Some(0.03),
            ..Group::new("Mouth Funnel", [funnel], (6, 3), lips)
        };
        let axes = with_opening(&LOWER, &LOWER_KEYS);
        let lower = self.deform(axes, |points, v| self.lower_lip(points, v[0], v[1]));
        let lowered = Group::new("Lower Lip", [lower], (8, 4), vec![rounded.into()]);
        let axes = [Axis::new(&WIDTH, ENDS), Axis::new(&PRESS, ENDS)];
        let shaped = self.deform(axes, |points, v| {
            let width = if self.guide.is_some() { 0.0 } else { v[0] };
            let shaped = points.iter().map(|&p| shape(p, hole, width, v[1]));
            shaped.collect()
        });
        let painted = Group::new("Mouth Shape", [shaped], (2, 2), vec![lowered.into()]);
        let speaking = self.deform([Axis::new(&SPEECH_WEIGHT, [0.0, 1.0])], move |points, v| {
            let narrow = |p: &DVec2| dvec2(p.x - 0.15 * v[0] * (p.x - centre), p.y);
            points.iter().map(narrow).collect()
        });
        let mut children = vec![painted.into()];
        children.extend(interiors);
        Group::new("Mouth Rig", [speaking], (1, 1), children)
    }
}

#[derive(Debug, Clone, Copy)]
struct Interior<'a> {
    mouth: &'a Mouth,
    teeth: bool,
    share: f64,
}

impl Interior<'_> {
    fn anchor(&self, opening: f64, form: f64, width: f64) -> DVec2 {
        let [upper, lower] = self.mouth.interior_bounds(opening, form, width);
        if !self.teeth {
            let up = self.share * smoothstep((opening - 0.12) / 0.3);
            return lower - (lower - upper) * up;
        }
        let guide = self.mouth.guide.as_ref();
        guide.map_or(upper, |guide| {
            upper + (lower - upper) * guide.tooth_fraction(opening, width)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::expression_guides::tests::{guide, hole};
    use super::super::frame::{measure, tests::portrait};
    use super::super::layers::Layer;
    use super::super::parts::{Detail, mesh};
    use super::*;
    use crate::grid::Rgba8;

    #[test]
    fn both_lips_meet_on_the_seam_when_the_mouth_is_closed() {
        let hole = hole();
        for i in 1..20 {
            let x = f64::from(i);
            let (top, bottom, _) = hole.edges(x);
            let upper = pose(dvec2(x, top), &hole, 0.0, 0.0);
            let lower = pose(dvec2(x, bottom), &hole, 0.0, 0.0);
            assert!(upper.distance(lower) < 1e-6, "{upper} {lower}");
        }
    }

    #[test]
    fn a_resting_funnel_keeps_its_width_and_a_full_one_narrows() {
        assert_eq!(funnel_width(1.0, 0.0, 1.0), 1.0);
        assert!(funnel_width(1.0, 1.0, 1.0) < 0.7);
        assert!(funnel_width(1.0, 2.0, 1.0) < funnel_width(1.0, 1.0, 1.0));
    }

    #[test]
    fn the_paint_around_a_steep_outline_ends_at_its_reach() {
        let hole = hole();
        let mut guide = guide();
        guide.art.reference_width = 100.0;
        guide.art.open_corners = [DVec2::ZERO, 100.0 * DVec2::X];
        let skirt = Skirt::new(&hole, &guide);
        let x = hole.x0 + 0.01 * hole.span();
        let (top, ..) = hole.edges(x);
        let steep = |edges: &[DVec2]| -> Vec<DVec2> {
            let tall = |p: &DVec2| dvec2(p.x, p.y + 40.0 * (p.x - x));
            edges.iter().map(tall).collect()
        };
        let far = skirt.painted(&hole, 0.01, Lip::Upper);
        let moved = painted_rim(&[dvec2(x, top), dvec2(x, top - far)], &hole, &skirt, steep);
        let edge = |u: f64| {
            let x = hole.x0 + u * hole.span();
            dvec2(x, hole.edge(x, Lip::Upper))
        };
        let outline = steep(&Skirt::steps().map(edge).collect::<Vec<_>>());
        let gaps = outline.iter().map(|q| q.distance(moved[1]));
        let gap = gaps.fold(f64::INFINITY, f64::min);
        let over = gap - skirt.reach();
        assert!(moved[1].y < moved[0].y, "{moved:?}");
        assert!((-1e-9..=1.0 / DENSITY + 1e-9).contains(&over), "{over}");
    }

    #[test]
    fn every_mouth_deform_is_finite_with_and_without_a_guide() {
        let roll = measure(&portrait()).unwrap().roll;
        let names = [
            "mouth-cavity",
            "mouth-teeth",
            "mouth-tongue",
            "mouth-rim",
            "mouth-upper",
        ];
        let layers = names.map(|name| {
            let image = Rgba8::new(40, 80, [120, 40, 40, 255]);
            Layer::new(name, [-10.0, 40.0, 40.0, 20.0], image)
        });
        let seam = [dvec2(0.0, 50.0), dvec2(20.0, 50.0)];
        let flat = Hole::new(vec![0.0, 20.0], vec![50.0; 2], vec![50.0; 2], seam);
        for (hole, guide) in [
            (hole(), None),
            (hole(), Some(guide())),
            (flat.clone(), None),
            (flat, Some(guide())),
        ] {
            let mouth = Mouth::new(roll, hole, guide);
            let parts = layers
                .iter()
                .map(|l| Part::new(l, mesh(l, Detail::Feature, None)));
            let group = mouth.rig(parts.collect());
            let mut pending = vec![&group];
            let mut checked = 0;
            while let Some(group) = pending.pop() {
                for child in &group.children {
                    match child {
                        Node::Group(group) => pending.push(group),
                        Node::Part(part) => {
                            for deform in &part.deforms {
                                let ends = [0, usize::MAX].map(|at| {
                                    let keys = deform.axes.iter().map(|axis| &axis.keys);
                                    keys.map(|k| k[at.min(k.len() - 1)]).collect::<Vec<_>>()
                                });
                                for values in ends {
                                    let moved = (deform.field)(&part.mesh.verts, &values);
                                    assert!(moved.iter().all(|p| p.is_finite()));
                                    checked += 1;
                                }
                            }
                        }
                        Node::Sensor(_) => {}
                    }
                }
            }
            assert!(checked > 4);
        }
    }
}

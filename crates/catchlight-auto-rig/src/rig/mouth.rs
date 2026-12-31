use std::f64::consts::{PI, TAU};
use std::sync::Arc;

use glam::{DVec2, dvec2};

use super::expr::{self, Curve, Hole, Lip, mouth_expression_strength};
use super::expression_art::{RIM_LOWER, RIM_UNDER_TONGUE, rim_reach};
use super::expression_guides::{MouthGuide, MouthName, transfer_y};
use super::frame::Roll;
use super::layers::Layer;
use super::meshing::curve_indices;
use super::mouth_art::{CONTACT, DENSITY, TONGUE_FRONT, guides_within_reach};
use super::mouth_ribbon::{Ribbon, lip_at, turn};
use super::parts::{COVER, PartMesh, band_mesh, columns_within};
use super::tree::{Axis, Deform, Fade, Group, Node, Param, Part};
use crate::ops::math::{linspace, smoothstep};

pub const OPEN: Param = Param::new("mouth_open", 0.0, 1.0, 0.0);
pub const FORM: Param = Param::new("mouth_smile", -1.0, 1.0, 0.0);
const WIDTH: Param = Param::new("mouth_width", -1.0, 1.0, 0.0);
const SPEECH_WEIGHT: Param = Param::new("speech_weight", 0.0, 1.0, 0.0);
const PRESS: Param = Param::new("mouth_press", -1.0, 1.0, 0.0);
const TEETH: Param = Param::new("teeth_upper_raise", -1.0, 1.0, 0.0);
const FUNNEL: Param = Param::new("mouth_funnel", 0.0, 2.0, 0.0);
const LOWER: Param = Param::new("lip_lower_drop", -1.0, 1.0, 0.0);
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
const TIP: f64 = 1.0 / 256.0;
const TIPS: [f64; 5] = [0.04, 0.08, 0.16, 0.32, 0.64];
const OVER: f64 = 1.5 / DENSITY;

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
    posed_lip(p, hole, 0.0, opening, lip)
}

fn posed_lip(p: DVec2, hole: &Hole, form: f64, opening: f64, lip: Lip) -> DVec2 {
    let x = p.x.clamp(hole.x0, hole.x1);
    let edge = dvec2(x, hole.edge(x, lip));
    p + pose(edge, hole, form, opening) - dvec2(x, hole.seam_y(x))
}

// Spread the paint along the lower edge before fitting the drawn
// contour. Pin the corners and keep the lip full when it puckers.
fn stretch_lip(p: DVec2, hole: &Hole, opening: f64, width: f64) -> DVec2 {
    let depth = p.y - hole.seam_y(p.x);
    let tension = smoothstep(opening / 0.4) * (1.0 + width.min(0.0));
    if depth <= 0.0 || tension == 0.0 {
        return p;
    }
    let u = across(p.x, hole);
    let along = (1.0 - u * u).max(0.0).powi(2);
    // The shadow below the lip lifts with it but keeps its own thickness.
    let distance = depth / hole.span();
    let lip = smoothstep(distance / 0.035) * smoothstep((0.20 - distance) / 0.11);
    let x = p.x + (p.x - hole.centre()) * 0.85 * tension * along * lip;
    let lift = 0.5 * tension * along * depth.min(0.11 * hole.span());
    dvec2(x, hole.seam_y(x) + depth - lift)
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

// A sharp change of scale at the round drawing's width kinks the
// corners of an O. Ease into compression over the width of the pucker.
pub(super) fn puckered_width(width: f64, round: f64, value: f64, gate: f64) -> f64 {
    let outside = (width - 0.75 * round).max(0.0).powi(2);
    let mix = outside / (outside + round.powi(2)).max(1e-12);
    width * (1.0 - mix * (1.0 - funnel_width(1.0, value, gate)))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mouth {
    roll: Roll,
    pub hole: Hole,
    drawn: Option<MouthGuide>,
    guide: Option<MouthGuide>,
}

impl Mouth {
    #[must_use]
    pub fn new(roll: Roll, hole: Hole, drawn: Option<MouthGuide>) -> Self {
        Self {
            roll,
            guide: drawn
                .as_ref()
                .map(|drawn| guides_within_reach(drawn, &hole)),
            hole,
            drawn,
        }
    }

    /// The art it speaks by.
    #[must_use]
    pub const fn drawn(&self) -> Option<&MouthGuide> {
        self.drawn.as_ref()
    }

    fn deform<'a>(
        &self,
        axes: impl Into<Vec<Axis>>,
        field: impl Fn(&[DVec2], &[f64]) -> Vec<DVec2> + Send + Sync + 'a,
    ) -> Deform<'a> {
        Deform::aligned(self.roll, axes, field)
    }

    fn shift<'a>(
        &self,
        axes: impl Into<Vec<Axis>>,
        shift: impl Fn(&[f64]) -> DVec2 + Send + Sync + 'a,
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
            let edges = [upper, lower].map(|edge| Curve::new(&edge));
            (guide.level(hole, opening), scale, edges)
        });
        move |x| {
            let Some((level, scale, edges)) = &drawn else {
                let (top, bottom, _) = hole.edges(x);
                let [top, bottom] = [top, bottom].map(|y| pose(dvec2(x, y), hole, 0.0, opening).y);
                return (top, bottom, across(x, hole));
            };
            let span = hole.span();
            let u = 0.5 + (x - hole.centre()) / (span * scale);
            let level = level(hole.x0 + u * span);
            let [top, bottom] = edges.each_ref().map(|edge| level + span * edge.at(u));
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
        if let Some(guide) = &self.guide {
            let round = guide[MouthName::Round].width;
            // The lips pucker; the paint beyond them, such as a drawn shadow
            // under the lower lip, eases back to rest instead of being drawn
            // into a point.
            let (upper, lower, _) = edges(centre);
            let lips = ((lower - upper) / 2.0).max(self.hole.span() * 0.08);
            let pucker = |p: &DVec2| {
                let (upper, lower, u) = edges(p.x);
                let side = smoothstep(u.abs());
                let off = p.y - f64::midpoint(upper, lower);
                let near = 1.0 - smoothstep((off.abs() / lips - 1.0) / 2.0);
                let width = 2.0 * (p.x - centre).abs() / self.hole.span();
                let target = puckered_width(width, round, value, gate);
                let shift = (target - width) * self.hole.span() * 0.5 * (p.x - centre).signum();
                dvec2(
                    p.x + shift * near,
                    p.y - strength * gate * 0.12 * side * off * near,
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
        let level = guide.level(hole, opening)(centre);
        [upper, lower].map(|edge| dvec2(centre, level + span * edge[16]))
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
        part.fades.push(appear(0.06));
        // Teeth can recede under the lip, but their painted proportions
        // must survive any combination of speech and expression controls.
        if teeth {
            part.deforms.push(self.shift(speech(), move |v| {
                interior.anchor(v[1], v[0], 0.0) - reference
            }));
            if self.guide.is_some() {
                part.deforms
                    .push(self.shift(wide(), move |v| interior.anchor(v[1], 0.0, v[0]) - at(v[1])));
            }
            part.deforms.push(self.shift(self.funnel_axes(), move |v| {
                -DVec2::Y * gap * 0.28 * smoothstep(v[0] / 2.0) * smoothstep(v[1] / 0.18)
            }));
            if painted {
                let lift = move |v: &[f64]| dvec2(0.0, -v[0] * gap * 0.28);
                part.deforms
                    .push(self.shift([Axis::new(&TEETH, ENDS)], lift));
            }
            return;
        }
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
        let axes = with_opening(&LOWER, &LOWER_KEYS);
        part.deforms.push(self.shift(axes, move |v| {
            self.lower_lip(&[at(v[1])], v[0], v[1])[0] - at(v[1])
        }));
        if painted {
            let axes = [Axis::new(&OPEN, [0.0, 1.0]), Axis::new(&TONGUE, ENDS)];
            part.deforms.push(self.shift(axes, move |v| {
                let reach = if v[1] < 0.0 { 0.8 } else { 0.2 };
                dvec2(0.0, -gap * reach * v[0] * v[1])
            }));
        }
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

    // Where along the mouth the paint of a drawn outline gets its vertices:
    // on the shared columns, and ever closer towards each corner, where an
    // open mouth's outline turns fastest.
    fn stations(&self, columns: &[f64]) -> Vec<f64> {
        let hole = &self.hole;
        let along = |x: &f64| (x - hole.x0) / hole.span();
        let tips = TIPS.map(|over| 0.5 - 0.5 * over.cos());
        let mut us: Vec<f64> = columns.iter().map(along).collect();
        us.extend(tips.iter().flat_map(|u| [*u, 1.0 - u]));
        us.retain(|u| (1e-9..=1.0 - 1e-9).contains(u));
        us.sort_by(f64::total_cmp);
        us.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        us
    }

    fn rim(
        &self,
        drawn: &MouthGuide,
        fitted: DVec2,
        columns: &[f64],
        under_tongue: bool,
    ) -> Ribbon {
        let hole = &self.hole;
        let shape = &drawn[MouthName::Open];
        let curves = [&shape.upper, &shape.lower].map(|edge| Curve::new(edge));
        let gap = |u: f64| curves[1].at(u) - curves[0].at(u);
        let size = hole.span() * fitted * dvec2(shape.width, 1.0);
        let [left, right] = hole.seam;
        let outline = |turn: f64| {
            let (lip, u) = lip_at(turn);
            let line = left.y + u * (right.y - left.y);
            let depth = curves[usize::from(lip == Lip::Lower)].at(u);
            dvec2(hole.centre() + (u - 0.5) * size.x, line + size.y * depth)
        };
        // The outline's ink is shown as thin as the hole held it before the
        // mouth opened.
        let thin = |u: f64| {
            let u = u.clamp(TIP, 1.0 - TIP);
            let (top, bottom, _) = hole.edges(hole.x0 + u * hole.span());
            (bottom - top) / (hole.span() * gap(u)).max(1e-9)
        };
        let reach = rim_reach(&drawn.art);
        let [skirt, ink] = reach.map(|painted| painted * size.y / drawn.art.reference_width);
        // At a corner the ink lies beside the outline, where a round mouth has
        // room for it and a pointed one has not.
        let beside = (ink / size.x).min(0.5);
        let room = |u: f64| size.y * gap(u.clamp(beside, 1.0 - beside)) / 3.0;
        let out = |row: usize, turn: f64| {
            let u = lip_at(turn).1;
            let painted = [skirt, 0.0, -ink.min(room(u))][row];
            let shown = if row == 2 { thin(u) } else { 1.0 };
            [painted, shown * painted / fitted.y]
        };
        let [from, to] = drawn.art.open_corners;
        let lap = (reach[0] + 1.5) / (to.x - from.x);
        let cut = (1.0 - RIM_UNDER_TONGUE) / 2.0;
        let stations = self.stations(columns);
        let between = |from: f64, to: f64| {
            let inside = stations
                .iter()
                .copied()
                .filter(move |&u| from < u && u < to);
            inside.chain([from, to])
        };
        let under = |u: f64| turn(u, Lip::Lower);
        let mut turns: Vec<f64> = if under_tongue {
            between(cut - lap, 1.0 - cut + lap).map(under).collect()
        } else {
            let left = between(0.0, cut + lap).map(|u| under(u) - TAU);
            let right = between(1.0 - cut - lap, 1.0).map(under);
            let over = between(0.0, 1.0).map(|u| turn(u, Lip::Upper));
            over.chain(left).chain(right).collect()
        };
        turns.sort_by(f64::total_cmp);
        turns.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        Ribbon::new(&turns, 3, outline, out)
    }

    // The cavity reaches out under the rim, whose paint is its visible edge.
    fn cavity(&self, columns: &[f64]) -> Ribbon {
        let hole = &self.hole;
        let outline = |turn: f64| {
            let (lip, u) = lip_at(turn);
            let x = hole.x0 + u * hole.span();
            dvec2(x, hole.edge(x, lip))
        };
        let stations = self.stations(columns);
        let upper = stations.iter().map(|&u| turn(u, Lip::Upper));
        let lower = stations.iter().rev().map(|&u| turn(u, Lip::Lower));
        let mut turns = vec![0.0];
        turns.extend(upper.chain([PI]).chain(lower));
        Ribbon::new(&turns, 2, outline, |row, _| [[OVER, 0.0][row]; 2]).filled()
    }

    fn rig_lip<'a>(&'a self, part: &mut Part<'a>, columns: &[f64]) {
        let (hole, layer) = (&self.hole, part.layer);
        let lip = match &*layer.tag {
            "mouth-upper" => Some(Lip::Upper),
            "mouth-lower" => Some(Lip::Lower),
            _ => None,
        }
        .filter(|_| self.guide.is_some());
        let meets = layer.tag == CONTACT;
        let field = move |p: DVec2, form: f64, opening: f64| match lip {
            Some(lip) => posed_lip(p, hole, form, opening, lip),
            None if meets => contact(p, hole, form, opening),
            None => pose(p, hole, form, opening),
        };
        let mut ribbon = None;
        if let Some(guide) = &self.guide {
            ribbon = self.ribbon(guide, layer, columns).map(Arc::new);
            let closed = move |p: DVec2, opening: f64, width: f64| {
                let p = if lip == Some(Lip::Lower) {
                    stretch_lip(p, hole, opening, width)
                } else {
                    p
                };
                field(p, 0.0, opening)
            };
            let [spoken, widened] = self.guided(guide, ribbon.clone(), lip, closed);
            part.deforms.extend(if layer.tag == "mouth-rim" {
                [widened, spoken]
            } else {
                [spoken, widened]
            });
        } else {
            part.deforms.push(self.deform(speech(), move |points, v| {
                points.iter().map(|&p| field(p, v[0], v[1])).collect()
            }));
        }
        part.mesh = match ribbon {
            Some(ribbon) => ribbon.mesh(layer, &self.roll),
            None => self.band(part, columns, lip),
        };
        part.fades.extend(self.fade(&layer.tag));
    }

    /// The mesh of a piece that lies along the lips.
    fn band(&self, part: &Part<'_>, columns: &[f64], lip: Option<Lip>) -> PartMesh {
        let bounds = part.bounds(&self.roll);
        let edges = |x| {
            let (top, bottom, seam) = self.hole.edges(x);
            if lip.is_some() {
                (seam, seam)
            } else {
                (top, bottom)
            }
        };
        let rows = match lip {
            Some(Lip::Lower) if self.guide.is_some() => [1, 0, 8],
            Some(_) => [1, 0, 1],
            None => [1, 1, 1],
        };
        let xs = columns_within(&bounds, columns);
        band_mesh(part.layer, &self.roll, &bounds, &xs, edges, rows)
    }

    /// The drawn paint that a rim or a cavity shows instead of its own.
    fn ribbon(&self, guide: &MouthGuide, layer: &Layer, columns: &[f64]) -> Option<Ribbon> {
        let drawn = self.drawn.as_ref()?;
        match &*layer.tag {
            "mouth-rim" => {
                let fitted = guide[MouthName::Open].against(&drawn[MouthName::Open]);
                Some(self.rim(drawn, fitted, columns, layer.name == RIM_LOWER))
            }
            "mouth-cavity" => Some(self.cavity(columns)),
            _ => None,
        }
    }

    /// How a piece takes on the drawn shapes as the mouth speaks and as it
    /// widens. `closed` says where its points go before that.
    fn guided<'a>(
        &'a self,
        guide: &'a MouthGuide,
        ribbon: Option<Arc<Ribbon>>,
        lip: Option<Lip>,
        closed: impl Fn(DVec2, f64, f64) -> DVec2 + Copy + Send + Sync + 'a,
    ) -> [Deform<'a>; 2] {
        let hole = &self.hole;
        let drawn = move |points: &[DVec2], opening, width, form| {
            let posed = |points: &[DVec2]| {
                let closed = points.iter().map(|&p| closed(p, opening, width));
                let closed: Vec<DVec2> = closed.collect();
                guide.mouth_pose(&closed, hole, opening, width, form, lip)
            };
            match &ribbon {
                Some(ribbon) => ribbon.posed(points, hole, posed),
                None => posed(points),
            }
        };
        let still = drawn.clone();
        [
            self.deform(speech(), move |points, v| still(points, v[1], 0.0, v[0])),
            self.deform(wide(), move |points, v| {
                let wide = drawn(points, v[1], v[0], 0.0);
                let still = drawn(points, v[1], 0.0, 0.0);
                let pairs = wide.iter().zip(&still).zip(points);
                pairs.map(|((wide, still), p)| p + wide - still).collect()
            }),
        ]
    }

    /// How a piece comes or goes as the mouth opens.
    fn fade<'a>(&self, tag: &str) -> Option<Fade<'a>> {
        let guided = self.guide.is_some();
        match tag {
            "mouth-cavity" => Some(appear(0.06)),
            "mouth-under-shadow" => {
                let axis = Axis::new(&OPEN, [0.0, 0.25, 1.0]);
                Some(Fade::new([axis], |v| 0.75 + 0.25 * (v[0] / 0.25).min(1.0)))
            }
            // Fade the closed seam as the upper rim comes in, keeping the
            // lower lip with its gloss and the shadow beneath it.
            "mouth-upper" if guided => {
                let axis = Axis::new(&OPEN, [0.0, 0.08, 0.2, 0.35, 1.0]);
                Some(Fade::new([axis], |v| 1.0 - smoothstep(v[0] / 0.35)))
            }
            "mouth-rim" => Some(appear(if guided { RIM_FADE } else { 0.25 })),
            _ => None,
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
        let mut teeth = Vec::new();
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
                    if part.layer.tag == "mouth-teeth" {
                        teeth.push(part.into());
                    } else {
                        interiors.push(part.into());
                    }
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
        let speech = self.group(&columns, lips, interiors);
        if teeth.is_empty() {
            return speech;
        }
        let row = Group::new("Tooth Row", [], Group::TRIANGLE, teeth);
        Group::new("Mouth Parts", [], (1, 1), vec![speech.into(), row.into()])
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
    fn a_pucker_rounds_the_lips_and_leaves_paint_well_below_them() {
        let roll = measure(&portrait()).unwrap().roll;
        let mouth = Mouth::new(roll, hole(), Some(guide()));
        let (upper, lower, _) = mouth.neutral_edges(1.0)(10.0);
        let lip = dvec2(18.0, lower);
        let shadow = [
            dvec2(4.0, lower + 3.0 * (lower - upper)),
            dvec2(16.0, lower + 3.0 * (lower - upper)),
        ];
        let moved = mouth.funnel(&[lip, shadow[0], shadow[1]], 1.0, 1.0);
        assert!(moved[0].x < lip.x - 1.0, "{}", moved[0]);
        for (before, after) in shadow.iter().zip(&moved[1..]) {
            assert!(before.distance(*after) < 0.05, "{before} {after}");
        }
    }

    #[test]
    fn the_lower_lip_stretches_along_the_opening_but_stays_full_on_a_pucker() {
        use crate::rig::{compact, layers::Stack, material::bind, tree::flatten};
        use crate::rigmeasure::geometry;
        use catchlight_core::{Model, NodeId, ParamId};

        let roll = measure(&portrait()).unwrap().roll;
        let mouth = Mouth::new(roll, hole(), Some(guide()));
        let image = Rgba8::new(40, 80, [120, 40, 40, 255]);
        let lip = Layer::new("mouth-lower", [-10., 40., 40., 20.], image);
        let stack = Stack::new(dvec2(20., 100.), vec![lip]);
        let lip = &stack.layers[0];
        let part = Part::new(lip, mesh(lip, Detail::Feature));
        let rig = flatten(&mouth.rig(vec![part]), &stack).unwrap();
        let textures = vec![compact::png(&lip.image).unwrap()];
        let file = crate::clm::file(rig.structure().unwrap(), textures).unwrap();
        let model = Model::from_clm_file(&file).unwrap();
        let lower = NodeId::new("mouth-lower").unwrap();
        let rest = geometry(&model, &[], [&lower]).unwrap();
        let tris = crate::rigmeasure::mesh(&model, &lower).unwrap().tris;
        let paint = [
            DVec2::ZERO,
            dvec2(0., -2.),
            dvec2(-1., -2.),
            dvec2(1., -2.),
            dvec2(0., -5.),
            dvec2(0., -7.),
        ];
        let track = bind(&rest[&lower], &tris, &paint);
        let [opening, width] = ["mouth_open", "mouth_width"].map(|s| ParamId::new(s).unwrap());
        for (gap, wide) in [(0., 0.), (0.5, 0.), (1., 0.), (0.5, 1.), (0.3, -1.)] {
            let pose = geometry(&model, &[(&opening, gap), (&width, wide)], [&lower]).unwrap();
            let p = track.evaluate(&pose[&lower]);
            let depth = p[0].unwrap().y - p[1].unwrap().y;
            let spread = p[3].unwrap().x - p[2].unwrap().x;
            let shadow = p[4].unwrap().y - p[5].unwrap().y;
            assert!((shadow - 2.).abs() < 0.05, "{p:?}");
            if gap == 0. || wide < 0. {
                assert!((depth - 2.).abs() < 0.05, "{p:?}");
                assert!(
                    (spread - if gap == 0. { 2. } else { 1. }).abs() < 0.05,
                    "{p:?}"
                );
            } else {
                assert!((0.6..1.4).contains(&depth) && spread > 2.6, "{p:?}");
            }
        }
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
                .map(|l| Part::new(l, mesh(l, Detail::Feature)));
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
                    }
                }
            }
            assert!(checked > 4);
        }
    }
}

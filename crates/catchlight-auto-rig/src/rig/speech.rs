use catchlight_core::{Model, ModelError, ModelParam, NodeId, ParamId};
use catchlight_extension_expressions::{Expression, Expressions, Group, Setting};
use glam::{DVec2, dvec2};

use super::expr::Hole;
use super::expression_guides::{MouthGuide, MouthName};
use super::material::{Track, bind};
use super::mouth::{self, TONGUE_UP, puckered_width};
use super::mouth_art::guides_within_reach;
use crate::error::{Result, RigError};
use crate::ops::math::{arange, argmin, interp, linspace, round_to, smoothstep};
use crate::rigmeasure::{geometry, textured};

struct Viseme {
    name: &'static str,
    width: f64,
    height: f64,
    teeth: f64,
    funnel: f64,
    tongue: f64,
}

const fn viseme(name: &'static str, shape: [f64; 5]) -> Viseme {
    let [width, height, teeth, funnel, tongue] = shape;
    Viseme {
        name,
        width,
        height,
        teeth,
        funnel,
        tongue,
    }
}

const VISEMES: [Viseme; 20] = [
    viseme("ae", [0.98, 0.31, 0.03, 0.0, 0.0]),
    viseme("aa", [0.97, 0.32, 0.04, 0.0, 0.0]),
    viseme("ao", [0.38, 0.20, 0.0, 1.35, -0.18]),
    viseme("eh", [0.93, 0.20, 0.27, 0.0, 0.0]),
    viseme("er", [0.93, 0.17, 0.25, 0.0, 0.0]),
    viseme("iy", [0.81, 0.11, 0.48, 0.0, -0.35]),
    viseme("uw", [0.27, 0.12, 0.0, 1.9, -0.24]),
    viseme("ow", [0.67, 0.19, 0.0, 0.65, 0.0]),
    viseme("aw", [0.96, 0.26, 0.0, 0.0, 0.0]),
    viseme("oy", [0.39, 0.20, 0.0, 1.3, -0.18]),
    viseme("ay", [0.99, 0.30, 0.04, 0.0, 0.0]),
    viseme("hh", [0.84, 0.18, 0.18, 0.25, 0.0]),
    viseme("rr", [0.51, 0.21, 0.0, 0.85, 0.0]),
    viseme("ll", [0.75, 0.18, 0.40, 0.35, TONGUE_UP]),
    viseme("ss", [0.74, 0.13, 0.87, 0.5, -0.5]),
    viseme("sh", [0.32, 0.13, 0.82, 1.65, -0.5]),
    viseme("th", [0.83, 0.19, 0.48, 0.3, TONGUE_UP]),
    viseme("ff", [0.58, 0.05, 0.92, 0.85, -1.0]),
    viseme("dd", [0.90, 0.17, 0.26, 0.0, TONGUE_UP]),
    // The back of the tongue makes it, so the mouth opens no farther than for an e.
    viseme("kk", [0.93, 0.20, 0.27, 0.0, 0.0]),
];
const CLOSED: &str = "pp";

const ROUND: f64 = 1.2;
const ROUND_WIDTH: f64 = 0.36;
const ROUND_HEIGHT: f64 = 0.85;
const ROUND_FLAT: f64 = 0.7;
const MIN_HEIGHT: f64 = 0.14;
const TEETH: f64 = 0.35;
const LIP: f64 = -0.5;
const TOOTH: &str = "teeth_upper_raise";

type Settings = Vec<(ParamId, f64)>;

fn find<'a>(model: &'a Model, name: &str) -> Option<(&'a ParamId, &'a ModelParam)> {
    let id = model.param_ids().iter().find(|id| id.as_str() == name)?;
    Some((id, model.param(id)?))
}

fn legible(guides: &MouthGuide, viseme: &Viseme) -> (f64, f64) {
    let (mut width, mut height) = (viseme.width, viseme.height);
    if viseme.funnel >= ROUND {
        width = width.max(ROUND_WIDTH);
        let shape = &guides[MouthName::Round];
        let aspect = shape.gap() / shape.width;
        height = height.max((ROUND_HEIGHT * aspect).max(ROUND_FLAT) * width);
    }
    (width, height.max(MIN_HEIGHT))
}

struct Opening {
    jaw: f64,
    stretch: f64,
    scale: f64,
    gap: f64,
    /// How far down the upper teeth reach.
    teeth: f64,
}

fn openings(guides: &MouthGuide) -> Vec<Opening> {
    let stretches = linspace(-1.0, 1.0, 41);
    let mut out = Vec::with_capacity(40 * stretches.len());
    for jaw in arange(0.025, 1.001, 0.025) {
        for &stretch in &stretches {
            let shape = guides.mouth_bounds(jaw, stretch, 0.0);
            out.push(Opening {
                jaw,
                stretch,
                scale: shape.width,
                gap: shape.gap(),
                teeth: shape.teeth[0],
            });
        }
    }
    out
}

fn shapes(model: &Model, guides: &MouthGuide, hole: &Hole) -> Result<Vec<Settings>> {
    let guides = guides_within_reach(guides, hole);
    let open = &guides[MouthName::Open];
    let full_gap = open.gap();
    if full_gap <= 0.0 {
        return Err(RigError::Expression(
            "the open mouth on the sheet needs a measurable gap".to_owned(),
        ));
    }
    let travel = mouth::teeth_travel(full_gap, 1.0);
    let openings = openings(&guides);
    let lowest = find(model, "lip_lower_drop").map_or(0.0, |(_, param)| f64::from(param.min));
    let lip_floor = lowest.max(LIP);
    let widest = find(model, "mouth_funnel").map_or(0.0, |(_, param)| f64::from(param.max));
    let settings = |values: [(&str, f64); 8]| -> Settings {
        let known = values.into_iter().filter_map(|(name, value)| {
            let (id, param) = find(model, name)?;
            let value = value.clamp(f64::from(param.min), f64::from(param.max));
            Some((id.clone(), value))
        });
        known.collect()
    };
    let mut out = Vec::with_capacity(VISEMES.len() + 1);
    for viseme in &VISEMES {
        let (width, height) = legible(&guides, viseme);
        let DVec2 {
            x: width,
            y: height,
        } = hole.opens(f64::INFINITY) * dvec2(width, height);
        let funnel = viseme.funnel.min(widest);
        let posed = |opening: &Opening| {
            let gate = smoothstep(opening.jaw / 0.18);
            let gap = opening.gap;
            let lift = mouth::LIP_LIFT * gap * gate;
            let lip = ((height - gap) / lift.max(1e-8)).max(lip_floor).min(0.0);
            (gate, gap + lift * lip, lip)
        };
        let errors: Vec<f64> = openings
            .iter()
            .map(|opening| {
                let (gate, gap, lip) = posed(opening);
                let posed =
                    puckered_width(opening.scale, guides[MouthName::Round].width, funnel, gate);
                // A wide grin can expose more tooth than the upper jaw's
                // full travel can hide. Fit that constraint with the vowel.
                let excess = (opening.teeth - viseme.teeth * gap - 0.85 * travel).max(0.0);
                (posed - width).powi(2)
                    + (2.0 * (gap - height)).powi(2)
                    + (4.0 * excess).powi(2)
                    + (0.035 * lip).powi(2)
                    + (0.012 * opening.stretch).powi(2)
            })
            .collect();
        let best = &openings[argmin(&errors)];
        let (_, gap, lip) = posed(best);
        let tooth = if viseme.teeth > 0.0 {
            ((best.teeth - viseme.teeth * gap) / travel).clamp(-1.0, 1.0)
        } else {
            1.0
        };
        out.push(settings([
            ("mouth_open", best.jaw),
            ("mouth_width", best.stretch),
            ("mouth_smile", 0.0),
            ("mouth_funnel", funnel),
            ("lip_lower_drop", lip),
            (TOOTH, tooth),
            ("tongue_out", viseme.tongue),
            ("speech_weight", 1.0),
        ]));
    }
    let closed = out[0].iter().map(|(id, _)| {
        let value = f64::from(id.as_str() == "speech_weight");
        (id.clone(), value)
    });
    let closed = closed.collect();
    out.push(closed);
    Ok(out)
}

struct Curves {
    cavity: NodeId,
    teeth: NodeId,
    top: Track,
    bottom: Track,
    incisor: Track,
}

impl Curves {
    fn bind(model: &Model) -> Result<Option<Self>> {
        let node = |id: &str| NodeId::new(id).map_err(ModelError::from);
        let (cavity, teeth) = (node("mouth-cavity")?, node("mouth-teeth")?);
        if model.node(&cavity).is_none() || model.node(&teeth).is_none() {
            return Ok(None);
        }
        let (Some([top, bottom]), Some([_, incisor])) =
            (edges(model, &cavity)?, edges(model, &teeth)?)
        else {
            return Ok(None);
        };
        if [&top, &bottom, &incisor].iter().any(|t| t.valid() < 5) {
            return Ok(None);
        }
        Ok(Some(Self {
            cavity,
            teeth,
            top,
            bottom,
            incisor,
        }))
    }
}

fn edges(model: &Model, part: &NodeId) -> Result<Option<[Track; 2]>> {
    let (mesh, alpha) = textured(model, part)?;
    let span = |x: usize| {
        let mut solid = (0..alpha.h()).filter(|&y| alpha[(y, x)] > 127);
        let first = solid.next()?;
        Some((x, first, solid.next_back().unwrap_or(first)))
    };
    let columns: Vec<_> = (0..alpha.w()).filter_map(span).collect();
    let (Some(&(first, ..)), Some(&(last, ..))) = (columns.first(), columns.last()) else {
        return Ok(None);
    };
    if columns.len() < 5 {
        return Ok(None);
    }
    let mut picked: Vec<usize> = linspace(first as f64, last as f64, 65)
        .into_iter()
        .map(|x| x as usize)
        .collect();
    picked.dedup();
    let size = dvec2(alpha.w() as f64, alpha.h() as f64);
    let track = |edge: fn(&(usize, usize, usize)) -> usize| {
        let uvs: Vec<DVec2> = columns
            .iter()
            .filter(|column| picked.binary_search(&column.0).is_ok())
            .map(|column| (dvec2(column.0 as f64, edge(column) as f64) + 0.5) / size)
            .collect();
        bind(&mesh.uvs, &mesh.tris, &uvs)
    };
    Ok(Some([track(|c| c.1), track(|c| c.2)]))
}

fn fit_teeth(model: &Model, poses: &mut [Settings], rim: f64) -> Result<()> {
    let Some((tooth, range)) = find(model, TOOTH) else {
        return Ok(());
    };
    let Some(curves) = Curves::bind(model)? else {
        return Ok(());
    };
    let teeth_at = |value: f32| -> Result<DVec2> {
        let posed = geometry(model, &[(tooth, f64::from(value))], [&curves.teeth])?;
        let points = &posed[&curves.teeth];
        Ok(points.iter().sum::<DVec2>() / points.len() as f64)
    };
    let travel = teeth_at(range.min)? - teeth_at(range.default)?;
    let distance = travel.length();
    if distance < 1e-5 {
        return Ok(());
    }
    let down = travel / distance;
    let candidates = linspace(-1.0, 1.0, 201);
    for (pose, viseme) in poses.iter_mut().zip(&VISEMES) {
        if viseme.teeth == 0.0 {
            continue;
        }
        let at = |(id, value): &(ParamId, f64)| {
            if id == tooth {
                f64::from(range.default)
            } else {
                *value
            }
        };
        let values: Vec<_> = pose.iter().map(|set| (&set.0, at(set))).collect();
        let posed = geometry(model, &values, [&curves.cavity, &curves.teeth])?;
        let curve = |track: &Track, node: &NodeId| {
            let found = track.evaluate(&posed[node]).into_iter().flatten();
            let mut points: Vec<DVec2> = found
                .map(|p| dvec2(dvec2(-down.y, down.x).dot(p), down.dot(p)))
                .collect();
            points.sort_by(|a, b| a.x.total_cmp(&b.x));
            let xs: Vec<f64> = points.iter().map(|p| p.x).collect();
            let ys: Vec<f64> = points.iter().map(|p| p.y).collect();
            (xs, ys)
        };
        let top = curve(&curves.top, &curves.cavity);
        let bottom = curve(&curves.bottom, &curves.cavity);
        let incisor = curve(&curves.incisor, &curves.teeth);
        let ends = |xs: &[f64]| (xs[0], xs[xs.len() - 1]);
        let ((a0, a1), (b0, b1)) = (ends(&top.0), ends(&bottom.0));
        let (from, to) = ends(&incisor.0);
        let columns: Vec<[f64; 3]> = linspace(a0.max(b0), a1.min(b1), 81)
            .into_iter()
            .map(|x| {
                let upper = interp(x, &top.0, &top.1);
                let gap = (interp(x, &bottom.0, &bottom.1) - upper).max(0.0);
                let hidden = x < from || x > to;
                let reach = if hidden {
                    f64::NEG_INFINITY
                } else {
                    interp(x, &incisor.0, &incisor.1) - upper
                };
                let ink = rim.min(mouth::RIM_ROOM * gap);
                [gap, reach - ink, (gap - 2.0 * ink).max(0.0)]
            })
            .collect();
        let total: f64 = columns.iter().map(|[gap, ..]| gap).sum();
        if total < 1e-6 {
            continue;
        }
        let room: f64 = columns.iter().map(|[.., room]| room).sum();
        let errors: Vec<f64> = candidates
            .iter()
            .map(|&value| {
                let shown =
                    |&[_, reach, room]: &[f64; 3]| (reach - distance * value).max(0.0).min(room);
                let area: f64 = columns.iter().map(shown).sum();
                if area > TEETH * room {
                    1e6 + area
                } else {
                    (area / total - viseme.teeth).abs() + 0.001 * value.abs()
                }
            })
            .collect();
        let best = round_to(candidates[argmin(&errors)], 2);
        for (id, value) in pose {
            if id == tooth {
                *value = best;
            }
        }
    }
    Ok(())
}

pub fn write(model: &mut Model, guides: &MouthGuide, hole: &Hole) -> Result<()> {
    if find(model, "mouth_width").is_none() {
        return Ok(());
    }
    let mut poses = shapes(model, guides, hole)?;
    let rim = guides.art.line_width * hole.span() / guides.art.reference_width;
    fit_teeth(model, &mut poses, rim)?;
    let names = VISEMES.iter().map(|viseme| viseme.name).chain([CLOSED]);
    let visemes = names.zip(poses).map(|(name, pose)| {
        let settings = pose.into_iter();
        let settings = settings.map(|(id, value)| Setting::param(id, value as f32));
        Expression::new(name, settings.collect())
    });
    let visemes: Vec<_> = visemes.collect();
    let expressions = model
        .extension_or_default::<Expressions>()
        .map_err(|error| RigError::Rig(error.to_string()))?;
    for viseme in visemes {
        expressions.insert(Group::Viseme, viseme);
    }
    Ok(())
}

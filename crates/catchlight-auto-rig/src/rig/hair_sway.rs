use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use catchlight_core::{
    BindingKey, BindingParams, BindingTarget, Model, ModelBinding, ModelError, ModelNode,
    ModelNodeKind, ModelParam, MotionResponse, Name, NodeId, ParamId, ResponseInput,
    ResponseSource, SlotId,
};
use glam::{DMat2, DVec2, dvec2};

use super::hair_regions::{self, Chain, Guide, Layer, Link, Section};
use super::hair_ties::Ties;
use super::layers::{HairPiece, Rect, UNDER};
use super::motion_fit;
use super::parts::PartMesh;
use super::sway_map::Maps;
use crate::error::{Result, RigError};
use crate::grid::Grid;
use crate::ops::filter::{self, Edge};
use crate::ops::math::{argmin, interp, linspace, lstsq, quantile, smoothstep};
use crate::ops::sample;
use crate::rigmeasure::{FoldRows, Geometry, geometry, hair_parts, hair_responses, mesh, textured};

#[must_use]
pub fn weights(height: f64, crown: f64, tip: f64, face_width: f64) -> (f64, f64) {
    let length = (crown - tip).max(1.0);
    let anchor = (0.12 * face_width).min(0.12 * length);
    let hanging = length - anchor;
    let drop = (crown - anchor - height).max(0.0);
    let (strength, upper, distal) = swing(hanging, face_width);
    let bend = drop / (0.8 * face_width).min(0.60 * hanging);
    let upper = upper * smoothstep(bend);
    let bend = (drop / hanging - 0.18) / 0.82;
    let distal = distal * smoothstep(bend);
    (strength * upper, strength * distal)
}

/// The strength, upper bend and distal bend of a lock hanging `hanging`.
fn swing(hanging: f64, face_width: f64) -> (f64, f64, f64) {
    (
        interp(hanging / face_width, &[1.0, 3.0], &[0.42, 1.0]),
        (0.30 * face_width).min(0.24 * hanging),
        (0.46 * face_width).min(0.30 * hanging),
    )
}

/// The bends of a lock that hangs its whole swinging `length`.
fn hanging_weights(length: f64, face_width: f64) -> (f64, f64) {
    let (strength, upper, distal) = swing(length, face_width);
    (strength * upper, strength * distal)
}

struct Shape {
    bend: Vec<f64>,
    depth: Vec<DVec2>,
    hinge: f64,
}

fn response_at((period, damping): (f64, f64), link: usize) -> (f64, f64) {
    if link == 0 {
        (period, damping)
    } else {
        (period * 0.8_f64.powi(link as i32), 0.5)
    }
}

/// Where a guide's lock starts to hang and how far it runs below that.
fn span(guide: &Guide, (crown, bottom): (f64, f64), width: f64) -> (f64, f64) {
    let hang = crown - (0.12 * width).min(0.12 * (crown - bottom));
    let top = guide.top().y.min(hang);
    (top, (top - guide.tip().y).max(0.035 * width))
}

/// The length along `path` of its longest run of consecutive free points.
fn longest_run(path: &[DVec2], free: impl Fn(DVec2) -> bool) -> f64 {
    let (mut longest, mut run) = (0.0_f64, 0.0);
    for (i, &p) in path.iter().enumerate() {
        if !free(p) {
            run = 0.0;
        } else if i > 0 && free(path[i - 1]) {
            run += p.distance(path[i - 1]);
            longest = longest.max(run);
        }
    }
    longest
}

/// Progress down the lock, from 0 where it is held to 1 at its tip, moved
/// toward a sway map's grey as far as the map is trusted.
fn progress(p: DVec2, (top, run): (f64, f64), sway: Option<(f64, f64)>) -> f64 {
    let progress = (top - p.y) / run;
    sway.map_or(progress, |(trust, along)| {
        progress + (along - progress) * trust
    })
}

/// `mapped` when a sway map gave the guide its swinging length.
fn shape(
    points: &[DVec2],
    sway: Option<&[(f64, f64)]>,
    (guide, mapped): (&Guide, bool),
    layer: &Layer,
    link: usize,
    width: f64,
) -> Shape {
    let end = guide.tip().y;
    let (top, run) = span(guide, (layer.top, layer.bottom), width);
    let (upper, distal) = if mapped {
        hanging_weights(guide.length, width)
    } else {
        weights(end, layer.top, layer.bottom, width)
    };
    let mut stops = vec![0.0];
    if guide.links > 2 {
        stops.extend(linspace(0.20, 0.65, guide.links - 1));
    } else {
        stops.push(0.24);
    }
    let links = guide.links as f64;
    let total = links * (links - 1.0) / 2.0;
    let sink = (0.08 * width).min(0.09 * run);
    let (mut bend, mut depth) = (Vec::new(), Vec::new());
    for (i, p) in points.iter().enumerate() {
        let progress = progress(*p, (top, run), sway.map(|sway| sway[i]));
        let local = ((progress - stops[link]) / (1.0 - stops[link])).clamp(0.0, 1.0);
        bend.push(if link == 0 {
            let start = progress / (2.0 * width / run).min(0.65);
            let fade = 0.47 * smoothstep((progress - 0.36) / 0.60);
            upper * smoothstep(start) * (1.0 - fade)
        } else {
            (distal + 0.47 * upper) * link as f64 / total * smoothstep(local)
        });
        let z = smoothstep(local) * sink / links;
        let across = ((p.x - guide.x_at(p.y)) / width).clamp(-0.8, 0.8);
        depth.push(dvec2(across * z, z));
    }
    Shape {
        bend,
        depth,
        hinge: top - stops[link] * run,
    }
}

fn parts_under(model: &Model, group: &NodeId) -> Vec<NodeId> {
    let under = |id: &NodeId| {
        let node = model.node(id);
        let mut above = node.filter(|node| matches!(node.kind, ModelNodeKind::Part(_)));
        while let Some(parent) = above.and_then(|node| node.parent()) {
            if parent == group {
                return true;
            }
            above = model.node(parent);
        }
        false
    };
    let mut parts = model.nodes_in_order();
    parts.retain(under);
    parts
}

fn is_paint(model: &Model, part: &NodeId) -> bool {
    model.node(part).is_some_and(|node| {
        let name = node.properties.name.as_str();
        !name.to_lowercase().contains("shadow") && !name.ends_with(UNDER)
    })
}

fn tangent(local: &[DVec2], world: &[DVec2]) -> DMat2 {
    let centred = |points: &[DVec2]| {
        let middle = points.iter().sum::<DVec2>() / points.len() as f64;
        let rows = points.iter().map(|&p| (p - middle).to_array());
        rows.collect::<Vec<_>>()
    };
    let [x, y] = lstsq(&centred(world), &centred(local));
    DMat2::from_cols(x.into(), y.into())
}

const LARGEST_MASK: f64 = 1e8;

/// How far down the body, in face heights, hair that lies on it settles.
const LYING: f64 = 0.8;

#[derive(Debug)]
struct Paint {
    part: NodeId,
    ink: Vec<usize>,
}

/// The sigma, in face widths, the sway maps are smoothed over. Detail
/// finer than about a tenth of the face shears neighbouring strands.
const NEAR_BLUR: f64 = 0.10;

/// A piece's hair sway maps on its world grid: each cell holds how far the
/// maps are trusted there and the progress along the lock they give.
#[derive(Debug)]
struct Field {
    cells: Grid<[f64; 2]>,
    /// World distance to the nearest hair the maps hold, when they hold any.
    reach: Option<Grid<f64>>,
    origin: DVec2,
    step: f64,
}

impl Field {
    fn new(
        [trust, value]: [&Grid<f64>; 2],
        paint: &Grid<u8>,
        origin: DVec2,
        step: f64,
        width: f64,
    ) -> Self {
        let blur = |grid: &Grid<f64>, sigma: f64| filter::gaussian(grid, sigma * width / step);
        let paint = paint.map(|&alpha| f64::from(alpha) / 255.0);
        let near = [trust, value, &paint].map(|grid| blur(grid, NEAR_BLUR));
        let far = [trust, value, &paint].map(|grid| blur(grid, 0.25));
        let ratio = |part: f64, whole: f64| if whole > 1e-6 { part / whole } else { 0.0 };
        let cells = Grid::from_fn(trust.h(), trust.w(), |j, i| {
            let [near_trust, near_value, near_paint] = near.each_ref().map(|grid| grid[(j, i)]);
            let [far_trust, far_value, far_paint] = far.each_ref().map(|grid| grid[(j, i)]);
            // A lattice vertex with no hair around it stays still.
            if far_paint <= 1e-6 {
                return [1.0, 0.0];
            }
            // Trust is the share of the paint around a cell that the map
            // covers, so thin strands and soft edges count as fully mapped
            // when the map covers them. The broad estimates carry the map a
            // little past the paint, so lattice vertices beside the outline
            // follow the hair they border.
            let (close, broad) = (
                ratio(near_trust, near_paint).min(1.0),
                ratio(far_trust, far_paint).min(1.0),
            );
            let trusted = broad + (close - broad) * (near_paint / 0.05).min(1.0);
            let broad = ratio(far_value, far_trust);
            let close = if near_trust > 1e-6 {
                near_value / near_trust
            } else {
                broad
            };
            [
                trusted,
                broad + (close - broad) * (near_trust / 0.05).min(1.0),
            ]
        });
        let near_paint = &near[2];
        let free = Grid::from_fn(cells.h(), cells.w(), |j, i| {
            let [trust, along] = cells[(j, i)];
            near_paint[(j, i)] < 0.05 || trust < 0.5 || along >= 0.05
        });
        let reach = free
            .data()
            .contains(&false)
            .then(|| sample::distance_scaled(&free, (step, step)));
        Self {
            cells,
            reach,
            origin,
            step,
        }
    }

    /// Trust and progress along the lock at a world point.
    fn at(&self, p: DVec2) -> (f64, f64) {
        let cell = (p - self.origin) / self.step;
        let [trust, along] = sample::at_rgb(&self.cells, cell.y, cell.x, Edge::Nearest);
        (trust, along)
    }

    /// For each of `count` columns the maps cover, the swinging length of
    /// its longest lock: how far its free hair reaches from held hair, 0
    /// when none is free. A column is covered when the maps trust at
    /// least half of its painted cells.
    fn column_lengths(
        &self,
        columns: &Grid<Option<usize>>,
        reach: &Grid<f64>,
        count: usize,
    ) -> Vec<Option<f64>> {
        let mut painted = vec![0_usize; count];
        let mut trusted = vec![0_usize; count];
        let mut free = vec![Vec::new(); count];
        for (j, i, column) in columns.cells() {
            let Some(column) = *column else {
                continue;
            };
            let [trust, along] = self.cells[(j, i)];
            painted[column] += 1;
            if trust >= 0.5 {
                trusted[column] += 1;
                if along >= 0.05 {
                    free[column].push(reach[(j, i)]);
                }
            }
        }
        (0..count)
            .map(|column| {
                let covered = painted[column] > 0 && 2 * trusted[column] >= painted[column];
                covered.then(|| {
                    let free = &free[column];
                    if free.is_empty() {
                        0.0
                    } else {
                        quantile(free, 0.95)
                    }
                })
            })
            .collect()
    }

    /// World distance from a point to the nearest hair the maps hold.
    fn reach(&self, p: DVec2) -> Option<f64> {
        let cell = (p - self.origin) / self.step;
        let reach = self.reach.as_ref()?;
        Some(sample::at(reach, cell.y, cell.x, Edge::Nearest))
    }
}

#[derive(Debug)]
pub struct Hair {
    piece: HairPiece,
    group: NodeId,
    parts: Vec<NodeId>,
    paint: Vec<Paint>,
    layout: Layer,
    ties: Ties,
    /// Each column's share of the group's vertices.
    shares: Grid<f64>,
    face: Vec<DVec2>,
    face_width: f64,
    world: Geometry,
    chains: Vec<Chain>,
    field: Option<Field>,
    /// Columns whose locks the maps hold too short to swing.
    held: Vec<bool>,
    /// Columns whose swinging length the maps measure.
    mapped: Vec<bool>,
    /// The height below which the piece lies against the body.
    lies_below: Option<f64>,
    /// How much of its swing the head, and any folds, leave each of the
    /// group's vertices.
    free: Vec<f64>,
}

impl Hair {
    fn painted(
        model: &Model,
        piece: HairPiece,
        group: &NodeId,
        face: &NodeId,
        maps: &Maps,
    ) -> Result<Option<Self>> {
        let parts = parts_under(model, group);
        let painted: Vec<&NodeId> = parts.iter().filter(|part| is_paint(model, part)).collect();
        if painted.is_empty() {
            return Ok(None);
        }
        let world = geometry(model, &[], parts.iter().chain([group, face]))?;
        let outline = world[face].clone();
        let face = Rect::of(&outline);
        if face.w() < 1.0 {
            return Ok(None);
        }
        let all: Vec<DVec2> = painted
            .iter()
            .flat_map(|&part| &world[part])
            .copied()
            .collect();
        let all = Rect::of(&all);
        let step = (face.w() / 90.0).max(0.5);
        let origin = dvec2(all.x0, all.y0) - 2.0 * step;
        let size = ((dvec2(all.x1, all.y1) - origin) / step).ceil() + 3.0;
        if size.x * size.y > LARGEST_MASK {
            return Err(RigError::Rig(format!("{group} is too large for its face")));
        }
        let mut mask = Grid::new(size.y as usize, size.x as usize, 0_u8);
        let mut sway: Option<[Grid<f64>; 2]> = None;
        let mut paint = Vec::new();
        for part in painted {
            let (PartMesh { uvs, tris, .. }, alpha) = textured(model, part)?;
            let last = dvec2(alpha.w() as f64 - 1.0, alpha.h() as f64 - 1.0);
            let solid = |uv: &DVec2| {
                let texel = (*uv * last)
                    .map(f64::round_ties_even)
                    .clamp(DVec2::ZERO, last);
                alpha[(texel.y as usize, texel.x as usize)] >= 128
            };
            let ink = (0..uvs.len()).filter(|&i| solid(&uvs[i])).collect();
            let points: Vec<DVec2> = world[part].iter().map(|&p| (p - origin) / step).collect();
            let shape = mask.shape();
            let tile = hair_regions::raster(&alpha, &uvs, &points, &tris, shape);
            mask.zip_apply(&tile, |out, &value| *out = value.max(*out));
            if let Some(map) = maps.get(part) {
                let sums =
                    sway.get_or_insert_with(|| [0, 1].map(|_| Grid::new(shape.0, shape.1, 0.0)));
                for (sum, texture) in sums.iter_mut().zip([&map.trust, &map.value]) {
                    let tile = hair_regions::raster(texture, &uvs, &points, &tris, shape);
                    sum.zip_apply(&tile, |out, &value| *out += f64::from(value) / 255.0);
                }
            }
            paint.push(Paint {
                part: part.clone(),
                ink,
            });
        }
        let front = piece.front();
        let points = &world[group];
        let tris = mesh(model, group)?.tris;
        let ties = Ties::new(points, &tris, &mask, (origin, step), face.w());
        let lies_below = maps.lies_below.filter(|_| piece == HairPiece::Back);
        let free = points.iter().map(|&p| 1.0 - maps.still(piece, p)).collect();
        if let Some(rest) = lies_below {
            // Swing it as if it ended there.
            for y in 0..mask.h() {
                if origin.y + (y as f64 + 0.5) * step < rest {
                    mask.row_mut(y).fill(0);
                }
            }
        }
        let layout = hair_regions::layout(&mask, origin, step, face.cx(), face.w(), front);
        let Some(mut layout) = layout else {
            return Ok(None);
        };
        let field = sway.map(|[mut trust, mut value]| {
            // Overlapping parts add up; keep the grey of fully trusted hair.
            for (t, v) in trust.data_mut().iter_mut().zip(value.data_mut()) {
                let excess = t.max(1.0);
                *t /= excess;
                *v /= excess;
            }
            Field::new([&trust, &value], &mask, origin, step, face.w())
        });
        let mut held = vec![false; layout.guides.len()];
        let mut mapped = vec![false; layout.guides.len()];
        if let Some(field) = &field {
            if let Some(reach) = &field.reach {
                let lengths = field.column_lengths(&layout.columns, reach, layout.guides.len());
                for (column, length) in lengths.into_iter().enumerate() {
                    let Some(length) = length else {
                        continue;
                    };
                    layout.guides[column].swing_over(length, face.w(), front);
                    held[column] = length < 0.1 * face.w();
                    mapped[column] = true;
                }
            }
            let crown = (layout.top, layout.bottom);
            for (column, guide) in layout.guides.iter_mut().enumerate() {
                if mapped[column] || guide.path.iter().all(|&p| field.at(p).0 < 0.5) {
                    continue;
                }
                let span = span(guide, crown, face.w());
                let free = |p: DVec2| progress(p, span, Some(field.at(p))) >= 0.05;
                let length = longest_run(&guide.path, free);
                guide.swing_over(length, face.w(), front);
                held[column] = length < 0.1 * face.w();
            }
        }
        Ok(Some(Self {
            piece,
            group: group.clone(),
            paint,
            shares: ties.even(&layout.shares(points)),
            ties,
            layout,
            face: outline,
            face_width: face.w(),
            world,
            chains: Vec::new(),
            parts,
            field,
            held,
            mapped,
            lies_below,
            free,
        }))
    }

    /// The period and damping of a guide's chain. Locks of one piece stay
    /// halfway in step, since neighbours out of phase fold the sheet they
    /// are painted on.
    fn pace(&self, guide: &Guide) -> (f64, f64) {
        let (period, damping) = self.timing();
        let halfway = |a: f64, b: f64| (a * b).sqrt();
        (
            halfway(period, guide.period),
            halfway(damping, guide.damping),
        )
    }

    /// The period and damping the piece swings with as a whole. With sway
    /// maps, those of the column that swings longest, since most
    /// columns of a piece can be short fringe beside one long tail.
    fn timing(&self) -> (f64, f64) {
        let swinging = (0..self.layout.guides.len()).filter(|&column| !self.held[column]);
        let longest = swinging.reduce(|best, column| {
            let length = |column: usize| self.layout.guides[column].length;
            if length(column) > length(best) {
                column
            } else {
                best
            }
        });
        match longest.filter(|_| self.field.is_some()) {
            Some(column) => {
                let guide = &self.layout.guides[column];
                (guide.period, guide.damping)
            }
            None => self.layout.timing_without(&self.held),
        }
    }

    /// The ink vertex nearest the guide's top, among those the sway maps
    /// still hold when `held`.
    fn nearest(&self, guide: &Guide, held: bool) -> Option<(f64, &NodeId, usize)> {
        let blank = self.paint.iter().all(|paint| paint.ink.is_empty());
        let mut nearest: Option<(f64, &NodeId, usize)> = None;
        for Paint { part, ink } in &self.paint {
            let points = &self.world[part];
            let every: Vec<usize> = (0..points.len()).collect();
            let mut vertices = if blank { every } else { ink.clone() };
            if let Some(field) = self.field.as_ref().filter(|_| held) {
                vertices.retain(|&i| {
                    let (trust, along) = field.at(points[i]);
                    trust * along < 0.02
                });
            }
            if vertices.is_empty() {
                continue;
            }
            let away = |&i: &usize| points[i].distance(guide.top());
            let distances: Vec<f64> = vertices.iter().map(away).collect();
            let at = argmin(&distances);
            let site = (distances[at], part, vertices[at]);
            if nearest.is_none_or(|best| site < best) {
                nearest = Some(site);
            }
        }
        nearest
    }

    fn root(&self, model: &mut Model, prefix: &str, guide: &Guide) -> Result<ResponseSource> {
        let held = self.field.as_ref().and_then(|_| self.nearest(guide, true));
        let (_, part, vertex) = held
            .or_else(|| self.nearest(guide, false))
            .ok_or_else(|| RigError::Rig(format!("{prefix} has no paint")))?;
        let slot = SlotId::new(format!("{prefix}_root")).map_err(ModelError::from)?;
        model.slot_add(part, slot.clone())?;
        model.slot_fill(part, &slot, vertex as u32)?;
        let direction = guide.path[3.min(guide.path.len() - 1)] - guide.top();
        Ok(ResponseSource::PartSlot {
            part: part.clone(),
            slot,
            angle_deg: direction.x.atan2(-direction.y).to_degrees() as f32,
            reference_length: guide.length as f32,
        })
    }

    fn axis(
        &self,
        model: &mut Model,
        parent: &NodeId,
        output: &ParamId,
        response: MotionResponse,
        offsets: &[DVec2],
    ) -> Result<NodeId> {
        let id = NodeId::new(format!("motion/{output}")).map_err(ModelError::from)?;
        let name = output.as_str();
        let param = ModelParam::new(Name::truncated(name), -1.0, 1.0, 0.0);
        model.add_param_with_id(output.clone(), param)?;
        let node = ModelNode::new(name, ModelNodeKind::MotionResponse(response));
        model.add_node_with_id(id.clone(), parent, node)?;
        let key = deform(output, &self.group);
        model.add_binding_with_positions(&key, vec![vec![0.0, 0.5, 1.0]])?;
        for (x, sign) in [(0, -1.0), (1, 0.0), (2, 1.0)] {
            model.set_deform_vertices(&key, [x, 0], flat(offsets.iter().map(|&v| sign * v)))?;
        }
        Ok(id)
    }

    fn chain(
        &self,
        model: &mut Model,
        column: usize,
        amplitude: f64,
        damping: f64,
    ) -> Result<Chain> {
        let guide = &self.layout.guides[column];
        if self.held[column] {
            return Ok(Chain {
                column,
                guide: guide.clone(),
                section: Section::of(guide, &self.face, self.piece.front()),
                links: Vec::new(),
            });
        }
        let prefix = format!("{}_chain_{}", self.piece.key(), column + 1);
        let root = self.root(model, &prefix, guide)?;
        let timing = self.pace(guide);
        let gain = amplitude * (0.40 / timing.0).powf(0.65);
        let input = |source, gain: f64| ResponseInput {
            source,
            gain: gain as f32,
        };
        let pose = |param: &str, gain| {
            let param = ParamId::new(param).map_err(ModelError::from)?;
            Ok::<_, RigError>(input(ResponseSource::PoseParam { param }, gain))
        };
        let xy = vec![
            input(root, 0.42 * gain),
            pose("head_yaw", 0.034 * gain)?,
            pose("head_roll", 0.017 * gain)?,
        ];
        let z = vec![
            pose("head_pitch", -0.013 * amplitude)?,
            pose("body_pitch", 0.057 * amplitude)?,
            pose("hair_root_z", 0.25 * amplitude)?,
        ];
        let mut inputs = [xy, z];
        let mut parents = [self.group.clone(), self.group.clone()];
        let points = &self.world[&self.group];
        let mut shares = self.shares.column(column);
        let sway: Option<Vec<(f64, f64)>> = self
            .field
            .as_ref()
            .map(|field| points.iter().map(|&p| field.at(p)).collect());
        let scalp = Rect::of(&self.face);
        // The front sheet's lift already excludes separate locks held
        // against the cheek. Preserve those pins when replacing the
        // original strands with chains fitted to the painted guides.
        let sheet = model
            .bindings()
            .find(|b| lift(b) == Some((HairPiece::Front, &self.group)));
        let pins = sheet.and_then(|b| b.values().deform_cells());
        for (i, (share, p)) in shares.iter_mut().zip(points).enumerate() {
            let down = (scalp.y1 - p.y) / scalp.h().max(1.0);
            let held = down > 0.45
                && pins.is_some_and(|cells| {
                    cells.iter().all(|cell| {
                        let [x, y] = cell.value.as_chunks::<2>().0[i];
                        x.abs().max(y.abs()) < 1e-6
                    })
                });
            // Back hair lies against the skull down to the jaw; a fringe
            // hangs free from the hairline.
            let hold = if self.piece.front() {
                smoothstep((down - 0.22) / 0.30)
            } else {
                smoothstep((down - 0.35) / 0.75)
            };
            let hold = if held { 0.0 } else { hold };
            // What lies on the body follows the hair above it less and less.
            let lying = self
                .lies_below
                .map_or(0.0, |rest| smoothstep((rest - p.y) / (LYING * scalp.h())));
            let hold = hold * (1.0 - 0.7 * lying) * self.free[i];
            // Where a sway map is trusted, it alone decides what is held.
            *share *= sway
                .as_ref()
                .map_or(hold, |sway| hold + (1.0 - hold) * sway[i].0);
            // White is the tip of its own lock: a lock shorter than the
            // swinging length this chain is sized for swings less.
            if let (Some(sway), Some(reach)) =
                (&sway, self.field.as_ref().and_then(|f| f.reach(*p)))
            {
                let (trust, along) = sway[i];
                let own = reach / along.max(0.05);
                let scale = (own / guide.length).min(1.0);
                *share *= 1.0 + (scale - 1.0) * trust;
            }
        }
        let tangent = tangent(&mesh(model, &self.group)?.verts, points);
        let mut links = Vec::new();
        for link in 0..guide.links {
            let shape = shape(
                points,
                sway.as_deref(),
                (guide, self.mapped[column]),
                &self.layout,
                link,
                self.face_width,
            );
            let bend: Vec<f64> = shares
                .iter()
                .zip(&shape.bend)
                .map(|(s, dx)| s * dx)
                .collect();
            if bend.iter().all(|dx| dx.abs() < 0.002) {
                continue;
            }
            let (period, resistance) = response_at(timing, link);
            let name = format!("{prefix}_link_{}", link + 1);
            let outputs = [
                ParamId::new(&name).map_err(ModelError::from)?,
                ParamId::new(format!("{name}_z")).map_err(ModelError::from)?,
            ];
            // The chord from the pivot, not the guide's local tangent: at a
            // ragged tip the tangent jumps and folds neighbouring rows.
            let pivot = dvec2(guide.x_at(shape.hinge), shape.hinge);
            let reach = 0.3 * self.face_width;
            let swing = points.iter().map(|p| {
                let on = dvec2(guide.x_at(p.y), p.y);
                let slope = (on.x - pivot.x) / (pivot.y - on.y).max(reach);
                dvec2(1.0, slope.clamp(-0.5, 0.5)).normalize()
            });
            let depth = shares.iter().zip(&shape.depth);
            let offsets = [
                bend.iter()
                    .zip(swing)
                    .map(|(dx, axis)| tangent * (*dx * axis))
                    .collect(),
                depth.map(|(s, depth)| tangent * (*s * *depth)).collect(),
            ];
            for axis in 0..2 {
                let response = MotionResponse {
                    inputs: std::mem::take(&mut inputs[axis]),
                    period_s: ([1.0, 0.94][axis] * period) as f32,
                    damping_ratio: (resistance * damping) as f32,
                    output_param: Some(outputs[axis].clone()),
                };
                let offsets: &Vec<DVec2> = &offsets[axis];
                parents[axis] =
                    self.axis(model, &parents[axis], &outputs[axis], response, offsets)?;
                inputs[axis] = vec![input(ResponseSource::Parent, 0.93)];
            }
            let [xy, z] = outputs;
            links.push(Link {
                xy,
                z,
                hinge: pivot,
            });
        }
        Ok(Chain {
            column,
            guide: guide.clone(),
            section: Section::of(guide, &self.face, self.piece.front()),
            links,
        })
    }
}

/// Triangles that fold, by part and index.
type Spots = BTreeSet<(NodeId, usize)>;

impl Hair {
    /// Hold the sheet together where it folds, and swing it less around there.
    /// A fold that stays limits how far the whole piece swings.
    fn stiffen(&mut self, model: &Model, spots: &Spots) -> Result<()> {
        let mut folds = Vec::new();
        for part in &self.parts {
            let own: Vec<_> = spots.iter().filter(|(on, _)| on == part).collect();
            if own.is_empty() {
                continue;
            }
            let (points, tris) = (&self.world[part], mesh(model, part)?.tris);
            let middle = |&&(_, triangle): &&(NodeId, usize)| {
                tris[triangle].iter().map(|&i| points[i]).sum::<DVec2>() / 3.0
            };
            folds.extend(own.iter().map(middle));
        }
        if !folds.is_empty() {
            for (free, p) in self.free.iter_mut().zip(&self.world[&self.group]) {
                let near = folds.iter().map(|fold| fold.distance(*p));
                let near = near.fold(f64::MAX, f64::min) / (EASE_REACH * self.face_width);
                *free *= 1.0 - EASE * (1.0 - smoothstep(near));
            }
            self.ties.stiffen(&folds);
            let shares = self.layout.shares(&self.world[&self.group]);
            self.shares = self.ties.even(&shares);
        }
        Ok(())
    }

    /// Replace the piece's strands among the `old` responses with chains
    /// fitted to its guides.
    fn sway(
        &mut self,
        model: &mut Model,
        old: &[(NodeId, ParamId, MotionResponse)],
        amplitude: f64,
        damping: f64,
    ) -> Result<()> {
        for (id, output, _) in old {
            let output = output.as_str();
            let obsolete =
                HairPiece::output(output) == Some(self.piece) && !output.ends_with("_lift");
            if obsolete && model.node(id).is_some() {
                model.delete_node(id)?;
            }
        }
        self.chains.clear();
        for column in 0..self.layout.guides.len() {
            let chain = self.chain(model, column, amplitude, damping)?;
            if !chain.links.is_empty() {
                self.chains.push(chain);
            }
        }
        Ok(())
    }
}

fn deform(param: &ParamId, node: &NodeId) -> BindingKey {
    BindingKey::new(param.clone(), node.clone(), BindingTarget::Deform)
}

fn flat(offsets: impl Iterator<Item = DVec2>) -> Vec<f32> {
    offsets.flat_map(|v| v.as_vec2().to_array()).collect()
}

fn lift(binding: &ModelBinding) -> Option<(HairPiece, &NodeId)> {
    let BindingParams::One(param) = binding.params() else {
        return None;
    };
    let name = param.as_str().strip_suffix("_lift")?;
    let piece = HairPiece::ALL
        .into_iter()
        .find(|piece| piece.key() == name)?;
    Some((piece, binding.node()))
}

pub fn install(model: &mut Model, amplitude: f64, damping: f64, maps: &Maps) -> Result<Vec<Hair>> {
    let mut hair = survey(model, maps)?;
    swing_all(model, &mut hair, amplitude, damping)?;
    Ok(hair)
}

fn survey(model: &Model, maps: &Maps) -> Result<Vec<Hair>> {
    let groups: BTreeMap<_, _> = model
        .bindings()
        .filter_map(lift)
        .map(|(piece, id)| (piece, id.clone()))
        .collect();
    let face = NodeId::new("face").map_err(ModelError::from)?;
    if model.node(&face).is_none() {
        return Ok(Vec::new());
    }
    let mut found = Vec::new();
    for (piece, group) in groups {
        found.extend(Hair::painted(model, piece, &group, &face, maps)?);
    }
    Ok(found)
}

fn swing_all(model: &mut Model, hair: &mut Vec<Hair>, amplitude: f64, damping: f64) -> Result<()> {
    let old = hair_responses(model);
    for hair in hair.iter_mut() {
        hair.sway(model, &old, amplitude, damping)?;
    }
    // A piece its maps hold throughout keeps only its lift.
    hair.retain(|hair| !hair.chains.is_empty() || hair.field.is_some());
    Ok(())
}

#[must_use]
pub fn upper_response(length_in_faces: f64, along: f64) -> f64 {
    let long_lock = smoothstep((length_in_faces - 1.10) / (1.55 - 1.10));
    let upper = 1.0 - smoothstep((along - 0.50) / (0.75 - 0.50));
    1.0 - 0.30 * long_lock * upper
}

fn reweight<T>(
    model: &Model,
    changes: &BTreeMap<&ParamId, T>,
    weight: impl Fn(&T, f64) -> f64,
) -> Result<Option<Model>> {
    let change = |binding: &ModelBinding| match binding.params() {
        BindingParams::One(param) => changes.contains_key(param),
        BindingParams::Two(..) => false,
    };
    let bindings: Vec<&ModelBinding> = model.bindings().filter(|b| change(b)).collect();
    if bindings.is_empty() {
        return Ok(None);
    }
    let world = geometry(model, &[], bindings.iter().map(|binding| binding.node()))?;
    let mut out = model.clone();
    for binding in bindings {
        let (points, change) = (&world[binding.node()], &changes[binding.params().x()]);
        motion_fit::scale_deform_binding(&mut out, binding, |i| weight(change, points[i].y))?;
    }
    Ok(Some(out))
}

pub fn attenuate_upper(model: &Model, hair: &[Hair]) -> Result<Option<Model>> {
    let mut changes = BTreeMap::new();
    for hair in hair {
        for chain in &hair.chains {
            let length = chain.guide.length / hair.face_width;
            if upper_response(length, 0.0) < 1.0 {
                let params = chain.links.iter().flat_map(|link| [&link.xy, &link.z]);
                changes.extend(params.map(|param| (param, (length, &chain.guide))));
            }
        }
    }
    reweight(model, &changes, |(length, guide), y| {
        let (top, end) = (guide.top().y, guide.tip().y);
        upper_response(*length, (top - y) / (top - end).max(1.0))
    })
}

pub fn tune_sections(model: &Model, hair: &[Hair]) -> Result<Model> {
    let mut out = model.clone();
    for hair in hair {
        let group = &hair.group;
        let links = hair.chains.iter().flat_map(|chain| &chain.links);
        let links: BTreeSet<&ParamId> = links.flat_map(|link| [&link.xy, &link.z]).collect();
        let lifts = |binding: &ModelBinding| lift(binding) == Some((hair.piece, group));
        let driven = |binding: &&ModelBinding| match binding.params() {
            BindingParams::One(param) => links.contains(param) || lifts(binding),
            BindingParams::Two(..) => false,
        };
        let bindings = model.bindings().filter(driven);
        let weights = |node: &NodeId| {
            let points = &hair.world[node];
            let shares = hair.layout.shares(points);
            hair_regions::section_weights(&hair.chains, points, &shares, hair.face_width)
        };
        let tris = mesh(model, group)?.tris;
        if !hair_regions::coarse_fringe(&tris, &hair.world[group], &hair.chains) {
            let weights = weights(group);
            for binding in bindings {
                motion_fit::scale_deform_binding(&mut out, binding, |i| weights[i])?;
            }
            continue;
        }
        let mut parts = Vec::new();
        for part in &hair.parts {
            let tangent = tangent(&mesh(model, part)?.verts, &hair.world[part]);
            parts.push((part, weights(part), tangent));
        }
        for binding in bindings {
            let param = binding.params().x();
            let range = model.param(param);
            let range = range.ok_or_else(|| RigError::Rig(format!("unknown param {param}")))?;
            let pose = |value: f32| geometry(model, &[(param, value.into())], &hair.parts);
            let poses = [pose(range.min)?, pose(range.max)?];
            for (part, weights, tangent) in &parts {
                let rest = &hair.world[*part];
                let [low, high] = [&poses[0], &poses[1]].map(|posed| {
                    let moved = posed[*part].iter().zip(rest).zip(weights);
                    let change = |((posed, rest), weight): ((&DVec2, &DVec2), &f64)| {
                        *tangent * (*posed - *rest) * (weight - 1.0)
                    };
                    moved.map(change).collect::<Vec<_>>()
                });
                let offsets = low.iter().chain(&high);
                if offsets.map(|v| v.abs().max_element()).fold(0.0, f64::max) < 0.0001 {
                    continue;
                }
                let key = deform(param, part);
                out.add_binding_with_positions(&key, vec![vec![0.0, 0.5, 1.0]])?;
                let none = vec![DVec2::ZERO; rest.len()];
                for (x, offsets) in [low, none, high].into_iter().enumerate() {
                    let offsets = flat(offsets.into_iter());
                    out.set_deform_vertices(&key, [x as u32, 0], offsets)?;
                }
            }
        }
    }
    Ok(out)
}

pub fn move_fringe_hinges(model: &Model, hair: &[Hair]) -> Result<Option<Model>> {
    let mut changes = BTreeMap::new();
    for chain in hair.iter().flat_map(|hair| &hair.chains) {
        if chain.section != Section::Fringe || chain.links.len() < 2 {
            continue;
        }
        let hinges: Vec<DVec2> = chain.links.iter().map(|link| link.hinge).collect();
        let moved = hair_regions::fringe_hinge_positions(&chain.guide, &hinges);
        for (link, new) in chain.links[1..].iter().zip(moved) {
            let shift = (link.hinge.y, new.y, chain.guide.tip().y);
            changes.extend([(&link.xy, shift), (&link.z, shift)]);
        }
    }
    reweight(model, &changes, |&(old, new, tip), y| {
        hair_regions::shifted_hinge_weight(y, old, new, tip)
    })
}

/// Say so when the original strand rig replaces a fit given sway maps.
fn unused(maps: &Maps) {
    if !maps.is_empty() {
        tracing::warn!("the supplied hair sway maps were not used");
    }
}

/// How often to hold a sheet together where it folds before letting the
/// whole piece swing less.
const STIFFENINGS: usize = 4;

/// How much less hair swings at a fold after each of them, and how far around
/// it, in face widths.
const EASE: f64 = 0.3;
const EASE_REACH: f64 = 0.35;

pub(crate) struct Calibration {
    candidate: Model,
    hair: Vec<Hair>,
    check: Trials,
    folds: FoldRows,
    reference: f64,
}

// Changing a chain's gains, damping or range leaves its zero-response
// deformation at zero. Keep the reference local to this set of meshes.
struct Trials {
    parts: BTreeSet<NodeId>,
    poses: [OnceLock<crate::rigmeasure::FoldReference>; 2],
}

impl Trials {
    fn folds(&self, model: &Model, parts: &BTreeSet<NodeId>) -> Result<FoldRows> {
        let run = |release: bool| {
            let poses = &self.poses[usize::from(release)];
            // A reduced trial may read the full reference, never populate it.
            let shared = (poses.get().is_some() || parts == &self.parts).then_some(poses);
            crate::rigmeasure::measure_folds(model, parts, release, |_, _| {}, shared)
        };
        let (burst, release) = crate::ops::par::join(|| run(false), || run(true));
        Ok(motion_fit::combined_folds(burst?, &release?))
    }

    /// The folds over every part, and the triangles that make them.
    fn spots(&self, model: &Model) -> Result<(FoldRows, Spots)> {
        let run = |release: bool| -> Result<(FoldRows, Spots)> {
            let mut spots = Spots::new();
            let mut fold = |part: &NodeId, triangle: usize| {
                spots.insert((part.clone(), triangle));
            };
            let poses = Some(&self.poses[usize::from(release)]);
            let rows =
                crate::rigmeasure::measure_folds(model, &self.parts, release, &mut fold, poses)?;
            Ok((rows, spots))
        };
        let (burst, release) = crate::ops::par::join(|| run(false), || run(true));
        let ((burst, mut spots), (release, others)) = (burst?, release?);
        spots.extend(others);
        Ok((motion_fit::combined_folds(burst, &release), spots))
    }

    fn verify(&self, model: &mut Model) -> Result<FoldRows> {
        let folds = self.folds(model, &self.parts)?;
        self.fit(model, folds)
    }

    fn fit(&self, model: &mut Model, folds: FoldRows) -> Result<FoldRows> {
        motion_fit::fit_envelope_with(model, folds, |model, parts| self.folds(model, parts))
    }
}

pub fn fit(
    model: &mut Model,
    amplitude: f64,
    damping: f64,
    maps: &Maps,
) -> Result<Option<FoldRows>> {
    let Some(fit) = calibrate(model, amplitude, damping, maps)? else {
        return Ok(None);
    };
    let Some((candidate, folds)) = fit.at(amplitude, maps)? else {
        return Ok(None);
    };
    *model = candidate;
    Ok(Some(folds))
}

pub(crate) fn calibrate(
    model: &Model,
    amplitude: f64,
    damping: f64,
    maps: &Maps,
) -> Result<Option<Calibration>> {
    let parts = hair_parts(model);
    if parts.is_empty() {
        return Ok(None);
    }
    let mut base = model.clone();
    let reference = motion_fit::calibration_amplitude(amplitude);
    motion_fit::scale_responses(&mut base, reference, damping)?;
    let mut hair = survey(&base, maps)?;
    let check = Trials {
        parts,
        poses: Default::default(),
    };
    let mut rounds = 0..STIFFENINGS;
    let (mut candidate, folds) = loop {
        let mut candidate = base.clone();
        swing_all(&mut candidate, &mut hair, reference, damping)?;
        if hair.is_empty() {
            return Ok(None);
        }
        let (folds, spots) = check.spots(&candidate)?;
        if spots.is_empty() || rounds.next().is_none() {
            break (candidate, folds);
        }
        for hair in &mut hair {
            hair.stiffen(&base, &spots)?;
        }
    };
    let mut folds = check.fit(&mut candidate, folds)?;
    if motion_fit::any_squeezed(&folds) {
        tracing::warn!("using the original hair rig after the painted strand fit failed");
        unused(maps);
        return Ok(None);
    }
    if let Some(mut upper) = attenuate_upper(&candidate, &hair)? {
        let trial = check.verify(&mut upper)?;
        if motion_fit::any_squeezed(&trial) {
            tracing::warn!("keeping the strand weights after the upper shaft compressed");
        } else {
            (candidate, folds) = (upper, trial);
        }
    }
    Ok(Some(Calibration {
        candidate,
        hair,
        check,
        folds,
        reference,
    }))
}

impl Calibration {
    pub(crate) fn at(&self, amplitude: f64, maps: &Maps) -> Result<Option<(Model, FoldRows)>> {
        let reference = self.reference;
        debug_assert_eq!(reference, motion_fit::calibration_amplitude(amplitude));
        let hair = &self.hair;
        let mut candidate = self.candidate.clone();
        let folds = if amplitude == reference {
            self.folds.clone()
        } else {
            motion_fit::scale_fitted(&mut candidate, amplitude / reference)?;
            let folds = self.check.verify(&mut candidate)?;
            if motion_fit::any_squeezed(&folds) {
                unused(maps);
                return Ok(None);
            }
            folds
        };
        let mut sections = tune_sections(&candidate, hair)?;
        if let Some(fringe) = move_fringe_hinges(&sections, hair)? {
            let trial = self.check.folds(&fringe, &self.check.parts)?;
            if !motion_fit::any_squeezed(&trial) {
                return Ok(Some((fringe, trial)));
            }
            tracing::warn!("keeping the fringe hinges after a mesh compressed");
        }
        let trial = self.check.verify(&mut sections)?;
        if !motion_fit::any_squeezed(&trial) {
            return Ok(Some((sections, trial)));
        }
        tracing::warn!("keeping the hair weights after a section compressed");
        Ok(Some((candidate, folds)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::fixture::{add_part, back_hair, hair, node};
    use crate::rig::sway_map::Texture;
    use crate::rigmeasure::hair_trace;

    #[test]
    fn strands_bend_most_at_their_tips() {
        assert_eq!(weights(400.0, 400.0, 0.0, 100.0), (0.0, 0.0));
        let (upper, distal) = weights(0.0, 400.0, 0.0, 100.0);
        assert!((upper - 30.0).abs() < 1e-9);
        assert!((distal - 46.0).abs() < 1e-9);
        // The same bits as before the swing sizes were shared.
        let bits = |(upper, distal): (f64, f64)| (upper.to_bits(), distal.to_bits());
        let cases = [
            (
                (0.0, 400.0, 0.0, 100.0),
                (4629137466983448576, 4631670741773844480),
            ),
            (
                (50.0, 300.0, -20.0, 80.0),
                (4627448617123184640, 4629132068236048221),
            ),
            (
                (120.0, 200.0, 60.0, 90.0),
                (4624456657428147161, 4620970663929487897),
            ),
        ];
        for ((height, crown, tip, width), expected) in cases {
            assert_eq!(bits(weights(height, crown, tip, width)), expected);
        }
        assert_eq!(upper_response(1.0, 0.0), 1.0);
        assert!((upper_response(2.0, 0.2) - 0.7).abs() < 1e-12);
        assert_eq!(upper_response(2.0, 0.9), 1.0);
    }

    #[test]
    fn cached_poses_match_independent_playback_after_retuning() -> Result<()> {
        let mut model = hair(0.1, 0.02)?;
        let hair = install(&mut model, 4.0, 1.0, &Maps::default())?;
        let trials = Trials {
            parts: hair_parts(&model),
            poses: Default::default(),
        };
        let first = trials.folds(&model, &trials.parts)?;
        assert!(!first.is_empty());
        assert!(trials.poses.iter().all(|p| p.get().is_some()));
        motion_fit::scale_fitted(&mut model, 0.6)?;
        let tuned = tune_sections(&model, &hair)?;
        assert_eq!(
            trials.folds(&tuned, &trials.parts)?,
            motion_fit::all_folds(&tuned, &trials.parts)?
        );
        Ok(())
    }

    #[test]
    fn painted_chains_replace_the_old_strands() {
        let mut model = hair(0.1, 0.02).unwrap();
        let installed = install(&mut model, 5.0, 1.0, &Maps::default()).unwrap();
        assert_eq!(installed.len(), 1);
        assert!(
            model
                .node(&node("motion/front_hair_strand").unwrap())
                .is_none()
        );
        assert!(
            model
                .node(&node("motion/front_hair_lift").unwrap())
                .is_some()
        );
        let chains = &installed[0].chains;
        assert_eq!(chains.len(), 5);
        let responses: BTreeMap<_, _> = hair_responses(&model)
            .into_iter()
            .map(|(node, param, response)| (param, (node, response)))
            .collect();
        for chain in chains {
            for pair in chain.links.windows(2) {
                for (start, end) in [(&pair[0].xy, &pair[1].xy), (&pair[0].z, &pair[1].z)] {
                    let (parent, root) = &responses[start];
                    let (node, tip) = &responses[end];
                    assert_eq!(model.node(node).unwrap().parent(), Some(parent));
                    assert!(tip.period_s < root.period_s);
                }
            }
        }
        let links: Vec<&Link> = chains.iter().flat_map(|chain| &chain.links).collect();
        assert_eq!(hair_responses(&model).len(), 1 + 2 * links.len());
        let outputs = [links[0].xy.clone(), links[0].z.clone()];
        let trace = hair_trace(&model, &outputs).unwrap();
        assert!(
            trace
                .iter()
                .all(|values| values.iter().any(|v| v.abs() > 1e-3))
        );
        assert!(tune_sections(&model, &installed).is_ok());
    }

    #[test]
    fn locks_of_a_piece_stay_halfway_in_step() {
        let mut model = hair(0.1, 0.02).unwrap();
        let installed = install(&mut model, 5.0, 1.0, &Maps::default()).unwrap();
        let responses: BTreeMap<_, _> = hair_responses(&model)
            .into_iter()
            .map(|(_, param, response)| (param, response))
            .collect();
        let shared = installed[0].layout.timing();
        let chains = &installed[0].chains;
        assert!(chains.len() > 1 && chains.iter().all(|chain| chain.links.len() > 2));
        for chain in chains {
            let period = (shared.0 * chain.guide.period).sqrt();
            let damping = (shared.1 * chain.guide.damping).sqrt();
            for (k, link) in chain.links.iter().enumerate() {
                let (xy, z) = (&responses[&link.xy], &responses[&link.z]);
                let (quicker, calmer) = if k == 0 {
                    (period, damping)
                } else {
                    (period * 0.8_f64.powi(k as i32), 0.5)
                };
                assert!((f64::from(xy.period_s) - quicker).abs() < 1e-6);
                assert!((f64::from(xy.damping_ratio) - calmer).abs() < 1e-6);
                assert!((f64::from(z.period_s) - 0.94 * quicker).abs() < 1e-6);
                assert_eq!(z.damping_ratio, xy.damping_ratio);
            }
        }
    }

    #[test]
    fn back_hair_holds_to_the_skull_and_sways_below_the_jaw() {
        let mut model = back_hair().unwrap();
        let installed = install(&mut model, 5.0, 1.0, &Maps::default()).unwrap();
        assert_eq!(installed[0].piece, HairPiece::Back);
        let group = node("mg-back-hair").unwrap();
        let links: Vec<ParamId> = installed[0]
            .chains
            .iter()
            .flat_map(|chain| chain.links.iter().map(|link| link.xy.clone()))
            .collect();
        let swung: Vec<(&ParamId, f64)> = links.iter().map(|link| (link, 1.0)).collect();
        let rest = &geometry(&model, &[], [&group]).unwrap()[&group];
        let posed = &geometry(&model, &swung, [&group]).unwrap()[&group];
        let most = |band: std::ops::Range<f64>| {
            let moved = rest.iter().zip(posed).filter(|(p, _)| band.contains(&p.y));
            moved.map(|(p, q)| p.distance(*q)).fold(0.0, f64::max)
        };
        let (temple, below_jaw) = (most(-10.0..61.0), most(-181.0..-80.0));
        assert!(below_jaw > 1.0, "{below_jaw}");
        assert!(temple < 0.1 * below_jaw, "{temple} {below_jaw}");
    }

    /// A trusted hair sway map over `part` whose grey depends on the
    /// texture's v, 0 at the top of the part and 1 at its bottom. It has the
    /// resolution of the fixture's paint, so both end at the same outline.
    fn sway(part: &str, grey: impl Fn(f64) -> f64) -> Maps {
        let rows = 24;
        let value = Grid::from_fn(rows, 24, |j, _| {
            (grey(j as f64 / (rows - 1) as f64) * 255.0).round() as u8
        });
        let trust = Grid::new(rows, 24, 255);
        let mut maps = Maps::default();
        maps.insert(node(part).unwrap(), Texture { trust, value });
        maps
    }

    fn lower_half(v: f64) -> f64 {
        ((v - 0.5) / 0.5).max(0.0)
    }

    /// Each vertex of the group at rest, with the most any chain moves it.
    fn chain_travel(model: &Model, group: &NodeId) -> Vec<(DVec2, f64)> {
        let rest = &geometry(model, &[], [group]).unwrap()[group];
        let mut most = vec![0.0_f64; rest.len()];
        let chains = model.bindings().filter(|binding| {
            binding.node() == group && binding.params().x().as_str().contains("_chain_")
        });
        for binding in chains {
            for cell in binding.values().deform_cells().unwrap() {
                for (most, offset) in most.iter_mut().zip(cell.value.as_chunks::<2>().0) {
                    *most = most.max(f64::from(offset[0].hypot(offset[1])));
                }
            }
        }
        rest.iter().copied().zip(most).collect()
    }

    #[test]
    fn hair_a_sway_map_holds_stays_still_while_its_tips_swing() {
        let group = node("mg-back-hair").unwrap();
        let travel = |maps: &Maps| {
            let mut model = back_hair().unwrap();
            install(&mut model, 5.0, 1.0, maps).unwrap();
            chain_travel(&model, &group)
        };
        let upper = |travel: &[(DVec2, f64)]| {
            // The black half ends at y = -55, on the lattice's middle row.
            let held = travel.iter().filter(|(p, _)| p.y > -50.0);
            held.map(|(_, most)| *most).fold(0.0, f64::max)
        };
        let tips = |travel: &[(DVec2, f64)]| {
            let tips = travel.iter().filter(|(p, _)| p.y < -150.0);
            tips.map(|(_, most)| *most).fold(0.0, f64::max)
        };
        let mapped = travel(&sway("back-hair", lower_half));
        let plain = travel(&Maps::default());
        assert!(upper(&mapped) < 1e-3, "{}", upper(&mapped));
        assert!(tips(&mapped) > 1.0, "{}", tips(&mapped));
        assert!(upper(&plain) > 0.1, "{}", upper(&plain));
    }

    #[test]
    fn a_lock_released_halfway_down_swings_quicker() {
        let period = |maps: &Maps| {
            let mut model = back_hair().unwrap();
            let installed = install(&mut model, 5.0, 1.0, maps).unwrap();
            installed[0].layout.timing().0
        };
        let (mapped, plain) = (
            period(&sway("back-hair", lower_half)),
            period(&Maps::default()),
        );
        assert!(mapped < plain - 0.05, "{mapped} {plain}");
    }

    #[test]
    fn a_piece_its_map_holds_throughout_keeps_only_its_lift() {
        let mut model = hair(0.1, 0.02).unwrap();
        let folds = fit(&mut model, 2.5, 1.0, &sway("fringe", |_| 0.0)).unwrap();
        assert!(!motion_fit::any_squeezed(&folds.unwrap()));
        let outputs: Vec<String> = hair_responses(&model)
            .into_iter()
            .map(|(_, output, _)| output.as_str().to_owned())
            .collect();
        assert_eq!(outputs, ["front_hair_lift"]);
    }

    #[test]
    fn thin_strands_a_black_map_covers_are_held_throughout() {
        // Only every fourth texel column of the fringe is painted.
        let alpha = Grid::from_fn(24, 24, |_, x| if x % 4 == 0 { 255 } else { 0 });
        let mut model = hair(0.1, 0.02).unwrap();
        repaint(&mut model, "fringe", &alpha);
        let outputs = |maps: &Maps| {
            let mut model = model.clone();
            assert!(fit(&mut model, 2.5, 1.0, maps).unwrap().is_some());
            let responses = hair_responses(&model).into_iter();
            responses
                .map(|(_, output, _)| output.as_str().to_owned())
                .collect::<Vec<_>>()
        };
        let plain = outputs(&Maps::default());
        assert!(plain.iter().any(|output| output.contains("_chain_")));
        let mut black = Maps::default();
        let value = Grid::new(24, 24, 0);
        let texture = Texture {
            trust: alpha,
            value,
        };
        black.insert(node("fringe").unwrap(), texture);
        assert_eq!(outputs(&black), ["front_hair_lift"]);
    }

    /// Give a fixture part 24 by 24 paint with this alpha.
    fn repaint(model: &mut Model, part: &str, alpha: &Grid<u8>) {
        let paint = crate::grid::Rgba8::from_fn(24, 24, |y, x| [90, 60, 40, alpha[(y, x)]]);
        let texture = catchlight_core::ModelTexture {
            encoding: catchlight_core::formats::clm::TextureEncoding::Png,
            alpha: catchlight_core::formats::clm::TextureAlpha::Straight,
            data: crate::ops::pil::encode_png(&paint).unwrap().into(),
        };
        let id = catchlight_core::TexId::new(format!("tex-{part}-repainted")).unwrap();
        model
            .add_texture_with_id(id, &node(part).unwrap(), texture)
            .unwrap();
    }

    /// The back hair fixture swayed under `maps`, with or without sizing
    /// each lock's swing by its own length.
    fn swayed_back_hair(maps: &Maps, own_length: bool) -> (Hair, Vec<(DVec2, f64)>) {
        swayed(back_hair().unwrap(), maps, own_length)
    }

    fn swayed(mut model: Model, maps: &Maps, own_length: bool) -> (Hair, Vec<(DVec2, f64)>) {
        let (group, face) = (node("mg-back-hair").unwrap(), node("face").unwrap());
        let mut hair = Hair::painted(&model, HairPiece::Back, &group, &face, maps)
            .unwrap()
            .unwrap();
        if !own_length {
            hair.field.as_mut().unwrap().reach = None;
        }
        let old = hair_responses(&model);
        hair.sway(&mut model, &old, 5.0, 1.0).unwrap();
        let travel = chain_travel(&model, &group);
        (hair, travel)
    }

    fn most(travel: &[(DVec2, f64)], band: std::ops::Range<f64>) -> f64 {
        let inside = travel.iter().filter(|(p, _)| band.contains(&p.y));
        inside.map(|(_, most)| *most).fold(0.0, f64::max)
    }

    /// Back hair painted as a cap over the top half and, below a gap, one
    /// narrow lock down the middle, with a map black on the cap and
    /// ramping to white down the lock.
    fn cap_and_tail() -> (Model, Maps) {
        let mut model = back_hair().unwrap();
        let alpha = Grid::from_fn(24, 24, |y, x| match y {
            0..12 => 255,
            14.. if (9..15).contains(&x) => 255,
            _ => 0,
        });
        repaint(&mut model, "back-hair", &alpha);
        let value = Grid::from_fn(24, 24, |y, _| {
            (y.saturating_sub(14) as f64 / 9.0 * 255.0).round() as u8
        });
        let mut maps = Maps::default();
        let trust = Grid::new(24, 24, 255);
        maps.insert(node("back-hair").unwrap(), Texture { trust, value });
        (model, maps)
    }

    #[test]
    fn a_free_lock_below_held_hair_in_its_column_swings_its_own_length() {
        let (model, maps) = cap_and_tail();
        let (hair, travel) = swayed(model, &maps, true);
        let middle = 1;
        assert!(hair.mapped[middle] && !hair.held[middle]);
        // The lock hangs ten of the part's 24 rows of 250 / 24.
        let lock = 10.0 * 250.0 / 24.0;
        let length = hair.layout.guides[middle].length;
        assert!((length / lock - 1.0).abs() < 0.25, "{length} {lock}");
        let tip = most(&travel, -1e3..-160.0);
        assert!(tip > 3.0, "{tip}");
    }

    #[test]
    fn a_piece_swings_with_the_timing_of_its_unheld_columns() {
        let value = Grid::from_fn(24, 24, |y, x| {
            let v = y as f64 / 23.0;
            // The black reaches past the first column, so no grey
            // blurred out of the next one frees its edge.
            let grey = match x {
                0..10 => 0.0,
                10..16 => lower_half(v),
                _ => ((v - 0.2) / 0.8).max(0.0),
            };
            (grey * 255.0).round() as u8
        });
        let mut maps = Maps::default();
        let trust = Grid::new(24, 24, 255);
        maps.insert(node("back-hair").unwrap(), Texture { trust, value });
        let mut model = back_hair().unwrap();
        let (group, face) = (node("mg-back-hair").unwrap(), node("face").unwrap());
        let mut hair = Hair::painted(&model, HairPiece::Back, &group, &face, &maps)
            .unwrap()
            .unwrap();
        let old = hair_responses(&model);
        hair.sway(&mut model, &old, 5.0, 1.0).unwrap();
        assert_eq!(hair.held, [true, false, false]);
        let [_, short, long] = [0, 1, 2].map(|i| hair.layout.guides[i].period);
        assert!(short < long, "{short} {long}");
        // The upper median of the two swinging columns, not of all three.
        assert_eq!(hair.layout.timing_without(&hair.held).0, long);
        assert_eq!(hair.layout.timing().0, short);
        let responses: BTreeMap<_, _> = hair_responses(&model)
            .into_iter()
            .map(|(_, param, response)| (param, response))
            .collect();
        for chain in &hair.chains {
            let first = &responses[&chain.links[0].xy];
            let between = (long * chain.guide.period).sqrt();
            assert!((f64::from(first.period_s) - between).abs() < 1e-6);
        }
    }

    #[test]
    fn hair_that_lies_on_the_body_travels_no_farther_than_at_the_shoulders() {
        let (free, loose) = swayed_back_hair(&Maps::default(), true);
        let mut maps = Maps::default();
        maps.lies_below = Some(-60.0);
        let (hair, travel) = swayed_back_hair(&maps, true);
        for (guide, free) in hair.layout.guides.iter().zip(&free.layout.guides) {
            assert!(guide.tip().y > -70.0 && guide.length < free.length);
        }
        assert!(hair.timing().0 < free.timing().0);
        let tips = -1e3..-150.0;
        assert!(most(&travel, tips.clone()) < 0.5 * most(&travel, -75.0..-45.0));
        assert!(most(&travel, tips.clone()) < 0.4 * most(&loose, tips));
    }

    #[test]
    fn a_mapped_piece_swings_with_the_timing_of_its_longest_lock() {
        // Two locks end halfway down beside one that hangs the whole part;
        // each ramps from black at the top to white at its own tip.
        let mut model = back_hair().unwrap();
        let long = |x: usize| (10..14).contains(&x);
        let alpha = Grid::from_fn(24, 24, |y, x| if y < 12 || long(x) { 255 } else { 0 });
        repaint(&mut model, "back-hair", &alpha);
        let value = Grid::from_fn(24, 24, |y, x| {
            let tip = if long(x) { 23.0 } else { 11.0 };
            ((y as f64 / tip).min(1.0) * 255.0).round() as u8
        });
        let mut maps = Maps::default();
        maps.insert(
            node("back-hair").unwrap(),
            Texture {
                trust: alpha,
                value,
            },
        );
        let (hair, _) = swayed(model, &maps, true);
        assert_eq!(hair.held, [false; 3]);
        let guides = &hair.layout.guides;
        let periods = [0, 1, 2].map(|i| guides[i].period);
        assert!(guides[1].length > guides[0].length.max(guides[2].length));
        assert!(periods[1] > periods[0].max(periods[2]), "{periods:?}");
        assert_eq!(hair.timing(), (periods[1], guides[1].damping));
        assert!(hair.layout.timing().0 < periods[1]);
    }

    #[test]
    fn hair_a_black_map_holds_throughout_builds_no_chain_and_a_valid_model() {
        let black = sway("back-hair", |_| 0.0);
        let (hair, travel) = swayed_back_hair(&black, true);
        assert!(hair.layout.guides.iter().all(|guide| guide.length == 0.0));
        assert!(hair.held.iter().all(|&held| held));
        assert!(hair.chains.is_empty());
        assert_eq!(most(&travel, -1e3..1e3), 0.0);

        let mut model = back_hair().unwrap();
        crate::rig::fits::fit_hair_with(&mut model, 2.5, 1.0, &black).unwrap();
        let outputs: Vec<String> = hair_responses(&model)
            .into_iter()
            .map(|(_, output, _)| output.as_str().to_owned())
            .collect();
        assert_eq!(outputs, ["back_hair_lift"]);
        let back = node("back-hair").unwrap();
        assert!(model.slots(&back).is_none_or(<[_]>::is_empty));
        Model::from_clm_bytes(&model.to_clm_bytes().unwrap()).unwrap();
    }

    #[test]
    fn a_short_lock_above_a_long_one_swings_by_its_own_length() {
        // The short lock is the top quarter, held by a band down to 0.4.
        let stacked = sway("back-hair", |v| {
            if v < 0.25 {
                v / 0.25
            } else if v < 0.4 {
                0.0
            } else {
                (v - 0.4) / 0.6
            }
        });
        let (hair, scaled) = swayed_back_hair(&stacked, true);
        let (_, unscaled) = swayed_back_hair(&stacked, false);
        for guide in &hair.layout.guides {
            // The long run is about 0.6 of the path, both runs about 0.85.
            let whole: f64 = guide.path.windows(2).map(|p| p[0].distance(p[1])).sum();
            let share = guide.length / whole;
            assert!((0.5..0.7).contains(&share), "{share}");
        }
        // The short lock's white tip lies at y = 7.5, the long lock's below -150.
        let ratio = |travel: &[(DVec2, f64)]| most(travel, 5.0..35.0) / most(travel, -1e3..-150.0);
        assert!(ratio(&scaled) < 0.5, "{}", ratio(&scaled));
        assert!(
            ratio(&scaled) < 0.5 * ratio(&unscaled),
            "{}",
            ratio(&unscaled)
        );
    }

    #[test]
    fn a_map_holding_no_hair_leaves_each_lock_its_full_swing() {
        let grey = sway("back-hair", |v| 0.3 + 0.7 * v);
        let (hair, travel) = swayed_back_hair(&grey, true);
        assert!(hair.field.as_ref().unwrap().reach.is_none());
        assert_eq!(travel, swayed_back_hair(&grey, false).1);
        assert!(most(&travel, -1e3..-150.0) > 1.0);
    }

    #[test]
    fn fitted_hair_stays_open() {
        let mut model = hair(0.1, 0.02).unwrap();
        let folds = fit(&mut model, 2.5, 1.0, &Maps::default())
            .unwrap()
            .unwrap();
        assert!(!motion_fit::any_squeezed(&folds));
        assert!(hair_responses(&model).len() > 2);
    }

    #[test]
    fn hair_swings_less_around_a_fold_and_as_before_elsewhere() {
        let model = back_hair().unwrap();
        let mut hair = survey(&model, &Maps::default()).unwrap().remove(0);
        let part = hair.parts[0].clone();
        let triangle = mesh(&model, &part).unwrap().tris[0];
        let fold = triangle.map(|i| hair.world[&part][i]).iter().sum::<DVec2>() / 3.0;
        for round in 1..3 {
            hair.stiffen(&model, &Spots::from([(part.clone(), 0)]))
                .unwrap();
            let free = hair.world[&hair.group].iter().zip(&hair.free);
            let (near, far): (Vec<_>, Vec<_>) =
                free.partition(|(p, _)| p.distance(fold) < EASE_REACH * hair.face_width);
            assert!(!near.is_empty() && far.len() > near.len());
            assert!(near.iter().all(|(_, free)| **free < 1.0));
            assert!(far.iter().all(|(_, free)| **free == 1.0));
            let least = near.iter().map(|(_, free)| **free).fold(1.0, f64::min);
            assert!(least >= (1.0 - EASE).powi(round), "{least}");
        }
    }

    #[test]
    fn hair_without_a_face_or_paint_is_left_alone() {
        let before = hair(0.1, 0.02).unwrap();
        let untouched = |mut model: Model| {
            let bytes = model.to_clm_bytes().unwrap();
            assert!(
                fit(&mut model, 2.5, 1.0, &Maps::default())
                    .unwrap()
                    .is_none()
            );
            assert_eq!(model.to_clm_bytes().unwrap(), bytes);
        };
        let mut model = before.clone();
        model.delete_node(&node("face").unwrap()).unwrap();
        untouched(model);
        let mut model = before;
        model.delete_node(&node("fringe").unwrap()).unwrap();
        let area = Rect::new(-60.0, 0.0, 60.0, 100.0);
        let group = node("mg-hair").unwrap();
        add_part(&mut model, "hair-shadow", &group, area).unwrap();
        untouched(model);
    }
}

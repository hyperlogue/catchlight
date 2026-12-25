use std::borrow::Cow;
use std::fmt;
use std::sync::Arc;

use catchlight_core::formats::clm::{
    ClmBinding, ClmBindingValues, ClmCell, ClmCells, ClmNode, ClmNodeKind, ClmParam, ClmSlot,
    ClmSlotPair, ClmStructure, ClmWeld,
};
use catchlight_core::{InterpolateMode, ModelError, NodeId, ParamId, SlotId};
use glam::{DVec2, dvec2};

use super::frame::Roll;
use super::layers::{HairPiece, Layer, Rect, Stack};
use super::parts::{PartMesh, guided_lattice, lattice};
use super::{compact, sampling};
use crate::clm::{self, NodeKind};
use crate::error::{Result, RigError};
use crate::ops::mesh::Triangle;
use crate::ops::par;

/// A control of the model: its id, its range and where it rests.
#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub id: Cow<'static, str>,
    pub min: f64,
    pub max: f64,
    pub default: f64,
}

impl Param {
    /// Nothing may move at `default`, which is how the character was drawn.
    #[must_use]
    pub const fn new(id: &'static str, min: f64, max: f64, default: f64) -> Self {
        Self {
            id: Cow::Borrowed(id),
            min,
            max,
            default,
        }
    }

    fn position(&self, value: f64) -> f64 {
        (value - self.min) / (self.max - self.min)
    }

    /// Where the runtime reads `value` along this param's keys: it scales in
    /// f32, and a key written any other way can miss the default by a
    /// rounding step, so the rest pose would blend in a little of the next
    /// key's pose.
    fn read_at(&self, value: f64) -> f32 {
        let (min, max) = (self.min as f32, self.max as f32);
        ((value as f32).clamp(min, max) - min) / (max - min)
    }
}

/// A param and the values of it that a motion is worked out for, from the
/// least to the greatest. The model goes straight from one to the next.
#[derive(Debug, Clone, PartialEq)]
pub struct Axis {
    pub param: Param,
    pub keys: Vec<f64>,
}

impl Axis {
    /// `keys` rise, and the default of `param` is one of them.
    #[must_use]
    pub fn new(param: &Param, keys: impl Into<Vec<f64>>) -> Self {
        Self {
            param: param.clone(),
            keys: keys.into(),
        }
    }

    pub(crate) fn positions(&self) -> Vec<f64> {
        self.keys.iter().map(|&k| self.param.position(k)).collect()
    }
}

pub type Value<'a> = Arc<dyn Fn(&[f64]) -> f64 + Send + Sync + 'a>;
pub type Field<'a> = Arc<dyn Fn(&[DVec2], &[f64]) -> Vec<DVec2> + Send + Sync + 'a>;

/// How one param or two together move points. Points are in pixels of the
/// drawing, with y down.
#[derive(Clone)]
pub struct Deform<'a> {
    pub axes: Vec<Axis>,
    /// Takes points at rest and the value of each axis, and gives where each
    /// point goes.
    pub field: Field<'a>,
}

impl fmt::Debug for Deform<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = f.debug_struct("Deform");
        out.field("axes", &self.axes).finish_non_exhaustive()
    }
}

impl<'a> Deform<'a> {
    /// `field` moves all points of a mesh at once, and gives back as many.
    pub fn new(
        axes: impl Into<Vec<Axis>>,
        field: impl Fn(&[DVec2], &[f64]) -> Vec<DVec2> + Send + Sync + 'a,
    ) -> Self {
        Self {
            axes: axes.into(),
            field: Arc::new(field),
        }
    }

    /// `field` moves each point by itself.
    pub fn each(
        axes: impl Into<Vec<Axis>>,
        field: impl Fn(DVec2, &[f64]) -> DVec2 + Send + Sync + 'a,
    ) -> Self {
        Self::new(axes, move |points, values| {
            points.iter().map(|&p| field(p, values)).collect()
        })
    }

    /// What `next`, which follows the same param, does after this.
    pub(crate) fn then(self, next: Self) -> Self {
        Self::new(self.axes, move |points, values| {
            (next.field)(&(self.field)(points, values), values)
        })
    }

    /// `field` moves points in the frame in which the head is upright, as the
    /// [`Anchors`](crate::Anchors) measure it.
    pub fn aligned(
        roll: Roll,
        axes: impl Into<Vec<Axis>>,
        field: impl Fn(&[DVec2], &[f64]) -> Vec<DVec2> + Send + Sync + 'a,
    ) -> Self {
        Self::new(axes, move |points, values| {
            let aligned: Vec<DVec2> = points.iter().map(|&p| roll.to_aligned(p)).collect();
            let posed = field(&aligned, values).into_iter();
            posed.map(|p| roll.to_canvas(p)).collect()
        })
    }

    /// The points at every combination of keys.
    fn poses(&self, points: &[DVec2]) -> Vec<Vec<DVec2>> {
        par::map(&poses(&self.axes), |values| {
            let posed = (self.field)(points, values);
            assert_eq!(posed.len(), points.len(), "a deform places every point");
            posed
        })
    }

    fn offsets(&self, points: &[DVec2]) -> Vec<Vec<DVec2>> {
        let mut out = self.poses(points);
        for posed in &mut out {
            for (p, rest) in posed.iter_mut().zip(points) {
                *p -= *rest;
            }
        }
        out
    }

    fn sample(&self, points: &[DVec2]) -> (Vec<Axis>, ClmCells<Vec<f32>>) {
        self.sample_offsets(self.offsets(points))
    }

    fn sample_offsets(&self, mut probes: Vec<Vec<DVec2>>) -> (Vec<Axis>, ClmCells<Vec<f32>>) {
        for offset in probes.iter_mut().flatten() {
            *offset = offset.as_vec2().as_dvec2();
        }
        let axis = |d: usize| self.axes.get(d);
        let keep = sampling::keys(
            &[0, 1].map(|d| axis(d).map_or_else(|| vec![0.0], Axis::positions)),
            [0, 1].map(|d| axis(d).map_or(0.0, |a| a.param.position(a.param.default))),
            &probes,
        );
        let kept = |(axis, keep): (&Axis, &Vec<usize>)| {
            Axis::new(
                &axis.param,
                keep.iter().map(|&i| axis.keys[i]).collect::<Vec<_>>(),
            )
        };
        let across = axis(1).map_or(1, |axis| axis.keys.len());
        let axes: Vec<Axis> = self.axes.iter().zip(&keep).map(kept).collect();
        let cells = cells(&axes, |x, y| {
            probes[keep[0][x] * across + keep[1][y]]
                .iter()
                .flat_map(|d| [d.x as f32, -d.y as f32])
                .collect()
        });
        (axes, cells)
    }
}

/// How much of its opacity one param or two together leave a part.
#[derive(Clone)]
pub struct Fade<'a> {
    pub axes: Vec<Axis>,
    /// Takes the value of each axis and gives the share, from 0 to 1.
    pub value: Value<'a>,
}

impl fmt::Debug for Fade<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = f.debug_struct("Fade");
        out.field("axes", &self.axes).finish_non_exhaustive()
    }
}

impl<'a> Fade<'a> {
    /// `value` gives the share that shows at the value of each axis.
    pub fn new(
        axes: impl Into<Vec<Axis>>,
        value: impl Fn(&[f64]) -> f64 + Send + Sync + 'a,
    ) -> Self {
        Self {
            axes: axes.into(),
            value: Arc::new(value),
        }
    }
}

/// A piece on its mesh, with what moves and fades it.
#[derive(Debug, Clone)]
pub struct Part<'a> {
    /// One of [`Rig::pieces`](crate::Rig::pieces).
    pub layer: &'a Layer,
    /// The seams in [`Motion::welds`](crate::motion::Motion::welds) go by the
    /// numbers of its vertices, so another mesh needs seams of its own.
    pub mesh: PartMesh,
    /// Each moves the mesh from where it is at rest. What they do adds up.
    pub deforms: Vec<Deform<'a>>,
    pub fades: Vec<Fade<'a>>,
    /// Its place in the paint order, if not that of its piece.
    pub draw_rank: Option<f64>,
}

impl<'a> Part<'a> {
    /// `layer` on `mesh`, with nothing that moves it yet.
    #[must_use]
    pub const fn new(layer: &'a Layer, mesh: PartMesh) -> Self {
        Self {
            layer,
            mesh,
            deforms: Vec::new(),
            fades: Vec::new(),
            draw_rank: None,
        }
    }

    /// The box around its mesh, in the frame that `roll` turns upright.
    #[must_use]
    pub fn bounds(&self, roll: &Roll) -> Rect {
        let verts = self.mesh.verts.iter();
        Rect::of(&verts.map(|&p| roll.to_aligned(p)).collect::<Vec<_>>())
    }
}

/// A grid that carries groups and parts. They move within it, and it moves
/// with them within the group that holds it.
#[derive(Debug, Clone)]
pub struct Group<'a> {
    pub name: String,
    /// What moves the grid. It must rest where the params do.
    pub deforms: Vec<Deform<'a>>,
    /// Columns and rows of the grid, or [`Self::TRIANGLE`].
    pub cells: (usize, usize),
    /// Vertices and triangles to use instead of cells. They reach past
    /// everything the group holds.
    pub mesh: Option<(Vec<DVec2>, Vec<Triangle>)>,
    pub children: Vec<Node<'a>>,
    /// Points that vertices of the grid have to lie on.
    pub guide_points: Option<Vec<DVec2>>,
    /// Heights in the drawing at which the grid has to have a row.
    pub guide_rows: Vec<f64>,
}

impl<'a> Group<'a> {
    /// One triangle around all of it, for what moves without a bend. It has one
    /// affine map, even when the parent bends. A rectangular cell has two and
    /// can kink at the diagonal.
    pub const TRIANGLE: (usize, usize) = (0, 0);

    /// A grid of `cells` around `children` that `deforms` move.
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        deforms: impl Into<Vec<Deform<'a>>>,
        cells: (usize, usize),
        children: Vec<Node<'a>>,
    ) -> Self {
        Self {
            name: name.into(),
            deforms: deforms.into(),
            cells,
            mesh: None,
            children,
            guide_points: None,
            guide_rows: Vec::new(),
        }
    }
}

/// What a group holds.
#[derive(Debug, Clone)]
pub enum Node<'a> {
    Group(Group<'a>),
    Part(Part<'a>),
}

impl Node<'_> {
    /// Whether there is a part in it. A group without one is left out.
    fn shows(&self) -> bool {
        match self {
            Self::Group(group) => group.children.iter().any(Self::shows),
            Self::Part(_) => true,
        }
    }
}

impl<'a> From<Group<'a>> for Node<'a> {
    fn from(group: Group<'a>) -> Self {
        Self::Group(group)
    }
}

impl<'a> From<Part<'a>> for Node<'a> {
    fn from(part: Part<'a>) -> Self {
        Self::Part(part)
    }
}

/// The values at which a model samples what moves along `axes`: every
/// combination of their keys.
#[must_use]
pub fn poses(axes: &[Axis]) -> Vec<Vec<f64>> {
    axes.iter().fold(vec![Vec::new()], |poses, axis| {
        poses
            .iter()
            .flat_map(|pose| {
                axis.keys.iter().map(move |&key| {
                    let mut pose = pose.clone();
                    pose.push(key);
                    pose
                })
            })
            .collect()
    })
}

pub fn cells<T>(axes: &[Axis], mut value: impl FnMut(usize, usize) -> T) -> ClmCells<T> {
    assert!((1..=2).contains(&axes.len()));
    let rows = axes.get(1).map_or(1, |axis| axis.keys.len());
    let mut cells = Vec::with_capacity(rows * axes[0].keys.len());
    for y in 0..rows {
        for x in 0..axes[0].keys.len() {
            cells.push(ClmCell {
                x: x as u32,
                y: y as u32,
                value: value(x, y),
            });
        }
    }
    ClmCells { cells }
}

#[must_use]
pub fn opacity(fade: &Fade<'_>) -> ClmCells<f32> {
    cells(&fade.axes, |x, y| {
        let keys = fade.axes.iter().zip([x, y]);
        let pose: Vec<f64> = keys.map(|(axis, i)| axis.keys[i]).collect();
        (fade.value)(&pose) as f32
    })
}

fn envelope(points: &[DVec2], deforms: &[Deform<'_>]) -> Rect {
    let mut bounds = Rect::of(points);
    for posed in deforms.iter().flat_map(|deform| deform.poses(points)) {
        bounds = bounds.union(&Rect::of(&posed));
    }
    bounds
}

#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    pub verts: Vec<DVec2>,
    pub tris: Vec<Triangle>,
    pub reach: Rect,
    pub groups: Vec<Self>,
}

const PAD: f64 = 0.06;
const PAD_LEAST: f64 = 3.0;

type Samples = Vec<(Vec<Axis>, ClmCells<Vec<f32>>)>;

fn layout(group: &Group<'_>, mut samples: Option<&mut Vec<Samples>>) -> Result<Placed> {
    // Record groups in the same pre-order that add_group visits them.
    let slot = samples.as_deref_mut().map(|out| {
        out.push(Vec::new());
        out.len() - 1
    });
    let mut groups = Vec::new();
    let mut bounds = Vec::with_capacity(group.children.len());
    for child in group.children.iter().filter(|child| child.shows()) {
        bounds.push(Some(match child {
            Node::Group(child) => {
                let placed = layout(child, samples.as_deref_mut())?;
                let reach = placed.reach;
                groups.push(placed);
                reach
            }
            Node::Part(part)
                if group.cells == Group::TRIANGLE || HairPiece::of(part.layer).is_some() =>
            {
                // A row can slide under several controls at once, and several
                // springs swing a strand. Sum the ranges of each vertex so that
                // it can never leave the grid.
                let points = &part.mesh.verts;
                let mut ends: Vec<_> = points.iter().map(|&p| [p; 2]).collect();
                for deform in &part.deforms {
                    let poses = deform.offsets(points);
                    for (at, [low, high]) in ends.iter_mut().enumerate() {
                        let offsets = poses.iter().map(|offsets| offsets[at]);
                        *low += offsets.clone().fold(DVec2::INFINITY, DVec2::min);
                        *high += offsets.fold(DVec2::NEG_INFINITY, DVec2::max);
                    }
                }
                Rect::of(ends.as_flattened())
            }
            Node::Part(part) => envelope(&part.mesh.verts, &part.deforms),
        }));
    }
    let frame = Rect::union_all(bounds)
        .ok_or_else(|| RigError::Rig(format!("{} has nothing to deform", group.name)))?
        .pad(PAD, PAD_LEAST);
    let (cols, rows) = group.cells;
    let (verts, tris) = match &group.guide_points {
        _ if group.mesh.is_some() => group.mesh.clone().unwrap_or_default(),
        None if group.cells == Group::TRIANGLE => {
            let top = dvec2(frame.cx(), frame.y0 - frame.h());
            let right = dvec2(frame.cx() + frame.w(), frame.y1);
            let left = dvec2(frame.cx() - frame.w(), frame.y1);
            (vec![top, right, left], vec![[0, 1, 2]])
        }
        None => {
            let (verts, _, tris) = lattice(&frame, cols, rows, &group.guide_rows);
            (verts, tris)
        }
        Some(points) => guided_lattice(&frame, cols, rows, points),
    };
    let reach = if let (Some(out), Some(index)) = (samples, slot) {
        let mut reach = Rect::of(&verts);
        for deform in &group.deforms {
            let mut posed = deform.poses(&verts);
            for points in &mut posed {
                reach = reach.union(&Rect::of(points));
                for (p, rest) in points.iter_mut().zip(&verts) {
                    *p -= *rest;
                }
            }
            out[index].push(deform.sample_offsets(posed));
        }
        reach
    } else {
        envelope(&verts, &group.deforms)
    };
    Ok(Placed {
        verts,
        tris,
        reach,
        groups,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct Binding {
    pub node: usize,
    pub axes: Vec<Axis>,
    pub values: ClmBindingValues,
}

/// The farthest that two vertices of a seam lie apart at rest, in pixels of the
/// drawing.
const SEAM: f64 = 0.1;

/// Vertices of two parts, by name, that meet at rest and stay together.
/// The second part follows the first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Weld {
    pub parts: [String; 2],
    pub pairs: Vec<[usize; 2]>,
}

impl Weld {
    fn refused(&self, why: &str) -> RigError {
        let [held, follows] = &self.parts;
        RigError::Rig(format!("the seam of {held} and {follows} {why}"))
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Model {
    pub nodes: Vec<clm::Node>,
    pub params: Vec<Param>,
    pub bindings: Vec<Binding>,
    pub welds: Vec<Weld>,
}

#[must_use]
pub fn to_world(p: DVec2, world: DVec2) -> DVec2 {
    dvec2(p.x - world.x / 2.0, world.y / 2.0 - p.y)
}

#[must_use]
pub fn to_canvas(p: DVec2, world: DVec2) -> DVec2 {
    dvec2(p.x + world.x / 2.0, world.y / 2.0 - p.y)
}

fn stays_put(points: &[DVec2], deform: &Deform<'_>) -> bool {
    let rest: Vec<f64> = deform.axes.iter().map(|axis| axis.param.default).collect();
    let posed = (deform.field)(points, &rest);
    posed
        .iter()
        .zip(points)
        .all(|(q, p)| (*q - *p).abs().cmple(p.abs() * 1e-5 + 1e-4).all())
}

pub fn flatten(root: &Group<'_>, stack: &Stack) -> Result<Model> {
    let mut model = Model::default();
    model.nodes.push(clm::Node {
        kind: NodeKind::Group,
        parent: None,
        name: "Puppet".to_owned(),
        z_order: 0.0,
        id: None,
    });
    let mut samples = Vec::new();
    let placed = layout(root, Some(&mut samples))?;
    model.add_group(root, &placed, 0, stack, &mut samples.into_iter())?;
    Ok(model)
}

impl Model {
    fn note(&mut self, param: &Param) {
        if self.params.iter().all(|noted| noted.id != param.id) {
            self.params.push(param.clone());
        }
    }

    fn add_deforms(
        &mut self,
        node: usize,
        samples: impl IntoIterator<Item = (Vec<Axis>, ClmCells<Vec<f32>>)>,
    ) {
        for (axes, cells) in samples {
            for axis in &axes {
                self.note(&axis.param);
            }
            self.bindings.push(Binding {
                node,
                axes,
                values: ClmBindingValues::Deform(cells),
            });
        }
    }

    fn add_group(
        &mut self,
        group: &Group<'_>,
        placed: &Placed,
        parent: usize,
        stack: &Stack,
        samples: &mut impl Iterator<Item = Samples>,
    ) -> Result<()> {
        let node = self.nodes.len();
        self.nodes.push(clm::Node {
            kind: NodeKind::MeshGroup(PartMesh {
                verts: placed
                    .verts
                    .iter()
                    .map(|&p| to_world(p, stack.world))
                    .collect(),
                uvs: vec![DVec2::ZERO; placed.verts.len()],
                tris: placed.tris.clone(),
            }),
            parent: Some(parent),
            name: group.name.clone(),
            z_order: 0.0,
            id: Some(format!(
                "mg-{}",
                group.name.to_lowercase().replace(' ', "-")
            )),
        });
        if !group.deforms.iter().all(|d| stays_put(&placed.verts, d)) {
            return Err(RigError::Rig(format!(
                "{} must not move at its parameters' defaults",
                group.name
            )));
        }
        let prepared = samples.next().unwrap_or_default();
        if prepared.is_empty() {
            self.add_deforms(node, group.deforms.iter().map(|d| d.sample(&placed.verts)));
        } else {
            self.add_deforms(node, prepared);
        }
        let mut groups = placed.groups.iter();
        for child in group.children.iter().filter(|child| child.shows()) {
            match child {
                Node::Group(child) => {
                    if let Some(placed) = groups.next() {
                        self.add_group(child, placed, node, stack, samples)?;
                    }
                }
                Node::Part(part) => self.add_part(part, node, stack),
            }
        }
        Ok(())
    }

    fn add_part(&mut self, part: &Part<'_>, parent: usize, stack: &Stack) {
        let layer = part.layer;
        let mesh = &part.mesh;
        let node = self.nodes.len();
        let rank = part.draw_rank.unwrap_or(layer.rank as f64);
        self.nodes.push(clm::Node {
            kind: NodeKind::Part(clm::Part {
                mesh: PartMesh {
                    verts: mesh
                        .verts
                        .iter()
                        .map(|&p| to_world(p, stack.world))
                        .collect(),
                    ..mesh.clone()
                },
                albedo: layer.rank,
                opacity: layer.opacity,
                blend: layer.blend,
                masks: Vec::new(),
            }),
            parent: Some(parent),
            name: layer.name.clone(),
            z_order: rank - (stack.layers.len() as f64 - 1.0),
            id: None,
        });
        self.add_deforms(node, part.deforms.iter().map(|d| d.sample(&mesh.verts)));
        for fade in &part.fades {
            for axis in &fade.axes {
                self.note(&axis.param);
            }
            self.bindings.push(Binding {
                node,
                axes: fade.axes.clone(),
                values: ClmBindingValues::Opacity(opacity(fade)),
            });
        }
    }

    pub fn structure(&self) -> Result<ClmStructure> {
        let ids = clm::node_ids(&self.nodes)?;
        let params = self.params.iter().map(|param| {
            Ok(ClmParam {
                id: param_id(param)?,
                name: param.id.to_string(),
                min: param.min as f32,
                max: param.max as f32,
                default: param.default as f32,
            })
        });
        let bindings = self.bindings.iter().map(|b| binding(b, &ids));
        let mut doc = ClmStructure {
            nodes: clm::node_rows(&self.nodes, &ids)?,
            params: params.collect::<Result<_>>()?,
            bindings: bindings.collect::<Result<_>>()?,
            ..ClmStructure::default()
        };
        compact::bindings(&mut doc.bindings);
        for weld in &self.welds {
            doc.welds.push(self.weld(weld, &mut doc.nodes)?);
        }
        Ok(doc)
    }

    fn weld(&self, weld: &Weld, rows: &mut [ClmNode]) -> Result<ClmWeld> {
        let part = |name: &String| {
            let mut nodes = self.nodes.iter().enumerate();
            let found = nodes.find_map(|(at, node)| match &node.kind {
                NodeKind::Part(part) if node.name == *name => Some((at, &part.mesh.verts)),
                _ => None,
            });
            found.ok_or_else(|| weld.refused(&format!("has no part {name}")))
        };
        let ends = [part(&weld.parts[0])?, part(&weld.parts[1])?];
        let meets = |&[i, j]: &[usize; 2]| {
            let pair = ends[0].1.get(i).zip(ends[1].1.get(j));
            pair.is_some_and(|(p, q)| p.distance(*q) < SEAM)
        };
        if !weld.pairs.iter().all(meets) {
            let why = "goes by the numbers of their vertices, and those do not meet at rest";
            return Err(weld.refused(why));
        }
        let [a, b] = ends.map(|(end, _)| rows[end].id.clone());
        let mut pairs = Vec::with_capacity(weld.pairs.len());
        for (count, vertices) in weld.pairs.iter().enumerate() {
            let slot = SlotId::new(format!("{b}-seam-{count}")).map_err(ModelError::from)?;
            for (&(end, _), &vertex) in ends.iter().zip(vertices) {
                if let ClmNodeKind::Part(part) = &mut rows[end].kind {
                    part.slots.push(ClmSlot {
                        id: slot.clone(),
                        vertex: Some(vertex as u32),
                    });
                }
            }
            pairs.push(ClmSlotPair {
                a: slot.clone(),
                b: slot,
                weight: 1.0,
            });
        }
        Ok(ClmWeld { a, b, pairs })
    }
}

pub fn param_id(param: &Param) -> Result<ParamId> {
    Ok(ParamId::new(&param.id).map_err(ModelError::from)?)
}

fn binding(binding: &Binding, ids: &[NodeId]) -> Result<ClmBinding> {
    let positions = |axis: &Axis| {
        axis.keys
            .iter()
            .map(|&key| axis.param.read_at(key))
            .collect()
    };
    Ok(ClmBinding {
        params: binding
            .axes
            .iter()
            .map(|axis| param_id(&axis.param))
            .collect::<Result<_>>()?,
        key_positions: binding.axes.iter().map(positions).collect(),
        node: ids[binding.node].clone(),
        interpolate_mode: InterpolateMode::Linear,
        values: binding.values.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Rgba8;

    const YAW: Param = Param::new("head_yaw", -30.0, 30.0, 0.0);
    const OPEN: Param = Param::new("mouth_open", 0.0, 1.0, 0.0);

    fn stack() -> Stack {
        let layer = |name: &str| {
            let image = Rgba8::new(4, 4, [9, 9, 9, 255]);
            Layer::new(name, [10.0, 10.0, 4.0, 4.0], image)
        };
        Stack::new(dvec2(40.0, 60.0), vec![layer("face"), layer("front hair")])
    }

    fn part(layer: &Layer) -> Part<'_> {
        let (verts, uvs, tris) = lattice(&Rect::new(10.0, 10.0, 14.0, 14.0), 1, 1, &[]);
        Part::new(layer, PartMesh { verts, uvs, tris })
    }

    fn shift<'a>(param: &Param, keys: &[f64], x: f64) -> Deform<'a> {
        Deform::each([Axis::new(param, keys)], move |p, v| {
            p + DVec2::X * x * v[0]
        })
    }

    #[test]
    fn a_tree_becomes_nodes_params_and_bindings() {
        let stack = stack();
        let mut face = part(&stack.layers[0]);
        face.fades.push(Fade::new(
            [
                Axis::new(&OPEN, [0.0, 0.5, 1.0]),
                Axis::new(&YAW, [-30.0, 30.0]),
            ],
            |v| v[0] + v[1] / 100.0,
        ));
        let mut hair = part(&stack.layers[1]);
        hair.draw_rank = Some(1.5);
        let turn = shift(&YAW, &[-30.0, -15.0, 0.0, 15.0, 30.0], 0.1);
        let inner = Group::new("Front Hair", [turn], (2, 1), vec![hair.into()]);
        let root = Group::new("Body", [], (1, 1), vec![face.into(), inner.into()]);
        let model = flatten(&root, &stack).unwrap();

        let names: Vec<_> = model.nodes.iter().map(|n| (&*n.name, n.parent)).collect();
        assert_eq!(
            names,
            [
                ("Puppet", None),
                ("Body", Some(0)),
                ("face", Some(1)),
                ("Front Hair", Some(1)),
                ("front hair", Some(3)),
            ]
        );
        assert_eq!(
            (model.nodes[2].z_order, model.nodes[4].z_order),
            (-1.0, 0.5)
        );
        let NodeKind::MeshGroup(frame) = &model.nodes[3].kind else {
            unreachable!()
        };
        assert_eq!(frame.verts[0], dvec2(7.0 - 20.0, 30.0 - 7.0));
        assert_eq!(frame.verts.len(), 6);

        let doc = model.structure().unwrap();
        let params: Vec<&str> = doc.params.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(params, ["mouth_open", "head_yaw"]);
        assert_eq!(doc.nodes[3].id.as_str(), "mg-front-hair");
        let [fade, turn] = &doc.bindings[..] else {
            unreachable!()
        };
        assert_eq!(fade.key_positions, [vec![0.0, 0.5, 1.0], vec![0.0, 1.0]]);
        let ClmBindingValues::Opacity(cells) = &fade.values else {
            unreachable!()
        };
        let cells: Vec<_> = cells.cells.iter().map(|c| (c.x, c.y, c.value)).collect();
        assert_eq!(cells[..2], [(0, 0, -0.3), (1, 0, 0.2)]);
        assert_eq!(cells[3], (0, 1, 0.3));
        assert_eq!(turn.key_positions, [vec![0.0, 0.5, 1.0]]);
        let ClmBindingValues::Deform(cells) = &turn.values else {
            unreachable!()
        };
        assert_eq!(cells.cells[2].value[..4], [3.0, 0.0, 3.0, 0.0]);
    }

    #[test]
    fn a_frame_holds_everything_its_children_reach() {
        let stack = stack();
        let mut moving = part(&stack.layers[0]);
        moving.deforms.push(shift(&YAW, &[-30.0, 30.0], 1.0));
        let inner = Group::new("Inner", [], (1, 1), vec![moving.into()]);
        let mut outer = Group::new("Outer", [], (1, 1), vec![inner.into()]);
        let placed = layout(&outer, None).unwrap();
        let held = &placed.groups[0].reach;
        assert!((held.x0 - (-20.0 - 64.0 * 0.06)).abs() < 1e-9);
        assert!((held.y1 - 17.0).abs() < 1e-9);
        assert!(placed.reach.x0 < held.x0);

        outer.guide_points = Some(vec![dvec2(12.0, 12.0)]);
        outer
            .children
            .push(Group::new("Empty", [], (1, 1), vec![]).into());
        assert_eq!(layout(&outer, None).unwrap().verts.len(), 5);
        outer.children.remove(0);
        assert!(layout(&outer, None).is_err());
    }

    #[test]
    fn a_frame_holds_a_strand_that_all_its_springs_swing_at_once() {
        let stack = stack();
        for (layer, reach) in stack.layers.iter().zip([44.0, 74.0]) {
            let mut moving = part(layer);
            moving.deforms.push(shift(&YAW, &[-30.0, 30.0], 1.0));
            moving.deforms.push(shift(&YAW, &[-30.0, 30.0], 1.0));
            let group = Group::new("Head", [], (1, 1), vec![moving.into()]);
            let frame = layout(&group, None).unwrap().reach;
            assert!(frame.x1 > reach && frame.x1 < reach + 12.0, "{frame:?}");
        }
    }

    #[test]
    fn a_seam_joins_vertices_that_meet() {
        let stack = stack();
        let parts = stack.layers.iter().map(|layer| part(layer).into());
        let root = Group::new("Body", [], (1, 1), parts.collect());
        let mut model = flatten(&root, &stack).unwrap();
        let mut sewn = |parts: [&str; 2], pair| {
            model.welds = vec![Weld {
                parts: parts.map(str::to_owned),
                pairs: vec![pair],
            }];
            model.structure()
        };
        let both = ["face", "front hair"];
        assert!(sewn(both, [1, 1]).is_ok());
        for (parts, pair) in [(both, [0, 1]), (both, [0, 9]), (["face", "horn"], [0, 0])] {
            let error = sewn(parts, pair).unwrap_err().to_string();
            assert!(parts.iter().all(|part| error.contains(part)), "{error}");
        }
    }

    #[test]
    fn a_group_must_rest_at_its_defaults() {
        let stack = stack();
        let deform = Deform::each([Axis::new(&OPEN, [0.0, 1.0])], |p, _| p + DVec2::X);
        let children = vec![part(&stack.layers[0]).into()];
        let group = Group::new("Mouth", [deform], (1, 1), children);
        assert!(flatten(&group, &stack).is_err());
    }
}

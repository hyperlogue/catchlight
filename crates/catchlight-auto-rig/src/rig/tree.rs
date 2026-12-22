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
use super::{compact, meshing, sampling};
use crate::clm::{self, NodeKind};
use crate::error::{Result, RigError};
use crate::ops::mesh::Triangle;
use crate::ops::par;

#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub id: Cow<'static, str>,
    pub min: f64,
    pub max: f64,
    pub default: f64,
}

impl Param {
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

#[derive(Debug, Clone, PartialEq)]
pub struct Axis {
    pub param: Param,
    pub keys: Vec<f64>,
}

impl Axis {
    #[must_use]
    pub fn new(param: &Param, keys: impl Into<Vec<f64>>) -> Self {
        Self {
            param: param.clone(),
            keys: keys.into(),
        }
    }

    #[must_use]
    pub fn positions(&self) -> Vec<f64> {
        self.keys.iter().map(|&k| self.param.position(k)).collect()
    }
}

pub type Value<'a> = Arc<dyn Fn(&[f64]) -> f64 + Send + Sync + 'a>;
pub type Field<'a> = Arc<dyn Fn(&[DVec2], &[f64]) -> Vec<DVec2> + Send + Sync + 'a>;

#[derive(Clone)]
pub struct Deform<'a> {
    pub axes: Vec<Axis>,
    pub field: Field<'a>,
}

impl fmt::Debug for Deform<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = f.debug_struct("Deform");
        out.field("axes", &self.axes).finish_non_exhaustive()
    }
}

impl<'a> Deform<'a> {
    pub fn new(
        axes: impl Into<Vec<Axis>>,
        field: impl Fn(&[DVec2], &[f64]) -> Vec<DVec2> + Send + Sync + 'a,
    ) -> Self {
        Self {
            axes: axes.into(),
            field: Arc::new(field),
        }
    }

    pub fn each(
        axes: impl Into<Vec<Axis>>,
        field: impl Fn(DVec2, &[f64]) -> DVec2 + Send + Sync + 'a,
    ) -> Self {
        Self::new(axes, move |points, values| {
            points.iter().map(|&p| field(p, values)).collect()
        })
    }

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
        par::map(&combos(&self.axes), |values| (self.field)(points, values))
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

    #[must_use]
    pub fn sample(&self, points: &[DVec2]) -> (Vec<Axis>, ClmCells<Vec<f32>>) {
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

#[derive(Clone)]
pub struct Fade<'a> {
    pub axes: Vec<Axis>,
    pub value: Value<'a>,
}

impl fmt::Debug for Fade<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = f.debug_struct("Fade");
        out.field("axes", &self.axes).finish_non_exhaustive()
    }
}

impl<'a> Fade<'a> {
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

#[derive(Debug, Clone)]
pub struct Part<'a> {
    pub layer: &'a Layer,
    pub mesh: PartMesh,
    pub deforms: Vec<Deform<'a>>,
    pub fades: Vec<Fade<'a>>,
    pub draw_rank: Option<f64>,
}

impl<'a> Part<'a> {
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

    #[must_use]
    pub fn bounds(&self, roll: &Roll) -> Rect {
        let verts = self.mesh.verts.iter();
        Rect::of(&verts.map(|&p| roll.to_aligned(p)).collect::<Vec<_>>())
    }
}

#[derive(Debug, Clone)]
pub struct Group<'a> {
    pub name: String,
    pub deforms: Vec<Deform<'a>>,
    pub cells: (usize, usize),
    pub children: Vec<Node<'a>>,
    pub guide_points: Option<Vec<DVec2>>,
    pub guide_rows: Vec<f64>,
    pub mesh_error: Option<f64>,
}

impl<'a> Group<'a> {
    // A single triangle has one affine map, even when the parent bends.
    // A rectangular cell has two and can kink at the diagonal.
    pub const TRIANGLE: (usize, usize) = (0, 0);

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
            children,
            guide_points: None,
            guide_rows: Vec::new(),
            mesh_error: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sensor {
    pub name: String,
    pub joints: Vec<DVec2>,
    pub bends: Vec<Param>,
    pub layer: HairPiece,
    pub reach: f64,
    pub lift: bool,
}

impl Sensor {
    fn envelope(&self) -> Rect {
        let bounds = Rect::of(&self.joints);
        let root = self.joints[0];
        [-self.reach, self.reach].iter().fold(bounds, |all, reach| {
            let turn = DVec2::from_angle(reach.to_radians());
            let corners = bounds.corners().map(|p| root + turn.rotate(p - root));
            all.union(&Rect::of(&corners))
        })
    }
}

#[derive(Debug, Clone)]
pub enum Node<'a> {
    Group(Group<'a>),
    Part(Part<'a>),
    Sensor(Sensor),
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

impl From<Sensor> for Node<'_> {
    fn from(sensor: Sensor) -> Self {
        Self::Sensor(sensor)
    }
}

#[must_use]
pub fn combos(axes: &[Axis]) -> Vec<Vec<f64>> {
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

pub fn place(group: &Group<'_>) -> Result<Placed> {
    layout(group, None)
}

type Samples = Vec<(Vec<Axis>, ClmCells<Vec<f32>>)>;

fn layout(group: &Group<'_>, mut samples: Option<&mut Vec<Samples>>) -> Result<Placed> {
    // Record groups in the same pre-order that add_group visits them.
    let slot = samples.as_deref_mut().map(|out| {
        out.push(Vec::new());
        out.len() - 1
    });
    let mut groups = Vec::new();
    let mut bounds = Vec::with_capacity(group.children.len());
    for child in &group.children {
        bounds.push(Some(match child {
            Node::Group(child) => {
                let placed = layout(child, samples.as_deref_mut())?;
                let reach = placed.reach;
                groups.push(placed);
                reach
            }
            Node::Part(part) if group.cells == Group::TRIANGLE => {
                // The row can slide under several controls at once. Sum
                // their ranges so no corner can ever leave its triangle.
                let points = &part.mesh.verts;
                let mut bounds = Rect::of(points);
                for deform in &part.deforms {
                    let offsets = deform.offsets(points);
                    let offsets = offsets.iter().map(|offset| Some(Rect::of(offset)));
                    if let Some(range) = Rect::union_all(offsets) {
                        bounds.x0 += range.x0;
                        bounds.y0 += range.y0;
                        bounds.x1 += range.x1;
                        bounds.y1 += range.y1;
                    }
                }
                bounds
            }
            Node::Part(part) => envelope(&part.mesh.verts, &part.deforms),
            Node::Sensor(sensor) => sensor.envelope(),
        }));
    }
    let frame = Rect::union_all(bounds)
        .ok_or_else(|| RigError::Rig(format!("{} has nothing to deform", group.name)))?
        .pad(PAD, PAD_LEAST);
    let (cols, rows) = group.cells;
    let (verts, tris) = match &group.guide_points {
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
        Some(points) => guided_lattice(&frame, cols, rows, points, &group.guide_rows),
    };
    // When placement keeps the lattice, the same poses define both the
    // envelope and the final binding. A simplified lattice must be resampled.
    let reach = if let (Some(out), Some(index), None) = (samples, slot, group.mesh_error) {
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
    let (verts, tris) = match group.mesh_error.filter(|_| !group.deforms.is_empty()) {
        None => (verts, tris),
        Some(tolerance) => meshing::simplify(
            verts,
            tris,
            |points| {
                let deforms = group.deforms.iter();
                deforms.flat_map(|deform| deform.offsets(points)).collect()
            },
            tolerance,
        ),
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

/// Vertices of two parts, by name, that meet at rest and stay together.
/// The second part follows the first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Weld {
    pub parts: [String; 2],
    pub pairs: Vec<[usize; 2]>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Model {
    pub nodes: Vec<clm::Node>,
    pub params: Vec<Param>,
    pub bindings: Vec<Binding>,
    pub sensors: Vec<(usize, Sensor)>,
    pub welds: Vec<Weld>,
}

#[must_use]
pub fn to_world(p: DVec2, world: DVec2) -> DVec2 {
    dvec2(p.x - world.x / 2.0, world.y / 2.0 - p.y)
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
        let start = self.bindings.len();
        let prepared = samples.next().unwrap_or_default();
        if prepared.is_empty() {
            self.add_deforms(node, group.deforms.iter().map(|d| d.sample(&placed.verts)));
        } else {
            self.add_deforms(node, prepared);
        }
        if let NodeKind::MeshGroup(mesh) = &mut self.nodes[node].kind {
            compact::trim_hair(group, placed, mesh, &mut self.bindings[start..]);
        }
        let mut groups = placed.groups.iter();
        for child in &group.children {
            match child {
                Node::Group(child) => {
                    if let Some(placed) = groups.next() {
                        self.add_group(child, placed, node, stack, samples)?;
                    }
                }
                Node::Part(part) => self.add_part(part, node, stack),
                Node::Sensor(sensor) => {
                    self.sensors.push((node, sensor.clone()));
                    for bend in &sensor.bends {
                        self.note(bend);
                    }
                }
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
        let start = self.bindings.len();
        self.add_deforms(node, part.deforms.iter().map(|d| d.sample(&mesh.verts)));
        if layer.tag.starts_with("eye")
            && let NodeKind::Part(eye) = &mut self.nodes[node].kind
        {
            compact::simplify_lid(layer, &mut eye.mesh, &mut self.bindings[start..]);
        }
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
        let mut ends = Vec::with_capacity(2);
        for name in &weld.parts {
            let found = self
                .nodes
                .iter()
                .position(|node| node.name == *name && matches!(node.kind, NodeKind::Part(_)));
            ends.push(found.ok_or_else(|| RigError::Rig(format!("no part {name} to weld")))?);
        }
        let mut pairs = Vec::with_capacity(weld.pairs.len());
        for (count, vertices) in weld.pairs.iter().enumerate() {
            let slot =
                SlotId::new(format!("{}-seam-{count}", weld.parts[1])).map_err(ModelError::from)?;
            for (&end, &vertex) in ends.iter().zip(vertices) {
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
        Ok(ClmWeld {
            a: rows[ends[0]].id.clone(),
            b: rows[ends[1]].id.clone(),
            pairs,
        })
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
    fn a_lid_keeps_the_column_that_bends_only_during_a_blink() {
        let mut stack = stack();
        stack.layers[0].tag = "eyelash-l".into();
        let layer = &stack.layers[0];
        let roll = Roll {
            angle: 0.,
            pivot: DVec2::ZERO,
        };
        let xs = crate::ops::math::linspace(10., 14., 97);
        let ys = [vec![10.; 97], vec![14.; 97]];
        let mesh = crate::rig::parts::row_mesh(layer, &roll, &xs, &ys);
        let mut lid = Part::new(layer, mesh);
        let crease = xs[17];
        let bend = Deform::each([Axis::new(&OPEN, [0., 0.5, 1.])], move |p, v| {
            if p.x == crease && v[0] == 0.5 {
                p + DVec2::Y
            } else {
                p
            }
        });
        lid.deforms.push(bend);
        let group = Group::new("Eye", [], (4, 3), vec![lid.into()]);
        let model = flatten(&group, &stack).unwrap();
        let NodeKind::Part(part) = &model.nodes[2].kind else {
            unreachable!()
        };
        let mesh = &part.mesh;
        assert!(mesh.verts.len() < 2 * xs.len());
        let cells = model.bindings[0].values.deform_cells().unwrap();
        let offsets = cells[1].value.as_chunks::<2>().0;
        let moved: Vec<_> = offsets
            .iter()
            .enumerate()
            .filter(|(_, d)| d[1] != 0.)
            .map(|(i, _)| mesh.uvs[i])
            .collect();
        assert_eq!(moved, [10., 14.].map(|y| layer.uv(dvec2(crease, y))));
    }

    #[test]
    fn a_hair_root_can_use_an_isolated_vertex() {
        let stack = stack();
        let mut hair = part(&stack.layers[1]);
        let root = dvec2(12., 12.);
        hair.mesh.verts.extend([dvec2(11., 12.), root]);
        hair.mesh.uvs.extend([dvec2(0.25, 0.5), DVec2::splat(0.5)]);
        let sensor = Sensor {
            name: "Root".into(),
            joints: vec![root, root + DVec2::Y],
            bends: vec![],
            layer: HairPiece::Front,
            reach: 0.,
            lift: true,
        };
        let group = Group::new("Hair", [], (2, 2), vec![hair.into(), sensor.into()]);
        let mut model = flatten(&group, &stack).unwrap();
        compact::compact_parts(&mut model, &stack);
        let NodeKind::Part(part) = &model.nodes[2].kind else {
            unreachable!()
        };
        assert_eq!(part.mesh.verts.len(), 5);
        assert_eq!(part.mesh.verts[4], to_world(root, stack.world));
        assert_eq!(part.mesh.uvs[4], DVec2::splat(0.5));
    }

    #[test]
    fn trimming_hair_keeps_the_original_pins_and_their_offsets() {
        use crate::ops::mesh::Locator;

        let mut stack = stack();
        stack.layers[0].name = "ponytail".into();
        let hair = part(&stack.layers[0]);
        let bend = Deform::each([Axis::new(&OPEN, [0., 1.])], |p, v| p + v[0] * p * p);
        let mut group = Group::new("Depth", [bend], (20, 20), vec![hair.clone().into()]);
        group.guide_rows.push(11.1);
        let full = place(&group).unwrap();
        let model = flatten(&group, &stack).unwrap();
        let NodeKind::MeshGroup(mesh) = &model.nodes[1].kind else {
            unreachable!()
        };
        let ClmBindingValues::Deform(cells) = &model.bindings[0].values else {
            unreachable!()
        };
        assert!(mesh.verts.len() < full.verts.len());
        let before = Locator::new(&full.verts, &full.tris, 1e-6);
        let after = Locator::new(&mesh.verts, &mesh.tris, 1e-6);
        let world = |p| to_world(p, stack.world);
        for &p in &hair.mesh.verts {
            let (old, _) = before.find(p).unwrap();
            let (new, _) = after.find(world(p)).unwrap();
            let corners = full.tris[old].map(|i| world(full.verts[i]));
            assert_eq!(mesh.tris[new].map(|i| mesh.verts[i]), corners);
        }
        let offsets = cells.cells[1].value.as_chunks::<2>().0;
        assert_eq!(offsets.len(), mesh.verts.len());
        for (&point, &offset) in mesh.verts.iter().zip(offsets) {
            let p = dvec2(point.x + stack.world.x / 2., stack.world.y / 2. - point.y);
            assert_eq!(offset, [(p.x * p.x) as f32, -(p.y * p.y) as f32]);
        }

        let Node::Part(part) = &mut group.children[0] else {
            unreachable!()
        };
        part.deforms.push(shift(&OPEN, &[0., 1.], 1.));
        let moving = flatten(&group, &stack).unwrap();
        let NodeKind::MeshGroup(mesh) = &moving.nodes[1].kind else {
            unreachable!()
        };
        assert_eq!(mesh.tris, place(&group).unwrap().tris);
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
        let sensor = Sensor {
            name: "Strand".to_owned(),
            joints: vec![dvec2(12.0, 10.0), dvec2(12.0, 30.0)],
            bends: vec![Param::new("bend", -1.0, 1.0, 0.0)],
            layer: HairPiece::Front,
            reach: 0.0,
            lift: false,
        };
        let turn = shift(&YAW, &[-30.0, -15.0, 0.0, 15.0, 30.0], 0.1);
        let inner = Group::new(
            "Front Hair",
            [turn],
            (2, 1),
            vec![hair.into(), sensor.into()],
        );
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
        assert_eq!((model.sensors.len(), model.sensors[0].0), (1, 3));
        let NodeKind::MeshGroup(frame) = &model.nodes[3].kind else {
            unreachable!()
        };
        assert_eq!(frame.verts[0], dvec2(7.0 - 20.0, 30.0 - 7.0));
        assert_eq!(frame.verts.len(), 6);

        let doc = model.structure().unwrap();
        let params: Vec<&str> = doc.params.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(params, ["mouth_open", "head_yaw", "bend"]);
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
        let placed = place(&outer).unwrap();
        let held = &placed.groups[0].reach;
        assert!((held.x0 - (-20.0 - 64.0 * 0.06)).abs() < 1e-9);
        assert!((held.y1 - 17.0).abs() < 1e-9);
        assert!(placed.reach.x0 < held.x0);

        outer.guide_points = Some(vec![dvec2(12.0, 12.0)]);
        outer.mesh_error = Some(0.1);
        assert_eq!(place(&outer).unwrap().verts.len(), 5);
        outer.children.clear();
        assert!(place(&outer).is_err());
    }

    #[test]
    fn a_group_must_rest_at_its_defaults() {
        let stack = stack();
        let deform = Deform::each([Axis::new(&OPEN, [0.0, 1.0])], |p, _| p + DVec2::X);
        let children = vec![part(&stack.layers[0]).into()];
        let group = Group::new("Mouth", [deform], (1, 1), children);
        assert!(flatten(&group, &stack).is_err());
    }

    #[test]
    fn a_swinging_strand_is_framed_to_its_reach() {
        let sensor = Sensor {
            name: String::new(),
            joints: vec![DVec2::ZERO, dvec2(100.0, 0.0)],
            bends: Vec::new(),
            layer: HairPiece::Front,
            reach: 90.0,
            lift: true,
        };
        let bounds = sensor.envelope();
        assert!((bounds.y0 + 100.0).abs() < 1e-9 && (bounds.y1 - 100.0).abs() < 1e-9);
    }
}

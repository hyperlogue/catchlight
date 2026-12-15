//! What a page draws over the picture to show how it moves and what it is
//! made of: the posed meshes, the parts and the motion responses, read from
//! the puppet as the last tick left it.

use catchlight_core::geometry::{EvaluatedGeometry, EvaluatedMesh};
use catchlight_core::model::DenseGrid;
use catchlight_core::{
    BindingTarget, Mat4, Mesh, Model, ModelBinding, ModelNodeKind, NodeId, NodeIdx, NodeKind,
    ParamId, PartData, Puppet, ResponseSource, Vec2,
};
use serde::Serialize;

use crate::hit::passes_through;

/// A motion response as the last tick left it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MotionResponseSample {
    pub id: NodeId,
    /// The response whose followed value it reads, when it has a parent input.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<NodeId>,
    /// The followed value minus the target, in the response's own units.
    pub lag: f32,
    /// What it writes to its output param, as a fraction of the param's range
    /// on that side of zero: -1..=1. Zero with no output param.
    pub output: f32,
    /// Where the vertex slot it reads is, in world units; the first, when it
    /// reads several.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<Vec2>,
    /// Where it starts to move the art, in world units: the middle of what
    /// it is first to move, as posed now. `None` when its output deforms
    /// nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Vec2>,
}

/// A part of the model as the last tick left it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PartSample {
    pub id: NodeId,
    pub name: String,
    /// Its posed mesh's box `[min_x, min_y, max_x, max_y]` in world units,
    /// Y-up; `None` for a mesh with no vertices.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bounds: Option<[f32; 4]>,
    /// The nodes whose coverage clips it, in the order they are applied.
    pub masks: Vec<NodeId>,
    /// Whether the render list counts it, ignoring upload state.
    pub drawn: bool,
    /// Its depth summed with its ancestors', which orders it within the
    /// isolating composite it is drawn into.
    pub z: f32,
    pub opacity: f32,
}

/// What of a motion response holds for one generation of the model.
#[derive(Debug)]
struct Response {
    id: NodeId,
    parent: Option<NodeId>,
    origin: Option<(NodeId, u32)>,
    /// The output param's least and greatest value.
    range: Option<(f32, f32)>,
    /// Per meshed node the output param deforms: the vertices it is first
    /// to move.
    hinge: Vec<(NodeId, Vec<u32>)>,
}

/// A vertex moved no further than this share of the furthest one is left
/// where it was, or moved only by rounding.
const UNMOVED: f32 = 0.02;

/// A vertex moved no further than this share of the furthest one is where a
/// response's hold begins. A band of the least moved, not a mean weighted by
/// how far each is moved: a link of a chain moves everything past its hinge
/// and the far end furthest, so that mean sits at the tip for every link.
const HINGE: f32 = 0.25;

/// A part or an isolating composite, drawn in its scope back to front.
#[derive(Debug, Clone, Copy)]
struct Drawn {
    /// The slot of the isolating composite it is drawn into; `None` for the
    /// picture.
    scope: Option<u32>,
    z: f32,
    node: NodeIdx,
}

/// A reusable list of visible nodes sorted back to front within each composite.
#[derive(Debug, Default)]
pub struct DrawOrder {
    drawn: Vec<Drawn>,
    ancestry: Vec<Ancestor>,
}

#[derive(Debug, Clone, Copy)]
struct Ancestor {
    enabled: bool,
    scope: Option<NodeIdx>,
}

impl DrawOrder {
    /// Each pair is (containing composite, drawable). The root scope comes first.
    pub fn evaluate(
        &mut self,
        playback: &crate::Playback,
    ) -> impl Iterator<Item = (Option<NodeIdx>, NodeIdx)> {
        let (model, puppet) = playback.model_and_puppet();
        self.collect(model, puppet);
        self.drawn.iter().map(|d| (d.scope.map(NodeIdx), d.node))
    }

    fn collect(&mut self, model: &Model, puppet: &Puppet) {
        let drawn = &mut self.drawn;
        drawn.clear();
        collect_drawables(model, puppet, &mut self.ancestry, |scope, node, _| {
            drawn.push(Drawn {
                scope: scope.map(|scope| scope.0),
                z: puppet.accumulated_z(node),
                node,
            });
        });
        drawn.sort_unstable_by(|a, b| {
            a.scope
                .cmp(&b.scope)
                .then(a.z.total_cmp(&b.z))
                .then(a.node.0.cmp(&b.node.0))
        });
    }
}

/// What is kept between readouts.
#[derive(Debug, Default)]
pub struct Readout {
    /// The model's identity and generation the rest is of.
    of: Option<(u64, u64)>,
    /// By node slot: each edge of the part's mesh once, the lesser vertex
    /// first, and both within the mesh's vertices.
    edges: Vec<Option<Vec<[u32; 2]>>>,
    responses: Option<Vec<Response>>,
    order: DrawOrder,
    vertices: Vec<Vec2>,
}

impl Readout {
    fn renew(&mut self, model: &Model) {
        let of = Some((model.identity(), model.generation()));
        if self.of != of {
            self.of = of;
            self.edges.clear();
            self.responses = None;
        }
    }

    pub fn mesh_edges(&mut self, model: &Model, puppet: &Puppet) -> Vec<f32> {
        self.renew(model);
        let Self {
            edges,
            order,
            vertices,
            ..
        } = self;
        edges.resize_with(puppet.len(), || None);
        order.collect(model, puppet);
        let transforms = puppet.transforms();
        let mut out = Vec::new();
        back_to_front(&order.drawn, None, puppet, &mut |node, part| {
            let Some(kept) = edges.get_mut(node.0 as usize) else {
                return;
            };
            let edges = kept.get_or_insert_with(|| edges_of(&part.mesh));
            vertices.clear();
            vertices.extend(posed(part, transforms.get(node)));
            out.reserve(edges.len() * 4);
            for &[from, to] in edges.iter() {
                let (from, to) = (vertices[from as usize], vertices[to as usize]);
                out.extend_from_slice(&[from.x, from.y, to.x, to.y]);
            }
        });
        out
    }

    pub fn motion_responses(
        &mut self,
        model: &Model,
        puppet: &Puppet,
    ) -> Vec<MotionResponseSample> {
        self.renew(model);
        let responses = self
            .responses
            .get_or_insert_with(|| responses_of(model, puppet));
        let geometry = EvaluatedGeometry::new(model, puppet).ok();
        let mesh = |node: &NodeId| geometry.as_ref()?.mesh(node).ok();
        let at = |mesh: &EvaluatedMesh<'_>, index: u32| {
            Some(mesh.vertex(index as usize)?.world.truncate())
        };
        responses
            .iter()
            .map(|response| {
                let trace = puppet.response_trace(&response.id).unwrap_or_default();
                let mut sum = Vec2::ZERO;
                let mut count = 0.0;
                for (node, hinge) in &response.hinge {
                    let Some(mesh) = mesh(node) else {
                        continue;
                    };
                    for at in hinge.iter().filter_map(|index| at(&mesh, *index)) {
                        sum += at;
                        count += 1.0;
                    }
                }
                let anchor = sum / count;
                MotionResponseSample {
                    id: response.id.clone(),
                    parent: response.parent.clone(),
                    lag: trace.lag as f32,
                    output: response.range.map_or(0.0, |(min, max)| {
                        let reach = if trace.emitted < 0.0 { -min } else { max };
                        if reach > 0.0 {
                            (trace.emitted / reach).clamp(-1.0, 1.0)
                        } else {
                            0.0
                        }
                    }),
                    origin: response
                        .origin
                        .as_ref()
                        .and_then(|(part, index)| at(&mesh(part)?, *index)),
                    anchor: (count > 0.0 && anchor.is_finite()).then_some(anchor),
                }
            })
            .collect()
    }
}

/// Every part of the model as posed now: those drawn back to front, as the
/// render list layers them, then the rest in tree order.
pub fn parts(model: &Model, puppet: &Puppet) -> Vec<PartSample> {
    let mut order = DrawOrder::default();
    order.collect(model, puppet);
    let mut nodes = Vec::new();
    back_to_front(&order.drawn, None, puppet, &mut |node, _| nodes.push(node));
    let drawn = nodes.len();
    let mut listed = vec![false; puppet.len()];
    for node in &nodes {
        listed[node.0 as usize] = true;
    }
    for (slot, listed) in listed.iter().enumerate() {
        let node = NodeIdx(slot as u32);
        let is_part = puppet
            .get(node)
            .is_some_and(|n| matches!(n.kind, NodeKind::Part(_)));
        if is_part && !listed {
            nodes.push(node);
        }
    }

    let transforms = puppet.transforms();
    let mut samples = Vec::with_capacity(nodes.len());
    for (at, node) in nodes.into_iter().enumerate() {
        let Some(NodeKind::Part(part)) = puppet.get(node).map(|n| &n.kind) else {
            continue;
        };
        let Some(id) = puppet.node_id(node) else {
            continue;
        };
        let bounds = posed(part, transforms.get(node))
            .map(|point| (point, point))
            .reduce(|(min, max), (point, _)| (min.min(point), max.max(point)))
            .map(|(min, max)| [min.x, min.y, max.x, max.y]);
        let masks = part
            .masks
            .iter()
            .filter_map(|mask| puppet.node_id(mask.source).cloned())
            .collect();
        samples.push(PartSample {
            id: id.clone(),
            name: model
                .node(id)
                .map_or_default(|node| node.properties.name.to_string()),
            bounds,
            masks,
            drawn: at < drawn,
            z: puppet.accumulated_z(node),
            opacity: part.opacity,
        });
    }
    samples
}

/// Calls `visit` with each part the render list counts and each isolating
/// composite it draws, in tree order: the isolating composite it is drawn
/// into, its node, and the part. Upload state is ignored.
pub fn drawables(
    model: &Model,
    puppet: &Puppet,
    visit: impl FnMut(Option<NodeIdx>, NodeIdx, Option<&PartData>),
) {
    collect_drawables(model, puppet, &mut Vec::new(), visit);
}

fn collect_drawables(
    model: &Model,
    puppet: &Puppet,
    ancestry: &mut Vec<Ancestor>,
    mut visit: impl FnMut(Option<NodeIdx>, NodeIdx, Option<&PartData>),
) {
    let tree = puppet.tree();
    let count = puppet.len();
    // Slots run depth-first, so a parent is decided before its children.
    ancestry.clear();
    ancestry.resize(
        count,
        Ancestor {
            enabled: false,
            scope: None,
        },
    );
    for slot in 0..count {
        let idx = NodeIdx(slot as u32);
        let Some(node) = puppet.get(idx) else {
            continue;
        };
        let parent = tree
            .get_parent(idx)
            .map(|parent| ancestry[parent.0 as usize]);
        if !node.enabled || parent.is_some_and(|p| !p.enabled) {
            continue;
        }
        let within = parent.and_then(|p| p.scope);
        ancestry[slot] = Ancestor {
            enabled: true,
            scope: within,
        };
        match &node.kind {
            NodeKind::Composite(composite) => {
                if within.is_some() && passes_through(puppet, idx, composite) {
                    continue;
                }
                // A hidden composite hides its subtree, as the collector
                // decides it.
                if composite.blend_mode.hides_at(composite.opacity) {
                    ancestry[slot].enabled = false;
                    continue;
                }
                ancestry[slot].scope = Some(idx);
                visit(within, idx, None);
            }
            NodeKind::Part(part) => {
                let drawn = part
                    .albedo_texture
                    .is_some_and(|texture| (texture.0 as usize) < model.texture_ids().len())
                    && !part.blend_mode.hides_at(part.opacity);
                if drawn {
                    visit(within, idx, Some(part));
                }
            }
            _ => {}
        }
    }
}

/// The parts of `scope` in `drawn`, which is sorted by scope and then z: back
/// to front, a composite's own in its place.
fn back_to_front(
    drawn: &[Drawn],
    scope: Option<u32>,
    puppet: &Puppet,
    visit: &mut impl FnMut(NodeIdx, &PartData),
) {
    let from = drawn.partition_point(|d| d.scope < scope);
    for d in drawn[from..].iter().take_while(|d| d.scope == scope) {
        match puppet.get(d.node).map(|node| &node.kind) {
            Some(NodeKind::Part(part)) => visit(d.node, part),
            Some(NodeKind::Composite(_)) => back_to_front(drawn, Some(d.node.0), puppet, visit),
            _ => {}
        }
    }
}

/// Each vertex of `part` in the world, in the mesh's order: `v - origin +
/// deform`, then the node's matrix, as the vertex shader places them.
pub fn posed(part: &PartData, matrix: Mat4) -> impl Iterator<Item = Vec2> + '_ {
    let deform = part
        .deform_stack
        .is_active()
        .then(|| part.deform_stack.combined());
    let origin = part.mesh.origin;
    part.mesh
        .vertices
        .iter()
        .enumerate()
        .map(move |(i, vertex)| {
            let offset = deform.and_then(|d| d.get(i).copied()).unwrap_or(Vec2::ZERO);
            matrix
                .transform_point3((*vertex - origin + offset).extend(0.0))
                .truncate()
        })
}

fn edges_of(mesh: &Mesh) -> Vec<[u32; 2]> {
    let count = mesh.vertices.len() as u32;
    let mut edges = Vec::with_capacity(mesh.indices.len());
    let mut indices = mesh.indices.iter_u32();
    // A trailing partial triangle contributes nothing, as in the renderer.
    while let (Some(a), Some(b), Some(c)) = (indices.next(), indices.next(), indices.next()) {
        for (from, to) in [(a, b), (b, c), (c, a)] {
            if from != to && from.max(to) < count {
                edges.push([from.min(to), from.max(to)]);
            }
        }
    }
    edges.sort_unstable();
    edges.dedup();
    edges
}

/// The model's motion responses in the order the puppet evaluates them.
fn responses_of(model: &Model, puppet: &Puppet) -> Vec<Response> {
    let response = |slot: usize| {
        let id = puppet.node_id(NodeIdx(slot as u32))?;
        let node = model.node(id)?;
        let ModelNodeKind::MotionResponse(config) = &node.kind else {
            return None;
        };
        let follows = config
            .inputs
            .iter()
            .any(|input| matches!(input.source, ResponseSource::Parent));
        let parent = node.parent().filter(|parent| {
            follows
                && matches!(
                    model.node(parent).map(|node| &node.kind),
                    Some(ModelNodeKind::MotionResponse(_))
                )
        });
        let origin = config.inputs.iter().find_map(|input| match &input.source {
            ResponseSource::PartSlot { part, slot, .. } => {
                Some((part.clone(), model.slot(part, slot)?.vertex()?))
            }
            _ => None,
        });
        let output = config.output_param.as_ref();
        let response = Response {
            id: id.clone(),
            parent: parent.cloned(),
            origin,
            range: output
                .and_then(|param| model.param(param))
                .map(|param| (param.min, param.max)),
            hinge: Vec::new(),
        };
        let moved = output.map_or_default(|param| Moved::by(model, param));
        Some((response, moved))
    };
    let (mut responses, moved): (Vec<_>, Vec<_>) = (0..puppet.len()).filter_map(response).unzip();

    // A parent is evaluated before the responses that follow it.
    let parents: Vec<_> = responses
        .iter()
        .map(|response| {
            let parent = response.parent.as_ref()?;
            responses.iter().position(|other| &other.id == parent)
        })
        .collect();
    let follows = |response: usize, of: usize| {
        std::iter::successors(parents[response], |parent| parents[*parent]).any(|up| up == of)
    };
    for (at, response) in responses.iter_mut().enumerate() {
        let followers = || (at + 1..moved.len()).filter(|other| follows(*other, at));
        // A link's hold fades along its sides as well as across its hinge.
        // The links after it share the sides and not the hinge.
        let first = moved[at].within(HINGE, |node, index| {
            !followers().any(|other| moved[other].moves(node, index))
        });
        response.hinge = [first, moved[at].within(HINGE, |_, _| true)]
            .into_iter()
            .find(|hinge| !hinge.is_empty())
            .unwrap_or_else(|| moved[at].within(1.0, |_, _| true));
    }
    responses
}

/// How far a response's output param moves the vertices of each meshed node
/// it deforms, and the furthest of them all.
#[derive(Debug, Default)]
struct Moved {
    reaches: Vec<(NodeId, Vec<f32>)>,
    furthest: f32,
}

impl Moved {
    fn by(model: &Model, param: &ParamId) -> Self {
        let reaches: Vec<_> = model
            .bindings_of_param(param)
            .filter(|binding| binding.target() == BindingTarget::Deform)
            .filter_map(|binding| Some((binding.node().clone(), reach(model, binding, param)?)))
            .collect();
        let furthest = reaches
            .iter()
            .flat_map(|(_, reach)| reach)
            .fold(0.0, |furthest: f32, far| furthest.max(*far));
        Self { reaches, furthest }
    }

    fn moves(&self, node: &NodeId, index: u32) -> bool {
        self.reaches.iter().any(|(of, reach)| {
            of == node
                && reach
                    .get(index as usize)
                    .is_some_and(|far| *far > self.furthest * UNMOVED)
        })
    }

    /// Per node, the vertices moved no further than `most` of the furthest
    /// that `keep` holds.
    fn within(&self, most: f32, keep: impl Fn(&NodeId, u32) -> bool) -> Vec<(NodeId, Vec<u32>)> {
        let vertices = |(node, reach): &(NodeId, Vec<f32>)| {
            let moved = |far: f32| far > self.furthest * UNMOVED && far <= self.furthest * most;
            let vertices: Vec<_> = (0..reach.len() as u32)
                .filter(|index| moved(reach[*index as usize]) && keep(node, *index))
                .collect();
            (!vertices.is_empty()).then(|| (node.clone(), vertices))
        };
        self.reaches.iter().filter_map(vertices).collect()
    }
}

/// How far a deform `binding` moves each vertex of its node from where
/// `param`'s zero leaves it, at the key of `param` that moves it furthest.
/// On a two-param binding that is measured along `param`'s axis alone, so
/// what the other param does is not counted.
fn reach(model: &Model, binding: &ModelBinding, param: &ParamId) -> Option<Vec<f32>> {
    let DenseGrid::Deform(cells) = &**model.binding_dense(binding.key())? else {
        return None;
    };
    let axis = usize::from(binding.params().axis_of(param)?);
    let positions = binding.key_positions();
    let keys = positions.get(axis)?;
    let width = positions.first()?.len();
    let lines = positions.get(1 - axis).map_or(1, Vec::len);
    let range = model.param(param)?;
    let zero = if range.max > range.min {
        -range.min / (range.max - range.min)
    } else {
        0.0
    };
    let rest = (0..keys.len())
        .min_by(|a, b| (keys[*a] - zero).abs().total_cmp(&(keys[*b] - zero).abs()))?;
    let cell = |key: usize, line: usize| {
        let (x, y) = if axis == 0 { (key, line) } else { (line, key) };
        cells.get(y * width + x)
    };
    let mut reach = Vec::new();
    for line in 0..lines {
        let Some(rest) = cell(rest, line) else {
            continue;
        };
        for key in 0..keys.len() {
            let Some(moved) = cell(key, line) else {
                continue;
            };
            let pairs = moved.as_chunks::<2>().0.iter().zip(rest.as_chunks::<2>().0);
            reach.resize(reach.len().max(pairs.len()), 0.0f32);
            for (far, (moved, rest)) in reach.iter_mut().zip(pairs) {
                let offset = Vec2::from_array(*moved) - Vec2::from_array(*rest);
                *far = far.max(offset.length());
            }
        }
    }
    Some(reach)
}

#[cfg(test)]
mod tests {
    use catchlight_core::formats::clm::{ClmIndices, ClmMesh, TextureAlpha, TextureEncoding};
    use catchlight_core::{
        BindingKey, MaskMode, ModelComposite, ModelNode, ModelParam, ModelPart, ModelTexture,
        MotionResponse, Name, ResponseInput, SeededHex, SlotId,
    };

    use super::*;
    use crate::Playback;

    fn nid(id: &str) -> NodeId {
        NodeId::new(id).expect("a node id")
    }

    fn pid(id: &str) -> ParamId {
        ParamId::new(id).expect("a param id")
    }

    fn texture() -> ModelTexture {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(2, 2, image::Rgba([255; 4]))
            .write_to(&mut bytes, image::ImageFormat::Png)
            .expect("encode a png");
        ModelTexture {
            encoding: TextureEncoding::Png,
            alpha: TextureAlpha::Straight,
            data: bytes.into_inner().into(),
        }
    }

    fn node(model: &mut Model, id: &str, parent: &str, kind: ModelNodeKind) {
        let parent = match parent {
            "" => model.root().expect("a root").clone(),
            parent => nid(parent),
        };
        model
            .add_node_with_id(nid(id), &parent, ModelNode::new(id, kind))
            .expect("add a node");
    }

    /// A textured part `id` under `parent`, or under the root for `""`.
    fn part(model: &mut Model, id: &str, parent: &str, mesh: ClmMesh) {
        node(model, id, parent, ModelNodeKind::Part(ModelPart::new(mesh)));
        model
            .add_texture(&nid(id), texture(), &mut SeededHex::new(7))
            .expect("add a texture");
    }

    /// A part of one quad: its vertices run from `min` counter-clockwise,
    /// about `origin`.
    fn quad(model: &mut Model, id: &str, parent: &str, (min, max): (Vec2, Vec2), origin: Vec2) {
        let mesh = ClmMesh {
            verts: vec![min.x, min.y, max.x, min.y, max.x, max.y, min.x, max.y],
            uvs: vec![0.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0],
            indices: ClmIndices::U16(vec![0, 1, 2, 0, 2, 3]),
            origin: origin.to_array(),
        };
        part(model, id, parent, mesh);
    }

    /// A part one unit wide that hangs from `y = 0` in `rows` unit quads:
    /// vertices `2 * row` and `2 * row + 1` are at `y = -row`.
    fn strip(model: &mut Model, id: &str, rows: u16) {
        let corners = (0..=rows).flat_map(|row| [0.0, -f32::from(row), 1.0, -f32::from(row)]);
        let quads = (0..rows).flat_map(|row| {
            let at = row * 2;
            [at, at + 2, at + 1, at + 1, at + 2, at + 3]
        });
        let mesh = ClmMesh {
            verts: corners.collect(),
            uvs: vec![0.0; (usize::from(rows) + 1) * 4],
            indices: ClmIndices::U16(quads.collect()),
            origin: [0.0; 2],
        };
        part(model, id, "", mesh);
    }

    /// A unit quad whose least corner is at `(x, 0)`.
    fn unit(model: &mut Model, id: &str, parent: &str, x: f32) {
        let min = Vec2::new(x, 0.0);
        quad(model, id, parent, (min, min + Vec2::ONE), Vec2::ZERO);
    }

    fn param(model: &mut Model, id: &str, min: f32, max: f32) {
        model
            .add_param_with_id(pid(id), ModelParam::new(Name::truncated(id), min, max, 0.0))
            .expect("add a param");
    }

    /// Moves the listed vertices of `part`, each by its offset, at key `key`
    /// of `param`; the others stay.
    fn deform(model: &mut Model, param: &str, part: &str, key: u32, moved: &[(usize, Vec2)]) {
        let key_of = BindingKey::new(pid(param), nid(part), BindingTarget::Deform);
        let mut offsets = vec![0.0; model.deform_len(&nid(part))];
        for (vertex, offset) in moved {
            offsets[vertex * 2..vertex * 2 + 2].copy_from_slice(&offset.to_array());
        }
        model
            .set_deform_vertices(&key_of, [key, 0], offsets)
            .expect("set a deform key");
    }

    fn response(
        model: &mut Model,
        id: &str,
        parent: &str,
        sources: Vec<ResponseSource>,
        output: Option<&str>,
    ) {
        let response = MotionResponse {
            inputs: sources
                .into_iter()
                .map(|source| ResponseInput { source, gain: 1.0 })
                .collect(),
            output_param: output.map(pid),
            ..MotionResponse::default()
        };
        node(model, id, parent, ModelNodeKind::MotionResponse(response));
    }

    fn played(build: impl FnOnce(&mut Model)) -> Playback {
        let mut playback = Playback::new();
        playback.update_model(build);
        playback.tick(0.0);
        playback
    }

    /// The least `x` of each part's edges, in the order the parts are listed.
    fn parts_by_x(edges: &[f32]) -> Vec<f32> {
        let least = |part: &[f32]| {
            part.iter()
                .step_by(2)
                .copied()
                .fold(f32::INFINITY, f32::min)
        };
        edges.chunks(5 * 4).map(least).collect()
    }

    #[test]
    fn each_edge_of_a_mesh_is_listed_once_where_the_pose_puts_it() {
        let mut playback = played(|model| {
            let (min, max) = (Vec2::ZERO, Vec2::new(2.0, 1.0));
            quad(model, "part", "", (min, max), Vec2::new(1.0, 0.5));
            model
                .update_node(&nid("part"), |node| {
                    node.transform.translation = [10.0, 20.0, 0.0];
                })
                .expect("move the part");
            param(model, "bend", 0.0, 1.0);
            deform(model, "bend", "part", 0, &[]);
            deform(model, "bend", "part", 1, &[(2, Vec2::new(0.5, 0.25))]);
        });
        #[rustfmt::skip]
        let rest = [
            9.0, 19.5, 11.0, 19.5,
            9.0, 19.5, 11.0, 20.5,
            9.0, 19.5, 9.0, 20.5,
            11.0, 19.5, 11.0, 20.5,
            11.0, 20.5, 9.0, 20.5,
        ];
        assert_eq!(playback.mesh_edges(), rest);

        assert!(playback.set_param(&pid("bend"), 1.0));
        playback.tick(0.0);
        #[rustfmt::skip]
        let bent = [
            9.0, 19.5, 11.0, 19.5,
            9.0, 19.5, 11.5, 20.75,
            9.0, 19.5, 9.0, 20.5,
            11.0, 19.5, 11.5, 20.75,
            11.5, 20.75, 9.0, 20.5,
        ];
        assert_eq!(playback.mesh_edges(), bent);
    }

    #[test]
    fn only_what_is_drawn_has_edges() {
        let mut playback = played(|model| {
            unit(model, "drawn", "", 0.0);
            unit(model, "disabled", "", 10.0);
            node(model, "off", "", ModelNodeKind::Group);
            unit(model, "under-disabled", "off", 20.0);
            unit(model, "clear", "", 30.0);
            let mut hidden = ModelComposite::new();
            hidden.opacity = 0.0;
            node(model, "hidden", "", ModelNodeKind::Composite(hidden));
            unit(model, "in-hidden", "hidden", 40.0);
            let bare = ModelPart::new(ClmMesh {
                verts: vec![50.0, 0.0, 51.0, 0.0, 51.0, 1.0],
                uvs: vec![0.0; 6],
                indices: ClmIndices::U16(vec![0, 1, 2]),
                origin: [0.0; 2],
            });
            node(model, "untextured", "", ModelNodeKind::Part(bare));
            for id in ["disabled", "off"] {
                model
                    .update_node(&nid(id), |node| node.enabled = false)
                    .expect("disable a node");
            }
            model
                .update_node_kind(&nid("clear"), |kind| {
                    if let ModelNodeKind::Part(part) = kind {
                        part.opacity = 0.0;
                    }
                })
                .expect("clear a part");
        });
        let edges = playback.mesh_edges();
        assert_eq!(edges.len(), 5 * 4);
        assert_eq!(parts_by_x(&edges), [0.0]);
        let bounds = playback.bounds().expect("a drawn part");
        assert_eq!((bounds.min, bounds.max), (Vec2::ZERO, Vec2::ONE));
    }

    #[test]
    fn parts_are_listed_back_to_front_with_a_composite_as_one() {
        let mut playback = played(|model| {
            unit(model, "front", "", 0.0);
            node(
                model,
                "composite",
                "",
                ModelNodeKind::Composite(ModelComposite::new()),
            );
            unit(model, "inside", "composite", 10.0);
            unit(model, "back", "", 20.0);
            for (id, z) in [
                ("front", 2.0),
                ("composite", 1.0),
                ("inside", 5.0),
                ("back", 0.0),
            ] {
                model
                    .update_node(&nid(id), |node| node.z_order = z)
                    .expect("order a node");
            }
        });
        assert_eq!(parts_by_x(&playback.mesh_edges()), [20.0, 10.0, 0.0]);
    }

    #[test]
    fn every_part_is_listed_with_what_is_drawn_back_to_front_first() {
        let playback = played(|model| {
            unit(model, "front", "", 0.0);
            unit(model, "back", "", 10.0);
            unit(model, "off", "", 20.0);
            model
                .update_node(&nid("front"), |node| node.z_order = 1.0)
                .expect("order a node");
            model
                .update_node(&nid("off"), |node| node.enabled = false)
                .expect("disable a node");
            model
                .mask_add(&nid("front"), &nid("back"), MaskMode::Mask)
                .expect("mask a part");
        });
        let listed: Vec<_> = playback
            .parts()
            .into_iter()
            .map(|part| (part.id.to_string(), part.drawn, part.bounds, part.masks))
            .collect();
        assert_eq!(
            listed,
            [
                (
                    "back".to_owned(),
                    true,
                    Some([10.0, 0.0, 11.0, 1.0]),
                    vec![]
                ),
                (
                    "front".to_owned(),
                    true,
                    Some([0.0, 0.0, 1.0, 1.0]),
                    vec![nid("back")]
                ),
                (
                    "off".to_owned(),
                    false,
                    Some([20.0, 0.0, 21.0, 1.0]),
                    vec![]
                ),
            ]
        );
    }

    #[test]
    fn a_part_gives_the_texture_it_draws() {
        let playback = played(|model| {
            unit(model, "part", "", 0.0);
            node(model, "group", "", ModelNodeKind::Group);
        });
        assert_eq!(playback.part_texture(&nid("part")), Some(&*texture().data));
        assert_eq!(playback.part_texture(&nid("group")), None);
        assert_eq!(playback.part_texture(&nid("nothing")), None);
    }

    #[test]
    fn a_model_that_changes_is_read_afresh() {
        let mut playback = played(|model| unit(model, "one", "", 0.0));
        assert_eq!(playback.mesh_edges().len(), 5 * 4);
        assert!(playback.motion_responses().is_empty());
        playback.update_model(|model| {
            unit(model, "two", "", 10.0);
            response(model, "response", "", Vec::new(), None);
        });
        playback.tick(0.0);
        assert_eq!(playback.mesh_edges().len(), 2 * 5 * 4);
        assert_eq!(playback.motion_responses().len(), 1);
    }

    #[test]
    fn a_response_anchors_where_its_hold_on_the_art_begins() {
        let mut playback = played(|model| {
            strip(model, "lock", 4);
            param(model, "turn", -1.0, 1.0);
            param(model, "bend", -1.0, 1.0);
            param(model, "slide", -1.0, 1.0);
            let turn = ResponseSource::PoseParam { param: pid("turn") };
            response(model, "bending", "", vec![turn.clone()], Some("bend"));
            response(model, "sliding", "", vec![turn], Some("slide"));
            // Hinged at the top row, and further aside with every row down.
            let bent = |side: f32| -> Vec<_> {
                (0..10)
                    .map(|vertex| (vertex, Vec2::new(side * (vertex / 2) as f32, 0.0)))
                    .collect()
            };
            deform(model, "bend", "lock", 0, &bent(-1.0));
            deform(model, "bend", "lock", 2, &bent(1.0));
            let slid: Vec<_> = (0..10).map(|vertex| (vertex, Vec2::X)).collect();
            deform(model, "slide", "lock", 2, &slid);
        });
        let anchors = |playback: &mut Playback| -> Vec<_> {
            let responses = playback.motion_responses();
            responses.iter().map(|r| r.anchor).collect()
        };
        assert_eq!(
            anchors(&mut playback),
            [Some(Vec2::new(0.5, -1.0)), Some(Vec2::new(0.5, -2.0))],
            "the first row that moves, and all of what moves as one"
        );

        playback.set_motion_paused(true);
        assert!(playback.set_param(&pid("bend"), -1.0));
        playback.tick(0.0);
        assert_eq!(anchors(&mut playback)[0], Some(Vec2::new(-0.5, -1.0)));
    }

    #[test]
    fn a_link_anchors_at_what_the_links_after_it_leave_alone() {
        let mut playback = played(|model| {
            strip(model, "lock", 4);
            strip(model, "twin", 4);
            param(model, "turn", -1.0, 1.0);
            for output in ["upper", "lower", "first", "second"] {
                param(model, output, -1.0, 1.0);
            }
            let turn = ResponseSource::PoseParam { param: pid("turn") };
            let parent = ResponseSource::Parent;
            response(model, "upper-link", "", vec![turn.clone()], Some("upper"));
            response(
                model,
                "lower-link",
                "upper-link",
                vec![parent.clone()],
                Some("lower"),
            );
            response(model, "first-link", "", vec![turn], Some("first"));
            response(
                model,
                "second-link",
                "first-link",
                vec![parent],
                Some("second"),
            );
            // From `row` down, the right side swings far and the left, where
            // the hold fades out, a quarter as far.
            let swung = |row: usize| -> Vec<_> {
                (row * 2..10)
                    .map(|vertex| {
                        (
                            vertex,
                            Vec2::new(if vertex % 2 == 0 { 1.0 } else { 4.0 }, 0.0),
                        )
                    })
                    .collect()
            };
            deform(model, "upper", "lock", 2, &swung(1));
            deform(model, "lower", "lock", 2, &swung(3));
            deform(model, "first", "twin", 2, &swung(1));
            deform(model, "second", "twin", 2, &swung(1));
        });
        let anchors: Vec<_> = playback
            .motion_responses()
            .iter()
            .map(|response| response.anchor)
            .collect();
        assert_eq!(
            anchors[..2],
            [Some(Vec2::new(0.0, -1.5)), Some(Vec2::new(0.0, -3.5))],
            "each link's own rows of the left side"
        );
        assert_eq!(
            anchors[2..],
            [Some(Vec2::new(0.0, -2.5)); 2],
            "all of the left side, which the second link moves as the first does"
        );
    }

    #[test]
    fn a_chain_of_responses_names_its_parents_and_anchors_where_its_outputs_deform() {
        let mut playback = played(|model| {
            quad(
                model,
                "hair",
                "",
                (Vec2::ZERO, Vec2::new(2.0, 4.0)),
                Vec2::ZERO,
            );
            let slot = SlotId::new("root").expect("a slot id");
            model
                .slot_add(&nid("hair"), slot.clone())
                .expect("add a slot");
            model
                .slot_fill(&nid("hair"), &slot, 3)
                .expect("fill a slot");
            param(model, "turn", -1.0, 1.0);
            param(model, "sway", -0.5, 0.5);
            param(model, "tip", -1.0, 1.0);
            param(model, "fade", -1.0, 1.0);
            let root = ResponseSource::PartSlot {
                part: nid("hair"),
                slot,
                angle_deg: 0.0,
                reference_length: 1.0,
            };
            let turn = ResponseSource::PoseParam { param: pid("turn") };
            response(model, "upper", "", vec![root, turn.clone()], Some("sway"));
            response(
                model,
                "lower",
                "upper",
                vec![ResponseSource::Parent],
                Some("tip"),
            );
            response(model, "beside", "upper", vec![turn.clone()], None);
            response(model, "fading", "", vec![turn], Some("fade"));
            deform(model, "sway", "hair", 0, &[(2, Vec2::new(-1.0, 0.0))]);
            deform(model, "sway", "hair", 2, &[(2, Vec2::new(1.0, 0.0))]);
            let down = [(0, Vec2::new(0.0, -1.0)), (1, Vec2::new(0.0, -3.0))];
            deform(model, "tip", "hair", 2, &down);
            let fade = BindingKey::new(
                pid("fade"),
                nid("hair"),
                BindingTarget::Scalar(catchlight_core::ScalarTarget::Opacity),
            );
            model
                .set_binding_key(&fade, [0, 0], 0.5)
                .expect("set a scalar key");
        });

        let rest = playback.motion_responses();
        let ids: Vec<_> = rest.iter().map(|r| r.id.to_string()).collect();
        assert_eq!(ids, ["upper", "lower", "beside", "fading"]);
        let parents: Vec<_> = rest.iter().map(|r| r.parent.clone()).collect();
        assert_eq!(parents, [None, Some(nid("upper")), None, None]);
        assert!(rest.iter().all(|r| r.lag == 0.0 && r.output == 0.0));
        let origins: Vec<_> = rest.iter().map(|r| r.origin).collect();
        assert_eq!(origins, [Some(Vec2::new(0.0, 4.0)), None, None, None]);
        let anchors: Vec<_> = rest.iter().map(|r| r.anchor).collect();
        // Neither output moves a vertex much less than its furthest, so
        // each anchors amid all it moves.
        assert_eq!(
            anchors,
            [
                Some(Vec2::new(2.0, 4.0)),
                Some(Vec2::new(1.0, 0.0)),
                None,
                None
            ]
        );

        assert!(playback.set_param(&pid("turn"), 1.0));
        playback.tick(1.0 / 60.0);
        let swung = playback.motion_responses();
        assert!(swung[0].lag < -0.5, "{}", swung[0].lag);
        assert_eq!(
            swung[0].output, -1.0,
            "held at the end of its param's range"
        );
        assert_eq!(swung[0].anchor, Some(Vec2::new(1.0, 4.0)));
        assert_eq!(swung[0].origin, rest[0].origin);
        assert_eq!(swung[2].output, 0.0);
    }
}

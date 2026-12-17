//! Where the selection gizmo is: its box and handles, in the viewport's
//! logical pixels. Hit-testing on the UI thread and drawing on the render
//! thread both go through [`GizmoLayout::of`].
//!
//! Sizes are the web's, from the selection-overlay rules in
//! packages/editor-web/src/theme.css and the SVG in
//! packages/editor-web/src/lib/gizmo.tsx, and hold at any zoom.

use catchlight_core::Vec2;
use catchlight_core::formats::clm::ClmIndices;
use catchlight_editor_protocol::NodeId;

use super::camera;
use crate::{Color, Scene};

/// Half the side of a corner's 6 px square.
pub const CORNER_HALF: f32 = 3.0;
/// The rotation handle's `r="4"`.
pub const ROTATE_RADIUS: f32 = 4.0;
/// The rotation stem's `v-24`, from the box's top edge.
pub const ROTATE_STEM: f32 = 24.0;
/// `[data-catchlight-selection-box]`'s `stroke-width: 1`.
pub const BOX_STROKE: f32 = 1.0;
/// The handles' `stroke-width: 1.25`.
pub const HANDLE_STROKE: f32 = 1.25;
/// A hovered handle's `stroke-width: 3`.
pub const HOVER_STROKE: f32 = 3.0;
/// `[data-catchlight-rotation-stem]`'s `stroke-width: 0.7`.
pub const STEM_STROKE: f32 = 0.7;
/// `:focus-visible`'s `outline: 2px` at `outline-offset: 2px`.
pub const FOCUS_OUTLINE: f32 = 2.0;
pub const FOCUS_OFFSET: f32 = 2.0;
/// An SVG shape with `pointer-events: all` is hit on its fill and its
/// stroke, so a handle reaches half its resting stroke past its edge.
pub const HIT_SLOP: f32 = HANDLE_STROKE / 2.0;

/// `[data-catchlight-mesh-lines]`'s `stroke-width: 0.6` (theme.css:1007).
pub const MESH_LINE_STROKE: f32 = 0.6;
/// The lines' group is at `opacity: 0.75` and each recording triangle at
/// `0.65` (theme.css:1008, 2778).
pub const MESH_LINE_OPACITY: f32 = 0.75 * 0.65;
/// A vertex's transparent hit circle, `r="11"` (gizmo.tsx:273).
pub const VERTEX_HIT_RADIUS: f32 = 11.0;
/// A vertex dot's `r="4"` (gizmo.tsx:268), `r: 5px` hovered or focused
/// (theme.css:3014).
pub const VERTEX_DOT_RADIUS: f32 = 4.0;
pub const VERTEX_DOT_LIT_RADIUS: f32 = 5.0;
/// `stroke-width: 1.25`, `2` hovered or focused (theme.css:3006, 3015).
pub const VERTEX_DOT_STROKE: f32 = 1.25;
pub const VERTEX_DOT_LIT_STROKE: f32 = 2.0;
/// The dots' colours are fixed in the web's theme rather than theme
/// variables, as mesh mode's are (theme.css:3004-3005, 3013).
pub const VERTEX_DOT_FILL: Color = Color::hex(0x703d40);
pub const VERTEX_DOT_STROKE_COLOR: Color = Color::hex(0xffccc9);
pub const VERTEX_DOT_LIT_FILL: Color = Color::hex(0xfff1f0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomRight,
    BottomLeft,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Handle {
    /// Scales proportionally about the node's pivot.
    Corner(Corner),
    Rotate,
}

impl Handle {
    /// Tab order: the corners clockwise from the top-left, then rotation, as
    /// the web's DOM orders them.
    pub const ALL: [Self; 5] = [
        Self::Corner(Corner::TopLeft),
        Self::Corner(Corner::TopRight),
        Self::Corner(Corner::BottomRight),
        Self::Corner(Corner::BottomLeft),
        Self::Rotate,
    ];
}

/// What the UI side tells the overlay about the gizmo. `node` is `None`
/// when no gizmo is shown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Gizmo {
    pub node: Option<NodeId>,
    pub hovered: Option<Handle>,
    pub focused: Option<Handle>,
    /// The handle a drag holds; drawn as hovered.
    pub active: Option<Handle>,
    /// A recording is armed: drawn in the style's record colour.
    pub recording: bool,
    /// Recording a mesh shape: the node's vertices are the handles, in
    /// place of the corners and rotation.
    pub vertices: Option<VertexHandles>,
    /// The box alone, with no handles: outside manual mode a selection is
    /// only looked at.
    pub box_only: bool,
}

/// The vertex handles' state while a mesh shape is recorded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VertexHandles {
    pub hovered: Option<u32>,
    pub focused: Option<u32>,
    /// The vertex a drag holds; drawn as hovered.
    pub active: Option<u32>,
}

impl VertexHandles {
    /// Drawn larger and lighter.
    #[must_use]
    pub fn lit(&self, vertex: u32) -> bool {
        [self.hovered, self.focused, self.active].contains(&Some(vertex))
    }
}

/// Where the vertex handles and the mesh between them are in one frame, in
/// the viewport's logical pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct VertexLayout {
    /// One per vertex of the node, evaluated, in vertex order.
    pub points: Vec<Vec2>,
    /// Each edge of the node's triangles once, as vertex indices.
    pub edges: Vec<[u32; 2]>,
}

impl VertexLayout {
    /// `None` unless a mesh shape is being recorded on a node with
    /// vertices.
    #[must_use]
    pub fn of(scene: &Scene) -> Option<Self> {
        let gizmo = scene.gizmo();
        gizmo.vertices?;
        let node = gizmo.node.as_ref()?;
        let size = scene.logical_size();
        let camera = scene.camera();
        let points: Vec<Vec2> = scene
            .view()
            .node_vertices(node)?
            .into_iter()
            .map(|world| camera::screen_at(camera, size, world))
            .collect();
        if points.is_empty() {
            return None;
        }
        let mut edges = Vec::new();
        if let Some(mesh) = scene.view().model().node_mesh(node) {
            let indices: Vec<u32> = match &mesh.indices {
                ClmIndices::U16(indices) => indices.iter().copied().map(u32::from).collect(),
                ClmIndices::U32(indices) => indices.clone(),
            };
            for triangle in indices.as_chunks::<3>().0 {
                for (a, b) in [(0, 1), (1, 2), (2, 0)] {
                    let (p, q) = (triangle[a], triangle[b]);
                    edges.push([p.min(q), p.max(q)]);
                }
            }
            edges.sort_unstable();
            edges.dedup();
        }
        Some(Self { points, edges })
    }

    /// The vertex under `point`; a later vertex is drawn over an earlier
    /// one, so it wins.
    #[must_use]
    pub fn hit(&self, point: Vec2) -> Option<u32> {
        self.points
            .iter()
            .rposition(|at| at.distance(point) <= VERTEX_HIT_RADIUS)
            .map(|i| i as u32)
    }
}

/// The gizmo's place in one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GizmoLayout {
    /// The box around the node's evaluated vertices; `min` is top-left.
    pub min: Vec2,
    pub max: Vec2,
}

impl GizmoLayout {
    /// `None` when no gizmo is shown or its node draws no vertices.
    #[must_use]
    pub fn of(scene: &Scene) -> Option<Self> {
        let node = scene.gizmo().node.as_ref()?;
        let vertices = scene.view().node_vertices(node)?;
        let size = scene.logical_size();
        let camera = scene.camera();
        let mut min = Vec2::INFINITY;
        let mut max = Vec2::NEG_INFINITY;
        for world in vertices {
            let at = camera::screen_at(camera, size, world);
            min = min.min(at);
            max = max.max(at);
        }
        (min.x <= max.x && min.y <= max.y && min.is_finite() && max.is_finite())
            .then_some(Self { min, max })
    }

    #[must_use]
    pub fn center(&self, handle: Handle) -> Vec2 {
        match handle {
            Handle::Corner(Corner::TopLeft) => self.min,
            Handle::Corner(Corner::TopRight) => Vec2::new(self.max.x, self.min.y),
            Handle::Corner(Corner::BottomRight) => self.max,
            Handle::Corner(Corner::BottomLeft) => Vec2::new(self.min.x, self.max.y),
            Handle::Rotate => Vec2::new((self.min.x + self.max.x) / 2.0, self.min.y - ROTATE_STEM),
        }
    }

    /// From the box's top edge up to the rotation handle's centre.
    #[must_use]
    pub fn stem(&self) -> (Vec2, Vec2) {
        let top = Vec2::new((self.min.x + self.max.x) / 2.0, self.min.y);
        (top, self.center(Handle::Rotate))
    }

    /// The handle under `point`. Rotation is drawn last, so it wins an
    /// overlap, and a later corner over an earlier one.
    #[must_use]
    pub fn hit(&self, point: Vec2) -> Option<Handle> {
        Handle::ALL
            .into_iter()
            .rev()
            .find(|&handle| self.hits(handle, point))
    }

    fn hits(&self, handle: Handle, point: Vec2) -> bool {
        let offset = point - self.center(handle);
        match handle {
            Handle::Corner(_) => {
                let reach = CORNER_HALF + HIT_SLOP;
                offset.x.abs() <= reach && offset.y.abs() <= reach
            }
            Handle::Rotate => offset.length() <= ROTATE_RADIUS + HIT_SLOP,
        }
    }

    /// Half the side of the handle's square bounding box, without stroke.
    #[must_use]
    pub const fn half_extent(handle: Handle) -> f32 {
        match handle {
            Handle::Corner(_) => CORNER_HALF,
            Handle::Rotate => ROTATE_RADIUS,
        }
    }
}

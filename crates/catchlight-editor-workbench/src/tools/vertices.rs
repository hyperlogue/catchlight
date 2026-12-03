//! Where mesh mode's artwork and vertices are, in the viewport's logical
//! pixels. Hit-testing on the UI thread and drawing on the render thread
//! both place them through [`MeshLayout`].
//!
//! Sizes are the web's, from the mesh rules in
//! packages/editor-web/src/theme.css and the SVG in
//! packages/editor-web/src/lib/mesh-editor.tsx, and hold at any zoom.

use catchlight_core::geometry::Bounds2;
use catchlight_core::{TexId, Vec2};
use catchlight_editor_protocol::Camera;

use super::camera;
use crate::{Color, Scene};

/// A vertex dot's `r="4"` (mesh-editor.tsx:403).
pub const VERTEX_RADIUS: f32 = 4.0;
/// A selected dot's `r: 5px` (theme.css:2533).
pub const SELECTED_RADIUS: f32 = 5.0;
/// `[data-catchlight-draft-vertex] > circle:first-child`'s
/// `stroke-width: 1.25` (theme.css:2524).
pub const VERTEX_STROKE: f32 = 1.25;
/// A selected dot's `stroke-width: 2` (theme.css:2532).
pub const SELECTED_STROKE: f32 = 2.0;
/// The transparent hit circle's `r="11"` (mesh-editor.tsx:407), which has
/// no stroke, so nothing reaches past it.
pub const HIT_RADIUS: f32 = 11.0;
/// `[data-catchlight-draft-triangles] polygon`'s `stroke-width: 0.85`
/// (theme.css:2518).
pub const TRIANGLE_STROKE: f32 = 0.85;
/// `[data-catchlight-draft-constraints]`'s `stroke-width: 1.5`
/// (theme.css:2970), in the accent colour.
pub const CONSTRAINT_STROKE: f32 = 1.5;
/// The Connect tool dims the triangles to `opacity: 0.5` (theme.css:2976).
pub const CONNECT_TRIANGLE_OPACITY: f32 = 0.5;

/// The mesh colours are fixed in the web's theme, not theme variables
/// (theme.css:2517, 2522-2523, 2530-2531).
pub const TRIANGLE_COLOR: Color = Color::hex(0x419fe8);
pub const VERTEX_FILL: Color = Color::hex(0x24699a);
pub const VERTEX_STROKE_COLOR: Color = Color::hex(0xc5e5ff);
pub const SELECTED_FILL: Color = Color::hex(0xf7fcff);
pub const SELECTED_STROKE_COLOR: Color = Color::hex(0x228fdf);

/// What the UI side tells the overlay about the mesh draft. Positions are in
/// the part's local space, Y up: the mesh camera's world.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeshOverlay {
    pub texture: Option<TexId>,
    /// Where the texture's top-left and bottom-right corners are; signed, so
    /// a flipped mapping draws the artwork flipped.
    pub texture_rect: [Vec2; 2],
    /// The artwork's, `0..=1`.
    pub opacity: f32,
    pub vertices: Vec<Vec2>,
    /// Each edge of the draft's triangulation once, as vertex indices.
    pub edges: Vec<[u32; 2]>,
    pub constraints: Vec<[u32; 2]>,
    /// The Connect tool is active: constraints are shown and the triangles
    /// dimmed.
    pub connecting: bool,
    /// One per vertex.
    pub selected: Vec<bool>,
    pub hovered: Option<u32>,
}

impl MeshOverlay {
    /// What a fit frames: the vertices, or the artwork while there are none
    /// (`meshBounds`, mesh-editor.tsx:25).
    #[must_use]
    pub fn bounds(&self) -> Bounds2 {
        if self.vertices.is_empty() {
            let [a, b] = self.texture_rect;
            return Bounds2 {
                min: a.min(b),
                max: a.max(b),
            };
        }
        let mut min = Vec2::INFINITY;
        let mut max = Vec2::NEG_INFINITY;
        for &v in &self.vertices {
            min = min.min(v);
            max = max.max(v);
        }
        Bounds2 { min, max }
    }
}

/// The mesh camera's mapping of one frame, from local units to logical
/// pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshLayout {
    center: Vec2,
    half_size: Vec2,
    /// Logical pixels per local unit.
    zoom: f32,
}

impl MeshLayout {
    /// `None` outside mesh mode.
    #[must_use]
    pub fn of(scene: &Scene) -> Option<Self> {
        scene.mesh()?;
        Some(Self::new(scene.camera(), scene.logical_size()))
    }

    #[must_use]
    pub fn new(camera: Camera, size: Vec2) -> Self {
        Self {
            center: Vec2::from_array(camera.center),
            half_size: size / 2.0,
            zoom: 1.0 / camera::world_per_pixel(camera, size),
        }
    }

    /// Where a local point is on screen, as [`camera::screen_at`] puts it.
    #[must_use]
    pub fn place(&self, local: Vec2) -> Vec2 {
        let offset = (local - self.center) * self.zoom;
        Vec2::new(self.half_size.x + offset.x, self.half_size.y - offset.y)
    }

    /// The texture's top-left, top-right, bottom-right and bottom-left
    /// corners on screen, the order [`Primitive::Image`](crate::Primitive)
    /// takes.
    #[must_use]
    pub fn artwork(&self, mesh: &MeshOverlay) -> [Vec2; 4] {
        let [a, b] = mesh.texture_rect;
        [
            self.place(a),
            self.place(Vec2::new(b.x, a.y)),
            self.place(b),
            self.place(Vec2::new(a.x, b.y)),
        ]
    }

    /// The vertex whose hit circle holds `point`. Later vertices are drawn
    /// over earlier ones, so the highest index wins an overlap, as the web's
    /// SVG does.
    #[must_use]
    pub fn hit(&self, mesh: &MeshOverlay, point: Vec2) -> Option<u32> {
        let reach = HIT_RADIUS * HIT_RADIUS;
        mesh.vertices
            .iter()
            .rposition(|&v| self.place(v).distance_squared(point) <= reach)
            .map(|i| i as u32)
    }

    /// The dot's radius and stroke width for vertex `i`.
    #[must_use]
    pub fn dot(mesh: &MeshOverlay, i: usize) -> Dot {
        let selected = mesh.selected.get(i).copied().unwrap_or(false);
        let hovered = mesh.hovered == Some(i as u32);
        if selected {
            Dot {
                radius: SELECTED_RADIUS,
                fill: SELECTED_FILL,
                stroke: SELECTED_STROKE_COLOR,
                width: SELECTED_STROKE,
            }
        } else {
            // The web marks a hovered vertex only by its cursor; the native
            // canvas grows the dot to the selected size in its own colours.
            Dot {
                radius: if hovered {
                    SELECTED_RADIUS
                } else {
                    VERTEX_RADIUS
                },
                fill: VERTEX_FILL,
                stroke: VERTEX_STROKE_COLOR,
                width: if hovered {
                    SELECTED_STROKE
                } else {
                    VERTEX_STROKE
                },
            }
        }
    }
}

/// How one vertex is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dot {
    pub radius: f32,
    pub fill: Color,
    pub stroke: Color,
    pub width: f32,
}

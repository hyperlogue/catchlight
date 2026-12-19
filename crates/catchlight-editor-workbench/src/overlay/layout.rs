//! Laying out a scene's overlays as primitives.

use catchlight_core::Vec2;

use super::{Color, Primitive, Stroke};
use crate::Scene;
use crate::tools::gizmo::{
    BOX_STROKE, FOCUS_OFFSET, FOCUS_OUTLINE, GizmoLayout, HANDLE_STROKE, HOVER_STROKE, Handle,
    MESH_LINE_OPACITY, MESH_LINE_STROKE, STEM_STROKE, VERTEX_DOT_FILL, VERTEX_DOT_LIT_FILL,
    VERTEX_DOT_LIT_RADIUS, VERTEX_DOT_LIT_STROKE, VERTEX_DOT_RADIUS, VERTEX_DOT_STROKE,
    VERTEX_DOT_STROKE_COLOR, VertexHandles, VertexLayout,
};
use crate::tools::vertices::{
    CONNECT_TRIANGLE_OPACITY, CONSTRAINT_STROKE, MeshLayout, TRIANGLE_COLOR, TRIANGLE_STROKE,
};

/// Called by the renderer each frame after the puppet has been advanced,
/// under the scene's lock, so overlays match the frame they are drawn with.
pub fn overlay(scene: &Scene, out: &mut Vec<Primitive>) {
    mesh(scene, out);
    gizmo(scene, out);
    spots(scene, out);
    marks(scene, out);
    nudge(scene, out);
}

/// A nudge: a box round each part it moved with a dot on each vertex it
/// moved, and the brush's ring.
fn nudge(scene: &Scene, out: &mut Vec<Primitive>) {
    let style = scene.style();
    let (camera, size) = (scene.camera(), scene.logical_size());
    let marks = scene.nudge_marks();
    for (node, moved) in &marks.parts {
        let Some(vertices) = scene.view().node_vertices(node) else {
            continue;
        };
        let screen: Vec<Vec2> = vertices
            .iter()
            .map(|&world| crate::camera::screen_at(camera, size, world))
            .collect();
        let Some(first) = screen.first().copied() else {
            continue;
        };
        let (min, max) = screen
            .iter()
            .fold((first, first), |(min, max), &p| (min.min(p), max.max(p)));
        out.push(Primitive::Rect {
            min,
            max,
            fill: None,
            stroke: Some(Stroke {
                width: 1.5,
                color: faded(style.accent, 0.7),
            }),
        });
        for &index in moved {
            if let Some(&center) = screen.get(index as usize) {
                out.push(Primitive::Circle {
                    center,
                    radius: 2.5,
                    fill: Some(style.accent),
                    stroke: None,
                });
            }
        }
    }
    if let Some((world, radius)) = marks.brush {
        out.push(Primitive::Circle {
            center: crate::camera::screen_at(camera, size, world),
            radius,
            fill: Some(faded(style.accent, 0.08)),
            stroke: Some(Stroke {
                width: 1.5,
                color: style.accent,
            }),
        });
    }
}

/// A box round each problem a check found.
fn marks(scene: &Scene, out: &mut Vec<Primitive>) {
    let style = scene.style();
    let (camera, size) = (scene.camera(), scene.logical_size());
    for &[min, max] in scene.marks() {
        let a = crate::camera::screen_at(camera, size, min);
        let b = crate::camera::screen_at(camera, size, max);
        out.push(Primitive::Rect {
            min: a.min(b),
            max: a.max(b),
            fill: None,
            stroke: Some(Stroke {
                width: 2.0,
                color: style.accent,
            }),
        });
    }
}

/// The spots review comments leave on a clip's frame: a ring round each
/// point with a dot at it, a tinted box for a box.
fn spots(scene: &Scene, out: &mut Vec<Primitive>) {
    let style = scene.style();
    let (camera, size) = (scene.camera(), scene.logical_size());
    for &[min, max] in scene.spots() {
        if min != max {
            let a = crate::camera::screen_at(camera, size, min);
            let b = crate::camera::screen_at(camera, size, max);
            out.push(Primitive::Rect {
                min: a.min(b),
                max: a.max(b),
                fill: Some(faded(style.accent, 0.1)),
                stroke: Some(Stroke {
                    width: 1.0,

                    color: style.accent,
                }),
            });
            continue;
        }
        let center = crate::camera::screen_at(camera, size, min);

        out.push(Primitive::Circle {
            center,
            radius: 11.0,
            fill: Some(faded(style.accent, 0.2)),
            stroke: Some(Stroke {
                width: 2.0,
                color: style.accent,
            }),
        });
        out.push(Primitive::Circle {
            center,
            radius: 3.0,
            fill: Some(style.accent),
            stroke: None,
        });
    }
}

/// In the SVG's order: artwork, triangles, constraints under the Connect
/// tool, then each vertex's dot in index order.
fn mesh(scene: &Scene, out: &mut Vec<Primitive>) {
    let (Some(layout), Some(mesh)) = (MeshLayout::of(scene), scene.mesh()) else {
        return;
    };
    if let Some(texture) = &mesh.texture {
        out.push(Primitive::Image {
            texture: texture.clone(),
            corners: layout.artwork(mesh),
            opacity: mesh.opacity,
        });
    }
    let screen: Vec<Vec2> = mesh.vertices.iter().map(|&v| layout.place(v)).collect();
    let at = |i: u32| screen.get(i as usize).copied();
    let triangles = if mesh.connecting {
        faded(TRIANGLE_COLOR, CONNECT_TRIANGLE_OPACITY)
    } else {
        TRIANGLE_COLOR
    };
    out.reserve(mesh.edges.len() + mesh.vertices.len() + 1);
    let line = |[a, b]: [u32; 2], width: f32, color: Color, out: &mut Vec<Primitive>| {
        if let (Some(from), Some(to)) = (at(a), at(b)) {
            out.push(Primitive::Line {
                from,
                to,
                width,
                color,
            });
        }
    };
    for &edge in &mesh.edges {
        line(edge, TRIANGLE_STROKE, triangles, out);
    }
    if mesh.connecting {
        let accent = scene.style().accent;
        for &edge in &mesh.constraints {
            line(edge, CONSTRAINT_STROKE, accent, out);
        }
    }
    for (i, &center) in screen.iter().enumerate() {
        let dot = MeshLayout::dot(mesh, i);
        out.push(Primitive::Circle {
            center,
            radius: dot.radius,
            fill: Some(dot.fill),
            stroke: Some(Stroke {
                width: dot.width,
                color: dot.stroke,
            }),
        });
    }
}

/// The web dims the whole group, so shared edges are not darker; each edge
/// is drawn once, so fading each line is the same.
fn faded(color: Color, opacity: f32) -> Color {
    Color {
        a: (f32::from(color.a) * opacity).round() as u8,
        ..color
    }
}

/// In the SVG's order: box, corners, stem, rotation handle, then the focus
/// ring over everything; or, recording a mesh shape, the box, the mesh and
/// the vertex dots. A recording draws in its own colour.
fn gizmo(scene: &Scene, out: &mut Vec<Primitive>) {
    let Some(layout) = GizmoLayout::of(scene) else {
        return;
    };
    let style = scene.style();
    let state = scene.gizmo();
    let accent = if state.recording {
        style.record
    } else {
        style.accent
    };
    out.push(Primitive::Rect {
        min: layout.min,
        max: layout.max,
        fill: None,
        stroke: Some(Stroke {
            width: BOX_STROKE,
            color: accent,
        }),
    });
    if let Some(handles) = state.vertices {
        vertices(scene, handles, accent, out);
        return;
    }
    if state.box_only {
        return;
    }
    let handle = |handle: Handle, out: &mut Vec<Primitive>| {
        let lit = state.hovered == Some(handle) || state.active == Some(handle);
        // The web fills a hovered handle white; the theme's text colour is
        // the style's nearest.
        let fill = Some(if lit { style.text } else { style.surface });
        let stroke = Some(Stroke {
            width: if lit { HOVER_STROKE } else { HANDLE_STROKE },
            color: accent,
        });
        let center = layout.center(handle);
        let half = GizmoLayout::half_extent(handle);
        out.push(match handle {
            Handle::Corner(_) => Primitive::Rect {
                min: center - half,
                max: center + half,
                fill,
                stroke,
            },
            Handle::Rotate => Primitive::Circle {
                center,
                radius: half,
                fill,
                stroke,
            },
        });
    };
    for corner in &Handle::ALL[..4] {
        handle(*corner, out);
    }
    let (from, to) = layout.stem();
    out.push(Primitive::Line {
        from,
        to,
        width: STEM_STROKE,
        color: accent,
    });
    handle(Handle::Rotate, out);

    if let Some(focused) = state.focused {
        // An outline sits outside the box the element's stroke paints.
        let reach = GizmoLayout::half_extent(focused)
            + HANDLE_STROKE / 2.0
            + FOCUS_OFFSET
            + FOCUS_OUTLINE / 2.0;
        let center = layout.center(focused);
        out.push(Primitive::Rect {
            min: center - Vec2::splat(reach),
            max: center + Vec2::splat(reach),
            fill: None,
            stroke: Some(Stroke {
                width: FOCUS_OUTLINE,
                color: accent,
            }),
        });
    }
}

/// Record mode's mesh lines, each edge once, then each vertex's dot in
/// vertex order.
fn vertices(scene: &Scene, handles: VertexHandles, color: Color, out: &mut Vec<Primitive>) {
    let Some(layout) = VertexLayout::of(scene) else {
        return;
    };
    let lines = faded(color, MESH_LINE_OPACITY);
    out.reserve(layout.edges.len() + layout.points.len());
    for &[a, b] in &layout.edges {
        if let (Some(&from), Some(&to)) =
            (layout.points.get(a as usize), layout.points.get(b as usize))
        {
            out.push(Primitive::Line {
                from,
                to,
                width: MESH_LINE_STROKE,
                color: lines,
            });
        }
    }
    for (i, &center) in layout.points.iter().enumerate() {
        let lit = handles.lit(i as u32);
        out.push(Primitive::Circle {
            center,
            radius: if lit {
                VERTEX_DOT_LIT_RADIUS
            } else {
                VERTEX_DOT_RADIUS
            },
            fill: Some(if lit {
                VERTEX_DOT_LIT_FILL
            } else {
                VERTEX_DOT_FILL
            }),
            stroke: Some(Stroke {
                width: if lit {
                    VERTEX_DOT_LIT_STROKE
                } else {
                    VERTEX_DOT_STROKE
                },
                color: VERTEX_DOT_STROKE_COLOR,
            }),
        });
    }
}

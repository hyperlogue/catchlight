//! Laying out a scene's overlays as primitives.

use catchlight_core::Vec2;

use super::{Primitive, Stroke};
use crate::Scene;
use crate::tools::gizmo::{
    BOX_STROKE, FOCUS_OFFSET, FOCUS_OUTLINE, GizmoLayout, HANDLE_STROKE, HOVER_STROKE, Handle,
    STEM_STROKE,
};

/// Called by the renderer each frame after the puppet has been advanced,
/// under the scene's lock, so overlays match the frame they are drawn with.
pub fn overlay(scene: &Scene, out: &mut Vec<Primitive>) {
    gizmo(scene, out);
}

/// In the SVG's order: box, corners, stem, rotation handle, then the focus
/// ring over everything.
fn gizmo(scene: &Scene, out: &mut Vec<Primitive>) {
    let Some(layout) = GizmoLayout::of(scene) else {
        return;
    };
    let style = scene.style();
    let state = scene.gizmo();
    out.push(Primitive::Rect {
        min: layout.min,
        max: layout.max,
        fill: None,
        stroke: Some(Stroke {
            width: BOX_STROKE,
            color: style.accent,
        }),
    });
    let handle = |handle: Handle, out: &mut Vec<Primitive>| {
        let lit = state.hovered == Some(handle) || state.active == Some(handle);
        // The web fills a hovered handle white; the theme's text colour is
        // the style's nearest.
        let fill = Some(if lit { style.text } else { style.surface });
        let stroke = Some(Stroke {
            width: if lit { HOVER_STROKE } else { HANDLE_STROKE },
            color: style.accent,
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
        color: style.accent,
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
                color: style.accent,
            }),
        });
    }
}

//! Viewport logical pixels against world units.
//!
//! World space is Y-up; screen space is logical pixels from the viewport's
//! top-left, Y-down. One viewport height is `camera.height` world units on
//! both axes.

use catchlight_core::Vec2;
use catchlight_core::geometry::Bounds2;
use catchlight_editor_protocol::Camera;

/// A fitted camera frames the bounds' larger extent plus this share of it
/// (`FIT_PADDING`, packages/player/src/camera.ts).
pub const FIT_PADDING: f32 = 0.35;

/// The height a box with no extent is framed at, and what a camera frames
/// before the model says otherwise. The web's `DEFAULT_CAMERA` is 2 units
/// tall; a native host previews pixel-sized models, so this stays at the
/// preview's default.
pub const DEFAULT_HEIGHT: f32 = 2000.0;

/// Only positivity and finiteness are clamped: models span from metres to
/// thousands of pixels (`MIN_HEIGHT`, `MAX_HEIGHT`,
/// packages/player/src/camera.ts).
pub const MIN_HEIGHT: f32 = 1e-6;
pub const MAX_HEIGHT: f32 = 1e9;

/// Zoom-out factor per wheel notch; a positive delta shows more world
/// (`ZOOM_PER_NOTCH`, packages/editor-web/src/lib/camera.ts).
pub const ZOOM_PER_NOTCH: f32 = 1.1;
/// (`LINES_PER_NOTCH`, packages/editor-web/src/lib/camera.ts)
pub const LINES_PER_NOTCH: f32 = 3.0;
/// A trackpad sends many small pixel deltas (`PIXELS_PER_NOTCH`,
/// packages/editor-web/src/lib/camera.ts).
pub const PIXELS_PER_NOTCH: f32 = 100.0;

/// The zoom keys' and buttons' factor: `zoom(1.2)` in
/// packages/editor-web/src/editor/CatchlightEditor.tsx.
pub const ZOOM_STEP: f32 = 1.2;
/// The zoom keys clamp the height to their own range (`zoom`,
/// packages/editor-web/src/editor/CatchlightEditor.tsx).
pub const STEP_MIN_HEIGHT: f32 = 0.001;
pub const STEP_MAX_HEIGHT: f32 = 1e7;

/// How a wheel event measures its delta, as the DOM's `deltaMode` does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WheelUnit {
    Pixels,
    Lines,
    Pages,
}

#[must_use]
pub const fn clamp_height(height: f32) -> f32 {
    if height.is_finite() {
        height.clamp(MIN_HEIGHT, MAX_HEIGHT)
    } else {
        MIN_HEIGHT
    }
}

/// World units per logical pixel; `size` is in logical pixels.
#[must_use]
pub fn world_per_pixel(camera: Camera, size: Vec2) -> f32 {
    camera.height / size.y.max(1.0)
}

#[must_use]
pub fn world_at(camera: Camera, size: Vec2, screen: Vec2) -> Vec2 {
    let scale = world_per_pixel(camera, size);
    Vec2::new(
        camera.center[0] + (screen.x - size.x / 2.0) * scale,
        camera.center[1] - (screen.y - size.y / 2.0) * scale,
    )
}

#[must_use]
pub fn screen_at(camera: Camera, size: Vec2, world: Vec2) -> Vec2 {
    let scale = world_per_pixel(camera, size);
    Vec2::new(
        size.x / 2.0 + (world.x - camera.center[0]) / scale,
        size.y / 2.0 - (world.y - camera.center[1]) / scale,
    )
}

/// Scales the height by `factor`, keeping the world point under `screen`
/// fixed.
#[must_use]
pub fn zoom_about(camera: Camera, size: Vec2, screen: Vec2, factor: f32) -> Camera {
    let height = clamp_height(camera.height * factor);
    let anchor = world_at(camera, size, screen);
    let scale = height / size.y.max(1.0);
    Camera {
        center: [
            anchor.x - (screen.x - size.x / 2.0) * scale,
            anchor.y + (screen.y - size.y / 2.0) * scale,
        ],
        height,
    }
}

/// Zooms about the centre by `factor`, `>1` showing less world, as the zoom
/// keys do.
#[must_use]
pub fn zoom_step(camera: Camera, factor: f32) -> Camera {
    Camera {
        center: camera.center,
        height: (camera.height / factor).clamp(STEP_MIN_HEIGHT, STEP_MAX_HEIGHT),
    }
}

/// Measured from the gesture's start, not the last move, so moves the UI
/// skipped cannot drift.
#[must_use]
pub fn pan_to(start: Camera, from: Vec2, size: Vec2, to: Vec2) -> Camera {
    let scale = world_per_pixel(start, size);
    Camera {
        center: [
            start.center[0] - (to.x - from.x) * scale,
            start.center[1] + (to.y - from.y) * scale,
        ],
        height: start.height,
    }
}

#[must_use]
pub fn wheel_notches(delta: f32, unit: WheelUnit) -> f32 {
    match unit {
        WheelUnit::Pixels => delta / PIXELS_PER_NOTCH,
        WheelUnit::Lines => delta / LINES_PER_NOTCH,
        WheelUnit::Pages => delta,
    }
}

/// The camera that frames `bounds` in a viewport of `size` with
/// [`FIT_PADDING`]; `None` for a non-finite or inverted box. A box with no
/// extent is centred at [`DEFAULT_HEIGHT`]. A viewport with no size is
/// taken as square.
#[must_use]
pub fn fit(bounds: Bounds2, size: Vec2) -> Option<Camera> {
    if !bounds.min.is_finite() || !bounds.max.is_finite() {
        return None;
    }
    let extent = bounds.max - bounds.min;
    if extent.x < 0.0 || extent.y < 0.0 {
        return None;
    }
    let aspect = if size.x > 0.0 && size.y > 0.0 {
        size.x / size.y
    } else {
        1.0
    };
    let covering = extent.y.max(extent.x / aspect);
    let framed = if covering > 0.0 {
        covering * (1.0 + FIT_PADDING)
    } else {
        DEFAULT_HEIGHT
    };
    let center = (bounds.min + bounds.max) * 0.5;
    Some(Camera {
        center: center.to_array(),
        height: clamp_height(framed),
    })
}

#[must_use]
pub fn same(a: Camera, b: Camera) -> bool {
    a.center == b.center && a.height == b.height
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Vec2 = Vec2::new(800.0, 600.0);

    fn camera() -> Camera {
        Camera {
            center: [10.0, -20.0],
            height: 300.0,
        }
    }

    #[test]
    fn screen_and_world_are_inverse() {
        let at = Vec2::new(123.0, 456.0);
        let back = screen_at(camera(), SIZE, world_at(camera(), SIZE, at));
        assert!((back - at).length() < 1e-3, "{back}");
        assert_eq!(
            world_at(camera(), SIZE, SIZE / 2.0),
            Vec2::new(10.0, -20.0),
            "the centre is the camera's"
        );
        assert!(
            world_at(camera(), SIZE, Vec2::ZERO).y > -20.0,
            "screen Y down is world Y up"
        );
    }

    #[test]
    fn zoom_about_keeps_the_world_point_under_the_cursor() {
        let at = Vec2::new(650.0, 80.0);
        let before = world_at(camera(), SIZE, at);
        for factor in [0.5, 1.1, 3.0] {
            let zoomed = zoom_about(camera(), SIZE, at, factor);
            assert!((zoomed.height - 300.0 * factor).abs() < 1e-3);
            let after = world_at(zoomed, SIZE, at);
            assert!((after - before).length() < 1e-3, "{after} vs {before}");
        }
    }

    #[test]
    fn the_height_is_clamped_to_positive_and_finite() {
        assert_eq!(
            zoom_about(camera(), SIZE, SIZE / 2.0, 0.0).height,
            MIN_HEIGHT
        );
        assert_eq!(
            zoom_about(camera(), SIZE, SIZE / 2.0, f32::INFINITY).height,
            MIN_HEIGHT,
            "a non-finite height falls to the minimum, as the web's does"
        );
        assert_eq!(
            zoom_about(camera(), SIZE, SIZE / 2.0, 1e12).height,
            MAX_HEIGHT
        );
        assert_eq!(zoom_step(camera(), 1e9).height, STEP_MIN_HEIGHT);
        assert_eq!(zoom_step(camera(), 1e-9).height, STEP_MAX_HEIGHT);
    }

    #[test]
    fn a_pan_moves_by_the_pointer_distance_in_world_units() {
        let panned = pan_to(
            camera(),
            Vec2::new(100.0, 100.0),
            SIZE,
            Vec2::new(160.0, 70.0),
        );
        // 300 world units over 600 pixels.
        assert_eq!(panned.center, [10.0 - 30.0, -20.0 - 15.0]);
        assert_eq!(panned.height, 300.0);
    }

    #[test]
    fn a_fit_frames_the_bounds_with_the_padding() {
        let tall = Bounds2 {
            min: Vec2::new(-50.0, 0.0),
            max: Vec2::new(50.0, 400.0),
        };
        let fitted = fit(tall, SIZE).unwrap();
        assert_eq!(fitted.center, [0.0, 200.0]);
        assert!((fitted.height - 400.0 * 1.35).abs() < 1e-3);

        let wide = Bounds2 {
            min: Vec2::new(0.0, 0.0),
            max: Vec2::new(800.0, 100.0),
        };
        let fitted = fit(wide, SIZE).unwrap();
        assert!(
            (fitted.height - 600.0 * 1.35).abs() < 1e-3,
            "the width covers the aspect"
        );

        let point = Bounds2 {
            min: Vec2::splat(5.0),
            max: Vec2::splat(5.0),
        };
        assert_eq!(fit(point, SIZE).unwrap().height, DEFAULT_HEIGHT);
        let nan = Bounds2 {
            min: Vec2::NAN,
            max: Vec2::ONE,
        };
        assert!(fit(nan, SIZE).is_none());
    }

    #[test]
    fn wheel_notches_follow_the_delta_unit() {
        assert_eq!(wheel_notches(100.0, WheelUnit::Pixels), 1.0);
        assert_eq!(wheel_notches(3.0, WheelUnit::Lines), 1.0);
        assert_eq!(wheel_notches(1.0, WheelUnit::Pages), 1.0);
    }
}

//! Plain data a renderer in another crate draws over or instead of the model.

use catchlight_core::{TexId, Vec2};
use catchlight_editor_protocol::Camera;

/// sRGB, straight alpha.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    /// Opaque, from `0xrrggbb`.
    #[must_use]
    pub const fn hex(rgb: u32) -> Self {
        Self {
            r: (rgb >> 16) as u8,
            g: (rgb >> 8) as u8,
            b: rgb as u8,
            a: 0xff,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stroke {
    /// In logical pixels.
    pub width: f32,
    pub color: Color,
}

/// One shape, positioned in the viewport's logical pixels: origin top-left,
/// y down.
#[derive(Debug, Clone, PartialEq)]
pub enum Primitive {
    Line {
        from: Vec2,
        to: Vec2,
        width: f32,
        color: Color,
    },
    /// Filled.
    Triangle { points: [Vec2; 3], color: Color },
    Rect {
        min: Vec2,
        max: Vec2,
        fill: Option<Color>,
        stroke: Option<Stroke>,
    },
    Circle {
        center: Vec2,
        radius: f32,
        fill: Option<Color>,
        stroke: Option<Stroke>,
    },
    /// A model texture drawn onto a quad.
    Image {
        texture: TexId,
        /// Where the texture's top-left, top-right, bottom-right and
        /// bottom-left corners land, in that order.
        corners: [Vec2; 4],
        opacity: f32,
    },
}

/// What fills the viewport behind everything else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Background {
    Plain,
    /// The editor's dot grid, fixed to the screen.
    #[default]
    Dots,
    /// A checkerboard, behind artwork in mesh mode.
    Checker,
}

/// What a picture of a scene shows in place of what its viewport shows, as
/// an exported preview does.
#[derive(Debug, Clone, Copy)]
pub struct Look {
    pub backdrop: Backdrop,
    pub content: Content,
    /// `None` keeps the scene's camera.
    pub camera: Option<Camera>,
}

/// What a picture is drawn over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Backdrop {
    /// [`OverlayStyle::canvas`], opaque.
    #[default]
    Canvas,
}

/// What the renderer draws under the primitives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Content {
    /// The posed puppet through the camera.
    #[default]
    Model,
    /// Only primitives, as mesh mode draws.
    Nothing,
}

/// The colours overlays use, set by the app from its theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverlayStyle {
    pub accent: Color,
    pub accent_soft: Color,
    pub accent_strong: Color,
    pub highlight: Color,
    pub text: Color,
    pub text_dim: Color,
    pub surface: Color,
    pub danger: Color,
    /// What a recording draws in: the gizmo and the mesh's lines.
    pub record: Color,
    /// Behind the model: [`Background::Plain`], and under the dots.
    pub canvas: Color,
    /// The dot grid's dots, drawn over [`Self::canvas`].
    pub dots: Color,
    /// [`Background::Checker`]'s ground and its alternate squares.
    pub checker: Color,
    pub checker_alt: Color,
}

/// The native UI's dark theme.
impl Default for OverlayStyle {
    fn default() -> Self {
        Self {
            accent: Color::hex(0x72bffb),
            accent_soft: Color::hex(0x16303f),
            accent_strong: Color::hex(0x68b7f7),
            highlight: Color::hex(0xffffff),
            text: Color::hex(0xe7ebef),
            text_dim: Color::hex(0x8491a0),
            surface: Color::hex(0x1d232a),
            danger: Color::hex(0xf5a6a6),
            // The web's `--cl-record`.
            record: Color::hex(0xdc3345),
            canvas: Color::hex(0x171d22),
            // The web's `#ffffff40` dots under its grid layer's 0.32 opacity.
            dots: Color {
                r: 0xff,
                g: 0xff,
                b: 0xff,
                a: 20,
            },
            checker: Color::hex(0x14171b),
            checker_alt: Color::hex(0x191d22),
        }
    }
}

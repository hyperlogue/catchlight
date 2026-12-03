//! Marking up an image before it goes on a comment: boxes, arrows,
//! freehand strokes and one crop, kept in the image's pixels.
//!
//! Wording and rules here are the React editor's, from
//! `packages/editor-web/src/lib/image-markup.tsx`. Drawing the marks and
//! baking them into a new PNG is the app's: [`Markup::view`] says what to
//! show over the image and [`Markup::bake`] what the finished image holds.

use catchlight_core::Vec2;

use crate::overlay::Color;
use crate::tools::{Button, PointerEvent};

/// What every mark is drawn in.
pub const INK: Color = Color::hex(0x00ff_4d5e);
/// Over what a crop cuts away.
pub const CROP_SHADE: Color = Color {
    r: 0,
    g: 0,
    b: 0,
    a: 0xaa,
};
pub const CROP_EDGE: Color = Color::hex(0x00ff_ffff);
/// A mark reaching less than this far from where it began, in image
/// pixels, was a slip and is dropped.
pub const MIN_EXTENT: f32 = 3.0;
/// An arrow's barbs are this many strokes long, turned this far (radians)
/// either side of its shaft.
const BARB_STROKES: f32 = 5.0;
const BARB_TURN: f32 = 0.45;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MarkupTool {
    #[default]
    Box,
    Arrow,
    Pen,
    Crop,
}

impl MarkupTool {
    pub const ALL: [Self; 4] = [Self::Box, Self::Arrow, Self::Pen, Self::Crop];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Box => "Box",
            Self::Arrow => "Arrow",
            Self::Pen => "Draw",
            Self::Crop => "Crop",
        }
    }

    /// An icon name from the editor's set.
    #[must_use]
    pub const fn icon(self) -> &'static str {
        match self {
            Self::Box => "grid",
            Self::Arrow => "arrow",
            Self::Pen => "pen",
            Self::Crop => "fit",
        }
    }
}

/// One mark, in image pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    pub tool: MarkupTool,
    /// Two corners for a box or crop, tail then head for an arrow, the path
    /// for a pen.
    pub points: Vec<Vec2>,
}

impl Shape {
    fn extent(&self) -> f32 {
        let Some(first) = self.points.first() else {
            return 0.0;
        };
        self.points
            .iter()
            .map(|p| (p.x - first.x).abs().max((p.y - first.y).abs()))
            .fold(0.0, f32::max)
    }

    /// The box or crop's corners, least first.
    fn rect(&self) -> (Vec2, Vec2) {
        let a = self.points.first().copied().unwrap_or_default();
        let b = self.points.get(1).copied().unwrap_or(a);
        (a.min(b), a.max(b))
    }

    /// The polylines that draw it in `stroke`-wide ink; none for a crop.
    fn strokes(&self, stroke: f32) -> Vec<Polyline> {
        match self.tool {
            MarkupTool::Crop => Vec::new(),
            MarkupTool::Box => {
                let (min, max) = self.rect();
                vec![Polyline {
                    points: vec![min, Vec2::new(max.x, min.y), max, Vec2::new(min.x, max.y)],
                    closed: true,
                }]
            }
            MarkupTool::Pen => vec![Polyline {
                points: self.points.clone(),
                closed: false,
            }],
            MarkupTool::Arrow => {
                let tail = self.points.first().copied().unwrap_or_default();
                let head = self.points.get(1).copied().unwrap_or(tail);
                let [left, right] = barbs(tail, head, stroke * BARB_STROKES);
                vec![
                    Polyline {
                        points: vec![tail, head],
                        closed: false,
                    },
                    Polyline {
                        points: vec![left, head, right],
                        closed: false,
                    },
                ]
            }
        }
    }
}

fn barbs(tail: Vec2, head: Vec2, length: f32) -> [Vec2; 2] {
    let angle = (head.y - tail.y).atan2(head.x - tail.x);
    let barb = |turn: f32| head - length * Vec2::new((angle + turn).cos(), (angle + turn).sin());
    [barb(BARB_TURN), barb(-BARB_TURN)]
}

/// Lines through `points` in ink, with round caps and joins.
#[derive(Debug, Clone, PartialEq)]
pub struct Polyline {
    pub points: Vec<Vec2>,
    /// The last point joins the first.
    pub closed: bool,
}

/// What a crop keeps: everything else of the image is shaded in
/// [`CROP_SHADE`], and its edge drawn dashed in [`CROP_EDGE`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CropShade {
    pub min: Vec2,
    pub max: Vec2,
    /// In image pixels.
    pub edge_width: f32,
    /// On, then off, in image pixels.
    pub dash: [f32; 2],
}

/// Where the image is on screen, in the same logical pixels as the pointer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MarkupFrame {
    pub min: Vec2,
    pub size: Vec2,
}

impl MarkupFrame {
    /// Whether `point` is over the image.
    #[must_use]
    pub fn contains(&self, point: Vec2) -> bool {
        let max = self.min + self.size;
        point.cmpge(self.min).all() && point.cmple(max).all()
    }
}

/// What to show over the image, in image pixels, in drawing order: the
/// crops' shading first, as the web draws each mark in turn and a crop is
/// rarely not the last.
#[derive(Debug, Clone, PartialEq)]
pub struct MarkupView {
    /// The image's size in pixels.
    pub size: [u32; 2],
    pub tools: Vec<ToolButton>,
    pub undo_enabled: bool,
    /// The marks kept, and the one being drawn.
    pub strokes: Vec<Polyline>,
    pub crops: Vec<CropShade>,
    /// In image pixels.
    pub stroke_width: f32,
    pub title: &'static str,
    pub undo: &'static str,
    pub cancel: &'static str,
    /// Bakes the marks in: [`Workbench::bake_markup`].
    ///
    /// [`Workbench::bake_markup`]: crate::Workbench::bake_markup
    pub done: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolButton {
    pub tool: MarkupTool,
    pub label: &'static str,
    pub icon: &'static str,
    pub pressed: bool,
}

/// The finished image, which the app draws and encodes as a PNG: a canvas
/// of `size` pixels with the source image drawn at `-offset`, then every
/// stroke in [`INK`] at `stroke_width`, with round caps and joins, also
/// moved by `-offset`.
#[derive(Debug, Clone, PartialEq)]
pub struct Bake {
    pub size: [u32; 2],
    pub offset: Vec2,
    pub strokes: Vec<Polyline>,
    pub stroke_width: f32,
}

/// An image being marked up.
#[derive(Debug, Clone, PartialEq)]
pub struct Markup {
    size: [u32; 2],
    tool: MarkupTool,
    shapes: Vec<Shape>,
    drawing: Option<Shape>,
}

impl Markup {
    /// An image of `size` pixels, with nothing on it.
    #[must_use]
    pub const fn new(size: [u32; 2]) -> Self {
        Self {
            size,
            tool: MarkupTool::Box,
            shapes: Vec::new(),
            drawing: None,
        }
    }

    #[must_use]
    pub const fn size(&self) -> [u32; 2] {
        self.size
    }

    #[must_use]
    pub const fn tool(&self) -> MarkupTool {
        self.tool
    }

    pub const fn set_tool(&mut self, tool: MarkupTool) {
        self.tool = tool;
    }

    #[must_use]
    pub fn shapes(&self) -> &[Shape] {
        &self.shapes
    }

    /// In image pixels: one 300th of the longer side, at least 2.
    #[must_use]
    pub fn stroke_width(&self) -> f32 {
        let [w, h] = self.size;
        (w.max(h) as f32 / 300.0).round().max(2.0)
    }

    const fn extent(&self) -> Vec2 {
        Vec2::new(self.size[0] as f32, self.size[1] as f32)
    }

    /// The image pixel under `point`, held to the image's edges.
    #[must_use]
    pub fn at(&self, frame: &MarkupFrame, point: Vec2) -> Vec2 {
        let extent = self.extent();
        let along = |i: usize| {
            if frame.size[i] > 0.0 {
                (point[i] - frame.min[i]) / frame.size[i] * extent[i]
            } else {
                0.0
            }
        };
        Vec2::new(along(0), along(1)).clamp(Vec2::ZERO, extent)
    }

    /// Begins a mark with the tool; only the primary button over the image
    /// does. Returns whether it began.
    pub fn press(&mut self, frame: &MarkupFrame, event: &PointerEvent) -> bool {
        if event.button != Button::Primary || !frame.contains(event.position) {
            return false;
        }
        let point = self.at(frame, event.position);
        self.drawing = Some(Shape {
            tool: self.tool,
            points: vec![point, point],
        });
        true
    }

    /// Extends the mark being drawn. Returns whether one is.
    pub fn drag(&mut self, frame: &MarkupFrame, position: Vec2) -> bool {
        let point = self.at(frame, position);
        let Some(shape) = &mut self.drawing else {
            return false;
        };
        if shape.tool == MarkupTool::Pen {
            shape.points.push(point);
        } else {
            shape.points.truncate(1);
            shape.points.push(point);
        }
        true
    }

    /// Keeps the mark being drawn unless it was a slip. A crop replaces the
    /// one before it. Returns whether a mark was kept.
    pub fn release(&mut self) -> bool {
        let Some(shape) = self.drawing.take() else {
            return false;
        };
        if shape.extent() < MIN_EXTENT {
            return false;
        }
        if shape.tool == MarkupTool::Crop {
            self.shapes.retain(|s| s.tool != MarkupTool::Crop);
        }
        self.shapes.push(shape);
        true
    }

    /// Drops the mark being drawn.
    pub fn cancel_stroke(&mut self) {
        self.drawing = None;
    }

    #[must_use]
    pub const fn can_undo(&self) -> bool {
        !self.shapes.is_empty()
    }

    /// Removes the last mark kept. A crop it replaced does not come back,
    /// as on the web.
    pub fn undo(&mut self) -> bool {
        self.shapes.pop().is_some()
    }

    #[must_use]
    pub fn view(&self) -> MarkupView {
        let stroke = self.stroke_width();
        let drawn = self.shapes.iter().chain(&self.drawing);
        let mut strokes = Vec::new();
        let mut crops = Vec::new();
        for shape in drawn {
            if shape.tool == MarkupTool::Crop {
                let (min, max) = shape.rect();
                crops.push(CropShade {
                    min,
                    max,
                    edge_width: (stroke / 2.0).max(1.0),
                    dash: [stroke * 3.0, stroke * 2.0],
                });
            } else {
                strokes.extend(shape.strokes(stroke));
            }
        }
        MarkupView {
            size: self.size,
            tools: MarkupTool::ALL
                .into_iter()
                .map(|tool| ToolButton {
                    tool,
                    label: tool.label(),
                    icon: tool.icon(),
                    pressed: tool == self.tool,
                })
                .collect(),
            undo_enabled: self.can_undo(),
            strokes,
            crops,
            stroke_width: stroke,
            title: "Mark up image",
            undo: "Undo",
            cancel: "Cancel",
            done: "Done",
        }
    }

    /// The finished image: the crop's part of it, or all of it, with every
    /// mark kept; [`Bake::render`] draws it.
    #[must_use]
    pub fn bake(&self) -> Bake {
        let stroke = self.stroke_width();
        let (offset, extent) = self
            .shapes
            .iter()
            .find(|s| s.tool == MarkupTool::Crop)
            .map_or_else(
                || (Vec2::ZERO, self.extent()),
                |crop| {
                    let (min, max) = crop.rect();
                    (min, max - min)
                },
            );
        let pixels = |v: f32| (v.round() as u32).max(1);
        Bake {
            size: [pixels(extent.x), pixels(extent.y)],
            offset,
            strokes: self.shapes.iter().flat_map(|s| s.strokes(stroke)).collect(),
            stroke_width: stroke,
        }
    }
}

impl Bake {
    /// Draws the marks into the crop of `source`, the image being marked
    /// up, as the web's canvas does: round caps and joins in [`INK`]. A
    /// PNG; `None` when `source` will not decode.
    #[must_use]
    pub fn render(&self, source: &[u8]) -> Option<Vec<u8>> {
        let source = image::load_from_memory(source).ok()?.into_rgba8();
        let [width, height] = self.size;
        let (left, top) = (self.offset.x.round() as i64, self.offset.y.round() as i64);
        let mut out = image::RgbaImage::from_fn(width, height, |x, y| {
            let (sx, sy) = (i64::from(x) + left, i64::from(y) + top);
            u32::try_from(sx)
                .ok()
                .zip(u32::try_from(sy).ok())
                .filter(|&(sx, sy)| sx < source.width() && sy < source.height())
                .map_or(image::Rgba([0, 0, 0, 0]), |(sx, sy)| {
                    *source.get_pixel(sx, sy)
                })
        });
        // How much ink covers each pixel: the most any segment gives, so
        // where segments meet is not inked twice.
        let mut cover = vec![0.0_f32; width as usize * height as usize];
        let radius = self.stroke_width / 2.0;
        let shift = Vec2::new(left as f32, top as f32);
        for line in &self.strokes {
            let points: Vec<Vec2> = line.points.iter().map(|p| *p - shift).collect();
            let closing = line
                .closed
                .then(|| (points.last().copied(), points.first().copied()));
            let segments = points
                .windows(2)
                .map(|pair| (pair[0], pair[1]))
                .chain(closing.and_then(|(a, b)| a.zip(b)))
                .chain((points.len() == 1).then(|| (points[0], points[0])));
            for (a, b) in segments {
                ink_segment(&mut cover, [width, height], a, b, radius);
            }
        }
        for (pixel, &cover) in out.pixels_mut().zip(&cover) {
            if cover > 0.0 {
                let ink = [INK.r, INK.g, INK.b];
                for (channel, ink) in pixel.0.iter_mut().zip(ink) {
                    let mixed = f32::from(ink).mul_add(cover, f32::from(*channel) * (1.0 - cover));
                    *channel = mixed.round().clamp(0.0, 255.0) as u8;
                }
                let alpha = f32::from(pixel.0[3]);
                pixel.0[3] = 255.0_f32.mul_add(cover, alpha * (1.0 - cover)).round() as u8;
            }
        }
        let mut png = std::io::Cursor::new(Vec::new());
        out.write_to(&mut png, image::ImageFormat::Png).ok()?;
        Some(png.into_inner())
    }
}

/// Covers the pixels within `radius` of the segment from `a` to `b`, a
/// half pixel of falloff at the edge. Pixel centres are at half steps.
fn ink_segment(cover: &mut [f32], [width, height]: [u32; 2], a: Vec2, b: Vec2, radius: f32) {
    let reach = radius + 1.0;
    let low = a.min(b) - Vec2::splat(reach);
    let high = a.max(b) + Vec2::splat(reach);
    let first = |v: f32| v.floor().max(0.0) as u32;
    let last = |v: f32, size: u32| (v.ceil().max(0.0) as u32).min(size);
    let along = b - a;
    let length = along.length_squared();
    for y in first(low.y)..last(high.y, height) {
        for x in first(low.x)..last(high.x, width) {
            let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
            let t = if length > 0.0 {
                ((p - a).dot(along) / length).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let distance = (p - (a + along * t)).length();
            let amount = (radius + 0.5 - distance).clamp(0.0, 1.0);
            let at = y as usize * width as usize + x as usize;
            cover[at] = cover[at].max(amount);
        }
    }
}

//! A check's review sheet: each problem drawn at the frame it is worst in,
//! framed on it with room around, its box marked.

use catchlight_core::{Model, Puppet, Vec2};
use catchlight_editor_protocol::{Camera, CheckSheetCell, SessionId};
use catchlight_wgpu::{Background, Framing};
use image::{Rgba, RgbaImage};

use super::{Finding, Played, Subject};
use crate::editor::{MAX_PREVIEW_PIXELS, lock};
use crate::preview::{Look, PreviewRenderer};
use crate::{Editor, EditorError, PreviewError};

/// Between pictures, in pixels.
pub const GAP: u32 = 4;
pub const GAP_COLOUR: Rgba<u8> = Rgba([0x80, 0x80, 0x80, 0xff]);
const CELL: u32 = 320;
const MAX_CELLS: usize = 16;
const MARK: Rgba<u8> = Rgba([230, 0, 40, 255]);
/// The least a cell shows, in thousandths of the character's height.
const LEAST_VIEW: f32 = 120.0;

/// One problem to draw: of the rest pose, or of a run in a group of runs.
pub enum Shown {
    Rest(Finding),
    Run(Finding, usize),
}

impl Shown {
    pub const fn rest(finding: Finding) -> Self {
        Self::Rest(finding)
    }

    pub const fn run(finding: Finding, group: usize) -> Self {
        Self::Run(finding, group)
    }

    const fn finding(&self) -> &Finding {
        match self {
            Self::Rest(finding) | Self::Run(finding, _) => finding,
        }
    }
}

/// Draws a box's outline, `thick` pixels wide, clipped to `image`.
pub fn outline(
    image: &mut RgbaImage,
    (x0, y0, x1, y1): (i64, i64, i64, i64),
    thick: i64,
    colour: Rgba<u8>,
) {
    let (w, h) = (i64::from(image.width()), i64::from(image.height()));
    let (x0, x1) = (x0.min(x1) - thick, x0.max(x1) + thick);
    let (y0, y1) = (y0.min(y1) - thick, y0.max(y1) + thick);
    for y in y0.max(0)..=y1.min(h - 1) {
        for x in x0.max(0)..=x1.min(w - 1) {
            let edge = x < x0 + thick || x > x1 - thick || y < y0 + thick || y > y1 - thick;
            if edge {
                image.put_pixel(x as u32, y as u32, colour);
            }
        }
    }
}

pub fn png(image: &RgbaImage) -> Result<Vec<u8>, EditorError> {
    let mut png = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(PreviewError::Encode)?;
    Ok(png)
}

impl Editor {
    /// `puppet` of `model` drawn `size` big through `camera`, on white or
    /// clear.
    pub(super) fn rendered(
        &self,
        session: SessionId,
        model: &Model,
        puppet: &Puppet,
        size: [u32; 2],
        camera: Camera,
        transparent: bool,
    ) -> Result<RgbaImage, EditorError> {
        let [width, height] = size;
        let pixels = u64::from(width) * u64::from(height);
        if pixels > MAX_PREVIEW_PIXELS {
            return Err(EditorError::Limit {
                resource: "preview_pixels",
                limit: MAX_PREVIEW_PIXELS,
                requested: pixels,
            });
        }
        let mut renderer = lock(&self.preview);
        if renderer.is_none() {
            *renderer = Some(PreviewRenderer::new()?);
        }
        let renderer = renderer.as_mut().ok_or(PreviewError::RendererUnavailable)?;
        let side = width.max(height);
        if side > renderer.max_texture_dimension() {
            return Err(EditorError::Limit {
                resource: "preview_dimension",
                limit: renderer.max_texture_dimension().into(),
                requested: side.into(),
            });
        }
        let look = Look {
            background: if transparent {
                Background::TRANSPARENT
            } else {
                Background::WHITE
            },
            keep: None,
        };
        let framing = Framing {
            center: Vec2::from_array(camera.center),
            height: camera.height,
        };
        let (pixels, w, h) =
            renderer.render_rgba(session, model, puppet, &look, width, height, framing)?;
        RgbaImage::from_raw(w, h, pixels)
            .ok_or_else(|| EditorError::BadRequest("the renderer drew no picture".into()))
    }

    /// A PNG of up to [`MAX_CELLS`] of `shown`, in order, and its cells;
    /// `None` with nothing to show.
    pub(super) fn draw_sheet(
        &self,
        session: SessionId,
        subject: &Subject,
        groups: &mut [Vec<Played>],
        shown: &[Shown],
    ) -> Result<(Option<Vec<u8>>, Vec<CheckSheetCell>), EditorError> {
        let shown = &shown[..shown.len().min(MAX_CELLS)];
        if shown.is_empty() {
            return Ok((None, Vec::new()));
        }
        let columns = (shown.len() as f64).sqrt().ceil() as u32;
        let rows = (shown.len() as u32).div_ceil(columns);
        let mut out = RgbaImage::from_pixel(
            columns * CELL + (columns - 1) * GAP,
            rows * CELL + (rows - 1) * GAP,
            GAP_COLOUR,
        );
        let unit = subject.unit();
        let mut cells = Vec::with_capacity(shown.len());
        for (index, show) in shown.iter().enumerate() {
            let finding = show.finding();
            let puppet = match (show, finding.at) {
                (Shown::Run(_, group), Some((run, frame))) => {
                    let Some(played) = groups.get_mut(*group).and_then(|g| g.get_mut(run)) else {
                        continue;
                    };
                    played.puppet(&subject.model, frame)
                }
                _ => subject.rest_puppet(),
            };
            let (min, max) = (finding.min, finding.max);
            let height = ((max - min).max_element() * 4.0)
                .max(LEAST_VIEW * unit)
                .min(unit * 1100.0);
            let centre = (min + max) * 0.5;
            let camera = Camera {
                center: centre.into(),
                height,
            };
            let mut picture = self.rendered(
                session,
                &subject.model,
                &puppet,
                [CELL, CELL],
                camera,
                false,
            )?;
            let per = CELL as f32 / height;
            let to_pixel = |p: Vec2| {
                (
                    (CELL as f32 / 2.0 + (p.x - centre.x) * per) as i64,
                    (CELL as f32 / 2.0 - (p.y - centre.y) * per) as i64,
                )
            };
            let (x0, y1) = to_pixel(min);
            let (x1, y0) = to_pixel(max);
            outline(&mut picture, (x0 - 2, y0 - 2, x1 + 2, y1 + 2), 2, MARK);
            let at = index as u32;
            let (x, y) = ((at % columns) * (CELL + GAP), (at / columns) * (CELL + GAP));
            image::imageops::replace(&mut out, &picture, x.into(), y.into());
            cells.push(CheckSheetCell {
                problem: at,
                x,
                y,
                size: [CELL, CELL],
                camera,
            });
        }
        Ok((Some(png(&out)?), cells))
    }
}

//! Previews that are more than one picture: the model beside the job's
//! drawing or a saved version with where they differ, whole or one tile
//! of it close up; and a sheet of poses.

use catchlight_core::{Model, ParamId, Puppet};
use catchlight_editor_protocol::*;
use image::{Rgba, RgbaImage, imageops};

use crate::checks::rest::{self, Drawing};
use crate::editor::{DEFAULT_CAMERA_HEIGHT, MAX_PREVIEW_PIXELS};
use crate::lettering;
use crate::session::Captured;
use crate::still::Still;
use crate::{Editor, EditorError, Payload};

/// Between panels and cells, in pixels.
const GAP: u32 = 4;
const GAP_COLOUR: Rgba<u8> = Rgba([0x80, 0x80, 0x80, 0xff]);
const DEFAULT_SIZE: [u32; 2] = [512, 512];
/// The longer side of each panel of a beside preview framed on its own.
const BESIDE_SIDE: f32 = 768.0;
const MAX_POSES: usize = 64;
/// The fewest pixels across a tile's shorter side.
const LEAST_TILE: f32 = 320.0;
/// The most columns or rows a framed area is cut into.
const MAX_TILES: u32 = 16;

fn bad(why: impl Into<String>) -> EditorError {
    EditorError::BadRequest(why.into())
}

/// `options` with its camera and size settled: `focus` framed on the zone
/// in the pose asked for, else `fallback` where no camera is named, else
/// what the kept parts draw in the pose, and the size multiplied by
/// `scale`.
pub fn reframe(
    model: &Model,
    options: &PreviewOptions,
    fallback: Option<Camera>,
) -> Result<PreviewOptions, EditorError> {
    let mut out = options.clone();
    let mut size = options.size.unwrap_or(DEFAULT_SIZE);
    if size[0] == 0 || size[1] == 0 {
        return Err(bad("a picture is at least one pixel each way"));
    }
    if let Some(zone) = &options.focus {
        if options.camera.is_some() {
            return Err(bad("frame on a zone or through a camera, one of them"));
        }
        let still = Still::new(model, options)?;
        let mut puppet = Puppet::new(model);
        puppet.set_motion_responses_enabled(false);
        still.pose(model, &mut puppet);
        let geometry = catchlight_core::geometry::EvaluatedGeometry::new(model, &puppet)
            .map_err(|e| bad(format!("measuring zone {zone}: {e}")))?;
        let bounds = catchlight_extension_humanoid::Body::zone_named(model, &geometry, zone)
            .map_err(|e| bad(format!("measuring zone {zone}: {e}")))?
            .ok_or_else(|| {
                bad(format!(
                    "the model marks no zone {zone:?}; `humanoid list` shows its zones"
                ))
            })?;
        out.camera = Some(crate::clip_render::framing_of(bounds, size));
    } else if options.camera.is_none() {
        out.camera = match (fallback, &options.keep) {
            (Some(camera), _) => Some(camera),
            (None, Some(keep)) => {
                let parts = crate::still::kept_parts(model, keep)?;
                let still = Still::new(model, options)?;
                let mut puppet = Puppet::new(model);
                puppet.set_motion_responses_enabled(false);
                still.pose(model, &mut puppet);
                crate::still::parts_bounds(model, &puppet, &parts)
                    .map(|bounds| crate::clip_render::framing_of(bounds, size))
            }
            (None, None) => None,
        };
    }
    if let Some(scale) = options.scale {
        if !(scale.is_finite() && scale > 0.0) {
            return Err(bad("a scale is a finite number above zero"));
        }
        size = size.map(|side| ((side as f32 * scale).round() as u32).max(1));
    }
    out.size = Some(size);
    out.focus = None;
    out.scale = None;
    Ok(out)
}

const fn default_camera() -> Camera {
    Camera {
        center: [0.0, 0.0],
        height: DEFAULT_CAMERA_HEIGHT,
    }
}

/// A world rectangle: its centre and size.
#[derive(Clone, Copy)]
struct Area {
    center: [f32; 2],
    size: [f32; 2],
}

impl Area {
    const fn camera(self) -> Camera {
        Camera {
            center: self.center,
            height: self.size[1],
        }
    }

    /// Its size in pixels at `ppu` pixels per world unit.
    fn pixels(self, ppu: f32) -> [u32; 2] {
        self.size.map(|side| ((side * ppu).round() as u32).max(1))
    }
}

/// The part of `drawing` under `area`, grown to whole drawing pixels: the
/// pixels' box `[x0, y0, x1, y1]` and the area it covers.
fn snapped(drawing: &Drawing, area: Area) -> ([i64; 4], Area) {
    let raster = drawing.raster();
    let (s, corner) = (raster.scale, raster.corner);
    let [cx, cy] = area.center;
    let [w, h] = area.size;
    let x0 = ((cx - w / 2.0 - corner.x) * s).floor() as i64;
    let x1 = (((cx + w / 2.0 - corner.x) * s).ceil() as i64).max(x0 + 1);
    let y0 = ((corner.y - (cy + h / 2.0)) * s).floor() as i64;
    let y1 = (((corner.y - (cy - h / 2.0)) * s).ceil() as i64).max(y0 + 1);
    let area = Area {
        center: [
            corner.x + (x0 + x1) as f32 / 2.0 / s,
            corner.y - (y0 + y1) as f32 / 2.0 / s,
        ],
        size: [(x1 - x0) as f32 / s, (y1 - y0) as f32 / s],
    };
    ([x0, y0, x1, y1], area)
}

/// `image`'s pixels in `[x0, y0, x1, y1]`, clear where it has none.
fn cut(image: &RgbaImage, [x0, y0, x1, y1]: [i64; 4]) -> RgbaImage {
    let (w, h) = (i64::from(image.width()), i64::from(image.height()));
    RgbaImage::from_fn((x1 - x0) as u32, (y1 - y0) as u32, |x, y| {
        let (u, v) = (x0 + i64::from(x), y0 + i64::from(y));
        if (0..w).contains(&u) && (0..h).contains(&v) {
            *image.get_pixel(u as u32, v as u32)
        } else {
            Rgba([0, 0, 0, 0])
        }
    })
}

/// `image` at `size`: each pixel a block when it grows, averaged when it
/// shrinks.
fn resized(image: &RgbaImage, [w, h]: [u32; 2]) -> RgbaImage {
    if image.dimensions() == (w, h) {
        return image.clone();
    }
    let filter = if w >= image.width() {
        imageops::FilterType::Nearest
    } else {
        imageops::FilterType::Triangle
    };
    imageops::resize(image, w, h, filter)
}

const fn check_sheet(width: u64, height: u64) -> Result<(u32, u32), EditorError> {
    let pixels = width.saturating_mul(height);
    if pixels > MAX_PREVIEW_PIXELS {
        return Err(EditorError::Limit {
            resource: "preview_pixels",
            limit: MAX_PREVIEW_PIXELS,
            requested: pixels,
        });
    }
    Ok((width as u32, height as u32))
}

/// The labelled pictures, left to right, each under a band with its
/// label, and the panels they became.
fn side_by_side(
    pictures: &[(String, RgbaImage)],
) -> Result<(RgbaImage, Vec<PreviewPanel>), EditorError> {
    let height = pictures.iter().map(|(_, p)| p.height()).max().unwrap_or(1);
    let fits = |scale: u32| {
        pictures
            .iter()
            .all(|(label, p)| lettering::width_of(label, scale) <= p.width())
    };
    let scale = (2..=lettering::scale_for(height))
        .rev()
        .find(|&scale| fits(scale))
        .unwrap_or(2);
    let band = lettering::band_height(scale);
    let width: u64 = pictures
        .iter()
        .map(|(_, p)| u64::from(p.width()))
        .sum::<u64>()
        + u64::from(GAP) * (pictures.len().saturating_sub(1) as u64);
    let (width, total) = check_sheet(width, u64::from(height + band))?;
    let mut out = RgbaImage::from_pixel(width, total, GAP_COLOUR);
    let mut panels = Vec::with_capacity(pictures.len());
    let mut x = 0;
    for (label, picture) in pictures {
        lettering::band(&mut out, x, 0, picture.width(), scale, label);
        imageops::replace(&mut out, picture, x.into(), band.into());
        panels.push(PreviewPanel {
            label: label.clone(),
            x,
            y: 0,
            width: picture.width(),
            height: picture.height() + band,
        });
        x += picture.width() + GAP;
    }
    Ok((out, panels))
}

fn png(image: &RgbaImage) -> Result<Vec<u8>, EditorError> {
    let mut png = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(crate::PreviewError::Encode)?;
    Ok(png)
}

/// `base` with `pose`'s inputs set over its own of the same name.
fn posed(base: &PreviewOptions, pose: &PreviewPose) -> Result<PreviewOptions, EditorError> {
    let mut out = base.clone();
    for input in &pose.inputs {
        let live = || LiveInput {
            name: input.name.clone(),
            value: input.value,
        };
        let over = |list: &mut Vec<LiveInput>| {
            list.retain(|i| i.name != input.name);
            list.push(live());
        };
        match input.kind {
            PoseInputKind::Param => {
                let param = ParamId::new(&input.name)
                    .map_err(|e| bad(format!("param {:?}: {e}", input.name)))?;
                out.pose.retain(|p| p.param != param);
                out.pose.push(ParamPose {
                    param,
                    value: input.value,
                });
            }
            PoseInputKind::Control => over(&mut out.controls),
            PoseInputKind::Expression => over(&mut out.expressions),
            PoseInputKind::Viseme => over(&mut out.visemes),
        }
    }
    Ok(out)
}

impl Editor {
    /// A preview with `beside` or `poses`: one PNG of labelled pictures.
    pub(crate) fn preview_sheet(
        &self,
        session: SessionId,
        options: &PreviewOptions,
        payload: &mut Option<Payload>,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        let (model, rev) = self.drawn_model(session, options.version, None)?;
        let (picture, info) = match options.beside {
            Some(_) if !options.poses.is_empty() => {
                return Err(bad(
                    "a pose sheet has no beside panels: preview each pose beside on its own",
                ));
            }
            Some(beside) => self.beside(session, &model, options, beside)?,
            None => self.poses(session, &model, options)?,
        };
        *payload = Some(Payload {
            content_type: "image/png",
            bytes: png(&picture)?,
        });
        Ok(Captured::at(
            ResponseBody::Preview { preview: info },
            rev.unwrap_or_default(),
        ))
    }

    /// The job's drawing, placed as the rest check places it.
    fn job_drawing(&self, session: SessionId) -> Result<Option<Drawing>, EditorError> {
        match self.character_jobs().drawing(session) {
            Ok(Some(bytes)) => Drawing::decode(&bytes, None, RestReference::Drawing).map(Some),
            Ok(None) | Err(_) => Ok(None),
        }
    }

    /// `model` posed and drawn through `area` at `pixels`, over clear.
    fn drawn(
        &self,
        session: SessionId,
        model: &Model,
        options: &PreviewOptions,
        area: Area,
        pixels: [u32; 2],
    ) -> Result<RgbaImage, EditorError> {
        let options = PreviewOptions {
            size: Some(pixels),
            camera: Some(area.camera()),
            background: Some(PreviewBackground {
                srgb: [1.0, 1.0, 1.0],
                alpha: 0.0,
            }),
            ..options.clone()
        };
        self.still_rgba(session, model, &Still::new(model, &options)?)
    }

    fn beside(
        &self,
        session: SessionId,
        model: &Model,
        options: &PreviewOptions,
        beside: Beside,
    ) -> Result<(RgbaImage, PreviewInfo), EditorError> {
        let drawing = self.job_drawing(session)?;
        let other = match beside {
            Beside::Drawing => {
                if drawing.is_none() {
                    return Err(bad(
                        "the session has no character job drawing to set the model beside",
                    ));
                }
                None
            }
            Beside::Version { version } => Some(self.drawn_model(session, Some(version), None)?.0),
        };
        // Unframed, the picture holds both sides' character and no more.
        let mut asked = options.clone();
        let mut fallback = None;
        if options.camera.is_none() && options.focus.is_none() {
            let theirs = match (&other, &drawing) {
                (Some(other), _) => posed_bounds(other, options)?,
                (None, Some(drawing)) => drawing.painted_bounds(),
                (None, None) => None,
            };
            let bounds = match (posed_bounds(model, options)?, theirs) {
                (Some(a), Some(b)) => Some(catchlight_core::geometry::Bounds2 {
                    min: a.min.min(b.min),
                    max: a.max.max(b.max),
                }),
                (a, b) => a.or(b),
            };
            if let Some(bounds) = bounds {
                let size = bounds.max - bounds.min;
                let long = size.x.max(size.y).max(1e-3);
                let fitted = [
                    ((BESIDE_SIDE * size.x / long).round() as u32).max(1),
                    ((BESIDE_SIDE * size.y / long).round() as u32).max(1),
                ];
                let size = *asked.size.get_or_insert(fitted);
                fallback = Some(crate::clip_render::framing_of(bounds, size));
            }
        }
        let base = reframe(model, &asked, fallback)?;
        let camera = base.camera.unwrap_or_else(default_camera);
        let size = base.size.unwrap_or(DEFAULT_SIZE);
        let framed = Area {
            center: camera.center,
            size: [
                camera.height * size[0] as f32 / size[1] as f32,
                camera.height,
            ],
        };
        let mut ppu = size[1] as f32 / camera.height;
        let (area, tile) = match options.tile {
            None => (framed, None),
            Some(PreviewTile { grid, at }) => {
                if grid.iter().any(|&n| n == 0 || n > MAX_TILES) {
                    return Err(bad(format!(
                        "tiles are 1 to {MAX_TILES} columns by 1 to {MAX_TILES} rows"
                    )));
                }
                if at[0] >= grid[0] || at[1] >= grid[1] {
                    return Err(bad("the tile is outside the grid"));
                }
                let scale = options.scale.unwrap_or(1.0);
                let fine = match &drawing {
                    Some(drawing) => drawing.raster().scale * scale,
                    None => ppu * grid[0].max(grid[1]) as f32,
                };
                let tile = [
                    framed.size[0] / grid[0] as f32,
                    framed.size[1] / grid[1] as f32,
                ];
                ppu = ppu.max(fine).max(LEAST_TILE / tile[0].min(tile[1]));
                let area = Area {
                    center: [
                        framed.center[0] - framed.size[0] / 2.0 + tile[0] * (at[0] as f32 + 0.5),
                        framed.center[1] + framed.size[1] / 2.0 - tile[1] * (at[1] as f32 + 0.5),
                    ],
                    size: tile,
                };
                (area, Some(format!("r{}c{} ", at[1] + 1, at[0] + 1)))
            }
        };
        let tile = tile.unwrap_or_default();
        let model_label = match options.version {
            Some(version) => format!("version {version}"),
            None => "live".to_owned(),
        };
        let (area, other_label, other_panel, model_panel, compared, marked) =
            match (&other, &drawing) {
                (Some(other), _) => {
                    let Beside::Version { version } = beside else {
                        return Err(bad("no version to set beside"));
                    };
                    let pixels = area.pixels(ppu);
                    let theirs = self.drawn(session, other, &base, area, pixels)?;
                    let ours = self.drawn(session, model, &base, area, pixels)?;
                    let compared = rest::compare(&theirs, &ours);
                    let marked = rest::marked(&theirs, &compared.verdicts);
                    (
                        area,
                        format!("{tile}version {version}"),
                        rest::whitened(&theirs),
                        rest::whitened(&ours),
                        compared,
                        marked,
                    )
                }
                (None, Some(drawing)) => {
                    let (bounds, area) = snapped(drawing, area);
                    let pixels = area.pixels(ppu);
                    let piece = cut(drawing.image(), bounds);
                    let at_drawing =
                        self.drawn(session, model, &base, area, piece.dimensions().into())?;
                    let compared = rest::compare(&piece, &at_drawing);
                    let marked = resized(&rest::marked(&piece, &compared.verdicts), pixels);
                    let ours = if pixels == <[u32; 2]>::from(piece.dimensions()) {
                        at_drawing
                    } else {
                        self.drawn(session, model, &base, area, pixels)?
                    };
                    (
                        area,
                        format!("{tile}drawing"),
                        resized(&rest::whitened(&piece), pixels),
                        rest::whitened(&ours),
                        compared,
                        marked,
                    )
                }
                (None, None) => return Err(bad("nothing to set the model beside")),
            };
        let differs = if compared.character == 0 {
            0.0
        } else {
            (compared.shifted as f64 * 100.0 / compared.character as f64) as f32
        };
        let (picture, panels) = side_by_side(&[
            (other_label, other_panel),
            (model_label, model_panel),
            (format!("differs {differs:.1}%"), marked),
        ])?;
        let info = PreviewInfo {
            width: picture.width(),
            height: picture.height(),
            camera: Some(area.camera()),
            panels,
            differs: Some(PreviewDiffers {
                character_pixels: compared.character,
                differing_pixels: compared.shifted,
                differs,
            }),
            outside: Vec::new(),
        };
        Ok((picture, info))
    }

    fn poses(
        &self,
        session: SessionId,
        model: &Model,
        options: &PreviewOptions,
    ) -> Result<(RgbaImage, PreviewInfo), EditorError> {
        if options.tile.is_some() {
            return Err(bad("tiles cut a beside preview: name what to set beside"));
        }
        let count = options.poses.len();
        if count > MAX_POSES {
            return Err(EditorError::Limit {
                resource: "preview_poses",
                limit: MAX_POSES as u64,
                requested: count as u64,
            });
        }
        if options.columns == Some(0) {
            return Err(bad("a sheet has at least one column"));
        }
        let base = reframe(model, options, None)?;
        let camera = base.camera.unwrap_or_else(default_camera);
        let [width, height] = base.size.unwrap_or(DEFAULT_SIZE);
        let columns = options
            .columns
            .unwrap_or_else(|| (count as f64).sqrt().ceil() as u32)
            .clamp(1, count as u32);
        let rows = (count as u32).div_ceil(columns);
        let scale = lettering::scale_for(height);
        let band = lettering::band_height(scale);
        let across = |cells: u32, side: u32| {
            u64::from(cells) * u64::from(side) + u64::from(cells - 1) * u64::from(GAP)
        };
        let (sheet_width, sheet_height) =
            check_sheet(across(columns, width), across(rows, height + band))?;
        let mut out = RgbaImage::from_pixel(sheet_width, sheet_height, GAP_COLOUR);
        let mut panels = Vec::with_capacity(count);
        for (at, pose) in options.poses.iter().enumerate() {
            let cell = PreviewOptions {
                camera: Some(camera),
                size: Some([width, height]),
                ..posed(&base, pose)?
            };
            let picture = self.still_rgba(session, model, &Still::new(model, &cell)?)?;
            let at = at as u32;
            let (x, y) = (
                (at % columns) * (width + GAP),
                (at / columns) * (height + band + GAP),
            );
            let label = pose.label();
            lettering::band(&mut out, x, y, width, scale, &label);
            imageops::replace(&mut out, &picture, x.into(), (y + band).into());
            panels.push(PreviewPanel {
                label,
                x,
                y,
                width,
                height: height + band,
            });
        }
        let info = PreviewInfo {
            width: sheet_width,
            height: sheet_height,
            camera: Some(camera),
            panels,
            differs: None,
            outside: Vec::new(),
        };
        Ok((out, info))
    }
}

/// What `model` draws in the pose `options` asks for.
fn posed_bounds(
    model: &Model,
    options: &PreviewOptions,
) -> Result<Option<catchlight_core::geometry::Bounds2>, EditorError> {
    let still = Still::new(model, options)?;
    let mut puppet = Puppet::new(model);
    puppet.set_motion_responses_enabled(false);
    still.pose(model, &mut puppet);
    Ok(catchlight_player::drawn_bounds(model, &puppet))
}

#[cfg(test)]
mod tests;

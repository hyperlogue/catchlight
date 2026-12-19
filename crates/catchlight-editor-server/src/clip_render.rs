//! `clip_render`: a review clip or one of the model's animations, seeked on
//! the fixed clock and drawn as one frame or as a review sheet.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use catchlight_core::{Model, NodeId};
use catchlight_editor_protocol::*;
use catchlight_extension_animations::{Animations, Clip};
use catchlight_player::{ClipSeek, drawn_bounds, read_wav};
use catchlight_wgpu::{Background, Framing};

use crate::editor::lock;
use crate::preview::{Look, PreviewRenderer};
use crate::session::Captured;
use crate::{Editor, EditorError, Payload, PreviewError};

/// Seeks kept warm between renders. A few, since a person compares one
/// clip on two versions and an agent renders one clip at a time.
const KEPT_SEEKS: usize = 4;
/// The most frames one review sheet draws.
const MAX_SHEET_FRAMES: usize = 64;
/// Large enough to judge a lash or a collar's edge in one cell.
pub const DEFAULT_SIZE: [u32; 2] = [768, 768];
/// Between the cells of a sheet, in pixels.
pub const GAP: u32 = 4;
/// Grey between a sheet's cells; it stays clear over transparency.
const GAP_GREY: u8 = 0x80;
/// Room around what a frame draws when it is framed on it.
const MARGIN: f32 = 1.1;

/// Which model a seek plays on.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ModelKey {
    Live { identity: u64, generation: u64 },
    Version(u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ClipKey {
    Review { clip: u64, revision: u64 },
    Animation(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SeekKey {
    session: SessionId,
    model: ModelKey,
    clip: ClipKey,
    still: bool,
}

pub struct Seeking {
    pub(crate) model: Model,
    pub(crate) seek: ClipSeek,
}

/// The seeks kept warm, most recently used last.
#[derive(Default)]
pub struct Seeks(Mutex<VecDeque<(SeekKey, Arc<Mutex<Seeking>>)>>);

impl Seeks {
    fn get(&self, key: &SeekKey) -> Option<Arc<Mutex<Seeking>>> {
        let mut kept = lock(&self.0);
        let at = kept.iter().position(|(k, _)| k == key)?;
        let entry = kept.remove(at)?;
        let found = Arc::clone(&entry.1);
        kept.push_back(entry);
        Some(found)
    }

    fn insert(&self, key: SeekKey, seeking: Seeking) -> Arc<Mutex<Seeking>> {
        let entry = Arc::new(Mutex::new(seeking));
        let mut kept = lock(&self.0);
        kept.retain(|(k, _)| *k != key);
        if kept.len() == KEPT_SEEKS {
            kept.pop_front();
        }
        kept.push_back((key, Arc::clone(&entry)));
        entry
    }

    /// A version's model some kept seek already decoded.
    fn version_model(&self, session: SessionId, version: u64) -> Option<Model> {
        let kept: Vec<_> = lock(&self.0)
            .iter()
            .filter(|(k, _)| k.session == session && k.model == ModelKey::Version(version))
            .map(|(_, seeking)| Arc::clone(seeking))
            .collect();
        kept.first().map(|seeking| lock(seeking).model.clone())
    }
}

/// What a render plays.
enum Source {
    Review {
        clip: Box<ReviewClip>,
        sound: Option<crate::review::Wav>,
    },
    Animation(String),
}

/// What a [`Command::ClipRender`] asks for.
pub struct RenderAsk {
    pub(crate) session: SessionId,
    pub(crate) clip: Option<u64>,
    pub(crate) animation: Option<String>,
    pub(crate) frames: ClipFrames,
    pub(crate) version: Option<u64>,
    pub(crate) revision: Option<u64>,
    pub(crate) camera: Option<Camera>,
    pub(crate) size: Option<[u32; 2]>,
    pub(crate) columns: Option<u32>,
    pub(crate) transparent: bool,
    pub(crate) clip_revision: Option<u64>,
    pub(crate) focus: Option<String>,
    pub(crate) still: bool,
    pub(crate) labels: bool,
    pub(crate) beside: Option<u64>,
    pub(crate) keep: Option<Vec<NodeId>>,
}

fn bad(why: impl Into<String>) -> EditorError {
    EditorError::BadRequest(why.into())
}

/// The times `frames` names, in seconds from the start of a clip whose last
/// frame is at `end` seconds.
fn times(frames: &ClipFrames, end: f32) -> Result<Vec<f32>, EditorError> {
    let times = match frames {
        ClipFrames::At { time } => vec![*time],
        ClipFrames::Times { times } => times.clone(),
        ClipFrames::Span { from, to, count } => {
            let from = from.unwrap_or(0.0);
            let to = to.unwrap_or(end);
            if !(from.is_finite() && to.is_finite() && to >= from) {
                return Err(bad("a span ends at or after its start"));
            }
            let count = *count as usize;
            if count == 0 || count > MAX_SHEET_FRAMES {
                return Err(EditorError::Limit {
                    resource: "review_sheet_frames",
                    limit: MAX_SHEET_FRAMES as u64,
                    requested: count as u64,
                });
            }
            let step = if count > 1 {
                (to - from) / (count - 1) as f32
            } else {
                0.0
            };
            (0..count).map(|i| from + step * i as f32).collect()
        }
    };
    if times.is_empty() || times.len() > MAX_SHEET_FRAMES {
        return Err(EditorError::Limit {
            resource: "review_sheet_frames",
            limit: MAX_SHEET_FRAMES as u64,
            requested: times.len() as u64,
        });
    }
    if times.iter().any(|t| !t.is_finite()) {
        return Err(bad("a time is seconds from the clip's start"));
    }
    Ok(times)
}

/// Framed on `bounds`, the whole of it in a `cell`-shaped frame.
pub fn framing_of(bounds: catchlight_core::geometry::Bounds2, cell: [u32; 2]) -> Camera {
    let size = bounds.max - bounds.min;
    let aspect = cell[0] as f32 / cell[1] as f32;
    let height = (size.y.max(size.x / aspect) * MARGIN).max(1.0);
    let center = (bounds.min + bounds.max) * 0.5;
    Camera {
        center: center.into(),
        height,
    }
}

pub const fn framing(camera: Camera) -> Framing {
    Framing {
        center: glam::Vec2::new(camera.center[0], camera.center[1]),
        height: camera.height,
    }
}

/// A seek kept warm for a render, and what drawing through it needs.
pub struct Seeked {
    pub(crate) seeking: Arc<Mutex<Seeking>>,
    /// The review clip's camera; empty for an animation.
    pub(crate) camera_keys: Vec<CameraKey>,
    /// The review clip's revision; `None` for an animation.
    pub(crate) revision: Option<u64>,
    /// Whether every lane of the review clip moves only the face.
    pub(crate) face_only: bool,
    /// The session's revision when the model was read.
    pub(crate) rev: Option<u64>,
}

impl Editor {
    /// The model a render draws: the saved `version`'s, the live one as the
    /// history keeps it at `revision`, or the live one; and the session's
    /// revision when it was read.
    pub(crate) fn drawn_model(
        &self,
        session: SessionId,
        version: Option<u64>,
        revision: Option<u64>,
    ) -> Result<(Model, Option<u64>), EditorError> {
        let live = self.with_session_captured(session, |s| match revision {
            None => Ok(s.model.clone()),
            Some(revision) => {
                let entry = s.history.resolve(revision)?;
                Ok(s.history.model_at(entry)?.clone())
            }
        })?;
        let model = match (version, revision) {
            (None, _) => live.value,
            (Some(_), Some(_)) => return Err(bad("draw a version or a revision, one of them")),
            (Some(version), None) => match self.seeks.version_model(session, version) {
                Some(model) => model,
                None => {
                    let (_, bytes) =
                        self.with_session(session, |s| s.versions.bytes(&s.files, version))?;
                    Model::from_clm_bytes(&bytes)?
                }
            },
        };
        Ok((model, live.rev))
    }

    /// The seek `ask`'s clip plays on, kept warm.
    pub(crate) fn seeked(&self, ask: &RenderAsk) -> Result<Seeked, EditorError> {
        let source = match (ask.clip, &ask.animation) {
            (Some(clip), None) => {
                let (clip, sound) = self.with_session(ask.session, |s| {
                    Self::review_clip(s, clip, ask.clip_revision)
                })?;
                Source::Review {
                    clip: Box::new(clip),
                    sound,
                }
            }
            (None, Some(_)) if ask.clip_revision.is_some() => {
                return Err(bad("an animation has no revisions; a review clip does"));
            }
            (None, Some(name)) => Source::Animation(name.clone()),
            _ => return Err(bad("render a review clip or an animation, one of them")),
        };
        let session = ask.session;
        let (model, rev) = self.drawn_model(session, ask.version, ask.revision)?;
        let key = SeekKey {
            session,
            model: match ask.version {
                Some(version) => ModelKey::Version(version),
                None => ModelKey::Live {
                    identity: model.identity(),
                    generation: model.generation(),
                },
            },
            clip: match &source {
                Source::Review { clip, .. } => ClipKey::Review {
                    clip: clip.clip,
                    revision: clip.revision,
                },
                Source::Animation(name) => ClipKey::Animation(name.clone()),
            },
            still: ask.still,
        };
        let (camera_keys, revision, face_only) = match &source {
            Source::Review { clip, .. } => (
                clip.camera.clone(),
                Some(clip.revision),
                !clip.lanes.is_empty() && clip.lanes.iter().all(moves_the_face),
            ),
            Source::Animation(_) => (Vec::new(), None, false),
        };
        let seeking = match self.seeks.get(&key) {
            Some(seeking) => seeking,
            None => {
                let (clip, voice) = match source {
                    Source::Review { clip, sound } => {
                        let voice = sound
                            .map(|bytes| read_wav(&bytes))
                            .transpose()
                            .map_err(|e| bad(format!("the clip's sound: {e}")))?;
                        let played = Clip {
                            name: clip.title.clone(),
                            timestep: clip.timestep,
                            length: clip.length,
                            lead_in: None,
                            lead_out: None,
                            lanes: crate::review::lanes_of(&clip.lanes)?,
                        };
                        (played, voice)
                    }
                    Source::Animation(name) => {
                        let clip = model
                            .extension::<Animations>()
                            .ok()
                            .and_then(|a| a.clip(&name))
                            .filter(|c| c.length > 0 && c.timestep > 0.0)
                            .ok_or(EditorError::NoAnimation(name))?;
                        (clip, None)
                    }
                };
                let seek = ClipSeek::with_motion_responses(&model, clip, voice, !ask.still);
                self.seeks.insert(key, Seeking { model, seek })
            }
        };
        Ok(Seeked {
            seeking,
            camera_keys,
            revision,
            face_only,
            rev,
        })
    }

    pub(crate) fn render_clip(
        &self,
        ask: &RenderAsk,
        payload: &mut Option<Payload>,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        if ask.focus.is_some() && ask.camera.is_some() {
            return Err(bad("frame on a zone or through a camera, one of them"));
        }
        let session = ask.session;
        let [width, height] = ask.size.unwrap_or(DEFAULT_SIZE);
        if width == 0 || height == 0 {
            return Err(bad("a frame is at least one pixel each way"));
        }
        let Seeked {
            seeking,
            camera_keys,
            revision,
            face_only,
            rev,
        } = self.seeked(ask)?;
        let mut seeking = lock(&seeking);
        let Seeking { model, seek } = &mut *seeking;

        let end = seek.time_of(seek.clip().length.saturating_sub(1));
        let frames: Vec<u32> = times(&ask.frames, end)?
            .into_iter()
            .map(|t| seek.frame_at(t))
            .collect();
        let count = frames.len() as u32;
        if let Some(other) = ask.beside {
            if ask.columns.is_some() {
                return Err(bad(
                    "beside another version, each version's frames take one row",
                ));
            }
            if ask.version == Some(other) {
                return Err(bad(format!("version {other} is the one drawn already")));
            }
        }
        let columns = if ask.beside.is_some() {
            count
        } else {
            ask.columns
                .unwrap_or_else(|| columns_for(count))
                .clamp(1, count)
        };
        let rows = count.div_ceil(columns);
        // Beside another version each row is labelled in a band above it.
        let band = if ask.beside.is_some() {
            crate::lettering::band_height(crate::lettering::scale_for(height))
        } else {
            0
        };
        // A short last row is centred, so no empty frame shows in the grid.
        let last_row = count - (rows - 1) * columns;
        let indent = (columns - last_row) * (width + GAP) / 2;
        let across = |cells: u32, side: u32| {
            u64::from(cells) * u64::from(side) + u64::from(cells - 1) * u64::from(GAP)
        };
        let (sheet_width, sheet_height) = if ask.beside.is_some() {
            (
                across(columns, width),
                2 * u64::from(band + height) + u64::from(GAP),
            )
        } else {
            (across(columns, width), across(rows, height))
        };
        let pixels = sheet_width.saturating_mul(sheet_height);
        if pixels > crate::editor::MAX_PREVIEW_PIXELS {
            return Err(EditorError::Limit {
                resource: "preview_pixels",
                limit: crate::editor::MAX_PREVIEW_PIXELS,
                requested: pixels,
            });
        }
        // Each side is under the pixel limit, which fits a u32.
        let (sheet_width, sheet_height) = (sheet_width as u32, sheet_height as u32);
        let zone = ask.focus.clone().or_else(|| {
            if !face_only || ask.camera.is_some() {
                return None;
            }
            let head = head_height(model, seek)?;
            camera_keys
                .first()
                .is_none_or(|key| key.height > head * FACE_ONLY_WIDER)
                .then(|| "head".to_owned())
        });
        let focused = match &zone {
            Some(zone) => {
                let first = seek.seek(model, 0);
                let geometry = catchlight_core::geometry::EvaluatedGeometry::new(model, first)
                    .map_err(|e| bad(format!("measuring zone {zone}: {e}")))?;
                let bounds =
                    catchlight_extension_humanoid::Body::zone_named(model, &geometry, zone)
                        .map_err(|e| bad(format!("measuring zone {zone}: {e}")))?
                        .ok_or_else(|| {
                            bad(format!(
                                "the model marks no zone {zone:?}; `humanoid list` shows its zones"
                            ))
                        })?;
                Some(framing_of(bounds, [width, height]))
            }
            None => None,
        };
        let fitted = if ask.camera.is_none() && focused.is_none() && camera_keys.is_empty() {
            let first = seek.seek(model, 0);
            drawn_bounds(model, first).map(|b| framing_of(b, [width, height]))
        } else {
            None
        };
        let camera_for = |frame: u32| -> Camera {
            ask.camera
                .or(focused)
                .or_else(|| camera_at(&camera_keys, frame as f32))
                .or(fitted)
                .unwrap_or(Camera {
                    center: [0.0, 0.0],
                    height: crate::editor::DEFAULT_CAMERA_HEIGHT,
                })
        };
        let look = Look {
            background: if ask.transparent {
                Background::TRANSPARENT
            } else {
                Background::WHITE
            },
            keep: ask
                .keep
                .as_ref()
                .map(|keep| crate::still::kept_parts(model, keep))
                .transpose()?,
        };

        let mut renderer = lock(&self.preview);
        if renderer.is_none() {
            *renderer = Some(PreviewRenderer::new()?);
        }
        let renderer = renderer.as_mut().ok_or(PreviewError::RendererUnavailable)?;
        let max_side = renderer.max_texture_dimension();
        if width.max(height) > max_side {
            return Err(EditorError::Limit {
                resource: "preview_dimension",
                limit: max_side.into(),
                requested: width.max(height).into(),
            });
        }
        let mut cells = Vec::with_capacity(frames.len());
        let mut drawn = Vec::with_capacity(frames.len());
        for (at, &frame) in frames.iter().enumerate() {
            let puppet = seek.seek(model, frame);
            let camera = camera_for(frame);
            let png = renderer.render_png(
                session,
                model,
                puppet,
                &look,
                width,
                height,
                framing(camera),
            )?;
            let at = at as u32;
            let shift = if at / columns == rows - 1 { indent } else { 0 };
            cells.push(SheetCell {
                time: seek.time_of(frame),
                frame,
                camera,
                x: (at % columns) * (width + GAP) + shift,
                y: (at / columns) * (height + GAP) + band,
                version: None,
            });
            drawn.push(png);
        }
        let mut bands = Vec::new();
        if let Some(other) = ask.beside {
            bands.push((
                0,
                match ask.version {
                    Some(version) => format!("version {version}"),
                    None => "live".to_owned(),
                },
            ));
            let row = band + height + GAP;
            bands.push((row, format!("version {other}")));
            let theirs = self.seeked(&RenderAsk {
                session,
                clip: ask.clip,
                animation: ask.animation.clone(),
                frames: ask.frames.clone(),
                version: Some(other),
                revision: None,
                camera: None,
                size: None,
                columns: None,
                transparent: ask.transparent,
                clip_revision: ask.clip_revision,
                focus: None,
                still: ask.still,
                labels: ask.labels,
                beside: None,
                keep: None,
            })?;
            let mut theirs = lock(&theirs.seeking);
            let Seeking {
                model: other_model,
                seek: other_seek,
            } = &mut *theirs;
            let look = Look {
                keep: ask
                    .keep
                    .as_ref()
                    .map(|keep| crate::still::kept_parts(other_model, keep))
                    .transpose()?,
                ..look.clone()
            };
            let ours: Vec<SheetCell> = cells.clone();
            for cell in ours {
                let frame = other_seek.frame_at(cell.time);
                let puppet = other_seek.seek(other_model, frame);
                let png = renderer.render_png(
                    session,
                    other_model,
                    puppet,
                    &look,
                    width,
                    height,
                    framing(cell.camera),
                )?;
                cells.push(SheetCell {
                    time: other_seek.time_of(frame),
                    frame,
                    y: cell.y + row,
                    version: Some(other),
                    ..cell
                });
                drawn.push(png);
            }
        }
        let bytes = if drawn.len() == 1 && !ask.labels {
            drawn.pop().unwrap_or_default()
        } else {
            sheet(
                &drawn,
                &cells,
                [sheet_width, sheet_height],
                [width, height],
                ask.transparent,
                ask.labels.then_some(height),
                &bands,
            )?
        };
        *payload = Some(Payload {
            content_type: "image/png",
            bytes,
        });
        Ok(Captured {
            value: ResponseBody::ClipRender {
                render: ClipRenderInfo {
                    width: sheet_width,
                    height: sheet_height,
                    columns,
                    cell: [width, height],
                    revision,
                    focus: zone,
                    cells,
                    beside: ask.beside,
                    version: ask.version,
                },
            },
            rev,
        })
    }
}

/// The frames, each a PNG of `cell` pixels, laid out where `cells` put
/// them, grey between them and the frames' own background round a short
/// last row; with `labelled`, each cell's height, its time written in its
/// top-left corner; and each of `bands`, a label across the sheet at its
/// `y`.
pub fn sheet(
    frames: &[Vec<u8>],
    cells: &[SheetCell],
    size: [u32; 2],
    cell: [u32; 2],
    transparent: bool,
    labelled: Option<u32>,
    bands: &[(u32, String)],
) -> Result<Vec<u8>, EditorError> {
    let (gap, background) = if transparent {
        (image::Rgba([0, 0, 0, 0]), image::Rgba([0, 0, 0, 0]))
    } else {
        (
            image::Rgba([GAP_GREY, GAP_GREY, GAP_GREY, 0xff]),
            image::Rgba([0xff, 0xff, 0xff, 0xff]),
        )
    };
    let mut out = image::RgbaImage::from_pixel(size[0], size[1], gap);
    if let Some(last) = cells.last() {
        for y in last.y..(last.y + cell[1]).min(size[1]) {
            for x in 0..size[0] {
                let framed = cells
                    .iter()
                    .any(|c| c.y == last.y && (c.x..c.x + cell[0] + GAP).contains(&x));
                if !framed {
                    out.put_pixel(x, y, background);
                }
            }
        }
    }
    for (png, cell) in frames.iter().zip(cells) {
        let frame = image::load_from_memory_with_format(png, image::ImageFormat::Png)
            .map_err(PreviewError::Encode)?
            .into_rgba8();
        image::imageops::replace(&mut out, &frame, cell.x.into(), cell.y.into());
        if let Some(cell_height) = labelled {
            crate::lettering::plate(
                &mut out,
                cell.x,
                cell.y,
                crate::lettering::scale_for(cell_height),
                &format!("{:.2}s", cell.time),
            );
        }
    }
    let scale = crate::lettering::scale_for(cell[1]);
    for (y, text) in bands {
        crate::lettering::band(&mut out, 0, *y, size[0], scale, text);
    }
    let mut png = Vec::new();
    out.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(PreviewError::Encode)?;
    Ok(png)
}

/// A review clip lane that moves only the face: its eyes, brows, mouth and
/// cheeks, an expression or a viseme.
fn moves_the_face(lane: &ClipLane) -> bool {
    const FACE: [&str; 8] = [
        "eye_", "brow_", "mouth_", "cheek_", "lip_", "teeth_", "tongue_", "blush",
    ];
    lane.expression.is_some()
        || lane.viseme.is_some()
        || lane
            .control
            .as_deref()
            .is_some_and(|c| FACE.iter().any(|f| c.starts_with(f)))
}

/// A face clip is framed on the head when its own camera shows this many
/// times as much.
const FACE_ONLY_WIDER: f32 = 1.5;

/// How tall the head zone frames at the clip's start, if the model marks one.
fn head_height(model: &Model, seek: &mut ClipSeek) -> Option<f32> {
    let first = seek.seek(model, 0);
    let geometry = catchlight_core::geometry::EvaluatedGeometry::new(model, first).ok()?;
    let bounds =
        catchlight_extension_humanoid::Body::zone_named(model, &geometry, "head").ok()??;
    Some(framing_of(bounds, [1, 1]).height)
}

/// Columns for `count` frames: about square, but a divisor of the count
/// near that where one is, so every row is full.
fn columns_for(count: u32) -> u32 {
    let square = f64::from(count).sqrt().ceil() as u32;
    (square..=(square * 2).min(count))
        .find(|c| count.is_multiple_of(*c))
        .unwrap_or(square)
        .max(1)
}

/// Some Vulkan drivers crash when one thread makes or drops a device while
/// another uses one, so a test that renders holds this while its editors
/// live.
#[cfg(test)]
pub fn test_gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: Mutex<()> = Mutex::new(());
    GPU.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests;

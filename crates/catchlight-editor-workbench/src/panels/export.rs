//! Exporting the preview: what the viewport shows, as a PNG file.
//!
//! The web's "Export preview" in `CatchlightEditor.tsx`, with its capture in
//! `workspace-layout.ts`, is the record. The frame is the app's to render:
//! [`Workbench::export_frame`] says which scene, at what size, and
//! [`Workbench::deliver_export_frame`] takes the pixels back to encode and
//! write on a job.

use std::path::PathBuf;

use catchlight_editor_protocol::{ErrorCode, SessionId};

use super::Question;
use super::official::no_session;
use super::review::DraftAt;
use crate::jobs::JobId;
use crate::modes::Guarded;
use crate::notices::NoticeLevel;
use crate::overlay::{Backdrop, Content, Look};
use crate::scene::SceneHandle;
use crate::workbench::{Refusal, Workbench};

pub const EXPORTED: &str = "Preview exported as PNG";

/// The export's working state on a replica.
#[derive(Debug, Default)]
pub struct State {
    /// Where the frame the app is asked for goes.
    wanted: Option<Wanted>,
    writing: bool,
}

/// Where a frame asked of the app goes.
#[derive(Debug, Clone)]
enum Wanted {
    File(PathBuf),
    /// Onto a comment being written, as the web's canvas capture.
    Review(DraftAt),
}

/// "Where should the preview go?": [`Answer::Location`] from the system's
/// save dialog, or [`Answer::Cancel`].
///
/// [`Answer::Location`]: crate::Answer::Location
/// [`Answer::Cancel`]: crate::Answer::Cancel
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportLocation {
    pub title: &'static str,
    /// The file name the dialog suggests, as in "lan.png".
    pub name: String,
    pub extensions: &'static [&'static str],
}

/// The menu entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportView {
    pub label: &'static str,
    pub detail: &'static str,
    pub icon: &'static str,
    pub enabled: bool,
    /// What the save dialog suggests.
    pub name: String,
}

/// A frame the app is asked to render: the scene's posed model on the
/// canvas colour, without the overlay or the grid, at the viewport's size in
/// physical pixels. The web's export is the player's frame, which mesh mode
/// leaves showing the model through arrange mode's camera.
#[derive(Debug, Clone)]
pub struct FrameRequest {
    pub session: SessionId,
    /// The live model's scene, or the saved version's on show.
    pub scene: SceneHandle,
    pub size: [u32; 2],
    /// Drawn in place of what the viewport shows.
    pub look: Look,
}

/// The preview's file name: the model's title without `.clm`, as `.png`.
#[must_use]
pub fn preview_name(title: &str) -> String {
    let title = title.rsplit('/').next().unwrap_or(title);
    let stem = title
        .len()
        .checked_sub(4)
        .filter(|&at| {
            title
                .get(at..)
                .is_some_and(|end| end.eq_ignore_ascii_case(".clm"))
        })
        .map_or(title, |at| &title[..at]);
    let stem = if stem.is_empty() { "model" } else { stem };
    format!("{stem}.png")
}

impl Workbench {
    /// The export entry for the session.
    #[must_use]
    pub fn export_view(&self, session: SessionId) -> ExportView {
        let replica = self.replica(session);
        ExportView {
            label: "Export preview…",
            detail: "Save the current view as PNG",
            icon: "download",
            enabled: replica.is_some_and(|r| !r.panels.export.writing),
            name: preview_name(replica.map_or("model", |r| r.title())),
        }
    }

    /// Exports what the viewport shows as a PNG, asking where first. A mesh
    /// draft with unapplied changes in the active tab asks before that; the
    /// UI calls this again when [`Self::take_resumed`] hands back
    /// [`Guarded::Export`].
    pub fn export_preview(&mut self, session: SessionId) -> Result<(), Refusal> {
        let title = self
            .replica(session)
            .ok_or_else(|| no_session(session))?
            .title()
            .to_owned();
        if !self.guard(Guarded::Export)? {
            return Ok(());
        }
        self.ask(
            session,
            Question::ExportLocation(ExportLocation {
                title: "Export preview",
                name: preview_name(&title),
                extensions: &["png"],
            }),
        );
        Ok(())
    }

    /// The person chose where the preview goes: ask the app for the frame.
    pub(crate) fn export_to(
        &mut self,
        session: SessionId,
        _question: ExportLocation,
        path: PathBuf,
    ) -> Result<(), Refusal> {
        let replica = self
            .replica_mut(session)
            .ok_or_else(|| no_session(session))?;
        replica.panels_mut().export.wanted = Some(Wanted::File(path));
        Ok(())
    }

    /// Attaches what the viewport shows to a comment being written: the app
    /// renders the frame as for an export, and it lands on the comment.
    pub fn capture_for_review(&mut self, session: SessionId, at: DraftAt) -> Result<(), Refusal> {
        let replica = self
            .replica_mut(session)
            .ok_or_else(|| no_session(session))?;
        if replica.panels.export.wanted.is_some() {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                "a frame is being drawn",
            ));
        }
        replica.panels_mut().export.wanted = Some(Wanted::Review(at));
        Ok(())
    }

    /// The frame the app is to render and hand to
    /// [`Self::deliver_export_frame`], while one is wanted for an export or a
    /// capture.
    #[must_use]
    pub fn export_frame(&self, session: SessionId) -> Option<FrameRequest> {
        let replica = self.replica(session)?;
        replica.panels.export.wanted.as_ref()?;
        let shown = self
            .viewing(session)
            .map_or_else(|| replica.scene(), |viewing| viewing.replica().scene());
        let size = replica.scene().lock().viewport();
        // Mesh mode moved the live scene's camera onto the part.
        let camera = match self.viewing(session) {
            Some(_) => None,
            None => replica.mesh().map(|mesh| mesh.stash.camera),
        };
        Some(FrameRequest {
            session,
            scene: shown.clone(),
            size,
            look: Look {
                backdrop: Backdrop::Canvas,
                content: Content::Model,
                camera,
            },
        })
    }

    /// Takes the frame asked for, straight-alpha RGBA rows top first, and
    /// writes it as a PNG on a job.
    pub fn deliver_export_frame(
        &mut self,
        session: SessionId,
        size: [u32; 2],
        rgba: Vec<u8>,
    ) -> Result<JobId, Refusal> {
        let state = &mut self
            .replica_mut(session)
            .ok_or_else(|| no_session(session))?
            .panels_mut()
            .export;
        let wanted = state
            .wanted
            .take()
            .ok_or_else(|| Refusal::new(ErrorCode::BadRequest, "no preview frame was asked for"))?;
        let path = match wanted {
            Wanted::File(path) => path,
            Wanted::Review(at) => {
                return Ok(self.spawn_job(
                    crate::JobKind::ReviewImages,
                    "Capturing the canvas",
                    Some(session),
                    move |_| encode_png(size, rgba),
                    move |workbench, png| match png {
                        Ok(png) => drop(workbench.attach_image(session, at, png)),
                        Err(error) => drop(workbench.notify(
                            NoticeLevel::Error,
                            Some(session),
                            format!("The canvas could not be captured: {error}"),
                        )),
                    },
                ));
            }
        };
        state.writing = true;
        Ok(self.spawn_job(
            crate::JobKind::Export,
            "Exporting the preview",
            Some(session),
            move |_| write_png(&path, size, rgba),
            move |workbench, written| {
                if let Some(replica) = workbench.replica_mut(session) {
                    replica.panels_mut().export.writing = false;
                }
                match written {
                    Ok(()) => workbench.notify(NoticeLevel::Info, Some(session), EXPORTED),
                    Err(error) => workbench.notify(
                        NoticeLevel::Error,
                        Some(session),
                        format!("The preview could not be exported: {error}"),
                    ),
                };
            },
        ))
    }

    /// Gives up the frame asked for, as when the app could not render it.
    pub fn cancel_export(&mut self, session: SessionId) {
        if let Some(replica) = self.replica_mut(session) {
            replica.panels_mut().export.wanted = None;
        }
    }
}

fn encode_png([width, height]: [u32; 2], rgba: Vec<u8>) -> Result<Vec<u8>, String> {
    let image = image::RgbaImage::from_raw(width, height, rgba)
        .ok_or_else(|| format!("a {width} by {height} frame is short of bytes"))?;
    let mut png = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(png.into_inner())
}

fn write_png(
    path: &std::path::Path,
    [width, height]: [u32; 2],
    rgba: Vec<u8>,
) -> Result<(), String> {
    let image = image::RgbaImage::from_raw(width, height, rgba).ok_or_else(|| {
        format!(
            "a {width} by {height} frame needs {} bytes",
            u64::from(width) * u64::from(height) * 4
        )
    })?;
    image
        .save_with_format(path, image::ImageFormat::Png)
        .map_err(|e| e.to_string())
}

//! The protocol's commands on a session's character job, each one call to
//! what the Editor's panel calls.

use catchlight_editor_protocol::{Command, ResponseBody, SessionId};

use super::{
    CLOSED_EYES, CharacterJobs, DRAWING, GivenLayers, HEAD, HandEdits, LAYERS, MOUTH_SHEET, bad,
};
use crate::editor::{Attachments, Payload};
use crate::session::Captured;
use crate::{EditorError, split};

/// Whether `key` names the layer sets rather than one file.
fn is_layers(key: &str) -> bool {
    key == LAYERS || key == "layers"
}

/// The pictures that may come with layers, by their attachments' names.
const PICTURES: [&str; 4] = [DRAWING, HEAD, MOUTH_SHEET, CLOSED_EYES];

/// The layers attached: `psd`, `info` and each `texture:<layer>`, or a
/// layer folder's `layers.json` as `layers` and each `texture:<file>`,
/// with any of the pictures; or each file of a folder as `folder:<path>`,
/// sorted as a See-through export or a layer folder is. `None` when no
/// layers are attached.
fn given_layers(
    attachments: &mut Attachments,
    file_name: Option<&str>,
) -> Result<Option<GivenLayers>, EditorError> {
    let folder = attachments.take_family("folder");
    let named = ["psd", "info", "layers"]
        .iter()
        .any(|name| attachments.names().contains(name))
        || attachments
            .names()
            .iter()
            .any(|name| name.starts_with("texture:"));
    let (mut files, from) = if folder.is_empty() {
        if !named {
            return Ok(None);
        }
        let mut files = Vec::new();
        for name in ["psd", "info", "layers"] {
            if let Some(bytes) = attachments.take(name) {
                files.push((name.to_owned(), bytes));
            }
        }
        for (layer, bytes) in attachments.take_family("texture") {
            files.push((format!("texture:{layer}"), bytes));
        }
        (files, "layers".to_owned())
    } else {
        if named {
            return Err(bad(
                "attach a folder's files or the layers by name, not both",
            ));
        }
        let names: Vec<String> = folder.iter().map(|(name, _)| name.clone()).collect();
        let sorted =
            split::folder_attachments(&names).map_err(|e| crate::see_through::refused(&e))?;
        let files: Vec<(String, Vec<u8>)> = sorted
            .into_iter()
            .map(|(attachment, at)| (attachment, folder[at].1.clone()))
            .collect();
        let folder_name = names
            .first()
            .and_then(|name| name.replace('\\', "/").split('/').next().map(str::to_owned))
            .unwrap_or_default();
        (files, folder_name)
    };
    for name in PICTURES {
        if let Some(bytes) = attachments.take(name) {
            if files.iter().any(|(given, _)| given == name) {
                return Err(bad(format!("the folder holds a {name} already")));
            }
            files.push((name.to_owned(), bytes));
        }
    }
    Ok(Some(GivenLayers {
        file_name: file_name.map_or(from, str::to_owned),
        files,
    }))
}

/// What `bytes` are, for a payload.
fn content_type(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"\x89PNG") {
        "image/png"
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        "image/jpeg"
    } else if bytes.get(8..12) == Some(b"WEBP") {
        "image/webp"
    } else if bytes.first() == Some(&b'{') {
        "application/json"
    } else {
        "application/octet-stream"
    }
}

impl CharacterJobs<'_> {
    pub(crate) fn command(
        &self,
        command: Command,
        attachments: &mut Attachments,
        payload: &mut Option<Payload>,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        let body = match command {
            Command::CharacterJobGet { session } => ResponseBody::CharacterJob {
                job: self.info(session)?.map(Box::new),
            },
            Command::CharacterJobCreate { session, file_name } => {
                self.create_attached(session, attachments, file_name.as_deref())?;
                ResponseBody::Empty
            }
            Command::CharacterJobSettingsSet { session, settings } => {
                self.set_settings(session, &settings)?;
                ResponseBody::Empty
            }
            #[cfg(not(target_arch = "wasm32"))]
            Command::CharacterJobRun {
                session,
                units,
                services,
                if_revision,
            } => self.run_command(session, &units, &services, if_revision)?,
            #[cfg(not(target_arch = "wasm32"))]
            Command::CharacterJobCancel { session } => {
                self.cancel(session)?;
                ResponseBody::Empty
            }
            #[cfg(target_arch = "wasm32")]
            Command::CharacterJobRun { .. } | Command::CharacterJobCancel { .. } => {
                return Err(EditorError::NativeOnly);
            }
            Command::CharacterJobFileSelect {
                session,
                key,
                version,
            } => {
                if is_layers(&key) {
                    self.make_set_current(session, version)?;
                } else {
                    self.make_current(session, &key, version)?;
                }
                ResponseBody::CharacterJobFile { key, version }
            }
            Command::CharacterJobFileGive {
                session,
                key,
                file_name,
            } => {
                let version = self.give_attached(session, &key, attachments, file_name)?;
                ResponseBody::CharacterJobFile { key, version }
            }
            Command::CharacterJobFileGet {
                session,
                key,
                version,
            } => {
                let bytes = self.file_of_key(session, &key, version)?;
                *payload = Some(Payload {
                    content_type: content_type(&bytes),
                    bytes,
                });
                ResponseBody::Empty
            }
            Command::CharacterJobRepaint {
                session,
                keys,
                within,
                erode,
                preview,
            } => {
                let (layers, picture) = self.repaint(session, &keys, within, erode, preview)?;
                if let Some(bytes) = picture {
                    *payload = Some(Payload {
                        content_type: "image/png",
                        bytes,
                    });
                }
                ResponseBody::CharacterJobRepainted { layers }
            }
            Command::CharacterJobRig {
                session,
                replace_hand_edits,
            } => {
                let hand = if replace_hand_edits {
                    HandEdits::Replace
                } else {
                    HandEdits::Carry
                };
                let rigged = self.rig(session, hand)?;
                return Ok(Captured {
                    value: ResponseBody::CharacterJobRigged {
                        name: rigged.name,
                        kept: rigged.kept,
                        not_kept: rigged.not_kept,
                        notes: rigged.notes,
                        saved: rigged.saved,
                    },
                    rev: rigged.rev,
                });
            }
            other => {
                return Err(bad(format!(
                    "`{}` is no character job command",
                    other.tag()
                )));
            }
        };
        Ok(Captured::unscoped(body))
    }

    /// Starts the session's job from what is attached: layers, a drawing,
    /// or nothing.
    fn create_attached(
        &self,
        session: SessionId,
        attachments: &mut Attachments,
        file_name: Option<&str>,
    ) -> Result<(), EditorError> {
        if let Some(layers) = given_layers(attachments, file_name)? {
            return self.create_from_layers(session, &layers);
        }
        if let Some(drawing) = attachments.take(DRAWING) {
            if let Some(extra) = attachments.names().first() {
                return Err(bad(format!(
                    "a job starts from a drawing or from layers; give `{extra}` once it is made"
                )));
            }
            return self.create_from_drawing(session, &drawing, file_name.unwrap_or(DRAWING));
        }
        if let Some(extra) = attachments.names().first() {
            return Err(bad(format!(
                "`{extra}` alone starts no job: attach a drawing or layers, or nothing for an \
                 empty job, and give it once the job is made"
            )));
        }
        self.create(session)
    }

    /// Gives what is attached as `key`'s new current version; the layers
    /// for `layers/`. Returns the version, or the layer set, now current.
    fn give_attached(
        &self,
        session: SessionId,
        key: &str,
        attachments: &mut Attachments,
        file_name: Option<String>,
    ) -> Result<u32, EditorError> {
        if is_layers(key) {
            let layers = given_layers(attachments, file_name.as_deref())?;
            let layers = layers.ok_or_else(|| {
                bad(
                    "attach the layers: `psd`, `info` and `texture:<layer>`, `layers` and \
                     `texture:<file>`, or a folder's files",
                )
            })?;
            return self.give_layers(session, &layers);
        }
        let bytes = attachments
            .take("file")
            .ok_or_else(|| bad(format!("attach the file to give as {key} as `file`")))?;
        if let Some(extra) = attachments.names().first() {
            return Err(bad(format!(
                "{key} takes one file, as `file`, not `{extra}`"
            )));
        }
        let name = file_name.unwrap_or_else(|| key.rsplit('/').next().unwrap_or(key).to_owned());
        self.give(session, key, &bytes, &name)
    }

    /// The bytes [`Command::CharacterJobFileGet`] answers with.
    fn file_of_key(
        &self,
        session: SessionId,
        key: &str,
        version: Option<u32>,
    ) -> Result<Vec<u8>, EditorError> {
        if is_layers(key) {
            let job = self.open(session)?;
            let sets = job.layer_sets();
            let set = match version {
                Some(set) => sets.iter().find(|s| s.id == set),
                None => sets.iter().find(|s| s.current),
            };
            let set = set.ok_or_else(|| bad("this job has no such layer set"))?;
            let side = set.size.0.max(set.size.1);
            return self.layer_set_picture(session, set.id, side);
        }
        match (key.strip_prefix(LAYERS), version) {
            (Some(tag), None) if key != super::LAYER_INFO => self.full_canvas_layer(session, tag),
            _ => self.file_bytes(session, key, version),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn run_command(
        &self,
        session: SessionId,
        units: &[catchlight_editor_protocol::JobUnit],
        services: &[catchlight_editor_protocol::JobServiceChoice],
        if_revision: Option<u64>,
    ) -> Result<ResponseBody, EditorError> {
        let job = self.open(session)?;
        self.editor.with_session(session, |s| {
            s.writable()?;
            match &s.placed {
                Some(_) => Ok(()),
                None => Err(bad(super::SAVE_FIRST)),
            }
        })?;
        if let Some(shown) = if_revision
            && shown != job.revision()
        {
            return Err(EditorError::JobChanged(format!(
                "it is at revision {} where {shown} was shown",
                job.revision()
            )));
        }
        for choice in services {
            super::check_service(choice.unit.into()).map_err(bad)?;
        }
        let units: Vec<super::Unit> = units.iter().copied().map(Into::into).collect();
        let available = self.units(&job);
        let default = self.default_service();
        let chosen = |unit: super::Unit| {
            let this_run = services
                .iter()
                .find(|choice| super::Unit::from(choice.unit) == unit)
                .and_then(|choice| choice.service);
            Self::service_of(&job, unit, this_run, default)
        };
        let plan = Self::plan_for(&job, &units, chosen, &available).map_err(bad)?;
        let record = self.start(session, job.name().to_owned(), plan.clone())?;
        Ok(ResponseBody::CharacterJobRun {
            run: record.info(),
            plan: super::info::plan_info(&plan),
        })
    }
}

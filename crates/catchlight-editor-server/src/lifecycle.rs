//! Session lifecycle: create, open, fork, list, close, save and export.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};

use catchlight_extension_animations::Animations;
use catchlight_extension_expressions::Expressions;
use catchlight_extension_humanoid::Humanoid;
use sha2::{Digest, Sha256};

use catchlight_core::formats::clm::TextureEncoding as CoreTextureEncoding;
use catchlight_core::id::Name;
use catchlight_core::{LoadBudget, Model, ModelError};
use catchlight_editor_core::{Manifest, ModelManifestExt as _, TextureData};
use catchlight_editor_protocol::*;

use crate::editor::lock;
use crate::ops::{clm_file_from_json, encoding_from_path, fragment_under};
use crate::project::OpenedProject;
use crate::see_through::rig_see_through;
use crate::session::{Captured, Session};
use crate::{
    Attachments, Editor, EditorError, Payload, join_key, key_stem, parent_key, review, versions,
};

pub fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

impl Editor {
    pub(super) fn alloc_id(&self) -> SessionId {
        SessionId(self.next_id.fetch_add(1, Ordering::Relaxed))
    }

    /// A view of a version is refused once the session it is of has left
    /// the registry: its close looks for views only after that, so it would
    /// never find this one.
    pub(super) fn insert_session(
        &self,
        id: SessionId,
        session: Session,
    ) -> Result<(), EditorError> {
        {
            let mut sessions = lock(&self.sessions);
            if let Some(viewing) = session.viewing
                && !sessions.contains_key(&viewing.session)
            {
                return Err(EditorError::NoSession(viewing.session));
            }
            sessions.insert(id, Arc::new(Mutex::new(session)));
        }
        self.notify_sessions();
        Ok(())
    }

    pub(super) fn create_session(
        &self,
        name: Option<String>,
        source: Option<SessionSource>,
        attachments: &mut Attachments,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        if let Some(name) = &name {
            validate_title(name)?;
        }
        check_source_attachments(source.as_ref(), attachments)?;
        let mut warnings = Vec::new();
        let (model, derived_name) = match source {
            None => (Model::new(), None),
            Some(SessionSource::Clm {}) => {
                let bytes = required_attachment(attachments, "model")?;
                let model = Model::from_clm_bytes(&bytes)?;
                let name = model_title(&model);
                (model, name)
            }
            Some(SessionSource::Json { textures }) => {
                let structure = required_attachment(attachments, "structure")?;
                let images = attachments.take_family("texture");
                let extensions = attachments.take_family("extension");
                let file = clm_file_from_json(&structure, &textures, images, extensions)?;
                let model = Model::from_clm_file(&file)?;
                let name = model_title(&model);
                (model, name)
            }
            Some(SessionSource::Manifest {}) => {
                let bytes = required_attachment(attachments, "manifest")?;
                let text = std::str::from_utf8(&bytes).map_err(|error| {
                    EditorError::BadRequest(format!("manifest is not UTF-8: {error}"))
                })?;
                let mut budget = LoadBudget::default();
                let manifest = Manifest::from_json_with_budget(text, &mut budget)?;
                let images: HashMap<String, Arc<[u8]>> = attachments
                    .take_family("texture")
                    .into_iter()
                    .map(|(reference, bytes)| (reference, bytes.into()))
                    .collect();
                let references: HashSet<&str> = manifest
                    .textures
                    .iter()
                    .map(|texture| texture.path.as_str())
                    .collect();
                if let Some(unused) = images
                    .keys()
                    .filter(|key| !references.contains(key.as_str()))
                    .min()
                {
                    return Err(EditorError::BadRequest(format!(
                        "unused attachment texture:{unused}"
                    )));
                }
                let mut data = HashMap::new();
                for texture in &manifest.textures {
                    let bytes = images.get(&texture.path).ok_or_else(|| {
                        EditorError::BadRequest(format!(
                            "manifest needs attachment texture:{}",
                            texture.path
                        ))
                    })?;
                    if data
                        .insert(
                            texture.id.clone(),
                            TextureData {
                                encoding: encoding_from_path(&texture.path),
                                bytes: bytes.clone(),
                            },
                        )
                        .is_some()
                    {
                        return Err(EditorError::BadRequest(format!(
                            "manifest repeats texture id {:?}",
                            texture.id
                        )));
                    }
                }
                let model = Model::from_manifest_with_budget(&manifest, &data, &mut budget)?;
                let name = (!manifest.name.is_empty()).then_some(manifest.name);
                (model, name)
            }
            Some(SessionSource::SeeThrough { options }) => {
                let (model, unused) = rig_see_through(options, attachments)?;
                warnings = unused;
                (model, None)
            }
        };
        let mut created = self.publish_session(model, name.or(derived_name), None, None)?;
        if let ResponseBody::Session { warnings: told, .. } = &mut created.value {
            told.extend(warnings);
        }
        Ok(created)
    }

    /// Opens `model`, such as one a character job rigged, as a new unsaved
    /// session named `name`, as `session_new` opens the model it rigs.
    /// Returns the session and the warnings its model carries.
    pub fn open_model(
        &self,
        model: Model,
        name: &str,
    ) -> Result<(SessionId, Vec<String>), EditorError> {
        let created = self.publish_session(model, Some(name.to_owned()), None, None)?;
        match created.value {
            ResponseBody::Session { session, warnings } => Ok((session, warnings)),
            _ => unreachable!("a new session without an origin is not a fork"),
        }
    }

    pub(super) fn open_session(
        &self,
        path: String,
        unlocked: bool,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        if is_project(&path) {
            let session = self.open_project(&path, unlocked)?;
            return self.with_session_captured(session, |s| {
                Ok(ResponseBody::Session {
                    session,
                    warnings: warnings_of(&s.model),
                })
            });
        }
        let model = Model::from_clm_bytes(&self.storage.read(&path)?)?;
        let title = key_stem(&path);
        let review = review::ReviewKeeping::open(&*self.kept_store, &path, &model);
        let versions = versions::Versions::open(&*self.kept_store, &path);
        self.publish_session_with(model, Some(title), Some(path), None, |session| {
            (session.review, session.review_keeping) = review;
            session.versions = versions;
            session.read_only = Some(ReadOnly::Model);
        })
    }

    /// The first session of the Project at `key`, opening it if no session
    /// here has it. Sessions that only read it because another program
    /// writes it are closed and opened again when `unlocked` takes over.
    fn open_project(&self, key: &str, unlocked: bool) -> Result<SessionId, EditorError> {
        if let Some(session) = self.session_of_project(key, unlocked)? {
            return Ok(session);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if !self.pumped {
            let opened = self.open_project_file(key, unlocked)?;
            return self.publish_project(key, opened);
        }
        Err(EditorError::BadRequest(format!(
            "this editor's host opens its projects, and was not asked for {key}"
        )))
    }

    /// The first session of the Project at `key` that is open already.
    /// When its sessions only read it because another program writes it,
    /// and `taking_over` says this one now can, they are closed instead.
    pub(crate) fn session_of_project(
        &self,
        key: &str,
        taking_over: bool,
    ) -> Result<Option<SessionId>, EditorError> {
        let open = self.sessions_of_file(key);
        let Some(&first) = open.first() else {
            return Ok(None);
        };
        let reading = self.with_session(first, |s| {
            Ok(matches!(s.read_only, Some(ReadOnly::OpenElsewhere { .. })))
        })?;
        if !(taking_over && reading) {
            return Ok(Some(first));
        }
        for session in open {
            self.close_session(session, true)?;
        }
        Ok(None)
    }

    /// One session per model of a Project just opened; returns the first.
    pub(crate) fn publish_project(
        &self,
        key: &str,
        opened: OpenedProject,
    ) -> Result<SessionId, EditorError> {
        let OpenedProject {
            placed,
            contents,
            elsewhere,
        } = opened;
        let read_only = elsewhere.map(|holder| ReadOnly::OpenElsewhere { holder });
        let mut first = None;
        for (index, (id, held)) in contents.models.into_iter().enumerate() {
            let title = if validate_title(&held.name).is_ok() {
                held.name
            } else {
                key_stem(key)
            };
            // Kept under the file's key, which only one model can have
            // until reviews and versions are the Project's own.
            let kept = (index == 0).then(|| {
                (
                    review::ReviewKeeping::open(&*self.kept_store, key, &held.model),
                    versions::Versions::open(&*self.kept_store, key),
                )
            });
            let placed = placed.clone().map(|placed| (placed, id));
            let read_only = read_only.clone();
            let published = self.publish_session_with(
                held.model,
                Some(title),
                Some(key.to_string()),
                None,
                |session| {
                    session.kept = None;
                    if let Some((review, versions)) = kept {
                        (session.review, session.review_keeping) = review;
                        session.versions = versions;
                        session.kept = Some(key.to_string());
                    }
                    session.placed = placed;
                    session.read_only = read_only;
                },
            )?;
            if let (None, ResponseBody::Session { session, .. }) = (first, published.value) {
                first = Some(session);
            }
        }
        first.ok_or_else(|| EditorError::BadRequest(format!("{key} holds no model")))
    }

    /// The sessions kept in, or showing, what `key` holds.
    pub(crate) fn sessions_of_file(&self, key: &str) -> Vec<SessionId> {
        self.sessions_where(|s| s.viewing.is_none() && s.file.as_deref() == Some(key))
    }

    /// The open session viewing exactly this version, if any.
    pub(super) fn viewing_session(&self, viewing: VersionViewing) -> Option<SessionId> {
        self.sessions_where(|s| s.viewing == Some(viewing))
            .into_iter()
            .next()
    }

    pub(super) fn views_of(&self, session: SessionId) -> Vec<SessionId> {
        self.sessions_where(|s| s.viewing.is_some_and(|v| v.session == session))
    }

    fn sessions_where(&self, wanted: impl Fn(&Session) -> bool) -> Vec<SessionId> {
        let handles: Vec<_> = lock(&self.sessions)
            .iter()
            .map(|(&id, session)| (id, session.clone()))
            .collect();
        let mut found: Vec<SessionId> = handles
            .into_iter()
            .filter(|(id, handle)| self.enter(*id, handle).is_ok_and(|s| wanted(&s)))
            .map(|(id, _)| id)
            .collect();
        found.sort_by_key(|id| id.0);
        found
    }

    pub(super) fn publish_viewing(
        &self,
        model: Model,
        title: String,
        viewing: VersionViewing,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        self.publish_session_with(model, Some(title), None, None, |session| {
            session.viewing = Some(viewing);
        })
    }

    pub(super) fn fork_session(
        &self,
        session: SessionId,
        if_rev: u64,
        name: Option<String>,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        if let Some(name) = &name {
            validate_title(name)?;
        }
        let capture = self.with_session_captured(session, |source| {
            source.check_revision(Some(if_rev))?;
            Ok((source.model.clone(), source.title.clone()))
        })?;
        let (model, source_title) = capture.value;
        // Forks get a fresh model identity while sharing immutable payloads.
        let mut independent = Model::new();
        independent.replace_from(&model);
        self.publish_session(
            independent,
            name.or(Some(source_title)),
            None,
            Some(SessionOrigin {
                session,
                rev: if_rev,
            }),
        )
    }

    fn publish_session(
        &self,
        model: Model,
        name: Option<String>,
        file: Option<String>,
        source: Option<SessionOrigin>,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        self.publish_session_with(model, name, file, source, |_| {})
    }

    fn publish_session_with(
        &self,
        model: Model,
        name: Option<String>,
        file: Option<String>,
        source: Option<SessionOrigin>,
        kept: impl FnOnce(&mut Session),
    ) -> Result<Captured<ResponseBody>, EditorError> {
        if model.is_fragment() {
            return Err(ModelError::Fragment.into());
        }
        if let Some(name) = &name {
            validate_title(name)?;
        }
        register_official_extensions()?;
        let session = self.alloc_id();
        let title = name.unwrap_or_else(|| format!("untitled-{}", session.0));
        let warnings = warnings_of(&model);
        let mut opened = Session::new(session, model, title, file);
        kept(&mut opened);
        self.insert_session(session, opened)?;
        let body = match source {
            Some(source) => ResponseBody::SessionFork { session, source },
            None => ResponseBody::Session { session, warnings },
        };
        Ok(Captured::at(body, 0))
    }

    pub(super) fn export_model(
        &self,
        session: SessionId,
        if_rev: u64,
        payload: &mut Option<Payload>,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        let capture = self.with_session_captured(session, |source| {
            source.check_revision(Some(if_rev))?;
            Ok(source.model.clone())
        })?;
        let bytes = capture.value.to_clm_bytes()?;
        let body = ResponseBody::ModelExport {
            format: ModelFormat::Clm,
            byte_length: bytes.len() as u64,
            sha256: sha256(&bytes),
        };
        *payload = Some(Payload {
            content_type: "application/octet-stream",
            bytes,
        });
        Ok(Captured {
            value: body,
            rev: capture.rev,
        })
    }

    pub(super) fn import_structure(
        &self,
        session: SessionId,
        parent: NodeId,
        if_rev: u64,
        textures: Vec<ImportTexture>,
        attachments: &mut Attachments,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        let structure = required_attachment(attachments, "structure")?;
        let images = attachments.take_family("texture");
        let file = clm_file_from_json(&structure, &textures, images, Vec::new())?;
        let incoming = fragment_under(file, &parent)?;
        self.edit_session_captured(session, |destination| {
            destination.check_revision(Some(if_rev))?;
            destination.model.install(&incoming)?;
            Ok(ResponseBody::Session {
                session,
                warnings: Vec::new(),
            })
        })
    }

    pub(super) fn list_sessions(&self) -> Result<Captured<ResponseBody>, EditorError> {
        let handles: Vec<_> = lock(&self.sessions)
            .iter()
            .map(|(&id, session)| (id, session.clone()))
            .collect();
        let mut sessions = Vec::with_capacity(handles.len());
        for (id, handle) in handles {
            let Ok(s) = self.enter(id, &handle) else {
                continue;
            };
            sessions.push(SessionInfo {
                session: id,
                title: s.title.clone(),
                file: s.file.clone(),
                dirty: s.dirty(),
                rev: s.rev,
                node_count: s.model.node_count() as u32,
                viewing: s.viewing,
                read_only: s.read_only.clone(),
                save_problem: s.status().save_problem,
                warnings: warnings_of(&s.model),
            });
        }
        sessions.sort_by_key(|s| s.session.0);
        Ok(Captured::unscoped(ResponseBody::Sessions {
            sessions,
            instance: self.instance.clone(),
        }))
    }

    pub(super) fn close_session(
        &self,
        session: SessionId,
        force: bool,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        // Never hold the registry lock while waiting for this handle.
        // Queued operations may already own an Arc; the closed marker
        // makes those handles fail after this publication wins the lock.
        let handle = self.session(session)?;
        let placed = self.enter(session, &handle)?.placed.clone();
        if let Some((placed, _)) = &placed
            && !force
        {
            // An edit landing after this is saved as the Project closes,
            // or by the sessions it stays open for.
            placed.flush()?;
        }
        // Let go of outside the session's lock: the last session of a
        // Project closes it, which waits for its saving thread.
        let _closing = {
            let mut state = self.enter(session, &handle)?;
            state.closed = true;
            lock(&self.sessions).remove(&session);
            state.placed.take()
        };
        // A version open for viewing goes with the session it is of.
        for view in self.views_of(session) {
            // A view closed meanwhile is already gone.
            if let Ok(handle) = self.session(view)
                && let Ok(mut state) = self.enter(view, &handle)
            {
                state.closed = true;
                lock(&self.sessions).remove(&view);
            }
        }
        self.notify_sessions();
        Ok(Captured::unscoped(ResponseBody::Empty))
    }

    pub(super) fn save(
        &self,
        session: SessionId,
        path: Option<String>,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        let queue = self.save_queue(session)?;
        let _saving = lock(&queue);
        let Some(key) = path else {
            let (placed, rev) = self.with_session(session, |s| {
                s.writable()?;
                let (placed, _) = s.placed.clone().ok_or(EditorError::NoSavePath)?;
                Ok((placed, s.rev))
            })?;
            placed.flush()?;
            let path = placed.key.clone();
            return Ok(Captured::at(ResponseBody::Saved { path }, rev));
        };
        if !is_project(&key) {
            return Err(EditorError::BadRequest(format!(
                "a session is saved as a .clp project, which {key:?} is not named as; \
                 clm_export writes a .clm"
            )));
        }
        let (held, title, model, rev) = self.with_session(session, |s| {
            if let Some(viewing) = s.viewing {
                return Err(EditorError::ReadOnly(viewing));
            }
            let held = s.placed.as_ref().map(|(placed, _)| placed.clone());
            Ok((held, s.title.clone(), s.model.clone(), s.rev))
        })?;
        if let Some(held) = &held
            && held.key == key
        {
            held.flush()?;
            return Ok(Captured::at(ResponseBody::Saved { path: key }, rev));
        }
        if !self.sessions_of_file(&key).is_empty() {
            return Err(EditorError::BadRequest(format!(
                "{key} is open in this editor; close it before saving over it"
            )));
        }
        let moved = match held {
            // The whole Project goes to the new place, and with it every
            // session it holds.
            Some(held) => {
                let placed = self.copy_project_file(&held, &key)?;
                let moved = self.sessions_where(|s| {
                    s.placed
                        .as_ref()
                        .is_some_and(|(of, _)| Arc::ptr_eq(of, &held))
                });
                moved
                    .into_iter()
                    .map(|session| (session, placed.clone(), None))
                    .collect()
            }
            None => {
                let contents = catchlight_project::Contents::of(title, model);
                let id = contents.models.keys().next().cloned();
                let placed = if self.pumped {
                    self.create_project_pumped(&key, contents)
                } else {
                    self.create_project_file(&key, contents)?
                };
                vec![(session, placed, id)]
            }
        };
        let mut problems = Vec::new();
        // Outside each session's lock: the old Project closes when the
        // last of these goes.
        let mut replaced = Vec::new();
        let mut told = Vec::new();
        let placed = moved.first().map(|(_, placed, _)| placed.clone());
        for (moving, placed, id) in moved {
            let recorded = self.with_session(moving, |s| {
                let id = id
                    .or_else(|| s.placed.as_ref().map(|(_, id)| id.clone()))
                    .ok_or(EditorError::NoSavePath)?;
                let from = s.kept.take();
                let kept = from.is_some() || s.placed.is_none();
                replaced.push(s.placed.replace((placed, id)));
                s.file = Some(key.clone());
                s.read_only = None;
                // An edit that landed while the file was made is not in it.
                s.hand_to_project();
                if !kept {
                    return Ok(None);
                }
                s.kept = Some(key.clone());
                let Session {
                    review,
                    review_keeping,
                    versions,
                    ..
                } = &mut *s;
                // The model is saved whatever becomes of its review and
                // versions: their failure is reported against a save
                // that has fully taken effect.
                let review = review_keeping.rekey(&*self.kept_store, from.as_deref(), &key, review);
                let versions = versions.rekey(&*self.kept_store, from.as_deref(), &key);
                Ok(Some((s.rev, review, versions)))
            });
            // Closed while the file was made; the file holds it all the same.
            let Ok(Some((now, review, versions))) = recorded else {
                continue;
            };
            told.push((moving, now));
            problems.extend(review.err().map(|e| (e, "review")));
            problems.extend(versions.err().map(|e| (e, "versions")));
        }
        drop(replaced);
        // What the sessions handed over as they moved.
        let settled = placed.map_or(Ok(()), |placed| placed.settle());
        for (moved, now) in told {
            // A save moves no revision but flips `dirty`.
            self.notify_model_changed(moved, now);
            // What the review and versions say of how long they are kept
            // changed.
            self.notify(Event::ReviewChanged { session: moved });
            self.notify(Event::VersionsChanged { session: moved });
        }
        self.notify_sessions();
        settled?;
        if let Some((e, what)) = problems.into_iter().next() {
            return Err(std::io::Error::new(
                e.kind(),
                format!("saved the project to {key}, but not its {what}: {e}"),
            )
            .into());
        }
        Ok(Captured::at(ResponseBody::Saved { path: key }, rev))
    }

    pub(super) fn export_clm(
        &self,
        session: SessionId,
        path: String,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        if is_project(&path) {
            return Err(EditorError::BadRequest(format!(
                "{path:?} names a project, which session_save writes"
            )));
        }
        let captured = self.with_session_captured(session, |s| Ok(s.model.to_clm_bytes()?))?;
        self.storage.write(&path, &captured.value)?;
        Ok(Captured {
            value: ResponseBody::Saved { path },
            rev: captured.rev,
        })
    }

    pub(super) fn export_manifest(
        &self,
        session: SessionId,
        path: String,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        let handle = self.session(session)?;
        let (manifest, textures, rev) = {
            let s = self.enter(session, &handle)?;
            let manifest = s.model.to_manifest().to_json()?;
            let textures = s
                .model
                .texture_ids()
                .iter()
                .enumerate()
                .filter_map(|(i, tid)| {
                    let texture = s.model.texture(tid)?;
                    let ext = match texture.encoding {
                        CoreTextureEncoding::Tga => "tga",
                        CoreTextureEncoding::Png => "png",
                    };
                    Some((format!("tex{i}.{ext}"), texture.data.clone()))
                })
                .collect::<Vec<_>>();
            (manifest, textures, s.rev)
        };
        self.storage.write(&path, manifest.as_bytes())?;
        let base = parent_key(&path).to_string();
        for (name, data) in textures {
            self.storage.write(&join_key(&base, &name), &data)?;
        }
        Ok(Captured::at(ResponseBody::Saved { path }, rev))
    }
}

/// Whether a storage key names a `.clp` Project rather than a `.clm` model.
pub fn is_project(key: &str) -> bool {
    key.len() >= 4 && key.as_bytes()[key.len() - 4..].eq_ignore_ascii_case(b".clp")
}

fn warnings_of(model: &Model) -> Vec<String> {
    model
        .migration_warnings()
        .iter()
        .map(ToString::to_string)
        .collect()
}

fn validate_title(title: &str) -> Result<(), EditorError> {
    Name::new(title)
        .map(|_| ())
        .map_err(|error| EditorError::BadRequest(format!("invalid session name: {error}")))
}

fn model_title(model: &Model) -> Option<String> {
    let title = &model.node(model.root()?)?.properties.name;
    (!title.is_empty()).then(|| title.to_string())
}

pub fn required_attachment(
    attachments: &mut Attachments,
    name: &str,
) -> Result<Vec<u8>, EditorError> {
    attachments
        .take(name)
        .ok_or_else(|| EditorError::BadRequest(format!("missing attachment {name}")))
}

pub fn check_source_attachments(
    source: Option<&SessionSource>,
    attachments: &Attachments,
) -> Result<(), EditorError> {
    let layered = attachments.0.contains_key("info");
    let json = matches!(source, Some(SessionSource::Json { .. }));
    let (required, optional, textures): (_, &[&str], _) = match source {
        None => (None, &[], false),
        Some(SessionSource::Clm {}) => (Some("model"), &[], false),
        Some(SessionSource::Json { .. }) => (Some("structure"), &[], true),
        Some(SessionSource::Manifest {}) => (Some("manifest"), &[], true),
        Some(SessionSource::SeeThrough { .. }) => (
            Some(if layered { "info" } else { "psd" }),
            &[
                "drawing",
                "head",
                "mouth_sheet",
                "closed_eyes",
                "head_graph",
            ],
            layered,
        ),
    };
    if let Some(required) = required
        && !attachments.0.contains_key(required)
    {
        return Err(EditorError::BadRequest(format!(
            "missing attachment {required}"
        )));
    }
    for name in attachments.names() {
        if Some(name) != required
            && !optional.contains(&name)
            && !(textures && name.starts_with("texture:"))
            && !(json && name.starts_with("extension:"))
        {
            return Err(EditorError::BadRequest(format!(
                "this session source does not use attachment {name}"
            )));
        }
    }
    Ok(())
}

/// A session installs addons and checks its model, which merge and check the
/// official extensions through the process-wide registry, and reading a file
/// decodes them only once registered; registering them once serves every
/// session.
pub fn register_official_extensions() -> Result<(), EditorError> {
    static REGISTERED: OnceLock<Result<(), String>> = OnceLock::new();
    REGISTERED
        .get_or_init(|| {
            catchlight_core::extension::register_official::<Animations>()
                .and_then(|()| catchlight_core::extension::register_official::<Humanoid>())
                .and_then(|()| catchlight_core::extension::register_official::<Expressions>())
                .map_err(|e| e.to_string())
        })
        .clone()
        .map_err(EditorError::BadRequest)
}

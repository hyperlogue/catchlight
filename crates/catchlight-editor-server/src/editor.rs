//! The editor: its sessions, its observers, and the requests it answers.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use catchlight_core::LoadLimits;
use catchlight_core::extension::{IdRef, Payload as ExtensionPayload, RawExtension};
use catchlight_core::formats::clm::TextureAlpha;
#[cfg(test)]
use catchlight_core::formats::clm::TextureEncoding as CoreTextureEncoding;
use catchlight_core::id::Name;

use catchlight_core::{
    ExtensionValue, Model, ModelError, ModelNode, ModelParam, ModelTexture, Puppet,
};
use catchlight_editor_core::{HistoryNavigation, ModelMeshExt as _};

use catchlight_editor_protocol::*;

#[cfg(not(target_arch = "wasm32"))]
use crate::FileStorage;
#[cfg(target_arch = "wasm32")]
use crate::NoStorage;
use crate::ops::{automesh, default_name, emptied_reply, image_dims, make_kind};
#[cfg(not(target_arch = "wasm32"))]
use crate::preview::PreviewRenderer;
use crate::session::{Captured, Session, SessionStatus};
use crate::{
    EditorError, Storage, edit, extension_value_info, limits, official, query, replica_query,
    versions,
};

/// What a [`Command::Preview`] frames when it names no camera: this many world
/// units tall, centred on the origin.
#[cfg(not(target_arch = "wasm32"))]
pub const DEFAULT_CAMERA_HEIGHT: f32 = 2000.0;

/// The most pixels one [`Command::Preview`] renders: its RGBA readback and
/// PNG encode are held in memory whole.
#[cfg(not(target_arch = "wasm32"))]
pub const MAX_PREVIEW_PIXELS: u64 = 8192 * 8192;

/// Called with no editor lock held, so it may re-enter [`Editor`].
pub type Observer = Box<dyn Fn(&Event) + Send + Sync>;

type SharedObserver = Arc<dyn Fn(&Event) + Send + Sync>;

pub type Observers = Mutex<Vec<(u64, SharedObserver)>>;

/// Its observer hears events until this is dropped.
#[must_use = "dropping a subscription unsubscribes its observer"]
#[derive(Debug)]
pub struct Subscription {
    observers: Weak<Observers>,
    id: u64,
}

impl Subscription {
    /// Keeps the observer subscribed for as long as the editor lives.
    pub const fn detach(self) {
        std::mem::forget(self);
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        if let Some(observers) = self.observers.upgrade() {
            lock(&observers).retain(|(id, _)| *id != self.id);
        }
    }
}

/// Their names are checked against [`COMMAND_BYTES`] and their total against
/// [`LoadLimits::encoded_bytes`] before any command runs.
#[derive(Debug, Default)]
pub struct Attachments(pub(crate) std::collections::BTreeMap<String, Vec<u8>>);

impl Attachments {
    #[must_use]
    pub fn none() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, name: impl Into<String>, bytes: Vec<u8>) {
        self.0.insert(name.into(), bytes);
    }

    pub fn names(&self) -> Vec<&str> {
        self.0.keys().map(String::as_str).collect()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn take(&mut self, name: &str) -> Option<Vec<u8>> {
        self.0.remove(name)
    }

    pub fn take_family(&mut self, family: &str) -> Vec<(String, Vec<u8>)> {
        let prefix = format!("{family}:");
        let names: Vec<String> = self
            .0
            .keys()
            .filter(|name| name.len() > prefix.len() && name.starts_with(&prefix))
            .cloned()
            .collect();
        names
            .into_iter()
            .filter_map(|name| {
                let bytes = self.0.remove(&name)?;
                Some((name[prefix.len()..].to_string(), bytes))
            })
            .collect()
    }
}

impl FromIterator<(String, Vec<u8>)> for Attachments {
    fn from_iter<I: IntoIterator<Item = (String, Vec<u8>)>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Payload {
    pub content_type: &'static str,
    pub bytes: Vec<u8>,
}

impl std::fmt::Debug for Payload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Payload")
            .field("content_type", &self.content_type)
            .field("bytes", &self.bytes.len())
            .finish_non_exhaustive()
    }
}

pub struct Editor {
    pub(crate) sessions: Mutex<HashMap<SessionId, Arc<Mutex<Session>>>>,
    /// Closed because a panic poisoned their lock, so a command naming one
    /// is told why rather than that it never existed.
    pub(crate) poisoned: Mutex<HashSet<SessionId>>,
    pub(crate) next_id: AtomicU64,
    pub(crate) observers: Arc<Observers>,
    pub(crate) next_observer: AtomicU64,
    pub(crate) storage: Arc<dyn Storage>,
    /// The Projects open here, by key.
    pub(crate) projects: crate::project::Projects,
    /// Whether the host saves Projects itself; see [`Self::with_pumped_projects`].
    pub(crate) pumped: bool,
    /// Milliseconds since the Unix epoch, for a version's time.
    pub(crate) clock: fn() -> u64,
    /// Told to clients with the session list; see [`mint_instance`].
    pub(crate) instance: String,
    pub(crate) version_limits: versions::VersionLimits,
    /// What its character jobs keep in memory.
    pub(crate) job_caches: crate::character_job::Caches,
    /// What its long commands have done so far.
    pub(crate) progress: crate::progress::Progress,
    /// This editor, once [`Self::allow_runs`] was told it is shared.
    pub(crate) shared: std::sync::OnceLock<Weak<Self>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) preview: Mutex<Option<PreviewRenderer>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) seeks: crate::clip_render::Seeks,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) face_download: std::sync::OnceLock<crate::face_weights::ConfirmDownload>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) image_model: Option<crate::ImageModel>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) preferences: Option<crate::DesignPreferences>,
}

/// Reads no lock, so it is safe while a session is held.
impl std::fmt::Debug for Editor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Editor")
            .field("instance", &self.instance)
            .field("next_id", &self.next_id)
            .field("version_limits", &self.version_limits)
            .finish_non_exhaustive()
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn system_clock() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

/// `SystemTime` panics on wasm32-unknown-unknown; the host supplies a clock.
#[cfg(target_arch = "wasm32")]
#[expect(
    clippy::missing_const_for_fn,
    reason = "shares the signature of the native clock, which cannot be const"
)]
fn system_clock() -> u64 {
    0
}

static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(0);

/// Unique to this editor and the process it runs in, so a session id a
/// client remembers is never mistaken for one a later editor handed out.
/// Nothing about it is secret.
#[cfg(not(target_arch = "wasm32"))]
fn mint_instance() -> String {
    let started = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    format!(
        "{:x}-{started:x}-{:x}",
        std::process::id(),
        NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed)
    )
}

/// Only the page that holds an in-tab editor reaches it.
#[cfg(target_arch = "wasm32")]
fn mint_instance() -> String {
    format!("tab-{:x}", NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed))
}

impl Editor {
    /// Filesystem rooted at the cwd natively; [`NoStorage`](crate::NoStorage)
    /// on wasm, where the host must use [`Editor::with_storage`].
    #[must_use]
    pub fn new() -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        let editor = Self::with_storage(Arc::new(FileStorage::default()));
        #[cfg(target_arch = "wasm32")]
        let editor = Self::with_storage(Arc::new(NoStorage));
        editor
    }

    /// Leaves saving Projects to the host, which owns their stores: it
    /// opens one with [`Self::open_project_pumped`] and writes what
    /// [`Self::project_plan`] gives it. Always so on wasm, where there are
    /// no files and no threads.
    #[must_use]
    pub const fn with_pumped_projects(mut self) -> Self {
        self.pumped = true;
        self
    }

    /// Milliseconds since the Unix epoch; a wasm host must supply one for
    /// versions to carry their time.
    pub fn with_clock(mut self, clock: fn() -> u64) -> Self {
        self.clock = clock;
        self
    }

    #[cfg(test)]
    pub(crate) const fn with_version_limits(mut self, versions: u64, bytes: u64) -> Self {
        self.version_limits = versions::VersionLimits { versions, bytes };
        self
    }

    pub fn with_storage(storage: Arc<dyn Storage>) -> Self {
        // Before any file is read: a file read with them unregistered keeps
        // their data raw, so a removed param would leave a marker in place
        // of their own policy. A failure is reported when a session opens.
        crate::lifecycle::register_official_extensions().ok();
        Self {
            sessions: Mutex::new(HashMap::new()),
            poisoned: Mutex::new(HashSet::new()),
            next_id: AtomicU64::new(1),
            observers: Arc::default(),
            next_observer: AtomicU64::new(1),
            storage,
            projects: crate::project::Projects::default(),
            pumped: cfg!(target_arch = "wasm32"),
            clock: system_clock,
            instance: mint_instance(),
            version_limits: versions::VersionLimits::default(),
            job_caches: crate::character_job::Caches::default(),
            progress: crate::progress::Progress::default(),
            shared: std::sync::OnceLock::new(),
            #[cfg(not(target_arch = "wasm32"))]
            preview: Mutex::new(None),
            #[cfg(not(target_arch = "wasm32"))]
            seeks: crate::clip_render::Seeks::default(),
            #[cfg(not(target_arch = "wasm32"))]
            face_download: std::sync::OnceLock::new(),
            #[cfg(not(target_arch = "wasm32"))]
            image_model: None,
            #[cfg(not(target_arch = "wasm32"))]
            preferences: None,
        }
    }

    /// What draws expression art; without this, nothing does.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn with_image_model(mut self, image_model: Option<crate::ImageModel>) -> Self {
        self.image_model = image_model;
        self
    }

    /// Where the person's design preferences are kept; without this, there
    /// are none.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn with_preferences(mut self, preferences: Option<crate::DesignPreferences>) -> Self {
        self.preferences = preferences;
        self
    }

    /// Lets a character job's run go on, on a thread of its own, after the
    /// command that started it is answered; that thread shares the editor.
    /// Whoever shares it calls this once.
    pub fn allow_runs(self: &Arc<Self>) {
        let _ = self.shared.set(Arc::downgrade(self));
    }

    /// [`Self::handle_with`] with nothing attached; byte-bearing commands are
    /// refused.
    pub fn handle(&self, req: Request) -> Reply {
        self.handle_with(req, Attachments::none()).0
    }

    pub fn handle_with(&self, req: Request, attachments: Attachments) -> (Reply, Option<Payload>) {
        let mut attachments = attachments;
        let mut payload = None;
        let dispatched = limits::json_size(&req, "request_bytes", limits::MAX_REQUEST_JSON_BYTES)
            .and_then(|()| check_attachments(&req.command, &attachments))
            .and_then(|()| check_attachment_budget(&attachments))
            .and_then(|()| checked_stamp(req.stamp))
            .and_then(|stamp| self.dispatch(req.command, &stamp, &mut attachments, &mut payload));
        let reply = match dispatched {
            Ok(captured) => Reply::Ok {
                id: req.id,
                rev: captured.rev,
                body: captured.value,
            },
            Err(e) => Reply::Err {
                id: req.id,
                code: e.code(),
                message: e.to_string(),
                op_index: match &e {
                    EditorError::Operation { index, .. } => Some(*index),
                    _ => None,
                },
                limit: e.limit_info(),
            },
        };

        debug_assert!(
            payload.is_none() || matches!(&reply, Reply::Ok { .. }),
            "a refused command answered with a payload",
        );
        (reply, payload)
    }

    /// `None` if the session is not open.
    pub fn revision(&self, id: SessionId) -> Option<u64> {
        self.with_session(id, |s| Ok(s.rev)).ok()
    }

    /// The callback runs on the command's thread with no editor lock held.
    pub fn subscribe(&self, observer: Observer) -> Subscription {
        let id = self.next_observer.fetch_add(1, Ordering::Relaxed);
        lock(&self.observers).push((id, Arc::from(observer)));
        Subscription {
            observers: Arc::downgrade(&self.observers),
            id,
        }
    }

    /// The list is copied out before the first call so an observer may
    /// (un)subscribe re-entrantly without deadlocking.
    pub(crate) fn notify(&self, event: Event) {
        let observers: Vec<SharedObserver> = {
            let guard = lock(&self.observers);
            guard.iter().map(|(_, o)| o.clone()).collect()
        };
        for observer in observers {
            observer(&event);
        }
    }

    /// `stamp` is the changing edit's; [`EditStamp::NONE`] for a save.
    pub(crate) fn notify_model_changed(&self, session: SessionId, rev: u64, stamp: &EditStamp) {
        self.notify(Event::ModelChanged {
            session,
            rev,
            author: stamp.author.clone(),
            note: stamp.note.clone(),
        });
    }

    pub(crate) fn notify_sessions(&self) {
        self.notify(Event::SessionsChanged);
    }

    /// Leaves the dirty flag alone: the bytes have landed nowhere yet.
    pub fn save_bytes(&self, id: SessionId) -> Result<Vec<u8>, EditorError> {
        self.with_session(id, |s| Ok(s.model.to_clm_bytes()?))
    }

    #[cfg(test)]
    pub(crate) fn is_dirty(&self, id: SessionId) -> Result<bool, EditorError> {
        self.with_session(id, |s| Ok(s.status().dirty))
    }

    pub fn with_model<R>(
        &self,
        id: SessionId,
        f: impl FnOnce(&Model) -> R,
    ) -> Result<R, EditorError> {
        self.with_session(id, |s| Ok(f(&s.model)))
    }

    /// The live model with its status, read under one acquisition of the
    /// session's lock, so no edit lands between them.
    pub fn with_model_status<R>(
        &self,
        id: SessionId,
        f: impl FnOnce(&Model, &SessionStatus) -> R,
    ) -> Result<R, EditorError> {
        self.with_session(id, |s| Ok(f(&s.model, &s.status())))
    }

    #[cfg(test)]
    fn add_texture_bytes(
        &self,
        id: SessionId,
        part: &NodeId,
        encoding: CoreTextureEncoding,
        bytes: Vec<u8>,
    ) -> Result<(TexId, Vec<TexId>), EditorError> {
        image_dims(&bytes, encoding)?;
        self.edit_session(id, |s| {
            let added = s.add_texture(
                part,
                None,
                ModelTexture {
                    encoding,
                    alpha: TextureAlpha::Straight,
                    data: bytes.into(),
                },
            )?;
            Ok(added)
        })
    }

    #[cfg(test)]
    pub(crate) fn with_model_revision<R>(
        &self,
        id: SessionId,
        f: impl FnOnce(&Model, u64) -> R,
    ) -> Result<R, EditorError> {
        self.with_session(id, |s| Ok(f(&s.model, s.rev)))
    }

    pub fn with_puppet<R>(
        &self,
        id: SessionId,
        f: impl FnOnce(&Model, &mut Puppet) -> R,
    ) -> Result<R, EditorError> {
        let session = self.session(id)?;
        let mut s = self.enter(id, &session)?;
        let (model, puppet) = s.puppet();
        Ok(f(model, puppet))
    }

    /// `stamp` is recorded with any edit `cmd` makes.
    fn dispatch(
        &self,
        cmd: Command,
        stamp: &EditStamp,
        attachments: &mut Attachments,
        payload: &mut Option<Payload>,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        let cmd = match SessionEdit::try_from(cmd) {
            Ok(SessionEdit {
                session,
                if_rev,
                op,
            }) => {
                return self.edit_session_captured(session, stamp, |s| {
                    s.check_revision(if_rev)?;
                    edit::apply(&mut s.model, op)
                });
            }
            Err(cmd) => cmd,
        };
        match cmd {
            Command::SessionNew { name, source } => self.create_session(name, source, attachments),
            #[cfg(not(target_arch = "wasm32"))]
            Command::ExpressionArtDraw { art, service } => {
                self.draw_expression_art(art, service.unwrap_or_default(), attachments, payload)
            }
            #[cfg(not(target_arch = "wasm32"))]
            Command::ImageModelGet { service } => {
                self.image_model_status(service.unwrap_or_default())
            }
            #[cfg(not(target_arch = "wasm32"))]
            Command::ImageModelSet {
                service,
                model,
                remove_key,
            } => {
                self.change_image_model(service.unwrap_or_default(), model, remove_key, attachments)
            }
            #[cfg(target_arch = "wasm32")]
            Command::ExpressionArtDraw { .. }
            | Command::ImageModelGet { .. }
            | Command::ImageModelSet { .. }
            | Command::PreferencesGet
            | Command::PreferencesSet { .. }
            | Command::PreferencesAdd { .. } => Err(EditorError::NativeOnly),
            #[cfg(not(target_arch = "wasm32"))]
            command @ (Command::PreferencesGet
            | Command::PreferencesSet { .. }
            | Command::PreferencesAdd { .. }) => self.preferences_command(&command),
            Command::BriefGet { session } => self.with_session_captured(session, |s| {
                Ok(ResponseBody::Brief {
                    brief: crate::brief::brief_of(&s.files)?,
                })
            }),
            Command::BriefSet {
                session,
                art,
                art_version,
                words,
            } => {
                let change = crate::brief::BriefChange {
                    art,
                    art_version,
                    words,
                };
                let brief = self.set_brief(session, change)?;
                Ok(Captured::unscoped(ResponseBody::Brief {
                    brief: Some(brief),
                }))
            }
            command @ (Command::CharacterJobGet { .. }
            | Command::CharacterJobCreate { .. }
            | Command::CharacterJobSettingsSet { .. }
            | Command::CharacterJobRun { .. }
            | Command::CharacterJobCancel { .. }
            | Command::CharacterJobFileSelect { .. }
            | Command::CharacterJobFileGive { .. }
            | Command::CharacterJobFileGet { .. }
            | Command::CharacterJobRepaint { .. }
            | Command::CharacterJobRig { .. }) => {
                self.character_jobs()
                    .stamped(stamp)
                    .command(command, attachments, payload)
            }
            Command::SessionOpen { path, unlocked } => self.open_session(path, unlocked),
            Command::SessionFork {
                session,
                if_rev,
                name,
            } => self.fork_session(session, if_rev, name),
            Command::ModelExport {
                session,
                if_rev,
                textures,
            } => self.export_model(session, if_rev, textures, payload),
            Command::SessionList => self.list_sessions(),
            Command::TextureGet { session, texture } => {
                let captured = self.with_session_captured(session, |s| {
                    let found = s
                        .model
                        .texture(&texture)
                        .ok_or_else(|| EditorError::NoTexture(texture.clone()))?;
                    Ok((query::texture_info(&texture, found), found.data.to_vec()))
                })?;
                let (info, bytes) = captured.value;
                *payload = Some(Payload {
                    content_type: match info.encoding {
                        TextureEncoding::Png => "image/png",
                        TextureEncoding::Tga => "image/x-tga",
                        TextureEncoding::Webp => "image/webp",
                    },
                    bytes,
                });
                Ok(Captured {
                    value: ResponseBody::TextureBytes { texture: info },
                    rev: captured.rev,
                })
            }
            Command::SessionClose { session, force } => self.close_session(session, force),
            Command::Save { session, path } => self.save(session, path),
            Command::ExportClm {
                session,
                path,
                textures,
                version,
            } => self.export_clm(session, path, textures, version),
            Command::ExportManifest { session, path } => self.export_manifest(session, path),
            Command::Status { session } => self.with_session_captured(session, |s| {
                let status = s.status();
                Ok(ResponseBody::Status {
                    status: StatusInfo {
                        title: status.title,
                        undo_steps: status.undo_steps as u32,
                        redo_steps: status.redo_steps as u32,
                        node_count: s.model.node_count() as u32,
                        param_count: s.model.param_ids().len() as u32,
                        texture_count: s.model.texture_ids().len() as u32,
                        dirty: status.dirty,
                        rev: status.rev,
                    },
                })
            }),
            Command::MeshGet { session, .. }
            | Command::ModelGet { session, .. }
            | Command::GeometryGet { session, .. }
            | Command::BindingCellsGet { session, .. }
            | Command::Check { session }
            | Command::NodeTree { session }
            | Command::NodeInfo { session, .. }
            | Command::TextureList { session }
            | Command::ParamList { session }
            | Command::BindingList { session, .. }
            | Command::Slots { session, .. }
            | Command::Welds { session }
            | Command::Extensions { session }
            | Command::ExtensionWarnings { session }
            | Command::SceneGet { session }
            | Command::HumanoidGet { session }
            | Command::ExpressionList { session }
            | Command::ClipList { session } => self.with_session_captured(session, |s| {
                query::check_revision(&cmd, s.rev)?;
                replica_query(&s.model, &cmd)
            }),
            Command::EditApply {
                session,
                if_rev,
                edits,
            } => {
                edit::check_batch(&edits)?;
                let captured = self.edit_session_captured(session, stamp, |s| {
                    s.check_revision(Some(if_rev))?;
                    edit::execute(&mut s.model, edits)
                })?;
                Ok(Captured {
                    value: ResponseBody::EditResults {
                        changed: captured.rev != Some(if_rev),
                        results: captured.value,
                    },
                    rev: captured.rev,
                })
            }
            Command::EditValidate {
                session,
                if_rev,
                edits,
            } => {
                edit::check_batch(&edits)?;
                self.with_session_captured(session, |s| {
                    s.check_revision(Some(if_rev))?;
                    let mut candidate = s.model.clone();
                    let results = edit::execute(&mut candidate, edits)?;
                    let would_change = !s.model.authored_eq(&candidate)?;
                    Ok(ResponseBody::EditValidated {
                        would_change,
                        results,
                    })
                })
            }
            Command::NodeAdd {
                session,
                parent,
                kind,
                name,
                node: None,
            } => self.edit_session_captured(session, stamp, |s| {
                let node = s.add_node(
                    &parent,
                    None,
                    ModelNode::new(name.unwrap_or_else(|| default_name(kind)), make_kind(kind)),
                )?;
                Ok(ResponseBody::Node {
                    node,
                    dropped: Vec::new(),
                })
            }),
            Command::NodeDuplicate {
                session,
                node,
                copy,
            } => self.edit_session_captured(session, stamp, |s| {
                let copy = s.duplicate_subtree(&node, copy)?;
                Ok(ResponseBody::Node {
                    node: copy,
                    dropped: Vec::new(),
                })
            }),
            Command::RenameId { session, rename } => {
                self.edit_session_captured(session, stamp, |s| {
                    match &rename {
                        Rename::Node { from, to } => {
                            s.model.rename_node_id(from, to.clone())?;
                            s.renamed = Some((from.clone(), to.clone()));
                        }
                        Rename::Param { from, to } => s.model.rename_param_id(from, to.clone())?,
                        Rename::Texture { from, to } => s.model.rename_tex_id(from, to.clone())?,
                        Rename::Slot { node, from, to } => {
                            s.model.rename_slot(node, from, to.clone())?;
                        }
                    }
                    s.review.rename(&rename);
                    Ok(ResponseBody::Empty)
                })
            }
            Command::MotionResponseSet {
                session,
                node,
                response,
            } => self.edit_session_captured(session, stamp, |s| {
                s.model.set_motion_response(&node, response)?;
                Ok(ResponseBody::Empty)
            }),
            Command::NodeDelete { session, node } => {
                self.edit_session_captured(session, stamp, |s| {
                    let dropped = s.model.textures_dropped_by_deleting(&node);
                    s.model.delete_node(&node)?;
                    Ok(ResponseBody::Node { node, dropped })
                })
            }
            Command::TextureAdd {
                session,
                node,
                encoding,
                texture: id,
            } => {
                // The attachment gate already refused a missing `texture`.
                let bytes = attachments.take("texture").unwrap_or_default();
                let encoding = encoding.into();
                self.edit_session_captured(session, stamp, move |s| {
                    image_dims(&bytes, encoding)?;
                    let (texture, dropped) = s.add_texture(
                        &node,
                        id,
                        ModelTexture {
                            encoding,
                            alpha: TextureAlpha::Straight,
                            data: bytes.into(),
                        },
                    )?;
                    Ok(ResponseBody::Texture { texture, dropped })
                })
            }
            Command::ParamAdd {
                session,
                name,
                min,
                max,
                default,
                param: id,
            } => self.edit_session_captured(session, stamp, |s| {
                if !catchlight_core::param_range_is_valid(min, max) {
                    return Err(ModelError::InvalidParamRange.into());
                }
                let param = s.add_param(
                    id,
                    ModelParam {
                        name: Name::truncated(name),
                        min,
                        max,
                        default,
                    },
                )?;
                Ok(ResponseBody::Param { param })
            }),
            Command::ParamSet {
                session,
                param,
                name,
                min,
                max,
                default,
            } => self.edit_session_captured(session, stamp, |s| {
                if let Some(n) = name {
                    s.model.set_param_name(&param, Name::truncated(n))?;
                }
                if min.is_some() || max.is_some() {
                    let p = s
                        .model
                        .param(&param)
                        .ok_or_else(|| ModelError::UnknownParam(param.clone()))?;
                    let (new_min, new_max) = (min.unwrap_or(p.min), max.unwrap_or(p.max));
                    s.model.set_param_range(&param, new_min, new_max)?;
                }
                if let Some(d) = default {
                    s.model.set_param_default(&param, d)?;
                }
                Ok(ResponseBody::Empty)
            }),
            Command::ParamDelete { session, param } => {
                self.edit_session_captured(session, stamp, |s| {
                    s.model.delete_param(&param)?;
                    Ok(ResponseBody::Empty)
                })
            }
            Command::MeshAuto {
                session,
                node,
                mode,
            } => self.edit_session_captured(session, stamp, |s| {
                let mesh = automesh(&s.model, &node, mode)?;
                let emptied = s.model.set_mesh_with_refit(&node, mesh)?;
                Ok(emptied_reply(node, emptied))
            }),
            Command::SlotAdd {
                session,
                node,
                slot: None,
            } => self.edit_session_captured(session, stamp, |s| {
                let slot = s.slot_add_generated(&node)?;
                Ok(ResponseBody::Slot {
                    slot: SlotAddr { node, slot },
                })
            }),
            // Taken as a `SessionEdit` above.
            Command::NodeAdd { node: Some(_), .. }
            | Command::SlotAdd { slot: Some(_), .. }
            | Command::NodeSet { .. }
            | Command::NodeReparent { .. }
            | Command::NodeReorder { .. }
            | Command::MaskAdd { .. }
            | Command::MaskDelete { .. }
            | Command::MeshSet { .. }
            | Command::BindingKeyInsert { .. }
            | Command::BindingKeyDelete { .. }
            | Command::BindingKeyMove { .. }
            | Command::BindingCellsSet { .. }
            | Command::BindingCellsUnset { .. }
            | Command::BindingAdd { .. }
            | Command::BindingDelete { .. }
            | Command::BindingInterpolationSet { .. }
            | Command::SlotFill { .. }
            | Command::SlotClear { .. }
            | Command::SlotDelete { .. }
            | Command::WeldSet { .. }
            | Command::WeldDelete { .. } => Err(EditorError::BadRequest(format!(
                "`{}` is a batch edit",
                cmd.tag()
            ))),
            Command::Undo { session, if_rev } => {
                self.navigate_history(session, if_rev, HistoryNavigation::Undo, stamp)
            }
            Command::Redo { session, if_rev } => {
                self.navigate_history(session, if_rev, HistoryNavigation::Redo, stamp)
            }
            Command::EditGoto {
                session,
                if_rev,
                revision,
            } => self.navigate_history(session, if_rev, HistoryNavigation::Goto(revision), stamp),
            Command::EditHistoryGet { session, if_rev } => {
                self.with_session_captured(session, |s| {
                    s.check_revision(if_rev)?;
                    let metadata = s.history.metadata();
                    Ok(ResponseBody::EditHistory {
                        root: metadata.root,
                        current: metadata.current,
                        pruned: metadata.pruned,
                        entries: metadata
                            .entries
                            .into_iter()
                            .map(|entry| EditHistoryEntry {
                                revision: entry.revision,
                                parent: entry.parent,
                                redo: entry.redo,
                                revisions: entry.revisions,
                                author: entry.stamp.author,
                                note: entry.stamp.note,
                            })
                            .collect(),
                    })
                })
            }
            Command::PresenceSet { session, presence } => {
                let captured = self.with_session_captured(session, |s| {
                    s.presence = Some(presence.clone());
                    Ok(ResponseBody::Empty)
                })?;
                self.notify(Event::PresenceChanged { session, presence });
                Ok(captured)
            }
            command @ (Command::ReviewGet { .. }
            | Command::ReviewThreadAdd { .. }
            | Command::ReviewThreadSet { .. }
            | Command::ReviewThreadDelete { .. }
            | Command::ReviewCommentAdd { .. }
            | Command::ReviewCommentEdit { .. }
            | Command::ReviewCommentDelete { .. }
            | Command::ReviewImageAdd { .. }
            | Command::ReviewImageGet { .. }
            | Command::ReviewSubmit { .. }
            | Command::ReviewPoll { .. }
            | Command::ReviewFetch { .. }
            | Command::ReviewAck { .. }
            | Command::ReviewClaim { .. }
            | Command::ReviewRelease { .. }
            | Command::ReviewStatus { .. }
            | Command::ReviewClipPut { .. }
            | Command::ReviewClipGet { .. }
            | Command::ReviewClipList { .. }
            | Command::ReviewClipRemove { .. }
            | Command::ReviewClipSoundGet { .. }
            | Command::ReviewClipMake { .. }
            | Command::ReviewClipMove { .. }) => self.review(command, attachments, payload),
            command @ (Command::VersionSave { .. }
            | Command::VersionList { .. }
            | Command::VersionGet { .. }
            | Command::VersionRestore { .. }
            | Command::VersionOpen { .. }
            | Command::VersionAccept { .. }
            | Command::VersionSupersede { .. }) => self.version(command, stamp, payload),
            Command::ProgressGet { session } => self.with_session_captured(session, |_| {
                Ok(ResponseBody::Progress {
                    task: self.progress.get(session),
                })
            }),
            Command::ModelDiff { session, from, to } => self.model_diff(session, from, to),
            #[cfg(not(target_arch = "wasm32"))]
            command @ (Command::CheckRest { .. }
            | Command::CheckSeams { .. }
            | Command::CheckMotion { .. }
            | Command::CheckAll { .. }
            | Command::CheckGet { .. }) => self.check(command, attachments, payload),
            #[cfg(target_arch = "wasm32")]
            Command::CheckRest { .. }
            | Command::CheckSeams { .. }
            | Command::CheckMotion { .. }
            | Command::CheckAll { .. }
            | Command::CheckGet { .. } => Err(EditorError::NativeOnly),
            Command::PresenceGet { session } => self.with_session_captured(session, |s| {
                Ok(ResponseBody::Presence {
                    presence: s.presence.clone(),
                })
            }),
            #[cfg(not(target_arch = "wasm32"))]
            Command::Preview { session, options } => self.run_preview(session, &options, payload),
            #[cfg(target_arch = "wasm32")]
            Command::Preview { .. } => Err(EditorError::NativeOnly),
            #[cfg(not(target_arch = "wasm32"))]
            Command::ClipRender {
                session,
                clip,
                animation,
                frames,
                version,
                revision,
                camera,
                size,
                columns,
                transparent,
                clip_revision,
                focus,
                still,
                labels,
                beside,
                keep,
            } => {
                let ask = crate::clip_render::RenderAsk {
                    session,
                    clip,
                    animation,
                    frames,
                    version,
                    revision,
                    camera,
                    size,
                    columns,
                    transparent,
                    clip_revision,
                    focus,
                    still,
                    labels,
                    beside,
                    keep,
                };
                self.render_clip(&ask, payload)
            }
            #[cfg(target_arch = "wasm32")]
            Command::ClipRender { .. } => Err(EditorError::NativeOnly),
            #[cfg(not(target_arch = "wasm32"))]
            Command::ReviewNudgeRender {
                session,
                thread,
                comment,
                camera,
                size,
            } => self.render_nudge(session, thread, comment, camera, size, payload),
            #[cfg(target_arch = "wasm32")]
            Command::ReviewNudgeRender { .. } => Err(EditorError::NativeOnly),
            Command::ExtensionSet {
                session,
                key,
                value,
            } => {
                // The gate refused undeclared attachments; which kind of value
                // this is depends on the command.
                let attached = attachments.take("value");
                let value = match (value, attached) {
                    (ExtensionSet::Json { .. }, Some(_)) => {
                        return Err(EditorError::BadRequest(
                            "a json extension carries its value inline; the `value` attachment \
                             is for kind \"bytes\""
                                .into(),
                        ));
                    }
                    (ExtensionSet::Json { value }, None) => ExtensionValue::Json(value),
                    (ExtensionSet::Bytes, Some(bytes)) => ExtensionValue::Bytes(bytes.into()),
                    (ExtensionSet::Bytes, None) => {
                        return Err(EditorError::BadRequest(
                            "a bytes extension needs the `value` attachment".into(),
                        ));
                    }
                    (
                        ExtensionSet::Maintained {
                            version,
                            refs,
                            value,
                        },
                        attached,
                    ) => {
                        let payload = match (value, attached) {
                            (Some(value), None) => ExtensionPayload::Json(value),
                            (None, Some(bytes)) => ExtensionPayload::Bytes(bytes.into()),
                            (Some(_), Some(_)) => {
                                return Err(EditorError::BadRequest(
                                    "a maintained extension's payload is its inline `value` \
                                     or the `value` attachment, not both"
                                        .into(),
                                ));
                            }
                            (None, None) => {
                                return Err(EditorError::BadRequest(
                                    "a maintained extension needs an inline `value` or the \
                                     `value` attachment"
                                        .into(),
                                ));
                            }
                        };
                        let refs = refs
                            .into_iter()
                            .map(IdRef::try_from)
                            .collect::<Result<_, _>>()
                            .map_err(|e| EditorError::BadRequest(e.to_string()))?;
                        ExtensionValue::Maintained(RawExtension {
                            version,
                            refs,
                            payload,
                        })
                    }
                };
                self.edit_session_captured(session, stamp, move |s| {
                    s.model.set_extension(key.clone(), value)?;
                    Ok(ResponseBody::Empty)
                })
            }
            Command::ScenePanel { session, selection } => {
                self.with_session_captured(session, |s| {
                    Ok(ResponseBody::Scene {
                        data: serde_json::json!(crate::scene_panel::panel(s, selection.as_ref())?),
                    })
                })
            }
            Command::SceneApply {
                session,
                if_rev,
                change,
            } => {
                let cmd = self.with_session(session, |s| {
                    s.check_revision(Some(if_rev))?;
                    crate::scene_panel::command(session, s, if_rev, change)
                })?;
                self.dispatch(cmd, stamp, attachments, payload)
            }
            Command::SceneAsset {
                session,
                model,
                if_rev,
            } => {
                let held = self.with_session_captured(session, |s| {
                    crate::scene_panel::asset(s, &model, if_rev)
                })?;
                let bytes = held.value.to_clm_bytes()?;
                let value = ResponseBody::ModelExport {
                    format: ModelFormat::Clm,
                    byte_length: bytes.len() as u64,
                    sha256: crate::lifecycle::sha256(&bytes),
                };
                *payload = Some(Payload {
                    content_type: "application/octet-stream",
                    bytes,
                });
                Ok(Captured {
                    value,
                    rev: held.rev,
                })
            }
            Command::SceneSet {
                session,
                if_rev,
                layout,
            } => self.edit_session_captured(session, stamp, |s| {
                s.check_revision(Some(if_rev))?;
                crate::casts::set(s, layout)
            }),
            Command::CastGet { session } => self.with_session_captured(session, |s| {
                let (p, id) = s.placed.as_ref().ok_or_else(|| {
                    EditorError::BadTarget("save as a Project to use casts".into())
                })?;
                p.casts(id, None)
            }),
            Command::CastUpdate { session, update } => {
                let response = self.with_session_captured(session, |s| {
                    s.writable()?;
                    let (p, id) = s.placed.as_ref().ok_or_else(|| {
                        EditorError::BadTarget("save as a Project to use casts".into())
                    })?;
                    p.casts(id, Some(update))
                })?;
                self.notify(Event::CastsChanged { session });
                Ok(response)
            }
            Command::HumanoidMap {
                session,
                control,
                param,
                stops,
                nonstandard,
            } => self.edit_session_captured(session, stamp, |s| {
                official::humanoid_map(&mut s.model, &control, &param, stops, nonstandard)
            }),
            Command::HumanoidUnmap { session, control } => {
                self.edit_session_captured(session, stamp, |s| {
                    official::humanoid_unmap(&mut s.model, &control)
                })
            }
            Command::HumanoidMarkZone {
                session,
                zone,
                nodes,
                nonstandard,
            } => self.edit_session_captured(session, stamp, |s| {
                official::humanoid_mark_zone(&mut s.model, &zone, &nodes, nonstandard)
            }),
            Command::HumanoidUnmarkZone { session, zone } => {
                self.edit_session_captured(session, stamp, |s| {
                    official::humanoid_unmark_zone(&mut s.model, &zone)
                })
            }
            Command::HumanoidMarkLandmark {
                session,
                landmark,
                part,
                vertex,
                nonstandard,
            } => self.edit_session_captured(session, stamp, |s| {
                official::humanoid_mark_landmark(
                    &mut s.model,
                    &landmark,
                    &part,
                    vertex,
                    nonstandard,
                )
            }),
            Command::HumanoidUnmarkLandmark { session, landmark } => {
                self.edit_session_captured(session, stamp, |s| {
                    official::humanoid_unmark_landmark(&mut s.model, &landmark)
                })
            }
            Command::ExpressionSet {
                session,
                group,
                name,
                settings,
                nonstandard,
            } => self.edit_session_captured(session, stamp, |s| {
                official::expression_set(&mut s.model, group, &name, settings, nonstandard)
            }),
            Command::ExpressionDelete {
                session,
                group,
                name,
            } => self.edit_session_captured(session, stamp, |s| {
                official::expression_delete(&mut s.model, group, &name)
            }),
            Command::VisemeAddStandard { session, replace } => {
                self.edit_session_captured(session, stamp, |s| {
                    official::viseme_add_standard(&mut s.model, replace)
                })
            }
            Command::ClipSet { session, clip } => self
                .edit_session_captured(session, stamp, |s| official::clip_set(&mut s.model, &clip)),
            Command::ClipRemove { session, name } => {
                self.edit_session_captured(session, stamp, |s| {
                    official::clip_remove(&mut s.model, &name)
                })
            }
            command @ (Command::TuningGet { .. }
            | Command::TuningUpdate { .. }
            | Command::TuningPreview { .. }) => self.tuning(command, stamp, payload),
            Command::ExtensionDelete { session, key } => {
                self.edit_session_captured(session, stamp, move |s| {
                    s.model.delete_extension(&key)?;
                    Ok(ResponseBody::Empty)
                })
            }
            Command::ExtensionGet { session, key } => {
                let captured = self.with_session_captured(session, |s| {
                    s.model
                        .extensions()
                        .get(&key)
                        .map(|value| (extension_value_info(value), value.bytes().cloned()))
                        .ok_or_else(|| EditorError::NoExtension(key.to_string()))
                })?;
                let (info, bytes) = captured.value;
                if let Some(bytes) = bytes {
                    *payload = Some(Payload {
                        content_type: "application/octet-stream",
                        bytes: bytes.to_vec(),
                    });
                }
                Ok(Captured {
                    value: ResponseBody::Extension { key, value: info },
                    rev: captured.rev,
                })
            }
            Command::ImportJson {
                session,
                parent,
                if_rev,
                textures,
            } => self.import_structure(session, stamp, parent, if_rev, textures, attachments),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn run_preview(
        &self,
        session: SessionId,
        options: &PreviewOptions,
        payload: &mut Option<Payload>,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        if options.beside.is_some() || !options.poses.is_empty() {
            return self.preview_sheet(session, options, payload);
        }
        if options.tile.is_some() {
            return Err(EditorError::BadRequest(
                "tiles cut a beside preview: name what to set beside".into(),
            ));
        }
        if options.columns.is_some() {
            return Err(EditorError::BadRequest(
                "columns lay out a pose sheet: name the poses".into(),
            ));
        }
        if let Some(version) = options.version {
            let captured =
                self.with_session_captured(session, |s| s.versions.bytes(&s.files, version))?;
            let model = Model::from_clm_bytes(&captured.value.1)?;
            let options = &crate::beside::reframe(&model, options, None)?;
            let still = crate::still::Still::new(&model, options)?;
            let mut puppet = Puppet::new(&model);
            puppet.set_motion_responses_enabled(false);
            *payload = Some(Payload {
                content_type: "image/png",
                bytes: self.render_still(session, &model, &mut puppet, &still)?,
            });
            return Ok(Captured::at(
                ResponseBody::Preview {
                    preview: PreviewInfo {
                        width: still.width,
                        height: still.height,
                        camera: None,
                        panels: Vec::new(),
                        differs: None,
                        outside: crate::still::kept_outside(&model, &puppet, options),
                    },
                },
                captured.rev.unwrap_or_default(),
            ));
        }
        let handle = self.session(session)?;
        // Cloned (shallow, same identity and generation) so the session lock
        // is not held across the GPU render.
        let (model, mut puppet, rev) = {
            let mut s = self.enter(session, &handle)?;
            let puppet = s.take_preview_puppet()?;
            (s.model.clone(), puppet, s.rev)
        };
        let rendered = crate::beside::reframe(&model, options, None).and_then(|options| {
            let still = crate::still::Still::new(&model, &options)?;
            let png = self.render_still(session, &model, &mut puppet, &still)?;
            let outside = crate::still::kept_outside(&model, &puppet, &options);
            Ok((png, still, outside))
        });

        if let Ok(mut s) = self.enter(session, &handle)
            && s.rev == rev
            && s.puppet.is_none()
        {
            s.puppet = Some(puppet);
            s.pending_preview_pose = None;
        }
        let (png, still, outside) = rendered?;
        *payload = Some(Payload {
            content_type: "image/png",
            bytes: png,
        });
        Ok(Captured::at(
            ResponseBody::Preview {
                preview: PreviewInfo {
                    width: still.width,
                    height: still.height,
                    camera: None,
                    panels: Vec::new(),
                    differs: None,
                    outside,
                },
            },
            rev,
        ))
    }
}

impl Default for Editor {
    fn default() -> Self {
        Self::new()
    }
}

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn check_attachments(cmd: &Command, attachments: &Attachments) -> Result<(), EditorError> {
    let declared: &[Attachment] = cmd.bytes().map_or(&[], |b| b.attachments);
    for name in attachments.names() {
        if !declared.iter().any(|a| a.admits(name)) {
            return Err(EditorError::BadRequest(format!(
                "{} takes no attachment named {name:?}",
                cmd.tag()
            )));
        }
    }
    for a in declared {
        if let Attachment::Fixed(name) = a
            && !attachments.names().contains(name)
        {
            return Err(EditorError::BadRequest(format!(
                "{} needs the attachment {name:?}",
                cmd.tag()
            )));
        }
    }
    Ok(())
}

/// The most bytes of an edit's note.
const MAX_NOTE_BYTES: usize = 280;

/// The stamp as history keeps it: a blank note is none, and a note is one
/// line.
fn checked_stamp(stamp: EditStamp) -> Result<EditStamp, EditorError> {
    let note = stamp
        .note
        .map(|note| note.trim().to_owned())
        .filter(|note| !note.is_empty());
    if let Some(note) = &note
        && (note.len() > MAX_NOTE_BYTES || note.contains(['\n', '\r']))
    {
        return Err(EditorError::BadRequest(format!(
            "an edit's note is one line of at most {MAX_NOTE_BYTES} bytes"
        )));
    }
    Ok(EditStamp {
        author: stamp.author.map(crate::review::author_of).transpose()?,
        note,
    })
}

fn check_attachment_budget(attachments: &Attachments) -> Result<(), EditorError> {
    let requested = attachments.0.values().fold(0u64, |total, bytes| {
        total.saturating_add(bytes.len() as u64)
    });
    let limit = LoadLimits::default().encoded_bytes;
    if requested > limit {
        return Err(EditorError::Limit {
            resource: "encoded_bytes",
            limit,
            requested,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests;

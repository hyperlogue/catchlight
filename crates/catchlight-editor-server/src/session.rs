//! An open session, and the locked reads and edits that publish its revisions.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use catchlight_core::id::{HexSource as _, SeededHex};
use catchlight_core::{Model, ModelNode, ModelParam, ModelTexture, Pose, Puppet};
use catchlight_editor_core::{HistoryLimits, HistoryNavigation, ModelHistory};
use catchlight_editor_protocol::*;

#[cfg(not(target_arch = "wasm32"))]
use crate::PreviewError;
use crate::editor::lock;
use crate::kept::KeptFiles;
use crate::project::{Placed, Standing};
use crate::{Editor, EditorError, review, versions};
use catchlight_project::{Files, ModelId};

#[cfg(test)]
mod history_tests;

/// Fixed, so a given [`SessionId`] always draws the same sequence.
const ID_SEED: u32 = 0x1d5e_ed01;

/// Deterministic so a replayed script rebuilds a byte-identical model;
/// per-session so two open sessions do not mint the same Ids for the same
/// edits. The seed is drawn through a `SeededHex` so consecutive session ids
/// land far apart in the sequence rather than one Weyl step apart.
fn session_hex(id: SessionId) -> SeededHex {
    SeededHex::new(SeededHex::new(ID_SEED ^ id.0 as u32).next_bits())
}

pub struct Session {
    pub(crate) model: Model,
    pub(crate) renamed: Option<(NodeId, NodeId)>,
    pub(crate) hex: SeededHex,
    pub(crate) title: String,
    /// Opaque storage key of the Project this session is kept in, or of
    /// the `.clm` it shows.
    pub(crate) file: Option<String>,
    /// The Project the model is kept in, saved as it is edited, and the
    /// model's id there.
    pub(crate) placed: Option<(Arc<Placed>, ModelId)>,
    /// Why the session takes no edits, when it is not for `viewing`.
    pub(crate) read_only: Option<ReadOnly>,
    /// What its review, versions and character job are kept in.
    pub(crate) files: KeptFiles,
    pub(crate) rev: u64,
    /// Each entry keeps who made it and why.
    pub(crate) history: ModelHistory<EditStamp>,
    /// The files as they were when the session last left each history
    /// entry, so going back to one brings its tuning back with its model.
    pub(crate) files_at: BTreeMap<u64, Files>,
    /// Set while holding this handle before removing it from the registry.
    pub(crate) closed: bool,
    pub(crate) puppet: Option<Puppet>,
    /// Carries the preview pose across navigation, and while a renderer owns
    /// the Puppet outside the session lock.
    pub(crate) pending_preview_pose: Option<Pose>,
    pub(crate) presence: Option<Presence>,
    pub(crate) review: review::ReviewState,
    pub(crate) review_keeping: review::ReviewKeeping,
    pub(crate) versions: versions::Versions,
    /// Set on a read-only session showing a saved version.
    pub(crate) viewing: Option<VersionViewing>,
    /// Held by a save that gives the session a new Project, so two such
    /// saves of one session do not race; edits never take it. Take it
    /// before the session's lock, never while holding it.
    pub(crate) saving: Arc<Mutex<()>>,
}

impl Session {
    pub(crate) fn new(id: SessionId, model: Model, title: String, file: Option<String>) -> Self {
        let history = ModelHistory::new(model.clone(), HistoryLimits::default());
        Self {
            model,
            renamed: None,
            hex: session_hex(id),
            title,
            file,
            files: KeptFiles::default(),
            placed: None,
            read_only: None,
            rev: 0,
            history,
            files_at: BTreeMap::new(),
            closed: false,
            puppet: None,
            pending_preview_pose: None,
            presence: None,
            review: review::ReviewState::default(),
            review_keeping: review::ReviewKeeping::default(),
            versions: versions::Versions::default(),
            viewing: None,
            saving: Arc::default(),
        }
    }

    pub(crate) fn writable(&self) -> Result<(), EditorError> {
        if let Some(viewing) = self.viewing {
            return Err(EditorError::ReadOnly(viewing));
        }
        match &self.read_only {
            Some(ReadOnly::Model) => Err(EditorError::ReadOnlyModel),
            Some(ReadOnly::OpenElsewhere { holder }) => Err(EditorError::OpenElsewhere {
                holder: holder.clone(),
            }),
            None => Ok(()),
        }
    }

    /// Hands the model and its files as they now are to the Project it is
    /// kept in.
    pub(crate) fn hand_to_project(&mut self) {
        self.files.take_changed();
        let rename = self.renamed.take();
        if let Some((placed, id)) = &self.placed {
            placed.changed(
                id,
                catchlight_project::ProjectModel {
                    name: self.title.clone(),
                    model: self.model.clone(),
                    files: self.files.files().clone(),
                },
                self.rev,
                self.history.current(),
                rename,
            );
        }
    }

    /// Hands the model to its Project if its files changed: a review or
    /// version change moves no revision.
    pub(crate) fn hand_files_to_project(&mut self) {
        if self.files.take_changed() {
            self.hand_to_project();
        }
    }

    /// How long its review and versions last, unless what was kept of them
    /// is `unreadable`.
    pub(crate) const fn kept(&self, unreadable: bool) -> Kept {
        if unreadable {
            Kept::Unreadable
        } else if self.placed.is_some() {
            Kept::Stored
        } else {
            Kept::Unsaved
        }
    }

    /// For a thread that followed an edit, which cannot fail on the review's
    /// account: a reopened review finds its targets through the renames it
    /// kept.
    pub(crate) fn keep_review(&mut self) {
        let Self {
            review_keeping,
            files,
            review,
            ..
        } = self;
        let _ = review_keeping.write(files, review);
        self.hand_files_to_project();
    }

    pub(crate) const fn ensure_open(&self, id: SessionId) -> Result<(), EditorError> {
        if self.closed {
            return Err(EditorError::NoSession(id));
        }
        Ok(())
    }

    pub(crate) fn next_revision(&self) -> Result<u64, EditorError> {
        self.rev
            .checked_add(1)
            .ok_or(EditorError::RevisionExhausted)
    }

    pub(crate) fn check_revision(&self, expected: Option<u64>) -> Result<(), EditorError> {
        if expected.is_some_and(|expected| expected != self.rev) {
            return Err(EditorError::RevisionConflict);
        }
        Ok(())
    }

    /// `id: None` draws a free Id; the charset was validated at decode.
    pub(crate) fn add_node(
        &mut self,
        parent: &NodeId,
        id: Option<NodeId>,
        node: ModelNode,
    ) -> Result<NodeId, EditorError> {
        let Self { model, hex, .. } = self;
        match id {
            Some(id) => {
                model.add_node_with_id(id.clone(), parent, node)?;
                Ok(id)
            }
            None => Ok(model.add_node(parent, node, hex)?),
        }
    }

    pub(crate) fn add_param(
        &mut self,
        id: Option<ParamId>,
        param: ModelParam,
    ) -> Result<ParamId, EditorError> {
        let Self { model, hex, .. } = self;
        match id {
            Some(id) => {
                model.add_param_with_id(id.clone(), param)?;
                Ok(id)
            }
            None => Ok(model.add_param(param, hex)?),
        }
    }

    pub(crate) fn add_texture(
        &mut self,
        part: &NodeId,
        id: Option<TexId>,
        texture: ModelTexture,
    ) -> Result<(TexId, Vec<TexId>), EditorError> {
        let dropped = self
            .model
            .texture_dropped_by_repointing(part, None)
            .into_iter()
            .collect();
        let Self { model, hex, .. } = self;
        let id = match id {
            Some(id) => {
                model.add_texture_with_id(id.clone(), part, texture)?;
                id
            }
            None => model.add_texture(part, texture, hex)?,
        };
        Ok((id, dropped))
    }

    pub(crate) fn slot_add_generated(&mut self, node: &NodeId) -> Result<SlotId, EditorError> {
        let Self { model, hex, .. } = self;
        Ok(model.slot_add_generated(node, hex)?)
    }

    pub(crate) fn duplicate_subtree(
        &mut self,
        node: &NodeId,
        root: Option<NodeId>,
    ) -> Result<NodeId, EditorError> {
        let Self { model, hex, .. } = self;
        Ok(model.duplicate_subtree_as(node, root, hex)?)
    }

    pub(crate) fn status(&self) -> SessionStatus {
        let (undo_steps, redo_steps) = self.history.depths();
        let standing = match &self.placed {
            Some((placed, _)) => placed.standing(),
            None if self.rev == 0 => Standing::Saved,
            None => Standing::Unsaved,
        };
        SessionStatus {
            rev: self.rev,
            title: self.title.clone(),
            file: self.file.clone(),
            dirty: standing != Standing::Saved,
            undo_steps,
            redo_steps,
            viewing: self.viewing,
            read_only_why: self.read_only.clone(),
            save_problem: match standing {
                Standing::Failed(why) => Some(why),
                Standing::Saved | Standing::Unsaved => None,
            },
        }
    }

    /// The session moved to another history entry: `left` is the one it
    /// left, which keeps the files as they are now, and the tuning of the
    /// entry it moved to comes back.
    fn tuning_follows_history(&mut self, left: u64) -> std::io::Result<()> {
        self.files_at.insert(left, self.files.files().clone());
        if let Some(files) = self.files_at.get(&self.history.current()) {
            let files = files.clone();
            self.files.install_tuning(&files)?;
        }
        self.forget_dropped_entries();
        Ok(())
    }

    fn forget_dropped_entries(&mut self) {
        let history = &self.history;
        self.files_at
            .retain(|entry, _| history.model_at(*entry).is_ok());
    }

    pub(crate) fn puppet(&mut self) -> (&Model, &mut Puppet) {
        // Destructured so the model and the puppet are two borrows of two
        // fields rather than one of the session.
        let Self {
            model,
            puppet,
            pending_preview_pose,
            ..
        } = self;
        let puppet = puppet.get_or_insert_with(|| {
            let mut built = Puppet::new(model);
            // Disabling motion responses keeps the authoring preview
            // deterministic and lets response-driven params be posed by hand.
            built.set_motion_responses_enabled(false);
            if let Some(pose) = pending_preview_pose.take() {
                built.apply_pose(&pose);
            }
            built
        });
        puppet.sync(model);
        (model, puppet)
    }

    /// A renderer may hold the runtime after releasing the session lock.
    /// Retain its pose so navigation can rebuild without awaiting the render.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn take_preview_puppet(&mut self) -> Result<Puppet, EditorError> {
        self.puppet();
        let puppet = self.puppet.take().ok_or(PreviewError::PuppetBuild)?;
        self.pending_preview_pose = Some(puppet.pose());
        Ok(puppet)
    }
}

/// What a session says of itself beside its model, as of one revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionStatus {
    pub rev: u64,
    pub title: String,
    /// The storage key it was opened from or last saved to.
    pub file: Option<String>,
    pub dirty: bool,
    pub undo_steps: usize,
    pub redo_steps: usize,
    /// Set on a read-only session showing a saved version.
    pub viewing: Option<VersionViewing>,
    /// Why the session takes no edits, when it is not for `viewing`.
    pub read_only_why: Option<ReadOnly>,
    /// Why the last save to its Project failed; it is tried again.
    pub save_problem: Option<String>,
}

impl SessionStatus {
    #[must_use]
    pub const fn read_only(&self) -> bool {
        self.viewing.is_some() || self.read_only_why.is_some()
    }
}

/// A result stamped while its addressed session is still locked. Never recover
/// this revision by looking up the session after running callbacks or IO.
#[derive(Debug)]
pub struct Captured<T> {
    pub(crate) value: T,
    pub(crate) rev: Option<u64>,
}

impl<T> Captured<T> {
    pub(crate) const fn at(value: T, rev: u64) -> Self {
        Self {
            value,
            rev: Some(rev),
        }
    }

    pub(crate) const fn unscoped(value: T) -> Self {
        Self { value, rev: None }
    }
}

impl Editor {
    pub(crate) fn session(&self, id: SessionId) -> Result<Arc<Mutex<Session>>, EditorError> {
        let handle = lock(&self.sessions).get(&id).cloned();
        handle.ok_or_else(|| {
            if lock(&self.poisoned).contains(&id) {
                EditorError::SessionPoisoned(id)
            } else {
                EditorError::NoSession(id)
            }
        })
    }

    /// The open session, locked. A panic while it was locked may have left
    /// its model half-edited, so a poisoned one is closed for good instead.
    /// Never call this holding the registry lock.
    pub(crate) fn enter<'a>(
        &self,
        id: SessionId,
        handle: &'a Mutex<Session>,
    ) -> Result<MutexGuard<'a, Session>, EditorError> {
        match handle.lock() {
            Ok(session) => {
                session.ensure_open(id)?;
                Ok(session)
            }
            Err(poisoned) => {
                poisoned.into_inner().closed = true;
                lock(&self.poisoned).insert(id);
                if lock(&self.sessions).remove(&id).is_some() {
                    tracing::error!("closed session {} after an edit panicked", id.0);
                    self.notify_sessions();
                }
                Err(EditorError::SessionPoisoned(id))
            }
        }
    }

    /// The session's save queue; see [`Session::saving`].
    pub(crate) fn save_queue(&self, id: SessionId) -> Result<Arc<Mutex<()>>, EditorError> {
        self.with_session(id, |s| Ok(s.saving.clone()))
    }

    pub(crate) fn with_session<R>(
        &self,
        id: SessionId,
        f: impl FnOnce(&mut Session) -> Result<R, EditorError>,
    ) -> Result<R, EditorError> {
        self.with_session_captured(id, f)
            .map(|captured| captured.value)
    }

    pub(crate) fn with_session_captured<R>(
        &self,
        id: SessionId,
        f: impl FnOnce(&mut Session) -> Result<R, EditorError>,
    ) -> Result<Captured<R>, EditorError> {
        let handle = self.session(id)?;
        let mut session = self.enter(id, &handle)?;
        let rev = session.rev;
        let result = f(&mut session);
        debug_assert_eq!(session.rev, rev, "read helper published a model edit");
        result.map(|value| Captured::at(value, rev))
    }

    #[cfg(test)]
    pub(crate) fn edit_session<R>(
        &self,
        id: SessionId,
        f: impl FnOnce(&mut Session) -> Result<R, EditorError>,
    ) -> Result<R, EditorError> {
        self.edit_session_captured(id, &EditStamp::NONE, f)
            .map(|captured| captured.value)
    }

    /// The single publication seam for authored edits; callbacks run only
    /// after unlocking. A failed or no-op edit restores the original model/rev.
    /// History keeps `stamp` with the edit.
    pub(crate) fn edit_session_captured<R>(
        &self,
        id: SessionId,
        stamp: &EditStamp,
        f: impl FnOnce(&mut Session) -> Result<R, EditorError>,
    ) -> Result<Captured<R>, EditorError> {
        let handle = self.session(id)?;
        let (result, moved, reviewed) = {
            let mut session = self.enter(id, &handle)?;
            session.writable()?;
            let before = session.rev;
            let snapshot = session.model.clone();
            let files_before = session.files.files().clone();
            let missing = session.review.missing(&session.model);
            let published = f(&mut session).and_then(|value| {
                // A tuning update can change the tuning and not the model.
                if snapshot.authored_eq(&session.model)?
                    && session.files.same_tuning(&files_before)?
                {
                    return Ok((value, None));
                }
                let next = before
                    .checked_add(1)
                    .ok_or(EditorError::RevisionExhausted)?;
                let model = session.model.clone();
                let left = session.history.current();
                session.history.record(model, next, stamp.clone())?;
                session.files_at.insert(left, files_before.clone());
                session.forget_dropped_entries();
                Ok((value, Some(next)))
            });
            let result = match published {
                Ok((value, Some(next))) => {
                    session.rev = next;
                    Ok(Captured::at(value, next))
                }
                Ok((value, None)) => {
                    session.model = snapshot;
                    session.rev = before;
                    Ok(Captured::at(value, before))
                }
                Err(e) => {
                    session.model = snapshot;
                    session.files.replace(files_before);
                    session.rev = before;
                    Err(e)
                }
            };
            let moved = (session.rev != before).then_some(session.rev);
            if moved.is_some() {
                session.hand_to_project();
            }
            session.renamed = None;
            let reviewed =
                session.review.take_touched() || missing != session.review.missing(&session.model);
            session.keep_review();
            (result, moved, reviewed)
        };
        if let Some(rev) = moved {
            self.notify_model_changed(id, rev, stamp);
        }
        if reviewed {
            self.notify(Event::ReviewChanged { session: id });
        }
        result
    }

    pub(crate) fn navigate_history(
        &self,
        id: SessionId,
        if_rev: u64,
        action: HistoryNavigation,
        stamp: &EditStamp,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        let handle = self.session(id)?;
        let (captured, changed, reviewed) = {
            let mut session = self.enter(id, &handle)?;
            session.writable()?;
            session.check_revision(Some(if_rev))?;
            let next = session.next_revision()?;
            let missing = session.review.missing(&session.model);
            let left = session.history.current();
            let restored = session.history.navigate(action, next)?;
            let changed = restored.is_some();
            if let Some(restored) = restored {
                session.tuning_follows_history(left)?;
                session.model.replace_from(&restored);
                session.rev = next;
                if let Some(puppet) = session.puppet.take() {
                    session.pending_preview_pose = Some(puppet.pose());
                }
                session.hand_to_project();
            }
            let Session { review, model, .. } = &mut *session;
            let reviewed = review.follow_model(model) || missing != review.missing(model);
            session.keep_review();
            (
                Captured::at(ResponseBody::Empty, session.rev),
                changed,
                reviewed,
            )
        };
        if changed {
            self.notify_model_changed(id, captured.rev.unwrap_or(if_rev), stamp);
        }
        if reviewed {
            self.notify(Event::ReviewChanged { session: id });
        }
        Ok(captured)
    }
}

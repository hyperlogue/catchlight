//! The editing modes, one per replica: arrange, mesh and record.
//!
//! Arrange poses and moves nodes. Mesh edits one part's mesh over its
//! artwork as a draft that becomes one edit when applied ([`mesh`]). Record
//! writes binding keypoints at the pose, each gesture one edit ([`record`]).
//! Every mode but arrange holds the pose. The guard ([`guard`]) asks before
//! anything would drop unapplied mesh changes; record mode holds nothing
//! unapplied.

mod guard;
pub mod mesh;
pub mod record;
pub mod workspace;

use catchlight_editor_protocol::{ErrorCode, SessionId, SlotId};

use crate::panels::versions::VIEWING_HOLDS;
use crate::{NoticeLevel, Refusal, Replica, Workbench};

pub use guard::Guarded;
pub use mesh::{Generate, MeshMode, MeshTool};
pub use record::{RecordMode, RecordTarget, RecordTool};

/// What a replica's viewport edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Mode {
    /// Posing, picking and moving nodes.
    #[default]
    Arrange,
    /// One part's mesh over its artwork.
    Mesh,
    /// Recording poses into bindings.
    Record,
}

/// A replica's mode with that mode's own data.
#[derive(Debug)]
pub enum ModeState {
    Arrange {
        /// The slots the last applied mesh emptied, which need reassigning.
        emptied: Vec<SlotId>,
    },
    Mesh(Box<MeshMode>),
    Record(Box<RecordMode>),
}

impl Default for ModeState {
    fn default() -> Self {
        Self::Arrange {
            emptied: Vec::new(),
        }
    }
}

impl ModeState {
    const fn mode(&self) -> Mode {
        match self {
            Self::Arrange { .. } => Mode::Arrange,
            Self::Mesh(_) => Mode::Mesh,
            Self::Record(_) => Mode::Record,
        }
    }
}

impl Replica {
    #[must_use]
    pub const fn mode(&self) -> Mode {
        self.mode.mode()
    }

    /// Mesh mode's draft and tools; `None` in other modes.
    #[must_use]
    pub fn mesh(&self) -> Option<&MeshMode> {
        match &self.mode {
            ModeState::Mesh(mesh) => Some(mesh),
            _ => None,
        }
    }

    pub(crate) fn mesh_mut(&mut self) -> Option<&mut MeshMode> {
        match &mut self.mode {
            ModeState::Mesh(mesh) => Some(mesh),
            _ => None,
        }
    }

    /// The slots the last applied mesh emptied, until another mode is
    /// entered.
    #[must_use]
    pub fn emptied_slots(&self) -> &[SlotId] {
        match &self.mode {
            ModeState::Arrange { emptied } => emptied,
            _ => &[],
        }
    }

    /// Whether an undo request has anything to undo: the draft's history in
    /// mesh mode, the session's otherwise.
    #[must_use]
    pub fn can_undo(&self) -> bool {
        self.mesh().map_or_else(
            || self.undo_steps() > 0,
            |mesh| mesh.can_undo() && !mesh.stale(),
        )
    }

    #[must_use]
    pub fn can_redo(&self) -> bool {
        self.mesh().map_or_else(
            || self.redo_steps() > 0,
            |mesh| mesh.can_redo() && !mesh.stale(),
        )
    }

    /// Changes to arrange or record from either, or leaves mesh mode,
    /// dropping its draft. Mesh mode is entered by [`Self::enter_mesh`].
    fn switch_mode(&mut self, next: Mode) {
        debug_assert_ne!(next, Mode::Mesh);
        if self.mode() == next {
            return;
        }
        self.cancel_gesture();
        self.with_scene(|scene| scene.preview = None);
        let previous = std::mem::replace(
            &mut self.mode,
            match next {
                Mode::Record => ModeState::Record(Box::default()),
                Mode::Arrange | Mode::Mesh => ModeState::default(),
            },
        );
        if let ModeState::Mesh(mesh) = previous {
            self.restore_arrange(mesh.into_stash());
        }
        let editing = next != Mode::Arrange;
        self.with_scene(|scene| scene.view_mut().set_editing(editing));
        self.sync_gizmo();
        self.changed();
    }

    /// Back to arrange mode with the slots an applied mesh emptied.
    pub(crate) fn leave_mesh(&mut self, emptied: Vec<SlotId>) {
        self.switch_mode(Mode::Arrange);
        if let ModeState::Arrange { emptied: held } = &mut self.mode {
            *held = emptied;
        }
    }
}

impl Workbench {
    pub(crate) fn editing(&mut self, session: SessionId) -> Result<&mut Replica, Refusal> {
        self.replica_mut(session).ok_or_else(|| {
            Refusal::new(
                ErrorCode::NoSession,
                format!("session {} is not open in the workbench", session.0),
            )
        })
    }

    /// Changes the session's mode, cancelling any gesture. Leaving a mesh
    /// draft with unapplied changes asks first ([`Self::guard`]); then the
    /// mode changes once the person answers. Entering mesh mode needs the
    /// selection to be a part with artwork, and is refused with a notice
    /// otherwise.
    pub fn set_mode(&mut self, session: SessionId, mode: Mode) -> Result<(), Refusal> {
        let replica = self.editing(session)?;
        replica.cancel_gesture();
        if replica.mode() == mode {
            return Ok(());
        }
        if mode != Mode::Arrange && replica.viewing_version() {
            return Err(Refusal::new(ErrorCode::ReadOnly, VIEWING_HOLDS));
        }
        if !self.guard(Guarded::Mode { session, mode })? {
            return Ok(());
        }
        self.enter_mode(session, mode)
    }

    /// M: into mesh mode, or out of it to arrange.
    pub fn toggle_mesh(&mut self, session: SessionId) -> Result<(), Refusal> {
        let next = if self.editing(session)?.mode() == Mode::Mesh {
            Mode::Arrange
        } else {
            Mode::Mesh
        };
        self.set_mode(session, next)
    }

    /// The mode change itself, after the guard has let it through.
    pub(crate) fn enter_mode(&mut self, session: SessionId, mode: Mode) -> Result<(), Refusal> {
        let replica = self.editing(session)?;
        if mode != Mode::Mesh {
            replica.switch_mode(mode);
            self.follow_mode();
            return Ok(());
        }
        if replica.mode() == Mode::Mesh {
            return Ok(());
        }
        let entered = replica.enter_mesh().inspect_err(|refusal| {
            self.notify(NoticeLevel::Error, Some(session), refusal.message.clone());
        });
        self.follow_mode();
        entered
    }
}

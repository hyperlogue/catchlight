//! The native Editor's behaviour, with no UI toolkit in it.
//!
//! One [`Workbench`] lives on the UI thread and is driven by method calls.
//! Three other kinds of thread reach it, each through one narrow door:
//!
//! - a render thread shares each replica's [`Scene`] through a
//!   [`SceneHandle`];
//! - job threads run slow host commands and send their outcome back through
//!   the inbox;
//! - door threads (agents over HTTP) call the editor host on their own, and
//!   the workbench hears of their edits through the host's events, which
//!   arrive in the same inbox.
//!
//! [`Workbench::pump`] drains the inbox on the UI thread. Quick commands are
//! [`Editor::handle`](catchlight_editor_server::Editor::handle) called on the
//! UI thread, followed at once by a pump, so the workbench's own edit is
//! installed by the same path as an agent's before the method returns.

mod changes;
pub mod chrome;
mod clock;
mod door;
mod host;
mod inbox;
mod jobs;
mod modes;
mod notices;
mod overlay;
pub mod palette;
pub mod panels;
mod presence;
mod prompts;
mod quit;
mod replica;
pub mod room;
mod scene;
mod tools;
mod workbench;

pub use catchlight_editor_view::room::clip_play::{ClipAt, Played};
pub use clock::{Clock, SystemClock};
pub use door::{Door, DoorOptions, hand_over_to};
pub use host::{Grants, native_host};
pub use inbox::Waker;
pub use jobs::{Job, JobId, JobKind};
pub use modes::{
    Generate, Guarded, MeshMode, MeshTool, Mode, RecordMode, RecordTarget, RecordTool, mesh,
    record, workspace,
};
pub use notices::{Notice, NoticeId, NoticeLevel};
pub use overlay::{
    Backdrop, Background, Color, Content, Look, OverlayStyle, Primitive, Stroke, overlay,
};
pub use presence::POSE_INTERVAL;
pub use prompts::{Answer, AnswerError, Prompt, PromptId, PromptKind};
pub use replica::Replica;
pub use scene::{FrameResults, NudgeMarks, Pane, Panes, PixelRect, Scene, SceneHandle, TimeLink};
pub use tools::camera;
pub use tools::gizmo::{self, Corner, Gizmo, GizmoLayout, Handle, VertexHandles, VertexLayout};
pub use tools::vertices::{self, Dot, MeshLayout, MeshOverlay};
pub use tools::{
    Button, Cursor, GestureKind, Key, KeyEvent, Modifiers, PointerEvent, Tool, WheelEvent,
    WheelUnit,
};
pub use workbench::{Done, Refusal, Tab, Workbench, document_name};

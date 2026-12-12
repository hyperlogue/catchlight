//! `session`: open, fork, list, pick and close sessions.

use catchlight_editor_protocol::{Command, SessionId, SessionSource};
use clap::Subcommand;
use serde_json::json;

use crate::args::absolute;
use crate::route::{Call, Route};

#[derive(Subcommand)]
pub enum SessionCmd {
    /// Start a new empty model.
    New {
        #[arg(long)]
        name: Option<String>,
        /// Initialize from a complete local CLM in one request.
        #[arg(long)]
        clm: Option<String>,
    },
    /// Fork the captured model into a clean session with independent history.
    Fork {
        #[arg(long)]
        name: Option<String>,
    },
    /// Open a `.clp` project to edit it, or a `.clm` model to look at it.
    ///
    /// A `.clm` session takes no edits: `session fork` it, then `save` the
    /// fork as a `.clp`. A project another program has open to write opens
    /// read-only too.
    Open {
        path: String,
        /// Write a project whatever else has it open: for a lock that
        /// nothing will let go of. Of two programs that both write, one
        /// has its saves refused.
        #[arg(long)]
        unlocked: bool,
    },
    /// List open sessions.
    List,
    /// Remember a session as the default for later commands.
    Use { id: u64 },
    /// Close a session, saving its project first.
    Close {
        /// Close even if its project cannot be saved, losing those edits.
        #[arg(long)]
        force: bool,
    },
}

pub fn route(action: &SessionCmd) -> Route<'_> {
    match action {
        SessionCmd::New { name, clm } => Route::plain(move |_| {
            let call = Call::from(Command::SessionNew {
                name: name.clone(),
                source: clm.as_ref().map(|_| SessionSource::Clm {}),
            });
            Ok(match clm {
                Some(path) => call.sibling("files", json!({"model": absolute(path)?})),
                None => call,
            }
            .remembered())
        }),
        SessionCmd::Fork { name } => Route::composed(move |remote| {
            Ok(Call::from(Command::SessionFork {
                session: remote.session,
                if_rev: remote.guard()?,
                name: name.clone(),
            })
            .remembered())
        }),
        SessionCmd::Open { path, unlocked } => Route::plain(move |_| {
            Ok(Call::from(Command::SessionOpen {
                path: path.clone(),
                unlocked: *unlocked,
            })
            .remembered())
        }),
        SessionCmd::List => Route::plain(|_| Ok(Command::SessionList)),
        SessionCmd::Use { id } => Route::Remember(SessionId(*id)),
        SessionCmd::Close { force } => Route::on_session(move |session| Command::SessionClose {
            session,
            force: *force,
        }),
    }
}

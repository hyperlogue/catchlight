//! Quitting: the session host lives in the Editor's process, so whatever
//! has not been saved goes with it unless the person is asked first.

use crate::modes::Guarded;
use crate::prompts::{PromptKind, Then};
use crate::{JobKind, MeshMode, Workbench};

impl Workbench {
    /// The person asked to quit. Asks about each tab's mesh draft with
    /// unapplied changes, then about the changes of a tab kept nowhere, as
    /// closing the tab would, and waits for each Project to hold its edits,
    /// asking about one that will not; [`Self::may_quit`] tells when the
    /// quit may go ahead. Keeping editing, cancelling a save's location, or
    /// a save to a new place or an apply that fails calls the quit off and
    /// withdraws what else it asked. Discarding on
    /// the quit's own questions closes no tab and drops no draft, so a quit
    /// called off leaves them as they were.
    pub fn quit(&mut self) {
        self.quitting = true;
        self.changes.bump();
        let sessions: Vec<_> = self.tabs().iter().map(|tab| tab.session).collect();
        for session in sessions {
            let draft = self.replicas.get(&session).and_then(|replica| {
                replica
                    .mesh()
                    .is_some_and(MeshMode::dirty)
                    .then(|| replica.title().to_owned())
            });
            if let Some(title) = draft {
                self.prompts_mut().ask(
                    PromptKind::MeshDraft {
                        session,
                        title,
                        action: Guarded::Quit(session),
                    },
                    Then::Nothing,
                );
            } else {
                self.quit_tab(session);
            }
        }
    }

    /// A quit was asked and nothing stands in its way: no question about
    /// unsaved work is left, whoever asked it, and no save is running.
    #[must_use]
    pub fn may_quit(&self) -> bool {
        self.quitting
            && !self.prompts().any(|prompt| {
                !matches!(
                    prompt.kind,
                    PromptKind::Panel { .. }
                        | PromptKind::OpenElsewhere { .. }
                        | PromptKind::CharacterLocation { .. }
                )
            })
            && !self.jobs().iter().any(|job| job.kind == JobKind::Save)
    }

    /// Calls a quit off, if one was asked, withdrawing the questions it
    /// asked; those asked by anything else stay.
    pub(crate) fn call_off_quit(&mut self) {
        if !self.quitting {
            return;
        }
        self.quitting = false;
        self.prompts_mut().withdraw(|prompt, then| {
            then == Then::Quit
                || matches!(
                    prompt.kind,
                    PromptKind::MeshDraft {
                        action: Guarded::Quit(_),
                        ..
                    }
                )
        });
        self.changes.bump();
    }
}

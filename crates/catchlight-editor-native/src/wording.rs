//! Wording the workbench does not give yet, copied from the web editor
//! (packages/editor-web/src/editor/CatchlightEditor.tsx and
//! packages/editor-web/src/lib/editing.tsx). Each belongs in the workbench;
//! this module goes once it says them.

use catchlight_editor_protocol::NodeId;
use catchlight_editor_workbench::{Replica, Workbench};

/// The toolbar's save state for the active tab.
#[must_use]
pub fn save_state(workbench: &Workbench) -> &'static str {
    let Some(replica) = workbench.active_replica() else {
        return "No model open";
    };
    if replica
        .mesh()
        .is_some_and(catchlight_editor_workbench::MeshMode::dirty)
    {
        "Mesh draft · not applied"
    } else if replica.dirty() {
        "Unsaved changes"
    } else {
        "All changes saved"
    }
}

/// Whether the toolbar's save-state dot shows unsaved work.
#[must_use]
pub fn unsaved(replica: &Replica) -> bool {
    replica.dirty()
        || replica
            .mesh()
            .is_some_and(catchlight_editor_workbench::MeshMode::dirty)
}

/// The status bar's selection.
#[must_use]
pub fn selection(node: Option<&NodeId>) -> String {
    node.map_or_else(
        || "Nothing selected".to_owned(),
        |node| {
            let id = node.as_str();
            format!("selected {}", id.rsplit('/').next().unwrap_or(id))
        },
    )
}

pub const HINT: &str = "Space + drag to pan · Scroll to zoom";

pub const UNSAVED_TITLE: &str = "Save your changes?";

#[must_use]
pub fn unsaved_text(title: &str) -> String {
    format!("“{title}” has changes that haven’t been saved.")
}

pub const UNSAVED_SAVE: &str = "Save and close";
pub const UNSAVED_KEEP: &str = "Keep editing";
pub const UNSAVED_DISCARD: &str = "Close without saving";

pub const DRAFT_TITLE: &str = "Finish your mesh edit";
pub const DRAFT_TEXT: &str = "Apply your mesh changes before continuing, or discard this draft. \
                              Your artwork and existing poses are preserved when you apply.";
pub const DRAFT_STALE: &str =
    "The model changed while this draft was open. Reload it before applying.";
pub const DRAFT_KEEP: &str = "Keep editing";
pub const DRAFT_DISCARD: &str = "Discard draft";
pub const DRAFT_APPLY: &str = "Apply & continue";

pub const CANCEL: &str = "Cancel";

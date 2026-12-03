//! The model's extensions: viewing, editing as JSON, adding and deleting.
//! Those under the format's own prefix are view-only here.

use catchlight_core::ExtensionKey;
use catchlight_editor_protocol::{
    Command, ErrorCode, ExtensionInfo, ExtensionRef, ExtensionSet, ExtensionValueInfo,
    ResponseBody, SessionId,
};

use crate::panels::official::{no_session, plural};
use crate::replica::Replica;
use crate::workbench::{Refusal, Workbench};

pub const EXTENSIONS_HEADING: &str = "Extensions";
pub const ADD_EXTENSION: &str = "Add extension";
/// The title of the dialog that views or edits one extension.
pub const EXTENSION_TITLE: &str = "Extension";
pub const KEY_LABEL: &str = "Key";
/// What a maintained extension without references shows in their place.
pub const NO_REFERENCES: &str = "No references.";
pub const EXTENSIONS_HINT: &str =
    "Optional data for your tools and pipeline. Stored with the model.";
const KEY_PLACEHOLDER: &str = "editor.notes";
const NEW_VALUE: &str = "{\n  \n}";
const INVALID_JSON: &str = "Enter valid JSON before saving.";
const BAD_KEY: &str = "A key has a dot, such as editor.notes.";
const VIEW_ONLY: &str = "This extension belongs to the format and is view-only here.";

/// The extension open in the editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Editing {
    /// `None` for a new extension, whose key is typed.
    key: Option<ExtensionKey>,
    /// The JSON as it opened, pretty-printed.
    value: String,
    /// Kept as they were; only the payload is edited.
    maintained: Option<(u32, Vec<ExtensionRef>)>,
    read_only: bool,
    problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extensions {
    pub hint: &'static str,
    pub rows: Vec<ExtensionRow>,
    /// The extension open in the editor.
    pub editor: Option<ExtensionEditor>,
}

/// What opening an extension does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opens {
    /// The format's own: shown read-only.
    View,
    Edit,
}

impl Opens {
    /// The label of the button that opens it.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::View => "View",
            Self::Edit => "Edit",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionRow {
    pub key: String,
    /// As in "JSON", "1,024 bytes" or "Version 1, 3 references".
    pub description: String,
    /// `None` when its value is bytes, which cannot be shown as JSON.
    pub opens: Option<Opens>,
    pub can_delete: bool,
    /// The label of the button that deletes it.
    pub delete_label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionEditor {
    /// The key, or empty for a new extension.
    pub key: String,
    /// Typed only for a new extension.
    pub key_editable: bool,
    pub key_placeholder: &'static str,
    pub maintained: Option<MaintainedView>,
    /// "JSON payload" for a maintained value, else "JSON value".
    pub value_label: &'static str,
    /// The text the field starts with; it keeps the person's edits until
    /// they save.
    pub value: String,
    pub read_only: bool,
    /// Why the last save was not sent.
    pub problem: Option<String>,
    /// "Close" when read-only, else "Cancel".
    pub dismiss_label: &'static str,
    pub save_label: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaintainedView {
    /// As in "Version 1. The editor keeps these references current as the
    /// model changes."
    pub text: String,
    /// Each as in "Param jaw"; empty shows "No references.".
    pub refs: Vec<String>,
}

fn group_thousands(n: u32) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn describe(value: &ExtensionValueInfo) -> String {
    match value {
        ExtensionValueInfo::Json { .. } => "JSON".to_owned(),
        ExtensionValueInfo::Bytes { size, .. } => format!("{} bytes", group_thousands(*size)),
        ExtensionValueInfo::Maintained {
            version,
            refs,
            size,
            ..
        } => {
            let refs = plural(refs.len(), "reference");
            match size {
                None => format!("Version {version}, {refs}"),
                Some(size) => {
                    format!(
                        "Version {version}, {refs}, {} bytes",
                        group_thousands(*size)
                    )
                }
            }
        }
    }
}

/// One reference of a maintained extension, for a person.
#[must_use]
pub fn describe_ref(r: &ExtensionRef) -> String {
    match r {
        ExtensionRef::Node(node) => format!("Node {node}"),
        ExtensionRef::Param(param) => format!("Param {param}"),
        ExtensionRef::Texture(texture) => format!("Texture {texture}"),
        ExtensionRef::Slot((node, slot)) => format!("Vertex slot {slot} on {node}"),
        ExtensionRef::Removed(inner) => format!("Removed: {}", describe_ref(inner)),
    }
}

/// The value as JSON to edit, when it has one.
const fn payload(value: &ExtensionValueInfo) -> Option<&serde_json::Value> {
    match value {
        ExtensionValueInfo::Json { value } => Some(value),
        ExtensionValueInfo::Maintained { value, .. } => value.as_ref(),
        ExtensionValueInfo::Bytes { .. } => None,
    }
}

fn extensions(replica: &Replica) -> Vec<ExtensionInfo> {
    let session = replica.session();
    match replica.query(&Command::Extensions { session }).as_deref() {
        Ok(ResponseBody::Extensions { extensions }) => extensions.clone(),
        _ => Vec::new(),
    }
}

pub(super) fn view(replica: &Replica) -> Extensions {
    Extensions {
        hint: EXTENSIONS_HINT,
        rows: extensions(replica)
            .iter()
            .map(|ext| {
                let official = ext.key.is_reserved();
                ExtensionRow {
                    key: ext.key.to_string(),
                    description: describe(&ext.value),
                    opens: payload(&ext.value)
                        .map(|_| if official { Opens::View } else { Opens::Edit }),
                    can_delete: !official,
                    delete_label: format!("Remove {}", ext.key),
                }
            })
            .collect(),
        editor: replica.panels.model.editing.as_ref().map(editor_view),
    }
}

fn editor_view(editing: &Editing) -> ExtensionEditor {
    ExtensionEditor {
        key: editing
            .key
            .as_ref()
            .map_or_else(String::new, ToString::to_string),
        key_editable: editing.key.is_none(),
        key_placeholder: KEY_PLACEHOLDER,
        maintained: editing
            .maintained
            .as_ref()
            .map(|(version, refs)| MaintainedView {
                text: format!(
                    "Version {version}. The editor keeps these references current as the model \
                 changes."
                ),
                refs: refs.iter().map(describe_ref).collect(),
            }),
        value_label: if editing.maintained.is_some() {
            "JSON payload"
        } else {
            "JSON value"
        },
        value: editing.value.clone(),
        read_only: editing.read_only,
        problem: editing.problem.clone(),
        dismiss_label: if editing.read_only { "Close" } else { "Cancel" },
        save_label: (!editing.read_only).then_some("Save extension"),
    }
}

fn refused(message: &str) -> Refusal {
    Refusal::new(ErrorCode::BadRequest, message)
}

impl Replica {
    /// Opens an extension: to view if it is the format's own, else to edit.
    /// `false` when the model lacks it or its value is bytes.
    pub fn open_extension(&mut self, key: &str) -> bool {
        let Some(ext) = extensions(self).into_iter().find(|e| e.key.as_str() == key) else {
            return false;
        };
        let Some(value) = payload(&ext.value) else {
            return false;
        };
        let editing = Editing {
            value: serde_json::to_string_pretty(value).unwrap_or_default(),
            maintained: match ext.value {
                ExtensionValueInfo::Maintained { version, refs, .. } => Some((version, refs)),
                _ => None,
            },
            read_only: ext.key.is_reserved(),
            key: Some(ext.key),
            problem: None,
        };
        self.panels_mut().model.editing = Some(editing);
        true
    }

    /// Opens the editor on a new extension.
    pub fn new_extension(&mut self) {
        self.panels_mut().model.editing = Some(Editing {
            key: None,
            value: NEW_VALUE.to_owned(),
            maintained: None,
            read_only: false,
            problem: None,
        });
    }

    pub fn close_extension(&mut self) {
        self.panels_mut().model.editing = None;
    }

    fn extension_problem(&mut self, problem: &str) -> Refusal {
        if let Some(editing) = self.panels_mut().model.editing.as_mut() {
            editing.problem = Some(problem.to_owned());
        }
        refused(problem)
    }
}

impl Workbench {
    /// Saves the open extension from the text in its field and closes it.
    /// `key` is what was typed for a new extension and is ignored for an
    /// existing one. JSON that does not parse, or a key without a dot, is
    /// shown as the editor's problem and sends nothing.
    pub fn save_extension(
        &mut self,
        session: SessionId,
        key: &str,
        text: &str,
    ) -> Result<(), Refusal> {
        let replica = self
            .replica_mut(session)
            .ok_or_else(|| no_session(session))?;
        let editing = replica
            .panels
            .model
            .editing
            .clone()
            .ok_or_else(|| refused("no extension is open"))?;
        if editing.read_only {
            return Err(refused(VIEW_ONLY));
        }
        let Ok(parsed) = serde_json::from_str::<serde_json::Value>(text) else {
            return Err(replica.extension_problem(INVALID_JSON));
        };
        let key = match editing.key {
            Some(key) => key,
            None => {
                let typed = key.trim();
                let dotted = typed
                    .split_once('.')
                    .is_some_and(|(head, tail)| !head.is_empty() && !tail.is_empty());
                match ExtensionKey::new(typed) {
                    Ok(key) if dotted => key,
                    _ => return Err(replica.extension_problem(BAD_KEY)),
                }
            }
        };
        if let Some(editing) = replica.panels_mut().model.editing.as_mut() {
            editing.problem = None;
        }
        let value = match editing.maintained {
            Some((version, refs)) => ExtensionSet::Maintained {
                version,
                refs,
                value: Some(parsed),
            },
            None => ExtensionSet::Json { value: parsed },
        };
        self.send(Command::ExtensionSet {
            session,
            key,
            value,
        })?;
        if let Some(replica) = self.replica_mut(session) {
            replica.close_extension();
        }
        Ok(())
    }

    /// Deletes an extension that is not the format's own.
    pub fn delete_extension(&mut self, session: SessionId, key: &str) -> Result<(), Refusal> {
        let key = ExtensionKey::new(key).map_err(|e| refused(&e.to_string()))?;
        if key.is_reserved() {
            return Err(refused(VIEW_ONLY));
        }
        self.send(Command::ExtensionDelete { session, key })
            .map(drop)
    }
}

//! What changed between two models, item by item and keyed by Id.
//!
//! The verdict is exact: a diff of two files is empty only when the decoded
//! files are equal, and a difference no item names is still one
//! [`Kind::Model`] change. List order is part of a model (draw order, cache
//! walk order), so reordering differs.
//!
//! Field values are rendered as text. Large arrays and byte payloads render
//! as a count and a digest that is for display only: whether a value changed
//! is always decided on the values themselves.

mod files;
mod person;
mod summary;
mod tuning;

pub use files::{enum_name, files};
pub use tuning::tuning;

/// The line [`Diff::lines`] gives for a [`Kind::Model`] change. Its
/// presence is a bug report, not a normal outcome.
pub const UNRENDERED: &str = "~ (the two files differ in a way this summary does not render)";

/// What sort of item changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Node,
    /// A meshed node's mesh, under the node's Id.
    Mesh,
    /// A motion response node.
    MotionResponse,
    Param,
    Texture,
    /// Keyed by its params, its node and its target.
    Binding,
    /// Keyed by the two parts it joins.
    Weld,
    Animation,
    Expression,
    Viseme,
    /// Any extension's value, those read as animations or expressions too.
    Extension,
    /// A tuning control of a Project's model.
    Tuning,
    /// The models differ in a way no item names.
    Model,
}

impl Kind {
    /// What one of these is called in a sentence.
    #[must_use]
    pub const fn noun(self) -> &'static str {
        match self {
            Self::Node => "node",
            Self::Mesh => "mesh",
            Self::MotionResponse => "motion response",
            Self::Param => "param",
            Self::Texture => "texture",
            Self::Binding => "binding",
            Self::Weld => "weld",
            Self::Animation => "animation",
            Self::Expression => "expression",
            Self::Viseme => "viseme",
            Self::Extension => "extension",
            Self::Tuning => "tuning",
            Self::Model => "model",
        }
    }

    /// The word [`Diff::lines`] names it by: a mesh and a motion response
    /// are fields of their node there.
    const fn word(self) -> &'static str {
        match self {
            Self::Node | Self::Mesh | Self::MotionResponse => "node",
            other => other.noun(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Added,
    Removed,
    Changed,
    /// The items of this kind both sides hold are in another order.
    Reordered,
}

/// One field of an item, as it was and as it is. An added item's fields have
/// no `before`, a removed one's no `after`, and a field only one side of a
/// change has is missing on the other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub kind: Kind,
    /// Its Id, key or name; absent for a reorder and for [`Kind::Model`].
    pub item: Option<String>,
    /// What a person calls it where that is not its key: a node's, param's
    /// or tuning control's name, as the side that still has it names it; a
    /// texture's parts', a binding's node's, and a weld's two parts'.
    pub name: Option<String>,
    pub what: What,
    /// Every field of an added or removed item; the fields that differ of a
    /// changed one, none when its difference has no field of its own.
    pub fields: Vec<Field>,
}

impl Change {
    /// Its item as a line names it: a clip, expression or viseme by its
    /// name in quotes, which may hold spaces.
    fn label(&self) -> String {
        let item = self.item.as_deref().unwrap_or_default();
        match self.kind {
            Kind::Animation | Kind::Expression | Kind::Viseme => format!("{item:?}"),
            _ => item.to_owned(),
        }
    }

    /// Its item as a person reads it: by its name where it has one.
    fn called(&self) -> String {
        match self.name.as_deref() {
            Some(name) if !name.trim().is_empty() => name.to_owned(),
            _ => self.label(),
        }
    }
}

/// The changes from one model to another, in a stable order: by kind, and
/// within a kind added items first, then the rest by key.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Diff {
    pub changes: Vec<Change>,
    /// Extension keys whose every change an animation, expression or viseme
    /// item already names, so a summary leaves their raw value out.
    read: Vec<String>,
}

impl Diff {
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    /// Appends `other`'s changes, such as [`tuning()`]'s to a [`files()`] diff.
    #[must_use]
    pub fn and(mut self, other: Self) -> Self {
        self.changes.extend(other.changes);
        self.read.extend(other.read);
        self
    }

    /// One line per added or removed item and per changed field, as
    /// `catchlight-cli diff` prints them: `+`, `-` or `~`, the kind, the key,
    /// then a field's `before -> after`.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut at = 0;
        while at < self.changes.len() {
            let change = &self.changes[at];
            let word = change.kind.word();
            let key = change.label();
            match change.what {
                What::Added if change.kind == Kind::Extension => {
                    out.push(format!("+ extension {key}: {}", only(change, |f| &f.after)));
                }
                What::Removed if change.kind == Kind::Extension => {
                    out.push(format!(
                        "- extension {key}: {}",
                        only(change, |f| &f.before)
                    ));
                }
                What::Changed if change.kind == Kind::Extension => out.push(format!(
                    "~ extension {key}: {} -> {}",
                    only(change, |f| &f.before),
                    only(change, |f| &f.after)
                )),
                What::Added => out.push(format!("+ {word} {key}")),
                What::Removed => out.push(format!("- {word} {key}")),
                What::Reordered => out.push(format!(
                    "~ order {word}s: the {word}s both files carry are in a different order"
                )),
                What::Changed if change.kind == Kind::Model => out.push(UNRENDERED.to_owned()),
                What::Changed => {
                    // A node's mesh is its own change here but one of the
                    // node's fields in a line, in the node's field order.
                    let mut fields: Vec<(String, &Field)> = Vec::new();
                    while let Some(next) = self.changes.get(at)
                        && next.what == What::Changed
                        && next.kind.word() == word
                        && next.item == change.item
                    {
                        let prefix = if next.kind == Kind::Mesh { "mesh." } else { "" };
                        fields.extend(
                            next.fields
                                .iter()
                                .map(|f| (format!("{prefix}{}", f.name), f)),
                        );
                        at += 1;
                    }
                    if fields.is_empty() {
                        out.push(format!("~ {word} {key} (differs)"));
                    }
                    fields.sort_by(|a, b| {
                        (&a.0, &a.1.before, &a.1.after).cmp(&(&b.0, &b.1.before, &b.1.after))
                    });
                    for (name, field) in fields {
                        out.push(format!(
                            "~ {word} {key} {name}: {} -> {}",
                            or_none(&field.before),
                            or_none(&field.after)
                        ));
                    }
                    continue;
                }
            }
            at += 1;
        }
        out
    }
}

fn or_none(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or(NONE)
}

/// The one rendered value of an extension change.
fn only(change: &Change, side: impl Fn(&Field) -> &Option<String>) -> &str {
    change
        .fields
        .first()
        .map_or(NONE, |field| or_none(side(field)))
}

const NONE: &str = "(none)";

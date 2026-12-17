//! A diff as a few plain lines for a person.

use catchlight_core::extension::Extension as _;
use catchlight_extension_animations::Animations;
use catchlight_extension_expressions::Expressions;

use crate::{Change, Diff, Field, Kind, What};

/// Past this many lines a summary says how many it left out.
const MOST_LINES: usize = 20;
/// Past this many changed fields an item is summed up in one line.
const MOST_FIELDS: usize = 3;

impl Diff {
    /// Lines such as `added expression "smile"` or `hair: motion response
    /// period_s 0.4 → 0.25`, at most twenty. A raw extension value is left
    /// out where its animations, expressions or visemes say what changed.
    #[must_use]
    pub fn summary(&self) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        for change in &self.changes {
            if self.said_by_items(change) {
                continue;
            }
            lines.extend(describe(change));
        }
        if lines.len() > MOST_LINES {
            let more = lines.len() - (MOST_LINES - 1);
            lines.truncate(MOST_LINES - 1);
            lines.push(format!("and {more} more changes"));
        }
        lines
    }

    fn said_by_items(&self, change: &Change) -> bool {
        let Some(key) = change.item.as_deref() else {
            return false;
        };
        if change.kind != Kind::Extension || !self.read.iter().any(|read| read == key) {
            return false;
        }
        let kinds: &[Kind] = match key {
            Animations::KEY => &[Kind::Animation],
            Expressions::KEY => &[Kind::Expression, Kind::Viseme],
            _ => &[],
        };
        self.changes.iter().any(|c| kinds.contains(&c.kind))
    }
}

fn describe(change: &Change) -> Vec<String> {
    let noun = change.kind.noun();
    let item = change.item.as_deref().unwrap_or_default();
    match change.what {
        What::Added => vec![format!("added {noun} {item}")],
        What::Removed => vec![format!("removed {noun} {item}")],
        What::Reordered => vec![format!("reordered the {noun}s")],
        What::Changed if change.kind == Kind::Model => {
            vec!["the models differ in a way no item names".to_owned()]
        }
        What::Changed if change.kind == Kind::Extension => {
            vec![format!("changed extension {item}")]
        }
        What::Changed if change.fields.is_empty() => vec![format!("{item}: {noun} changed")],
        What::Changed if change.fields.len() > MOST_FIELDS => {
            let named: Vec<&str> = change.fields[..MOST_FIELDS]
                .iter()
                .map(|f| f.name.as_str())
                .collect();
            vec![format!(
                "{item}: {noun} {} and {} more changed",
                named.join(", "),
                change.fields.len() - MOST_FIELDS
            )]
        }
        What::Changed => change
            .fields
            .iter()
            .map(|field| format!("{item}: {noun} {}", field_change(field)))
            .collect(),
    }
}

/// `name before → after`, without the digests that tell large values apart.
fn field_change(field: &Field) -> String {
    let show = |value: &Option<String>| {
        value
            .as_deref()
            .map_or_else(|| "(none)".to_owned(), |v| undigested(v).to_owned())
    };
    let (before, after) = (show(&field.before), show(&field.after));
    if before == after {
        format!("{} changed", field.name)
    } else {
        format!("{} {before} → {after}", field.name)
    }
}

/// `8 values, h 0123…` as `8 values`.
fn undigested(value: &str) -> &str {
    match value.rsplit_once(", h ") {
        Some((shown, digest))
            if digest == "(unrenderable)"
                || (digest.len() == 16 && digest.bytes().all(|b| b.is_ascii_hexdigit())) =>
        {
            shown
        }
        _ => value,
    }
}

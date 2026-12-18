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
    /// Lines such as `added expression "smile"` or `Hair: motion period 0.4
    /// → 0.25 s`, at most twenty, naming nodes, params and tuning controls
    /// by their names. A raw extension value is left out where its
    /// animations, expressions or visemes say what changed.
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

    /// [`Self::summary`] of a diff across a rebuild, such as a re-rig,
    /// where most meshes, bindings and textures change at once: one line,
    /// `what` and how many of each kind changed, then each tuning,
    /// expression and viseme change in full, as a person chose those.
    #[must_use]
    pub fn rebuilt_summary(&self, what: &str) -> Vec<String> {
        let chosen = |kind: Kind| matches!(kind, Kind::Tuning | Kind::Expression | Kind::Viseme);
        let mut counts: Vec<(&'static str, usize)> = Vec::new();
        for change in &self.changes {
            if chosen(change.kind) || self.said_by_items(change) {
                continue;
            }
            let noun = match (change.kind, change.what) {
                (Kind::Mesh, _) => "parts' meshes",
                (Kind::Node, What::Added) => "nodes added",
                (Kind::Node, What::Removed) => "nodes removed",
                (Kind::Node, _) => "nodes",
                (Kind::MotionResponse, _) => "motion responses",
                (Kind::Param, _) => "params",
                (Kind::Texture, _) => "textures",
                (Kind::Binding, _) => "bindings",
                (Kind::Weld, _) => "welds",
                (Kind::Animation, _) => "animations",
                (Kind::Extension, _) => "extensions",
                (Kind::Model | Kind::Tuning | Kind::Expression | Kind::Viseme, _) => "other",
            };
            match counts.iter_mut().find(|(n, _)| *n == noun) {
                Some((_, count)) => *count += 1,
                None => counts.push((noun, 1)),
            }
        }
        let counted: Vec<String> = counts
            .iter()
            .map(|(noun, count)| format!("{count} {noun}"))
            .collect();
        let mut lines = vec![if counted.is_empty() {
            format!("{what}, the same as before")
        } else {
            format!("{what}: {}", counted.join(", "))
        }];
        lines.extend(
            self.changes
                .iter()
                .filter(|c| chosen(c.kind))
                .flat_map(describe),
        );
        if lines.len() > MOST_LINES {
            let more = lines.len() - (MOST_LINES - 1);
            lines.truncate(MOST_LINES - 1);
            lines.push(format!("and {more} more changes"));
        }
        lines
    }

    pub(crate) fn said_by_items(&self, change: &Change) -> bool {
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
    let item = change.called();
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
            let named: Vec<String> = change.fields[..MOST_FIELDS]
                .iter()
                .map(|f| plain_field(change.kind, &f.name).0)
                .collect();
            vec![format!(
                "{item}: {}{} and {} more changed",
                what_of(change.kind),
                named.join(", "),
                change.fields.len() - MOST_FIELDS
            )]
        }
        What::Changed => change
            .fields
            .iter()
            .map(|field| {
                format!(
                    "{item}: {}{}",
                    what_of(change.kind),
                    field_change(change.kind, field)
                )
            })
            .collect(),
    }
}

/// The word before a changed field: none for a node, whose name says it.
const fn what_of(kind: Kind) -> &'static str {
    match kind {
        Kind::Node => "",
        Kind::MotionResponse => "motion ",
        Kind::Mesh => "mesh ",
        Kind::Param => "param ",
        Kind::Texture => "texture ",
        Kind::Binding => "binding ",
        Kind::Weld => "weld ",
        Kind::Animation => "animation ",
        Kind::Expression => "expression ",
        Kind::Viseme => "viseme ",
        Kind::Extension => "extension ",
        Kind::Tuning => "tuning ",
        Kind::Model => "model ",
    }
}

/// A node's field as a person says it, with the unit its values are in:
/// `damping_ratio` as `damping`, `period_s` as `period` in seconds,
/// `translation.x` as `translation x`. Other kinds' fields name controls
/// and params by Id, so they stay as they are.
fn plain_field(kind: Kind, name: &str) -> (String, &'static str) {
    if !matches!(kind, Kind::Node | Kind::Mesh | Kind::MotionResponse) {
        return (name.to_owned(), "");
    }
    match (name, name.strip_suffix("_s")) {
        ("damping_ratio", _) => ("damping".to_owned(), ""),
        (_, Some(name)) => (name.replace(['_', '.'], " "), " s"),
        (name, None) => (name.replace(['_', '.'], " "), ""),
    }
}

/// `name before → after`, without the digests that tell large values apart
/// and with numbers to a few figures, as many more as tell the two apart.
fn field_change(kind: Kind, field: &Field) -> String {
    let (name, unit) = plain_field(kind, &field.name);
    let before = field.before.as_deref().map(undigested);
    let after = field.after.as_deref().map(undigested);
    if before != after {
        for extra in 0..=MORE_PLACES {
            let show = |value: Option<&str>| {
                value.map_or_else(|| "(none)".to_owned(), |v| rounded(v, extra))
            };
            let (was, is) = (show(before), show(after));
            if was != is {
                return format!("{name} {was} → {is}{unit}");
            }
        }
    }
    format!("{name} changed")
}

/// How many more places a number may show past its first few, to differ
/// from the other side's.
const MORE_PLACES: usize = 6;

/// A number to two places from 1 up and to two significant figures below
/// it, with `extra` places more; any other value as it is.
pub fn rounded(value: &str, extra: usize) -> String {
    let Ok(number) = value.parse::<f64>() else {
        return value.to_owned();
    };
    if !number.is_finite() || number == 0.0 {
        return value.to_owned();
    }
    let mut places = 2;
    if number.abs() < 1.0 {
        places = 1;
        let mut scaled = number.abs();
        while scaled < 1.0 && places < 20 {
            scaled *= 10.0;
            places += 1;
        }
    }
    let places = places + extra;
    let text = format!("{number:.places$}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".to_owned()
    } else {
        text.to_owned()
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

//! Two Projects' tuning of one model compared control by control.

use catchlight_project::tuning::{Descriptor, TuningSummary, TuningValue};

use crate::{Change, Diff, Field, Kind, What};

/// A control's value is its selection, else its default. A model with no
/// tuning compares as one with no controls.
#[must_use]
pub fn tuning(a: Option<&TuningSummary>, b: Option<&TuningSummary>) -> Diff {
    let empty = TuningSummary::default();
    let (a, b) = (a.unwrap_or(&empty), b.unwrap_or(&empty));
    let mut changes = Vec::new();
    for (id, descriptor) in &b.controls {
        if !a.controls.contains_key(id) {
            changes.push(Change {
                kind: Kind::Tuning,
                item: Some(id.clone()),
                name: Some(descriptor.name.clone()),
                what: What::Added,
                fields: fields(b, id, descriptor)
                    .into_iter()
                    .map(|(name, value)| Field {
                        name: name.to_owned(),
                        before: None,
                        after: Some(value),
                    })
                    .collect(),
            });
        }
    }
    for (id, before) in &a.controls {
        let Some(after) = b.controls.get(id) else {
            changes.push(Change {
                kind: Kind::Tuning,
                item: Some(id.clone()),
                name: Some(before.name.clone()),
                what: What::Removed,
                fields: fields(a, id, before)
                    .into_iter()
                    .map(|(name, value)| Field {
                        name: name.to_owned(),
                        before: Some(value),
                        after: None,
                    })
                    .collect(),
            });
            continue;
        };
        let changed: Vec<Field> = fields(a, id, before)
            .into_iter()
            .zip(fields(b, id, after))
            .filter(|((_, was), (_, is))| was != is)
            .map(|((name, was), (_, is))| Field {
                name: name.to_owned(),
                before: Some(was),
                after: Some(is),
            })
            .collect();
        if !changed.is_empty() {
            changes.push(Change {
                kind: Kind::Tuning,
                item: Some(id.clone()),
                name: Some(after.name.clone()),
                what: What::Changed,
                fields: changed,
            });
        }
    }
    Diff {
        changes,
        read: Vec::new(),
    }
}

/// In the same order for every control, so two lists zip field by field.
fn fields(
    summary: &TuningSummary,
    id: &str,
    descriptor: &Descriptor,
) -> [(&'static str, String); 4] {
    let value = summary
        .selections
        .get(id)
        .cloned()
        .unwrap_or_else(|| descriptor.control.default_value());
    [
        ("value", value_text(&value)),
        ("name", format!("{:?}", descriptor.name)),
        ("description", format!("{:?}", descriptor.description)),
        (
            "control",
            serde_json::to_string(&descriptor.control).unwrap_or_else(|_| "?".to_owned()),
        ),
    ]
}

fn value_text(value: &TuningValue) -> String {
    match value {
        TuningValue::Choice(choice) => format!("{choice:?}"),
        TuningValue::Slider(at) => at.to_string(),
        TuningValue::Grid([x, y]) => format!("[{x}, {y}]"),
    }
}

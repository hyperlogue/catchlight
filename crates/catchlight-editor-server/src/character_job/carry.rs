//! What a re-rig carries from the model it replaces onto the new rig: what
//! was set by hand since the last rig, told from what that rig made, and
//! matched on the new rig by name, never by vertex number.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use catchlight_core::geometry::EvaluatedGeometry;
use catchlight_core::{Model, NodeId, Puppet, SlotId, Vec2};
use catchlight_editor_protocol::{HandEdit, HandEditKind};
use catchlight_extension_expressions::{Expressions, Group, Setting, Target};
use catchlight_extension_humanoid::Humanoid;
use catchlight_extension_humanoid::authoring::{self, ControlNames, MarkKeys};
use catchlight_project::tuning::{self, Control, Sample, TuningDefinition, TuningValue};
use catchlight_project::{ProjectModel, ProjectStore};

/// What a re-rig kept of the edits made by hand, and what it could not.
#[derive(Debug, Default, Clone)]
pub struct Carried {
    pub kept: Vec<HandEdit>,
    pub not_kept: Vec<HandEdit>,
}

impl Carried {
    pub fn kept(&mut self, kind: HandEditKind, target: &str) {
        self.kept.push(hand_edit(kind, target, None));
    }

    pub fn lost(&mut self, kind: HandEditKind, target: &str, why: String) {
        self.not_kept.push(hand_edit(kind, target, Some(why)));
    }
}

fn hand_edit(kind: HandEditKind, target: &str, why: Option<String>) -> HandEdit {
    HandEdit {
        kind,
        target: target.to_owned(),
        edit: Vec::new(),
        over_rig: false,
        why,
    }
}

/// The controls, zones, landmarks, expressions and visemes `before` holds
/// that `made` did not, set on `rigged` where it has what they name.
pub fn extensions(made: &Model, before: &Model, rigged: &mut Model, out: &mut Carried) {
    controls(made, before, rigged, out);
    zones(made, before, rigged, out);
    landmarks(made, before, rigged, out);
    for group in Group::ALL {
        members(made, before, rigged, group, out);
    }
}

fn humanoid(model: &Model) -> Option<&Humanoid> {
    model.extension::<Humanoid>().ok()
}

fn controls(made: &Model, before: &Model, rigged: &mut Model, out: &mut Carried) {
    let (was, now) = (humanoid(made), humanoid(before));
    let names: BTreeSet<String> = [was, now]
        .into_iter()
        .flatten()
        .flat_map(|h| h.mappings().map(|(name, _)| name.to_owned()))
        .collect();
    for name in names {
        let (made_it, held) = (
            was.and_then(|h| h.mapping(&name)),
            now.and_then(|h| h.mapping(&name)),
        );
        if made_it == held {
            continue;
        }
        match held {
            Some(mapping) => {
                match authoring::map(
                    rigged,
                    &name,
                    &mapping.param,
                    Some(mapping.stops),
                    mapping.travel,
                    ControlNames::AllowNonstandard,
                ) {
                    Ok(_) => out.kept(HandEditKind::Control, &name),
                    Err(why) => out.lost(HandEditKind::Control, &name, why.to_string()),
                }
            }
            None => {
                if authoring::unmap(rigged, &name).is_ok() {
                    out.kept(HandEditKind::Control, &name);
                }
            }
        }
    }
}

fn zones(made: &Model, before: &Model, rigged: &mut Model, out: &mut Carried) {
    let (was, now) = (humanoid(made), humanoid(before));
    let names: BTreeSet<String> = [was, now]
        .into_iter()
        .flatten()
        .flat_map(|h| h.zones().map(|(name, _)| name.to_owned()))
        .collect();
    for name in names {
        let (made_it, held) = (
            was.and_then(|h| h.zone(&name)),
            now.and_then(|h| h.zone(&name)),
        );
        if made_it == held {
            continue;
        }
        let Some(nodes) = held else {
            if authoring::unmark_zone(rigged, &name).is_ok() {
                out.kept(HandEditKind::Zone, &name);
            }
            continue;
        };
        let (found, missing): (Vec<NodeId>, Vec<NodeId>) = nodes
            .into_iter()
            .partition(|node| rigged.node(node).is_some());
        let missing: Vec<String> = missing.iter().map(ToString::to_string).collect();
        if found.is_empty() {
            out.lost(
                HandEditKind::Zone,
                &name,
                format!("the new rig has none of its nodes ({})", missing.join(", ")),
            );
            continue;
        }
        match authoring::mark_zone(rigged, &name, &found, MarkKeys::AllowNonstandard) {
            Ok(_) if missing.is_empty() => {
                out.kept(HandEditKind::Zone, &name);
            }
            Ok(_) => out.lost(
                HandEditKind::Zone,
                &name,
                format!(
                    "kept without {}, which the new rig lacks",
                    missing.join(", ")
                ),
            ),
            Err(why) => out.lost(HandEditKind::Zone, &name, why.to_string()),
        }
    }
}

/// Every part's vertices where the rest pose draws them, in world units.
struct Rest(HashMap<NodeId, Vec<Vec2>>);

impl Rest {
    fn of(model: &Model) -> Self {
        let mut puppet = Puppet::new(model);
        puppet.set_motion_responses_enabled(false);
        puppet.tick(model, 0.0);
        let Ok(geometry) = EvaluatedGeometry::new(model, &puppet) else {
            return Self(HashMap::new());
        };
        Self(
            model
                .node_ids()
                .filter_map(|id| {
                    let mesh = geometry.mesh(id).ok()?;
                    Some((
                        id.clone(),
                        mesh.vertices().map(|v| v.world.truncate()).collect(),
                    ))
                })
                .collect(),
        )
    }

    fn vertices(&self, part: &NodeId) -> &[Vec2] {
        self.0.get(part).map_or(&[], Vec::as_slice)
    }

    /// Where `model`'s `slot` on `part` lies at rest.
    fn at(&self, model: &Model, part: &NodeId, slot: &SlotId) -> Option<Vec2> {
        let vertex = model.slot(part, slot)?.vertex()?;
        self.vertices(part).get(vertex as usize).copied()
    }
}

/// How far apart two rest points may be and still be the same place.
const SAME_PLACE: f32 = 1e-3;

fn landmarks(made: &Model, before: &Model, rigged: &mut Model, out: &mut Carried) {
    let (was, now) = (humanoid(made), humanoid(before));
    let names: BTreeSet<String> = [was, now]
        .into_iter()
        .flatten()
        .flat_map(|h| h.landmarks().map(|(name, _)| name.to_owned()))
        .collect();
    if names.is_empty() {
        return;
    }
    let (made_rest, before_rest) = (Rest::of(made), Rest::of(before));
    let mut rigged_rest = None;
    for name in names {
        let place = |h: Option<&Humanoid>, model: &Model, rest: &Rest| {
            let (part, slot) = h?.landmark(&name)?;
            let at = rest.at(model, &part, &slot);
            Some((part, at))
        };
        let made_it = place(was, made, &made_rest);
        let held = place(now, before, &before_rest);
        let same = match (&made_it, &held) {
            (Some((a, at_a)), Some((b, at_b))) => {
                a == b
                    && match (at_a, at_b) {
                        (Some(p), Some(q)) => p.distance(*q) <= SAME_PLACE,
                        (None, None) => true,
                        _ => false,
                    }
            }
            (None, None) => true,
            _ => false,
        };
        if same {
            continue;
        }
        let Some((part, at)) = held else {
            if authoring::unmark_landmark(rigged, &name).is_ok() {
                out.kept(HandEditKind::Landmark, &name);
            }
            continue;
        };
        let Some(at) = at else {
            out.lost(
                HandEditKind::Landmark,
                &name,
                format!("its vertex on {part} was gone"),
            );
            continue;
        };
        let rest = rigged_rest.get_or_insert_with(|| Rest::of(rigged));
        let nearest = rest
            .vertices(&part)
            .iter()
            .enumerate()
            .map(|(i, p)| (i, p.distance(at)))
            .min_by(|a, b| a.1.total_cmp(&b.1));
        let Some((vertex, _)) = nearest else {
            out.lost(
                HandEditKind::Landmark,
                &name,
                format!("the new rig has no part {part}"),
            );
            continue;
        };
        match authoring::mark_landmark_at(
            rigged,
            &name,
            &part,
            vertex as u32,
            MarkKeys::AllowNonstandard,
        ) {
            Ok(_) => out.kept(HandEditKind::Landmark, &name),
            Err(why) => out.lost(HandEditKind::Landmark, &name, why.to_string()),
        }
    }
}

fn members(made: &Model, before: &Model, rigged: &mut Model, group: Group, out: &mut Carried) {
    let read = |model: &Model| model.extension::<Expressions>().ok().cloned();
    let (was, now) = (read(made), read(before));
    let names: BTreeSet<String> = [&was, &now]
        .into_iter()
        .flatten()
        .flat_map(|e| e.names(group).map(str::to_owned).collect::<Vec<_>>())
        .collect();
    let kind = match group {
        Group::Expression => HandEditKind::Expression,
        Group::Viseme => HandEditKind::Viseme,
    };
    for name in names {
        let (made_it, held) = (
            was.as_ref().and_then(|e| e.get(group, &name)),
            now.as_ref().and_then(|e| e.get(group, &name)),
        );
        if made_it == held {
            continue;
        }
        let Some(held) = held else {
            if catchlight_extension_expressions::authoring::remove(rigged, group, &name).is_ok() {
                out.kept(kind, &name);
            }
            continue;
        };
        let (settings, dropped): (Vec<Setting>, Vec<Setting>) =
            held.settings.into_iter().partition(|s| match &s.target {
                Target::Control(_) => true,
                Target::Param(param) => rigged.param(param).is_some(),
            });
        let dropped: Vec<String> = dropped
            .iter()
            .filter_map(|s| match &s.target {
                Target::Param(param) => Some(param.to_string()),
                Target::Control(_) => None,
            })
            .collect();
        if settings.is_empty() {
            out.lost(
                kind,
                &name,
                format!(
                    "the new rig has none of its params ({})",
                    dropped.join(", ")
                ),
            );
            continue;
        }
        match catchlight_extension_expressions::authoring::set(
            rigged,
            group,
            &name,
            settings,
            ControlNames::AllowNonstandard,
        ) {
            Ok(_) if dropped.is_empty() => out.kept(kind, &name),
            Ok(_) => out.lost(
                kind,
                &name,
                format!(
                    "kept without params {}, which the new rig lacks",
                    dropped.join(", ")
                ),
            ),
            Err(why) => out.lost(kind, &name, why.to_string()),
        }
    }
}

/// `made` with the tuning selections `before` holds set on it by the
/// definitions there, so what a selection wrote is not told as made by
/// hand. A selection that cannot be read is left out.
pub fn tuned(made: &Model, before: &ProjectModel, store: &dyn ProjectStore) -> Model {
    let mut out = made.clone();
    let Ok(Some(summary)) = tuning::read(before, store) else {
        return out;
    };
    for (id, value) in &summary.selections {
        if let Ok(definition) = tuning::definition(before, store, id)
            && let Ok(patch) = tuning::evaluate(&definition, value)
        {
            let _ = patch.apply_to(&mut out);
        }
    }
    out
}

/// The tuning selections `before` holds, each with its control's definition
/// there, read before a rig replaces them.
pub struct Selections(Vec<(String, TuningValue, Option<TuningDefinition>)>);

impl Selections {
    pub fn of(before: &ProjectModel, store: &dyn ProjectStore) -> Self {
        let Ok(Some(summary)) = tuning::read(before, store) else {
            return Self(Vec::new());
        };
        Self(
            summary
                .selections
                .into_iter()
                .map(|(id, value)| {
                    let definition = tuning::definition(before, store, &id).ok();
                    (id, value, definition)
                })
                .collect(),
        )
    }

    /// Selects each on `rigged` where its control still is: a choice the
    /// new rig no longer offers falls back to the nearest it does, by what
    /// each does to the model, and a value off the end of a slider to its
    /// end.
    pub fn select(
        self,
        rigged: &mut ProjectModel,
        store: &dyn ProjectStore,
        out: &mut Carried,
    ) -> Result<(), catchlight_project::ProjectError> {
        if self.0.is_empty() {
            return Ok(());
        }
        let controls = tuning::read(rigged, store)?.map_or_else(Default::default, |t| t.controls);
        let mut edit = tuning::TuningEdit::default();
        for (id, value, definition) in self.0 {
            let Some(descriptor) = controls.get(&id) else {
                out.lost(
                    HandEditKind::Tuning,
                    &id,
                    "the new rig has no such control".to_owned(),
                );
                continue;
            };
            let (chosen, line) = match (&descriptor.control, &value) {
                (Control::Choice { options, .. }, TuningValue::Choice(choice)) => {
                    if options.contains(choice) {
                        (value.clone(), None)
                    } else {
                        let new = tuning::definition(rigged, store, &id).ok();
                        let nearest = nearest_choice(definition.as_ref(), new.as_ref(), choice);
                        let Some(nearest) = nearest else {
                            out.lost(
                                HandEditKind::Tuning,
                                &id,
                                format!(
                                    "the new rig no longer offers {choice}, nor anything near it"
                                ),
                            );
                            continue;
                        };
                        let line = format!(
                            "the new rig no longer offers {choice}; chose {nearest}, the nearest"
                        );
                        (TuningValue::Choice(nearest), Some(line))
                    }
                }
                (Control::Slider { keys, .. }, TuningValue::Slider(at)) => {
                    let (low, high) = span(keys);
                    let clamped = at.clamp(low, high);
                    let line = (clamped != *at)
                        .then(|| format!("{at} is past the new rig's reach; set {clamped}"));
                    (TuningValue::Slider(clamped), line)
                }
                (Control::Grid { x_keys, y_keys, .. }, TuningValue::Grid([x, y])) => {
                    let ((x0, x1), (y0, y1)) = (span(x_keys), span(y_keys));
                    let clamped = [x.clamp(x0, x1), y.clamp(y0, y1)];
                    let line = (clamped != [*x, *y]).then(|| {
                        format!(
                            "{x},{y} is past the new rig's reach; set {},{}",
                            clamped[0], clamped[1]
                        )
                    });
                    (TuningValue::Grid(clamped), line)
                }
                _ => {
                    out.lost(
                        HandEditKind::Tuning,
                        &id,
                        "the new rig's control takes another kind of value".to_owned(),
                    );
                    continue;
                }
            };
            match line {
                Some(line) => out.lost(HandEditKind::Tuning, &id, line),
                None => out.kept(HandEditKind::Tuning, &id),
            }
            edit.selections.insert(id, Some(chosen));
        }
        if edit.selections.is_empty() {
            return Ok(());
        }
        tuning::update(rigged, store, edit)
    }
}

fn span(keys: &[f64]) -> (f64, f64) {
    let low = keys.iter().copied().fold(f64::INFINITY, f64::min);
    let high = keys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if low <= high { (low, high) } else { (0.0, 0.0) }
}

/// The option of `new` that does to the model most nearly what `choice`
/// did under `old`: each option's change from its default, property by
/// property, compared as numbers. Without a definition of each side, the
/// option at the same place in the list, else the default.
fn nearest_choice(
    old: Option<&TuningDefinition>,
    new: Option<&TuningDefinition>,
    choice: &str,
) -> Option<String> {
    let new = new?;
    let Control::Choice { options, default } = &new.control else {
        return None;
    };
    let Some(old) = old else {
        return Some(default.clone());
    };
    let Control::Choice {
        options: old_options,
        ..
    } = &old.control
    else {
        return Some(default.clone());
    };
    let wanted = effect(old, old_options.iter().position(|o| o == choice)?);
    let scored = options
        .iter()
        .enumerate()
        .filter_map(|(at, option)| {
            let got = effect(new, at);
            let shared = wanted.keys().any(|k| got.contains_key(k));
            shared.then(|| (distance(&wanted, &got), option))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0));
    if let Some((_, option)) = scored {
        return Some(option.clone());
    }
    let at = old_options.iter().position(|o| o == choice)?;
    Some(options.get(at).unwrap_or(default).clone())
}

/// Option `at`'s change from the default option, by property.
fn effect(definition: &TuningDefinition, at: usize) -> BTreeMap<String, Vec<f64>> {
    let Control::Choice { options, default } = &definition.control else {
        return BTreeMap::new();
    };
    let Some(base) = options.iter().position(|o| o == default) else {
        return BTreeMap::new();
    };
    definition
        .targets
        .iter()
        .filter_map(|target| {
            let key = serde_json::to_string(&target.property).ok()?;
            let from = numbers(target.samples.get(base)?);
            let to = numbers(target.samples.get(at)?);
            (from.len() == to.len() && !from.is_empty())
                .then(|| (key, to.iter().zip(&from).map(|(t, f)| t - f).collect()))
        })
        .collect()
}

fn numbers(sample: &Sample) -> Vec<f64> {
    fn walk(value: &serde_json::Value, out: &mut Vec<f64>) {
        match value {
            serde_json::Value::Number(n) => out.extend(n.as_f64()),
            serde_json::Value::Array(items) => items.iter().for_each(|v| walk(v, out)),
            serde_json::Value::Object(fields) => fields.values().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    match sample {
        Sample::Numbers(values) => values.iter().copied().map(f64::from).collect(),
        Sample::MotionResponse(_) => {
            let mut out = Vec::new();
            if let Ok(value) = serde_json::to_value(sample) {
                walk(&value, &mut out);
            }
            out
        }
        Sample::Texture(_) | Sample::Mesh(_) => Vec::new(),
    }
}

fn distance(a: &BTreeMap<String, Vec<f64>>, b: &BTreeMap<String, Vec<f64>>) -> f64 {
    let keys: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
    keys.into_iter()
        .map(|key| {
            let (x, y) = (a.get(key), b.get(key));
            let len = x.map_or(0, Vec::len).max(y.map_or(0, Vec::len));
            (0..len)
                .map(|i| {
                    let get =
                        |v: Option<&Vec<f64>>| v.and_then(|v| v.get(i)).copied().unwrap_or(0.0);
                    let (p, q) = (get(x), get(y));
                    // Relative, so a property in large units does not drown
                    // the rest.
                    let scale = p.abs().max(q.abs()).max(1e-6);
                    ((p - q) / scale).powi(2)
                })
                .sum::<f64>()
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use catchlight_core::ParamId;
    use catchlight_project::tuning::{Property, Target};

    use super::*;

    /// A choice over one param's range, each option the given range.
    fn choice(options: &[(&str, [f32; 2])]) -> TuningDefinition {
        TuningDefinition {
            id: "hair-swing".into(),
            name: "Hair swing".into(),
            description: String::new(),
            control: Control::Choice {
                options: options.iter().map(|(name, _)| (*name).to_owned()).collect(),
                default: options[0].0.to_owned(),
            },
            targets: vec![Target {
                property: Property::ParamRange(ParamId::new("sway").unwrap()),
                samples: options
                    .iter()
                    .map(|(_, range)| Sample::Numbers(range.to_vec()))
                    .collect(),
            }],
        }
    }

    #[test]
    fn a_choice_the_new_rig_lacks_falls_back_to_the_one_that_does_most_alike() {
        let old = choice(&[
            ("as-built", [0.0, 1.0]),
            ("looser", [0.0, 1.2]),
            ("livelier", [0.0, 1.5]),
        ]);
        let new = choice(&[
            ("as-built", [0.0, 2.0]),
            ("calmer", [0.0, 1.6]),
            ("looser", [0.0, 2.9]),
        ]);
        assert_eq!(
            nearest_choice(Some(&old), Some(&new), "livelier").as_deref(),
            Some("looser")
        );
        assert_eq!(
            nearest_choice(None, Some(&new), "livelier").as_deref(),
            Some("as-built"),
            "the default without the old definition"
        );
    }
}

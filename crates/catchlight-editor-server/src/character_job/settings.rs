//! Changing what a job keeps besides its files: its rig settings, the
//! service each picture is drawn by, its prompts and the units a run of the
//! whole job asks for. The Editor's panel and the protocol both change them
//! here.

use std::collections::BTreeMap;

use catchlight_editor_protocol::{ImageService, JobSettings};

use super::record::{Record, RigSettings};
use super::{CharacterJobs, Unit, bad, tuning_keys, tuning_overrides};
use crate::EditorError;

/// Why the prompts cannot change while a run goes on their job.
pub const PROMPT_WHILE_GENERATING: &str =
    "The prompts cannot change while this character is generating.";

/// A tuning value as the job keeps it: `None` for the rig's own value,
/// which is no override; why not for one the rig refuses.
pub fn tuning_value(key: &str, value: f64) -> Result<Option<f64>, String> {
    tuning_overrides(&[(key.to_owned(), value)])?;
    let default = tuning_keys()
        .into_iter()
        .find(|k| k.key == key)
        .map(|k| k.default);
    Ok((default != Some(value)).then_some(value))
}

/// Whether `unit` takes a service of the person's choosing.
pub fn check_service(unit: Unit) -> Result<(), String> {
    match unit.picture() {
        Some(_) => Ok(()),
        None => Err("the layers are always split by Gemini".to_owned()),
    }
}

/// A unit's name on the wire.
fn unit_name(unit: Unit) -> String {
    serde_json::to_value(unit)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// Each setting `record` holds other than the default, by the name
/// [`catchlight_editor_protocol::JobSettingBy`] gives it, with its value.
fn held(record: &Record) -> BTreeMap<String, String> {
    let mut held = BTreeMap::new();
    let options = record.rig.options;
    let default = RigSettings::default().options;
    for (name, on, was) in [
        ("blush", options.blush, default.blush),
        ("hair_shadow", options.hair_shadow, default.hair_shadow),
        (
            "clothing_shadows",
            options.clothing_shadows,
            default.clothing_shadows,
        ),
        ("tune_hair", options.tune_hair, default.tune_hair),
    ] {
        if on != was {
            held.insert(name.to_owned(), on.to_string());
        }
    }
    for (key, value) in &record.rig.tuning {
        held.insert(format!("tuning:{key}"), value.to_string());
    }
    for (unit, service) in &record.services {
        held.insert(
            format!("service:{}", unit_name(*unit)),
            format!("{service:?}"),
        );
    }
    for (unit, prompt) in &record.prompts {
        held.insert(format!("prompt:{}", unit_name(*unit)), prompt.clone());
    }
    if let Some(units) = &record.units {
        held.insert("units".to_owned(), format!("{units:?}"));
    }
    held
}

/// `prompt` as the job keeps it for `unit`: `None` for the default.
fn kept_prompt(unit: Unit, prompt: Option<&str>) -> Option<String> {
    prompt
        .filter(|p| !p.trim().is_empty() && *p != unit.default_prompt())
        .map(str::to_owned)
}

impl CharacterJobs<'_> {
    /// Changes what `settings` names, all of it or, when any of it is
    /// refused, none.
    pub fn set_settings(
        &self,
        session: catchlight_editor_protocol::SessionId,
        settings: &JobSettings,
    ) -> Result<(), EditorError> {
        let mut tuning = Vec::new();
        for value in &settings.tuning {
            let kept = match value.value {
                Some(number) => tuning_value(&value.key, number).map_err(bad)?,
                None => None,
            };
            tuning.push((value.key.clone(), kept));
        }
        let mut services: Vec<(Unit, Option<ImageService>)> = Vec::new();
        for choice in &settings.services {
            let unit = Unit::from(choice.unit);
            check_service(unit).map_err(bad)?;
            services.push((unit, choice.service));
        }
        if !settings.prompts.is_empty() && self.generating(session) {
            return Err(bad(PROMPT_WHILE_GENERATING));
        }
        let author = self.stamp.author.clone();
        self.update(session, |record, _| {
            let before = held(record);
            let options = &mut record.rig.options;
            for (to, from) in [
                (&mut options.blush, settings.blush),
                (&mut options.hair_shadow, settings.hair_shadow),
                (&mut options.clothing_shadows, settings.clothing_shadows),
                (&mut options.tune_hair, settings.tune_hair),
            ] {
                if let Some(on) = from {
                    *to = on;
                }
            }
            let kept = &mut record.rig.tuning;
            if settings.tuning_reset {
                kept.clear();
            }
            for (key, value) in tuning {
                match (kept.iter_mut().find(|(k, _)| *k == key), value) {
                    (Some(at), Some(value)) => at.1 = value,
                    (None, Some(value)) => kept.push((key, value)),
                    (_, None) => kept.retain(|(k, _)| *k != key),
                }
            }
            for (unit, service) in services {
                match service {
                    Some(service) => record.services.insert(unit, service),
                    None => record.services.remove(&unit),
                };
            }
            for choice in &settings.prompts {
                let unit = Unit::from(choice.unit);
                match kept_prompt(unit, choice.prompt.as_deref()) {
                    Some(prompt) => record.prompts.insert(unit, prompt),
                    None => record.prompts.remove(&unit),
                };
            }
            if let Some(units) = &settings.units {
                let units: std::collections::BTreeSet<Unit> =
                    units.iter().copied().map(Unit::from).collect();
                record.units = (units.len() < Unit::ALL.len()).then_some(units);
            }
            let after = held(record);
            record
                .set_by
                .retain(|setting, _| after.contains_key(setting));
            for (setting, value) in after {
                if before.get(&setting) == Some(&value) {
                    continue;
                }
                match &author {
                    Some(author) => record.set_by.insert(setting, author.clone()),
                    None => record.set_by.remove(&setting),
                };
            }
            Ok(())
        })
    }
}

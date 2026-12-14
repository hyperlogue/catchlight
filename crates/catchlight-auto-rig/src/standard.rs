//! The humanoid control map and the standard emotions every rig is built
//! with, authored through the same calls `catchlight-cli humanoid map` and
//! `expression set` make.
//!
//! The rig names its params after the controls they drive, so each standard
//! control maps onto the param of the same name. A model that lacks one (no
//! mouth rig without a mouth sheet, say) leaves that control unmapped, and an
//! emotion only sets mapped controls: a setting on an unmapped control would
//! be dead data and warn on every load.
//!
//! The visemes are written as param settings first. Each param whose every
//! setting its control can take moves to that control, which plays the same;
//! a param with one value out of the control's reach stays a param entirely.

use std::collections::BTreeSet;

use catchlight_core::{Model, ParamId};
use catchlight_extension_expressions::{
    Expressions, Group, Setting, Target, authoring as expressions, standard_emotions,
};
use catchlight_extension_humanoid::authoring::{self as humanoid, ControlNames};
use catchlight_extension_humanoid::{CONTROLS, Humanoid};

use crate::error::{Result, RigError};

fn authoring(error: impl std::fmt::Display) -> RigError {
    RigError::Expression(error.to_string())
}

pub fn author(model: &mut Model) -> Result<()> {
    let names = ControlNames::StandardOnly;
    let mut mapped = BTreeSet::new();
    for control in &CONTROLS {
        let param = ParamId::new(control.name).map_err(authoring)?;
        if model.param(&param).is_some() {
            humanoid::map(model, control.name, &param, None, names).map_err(authoring)?;
            mapped.insert(control.name);
        }
    }
    for control in crate::rig::limbs::controls() {
        let param = ParamId::new(&control).map_err(authoring)?;
        if model.param(&param).is_some() {
            humanoid::map(
                model,
                &control,
                &param,
                None,
                ControlNames::AllowNonstandard,
            )
            .map_err(authoring)?;
        }
    }
    for emotion in standard_emotions() {
        let settings: Vec<_> = emotion
            .settings
            .into_iter()
            .filter(|s| matches!(&s.target, Target::Control(c) if mapped.contains(c.as_str())))
            .collect();
        if !settings.is_empty() {
            expressions::set(model, Group::Expression, &emotion.name, settings, names)
                .map_err(authoring)?;
        }
    }
    Ok(())
}

/// Moves each param's settings onto the control that maps it, where
/// [`Expressions::movable_to`] finds one, so they play the same.
pub fn move_to_controls(model: &mut Model) -> Result<()> {
    let (Ok(humanoid), Ok(data)) = (
        model.extension::<Humanoid>(),
        model.extension::<Expressions>(),
    ) else {
        return Ok(());
    };
    let moves: Vec<(ParamId, String)> = humanoid
        .mappings()
        .filter_map(|(_, m)| Some((m.param.clone(), data.movable_to(humanoid, &m.param)?)))
        .collect();
    let mut changed = Vec::new();
    for group in Group::ALL {
        for mut member in data.all(group) {
            let mut moved = false;
            for setting in &mut member.settings {
                let Target::Param(param) = &setting.target else {
                    continue;
                };
                let Some((_, control)) = moves.iter().find(|(p, _)| p == param) else {
                    continue;
                };
                if let Some(value) = humanoid.reach(control, setting.value) {
                    *setting = Setting::control(control, value);
                    moved = true;
                }
            }
            if moved {
                changed.push((group, member));
            }
        }
    }
    for (group, member) in changed {
        expressions::set(
            model,
            group,
            &member.name,
            member.settings,
            ControlNames::StandardOnly,
        )
        .map_err(authoring)?;
    }
    Ok(())
}

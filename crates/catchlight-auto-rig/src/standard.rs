//! The humanoid control map and the standard emotions every rig is built
//! with, authored through the same calls `catchlight-cli humanoid map` and
//! `expression set` make.
//!
//! The rig names its params after the controls they drive, so each standard
//! control maps onto the param of the same name. A model that lacks one (no
//! mouth rig without a mouth sheet, say) leaves that control unmapped, and an
//! emotion only sets mapped controls: a setting on an unmapped control would
//! be dead data and warn on every load.

use std::collections::BTreeSet;

use catchlight_core::{Model, ParamId};
use catchlight_extension_expressions::{
    Group, Target, authoring as expressions, standard_emotions,
};
use catchlight_extension_humanoid::CONTROLS;
use catchlight_extension_humanoid::authoring::{self as humanoid, ControlNames};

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

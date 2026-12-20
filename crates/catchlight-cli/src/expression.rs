//! `expression` and `viseme`: the two groups of the official
//! `catchlight.expressions` extension. Each command reads one group and
//! reports only its warnings. No image is decoded.

use std::path::Path;

use catchlight_core::Model;
use catchlight_core::extension::{Extension, Warning};
use catchlight_extension_expressions::{EMOTIONS, Expression, Expressions, Group, Target, VISEMES};
use serde::ser::{Serialize, SerializeMap, Serializer};

use crate::humanoid::{WarningLine, warning_lines};
use crate::{Error, extension, file};

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct SettingLine {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub control: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub param: Option<String>,
    pub value: f32,
}

/// One expression or viseme.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ExpressionLine {
    pub name: String,
    pub settings: Vec<SettingLine>,
}

impl From<Expression> for ExpressionLine {
    fn from(expression: Expression) -> Self {
        Self {
            name: expression.name,
            settings: expression
                .settings
                .into_iter()
                .map(|s| match s.target {
                    Target::Control(name) => SettingLine {
                        control: Some(name),
                        param: None,
                        value: s.value,
                    },
                    Target::Param(id) => SettingLine {
                        control: None,
                        param: Some(id.to_string()),
                        value: s.value,
                    },
                })
                .collect(),
        }
    }
}

/// Prints as `{"expressions": [...], "warnings": [...]}`, or `visemes`.
#[derive(Debug, Clone, PartialEq)]
pub struct Listing {
    pub group: Group,
    pub members: Vec<ExpressionLine>,
    pub warnings: Vec<WarningLine>,
}

impl Serialize for Listing {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(2))?;
        map.serialize_entry(&format!("{}s", self.group.noun()), &self.members)?;
        map.serialize_entry("warnings", &self.warnings)?;
        map.end()
    }
}

/// The group's standard names: the emotions, or the visemes.
#[must_use]
pub const fn names(group: Group) -> &'static [&'static str] {
    match group {
        Group::Expression => &EMOTIONS,
        Group::Viseme => &VISEMES,
    }
}

pub fn list(path: &Path, group: Group) -> Result<Listing, Error> {
    let clm = file::read(path)?;
    let expressions: Expressions = extension::for_read(&clm, path)?;
    let (model, _) = file::load(&clm, path)?;
    Ok(Listing {
        group,
        members: expressions.all(group).map(ExpressionLine::from).collect(),
        warnings: warnings(&model, &expressions, group),
    })
}

/// The extension's warnings that concern `group`: the core's about a
/// reference the group uses or about the data as a whole, then the
/// extension's own check of the group.
fn warnings(model: &Model, expressions: &Expressions, group: Group) -> Vec<WarningLine> {
    let own = format!("{}/", Expressions::KEY);
    let mut out: Vec<Warning> = extension::model_warnings(model, Expressions::KEY)
        .into_iter()
        .filter(|w| !w.code.starts_with(&own))
        .filter(|w| w.subjects.is_empty() || w.subjects.iter().any(|r| expressions.uses(group, r)))
        .collect();
    out.extend(expressions.check_group(group, model));
    warning_lines(out)
}

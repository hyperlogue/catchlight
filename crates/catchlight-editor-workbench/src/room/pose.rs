//! The Pose instrument: posing by hand for a quick look. The standard
//! controls, the expressions and the visemes come first; every raw param
//! waits under "All". Posing changes the pose and the live inputs, never
//! the model.

use catchlight_editor_protocol::{
    Command, ExpressionGroup, ParamId, ResponseBody, SessionId, StandardControlInfo,
};

use crate::panels::controls::CONTROL_GROUPS;
use crate::panels::expressions::members;
use crate::panels::official::{param_options, read_official};
use crate::replica::Replica;
use crate::workbench::{Refusal, Workbench};

/// The Pose instrument's working state on a replica.
#[derive(Debug, Default)]
pub struct State {
    /// "All" is open.
    pub(crate) all: bool,
}

/// What a row poses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PoseInput {
    Control(String),
    Expression(String),
    Viseme(String),
    Param(ParamId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoseKind {
    Controls,
    Expressions,
    Visemes,
    All,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PoseRow {
    pub input: PoseInput,
    pub label: String,
    pub value: f32,
    pub min: f32,
    pub max: f32,
    /// Two decimals.
    pub text: String,
    /// Set by hand, so clearing it shows.
    pub set: bool,
    pub clear_label: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PoseSection {
    pub kind: PoseKind,
    pub title: &'static str,
    /// Folded sections show their title alone; only "All" folds.
    pub open: bool,
    /// Only "All" folds and unfolds.
    pub folds: bool,
    /// The fold button's label, on "All".
    pub toggle: Option<&'static str>,
    pub rows: Vec<PoseRow>,
    /// Said in place of rows the model has none of.
    pub empty: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PoseView {
    pub sections: Vec<PoseSection>,
    pub reset: &'static str,
}

pub const NO_CONTROLS: &str = "No standard controls are mapped on this model yet.";
pub const NO_EXPRESSIONS: &str = "This model has no expressions yet.";
pub const NO_VISEMES: &str = "This model has no visemes yet.";
pub const NO_PARAMS: &str = "This model has no params.";

fn row(input: PoseInput, label: String, live: Option<f32>, range: (f32, f32)) -> PoseRow {
    let value = live.unwrap_or(0.0);
    PoseRow {
        clear_label: format!("Clear {label}"),
        input,
        label,
        value,
        min: range.0,
        max: range.1,
        text: format!("{value:.2}"),
        set: live.is_some(),
    }
}

/// The mapped standard controls, in the standard's order by group.
fn controls(replica: &Replica) -> Vec<PoseRow> {
    let session = replica.session();
    let Ok(Some(body)) = read_official(
        replica,
        &Command::HumanoidGet { session },
        "humanoid control mappings",
    ) else {
        return Vec::new();
    };
    let ResponseBody::Humanoid {
        mappings, controls, ..
    } = &*body
    else {
        return Vec::new();
    };
    let inputs = replica.inputs().controls;
    let mapped = |c: &&StandardControlInfo| mappings.iter().any(|m| m.control == c.name);
    let group = |c: &StandardControlInfo| {
        CONTROL_GROUPS
            .iter()
            .position(|(_, prefixes)| prefixes.iter().any(|p| c.name.starts_with(p)))
            .unwrap_or(CONTROL_GROUPS.len())
    };
    let mut standard: Vec<&StandardControlInfo> = controls.iter().filter(mapped).collect();
    standard.sort_by_key(|c| group(c));
    let mut rows: Vec<PoseRow> = standard
        .into_iter()
        .map(|c| {
            row(
                PoseInput::Control(c.name.clone()),
                c.name.clone(),
                inputs.get(&c.name).copied(),
                (if c.one_sided { 0.0 } else { -1.0 }, 1.0),
            )
        })
        .collect();
    rows.extend(
        mappings
            .iter()
            .filter(|m| !controls.iter().any(|c| c.name == m.control))
            .map(|m| {
                row(
                    PoseInput::Control(m.control.clone()),
                    m.control.clone(),
                    inputs.get(&m.control).copied(),
                    crate::panels::controls::control_range(&m.control),
                )
            }),
    );
    rows
}

impl Replica {
    /// What the Pose instrument shows now.
    #[must_use]
    pub fn pose_view(&self) -> PoseView {
        let inputs = self.inputs();
        let (expressions, visemes) = members(self).map_or_else(
            |_| (Vec::new(), Vec::new()),
            |m| {
                let rows = |list: &[catchlight_editor_protocol::ExpressionInfo],
                            group: ExpressionGroup| {
                    list.iter()
                        .map(|member| {
                            let (input, weights) = match group {
                                ExpressionGroup::Expression => (
                                    PoseInput::Expression(member.name.clone()),
                                    &inputs.expressions,
                                ),
                                ExpressionGroup::Viseme => {
                                    (PoseInput::Viseme(member.name.clone()), &inputs.visemes)
                                }
                            };
                            row(
                                input,
                                member.name.clone(),
                                weights.get(&member.name).copied(),
                                (0.0, 1.0),
                            )
                        })
                        .collect::<Vec<_>>()
                };
                (
                    rows(&m.expressions, ExpressionGroup::Expression),
                    rows(&m.visemes, ExpressionGroup::Viseme),
                )
            },
        );
        let all = self.panels.pose.all;
        let params: Vec<PoseRow> = if all {
            param_options(self)
                .into_iter()
                .map(|p| {
                    let posed = self.param_value(&p.id);
                    let default = self.model().param(&p.id).map_or(0.0, |m| m.default);
                    PoseRow {
                        set: posed.is_some_and(|v| (v - default).abs() > f32::EPSILON),
                        ..row(
                            PoseInput::Param(p.id.clone()),
                            p.name,
                            Some(posed.unwrap_or(default)),
                            (p.min, p.max),
                        )
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        let section = |kind, title, rows: Vec<PoseRow>, empty| PoseSection {
            kind,
            title,
            open: true,
            folds: false,
            toggle: None,
            empty: rows.is_empty().then_some(empty),
            rows,
        };
        PoseView {
            sections: vec![
                section(PoseKind::Controls, "Controls", controls(self), NO_CONTROLS),
                section(
                    PoseKind::Expressions,
                    "Expressions",
                    expressions,
                    NO_EXPRESSIONS,
                ),
                section(PoseKind::Visemes, "Visemes", visemes, NO_VISEMES),
                PoseSection {
                    kind: PoseKind::All,
                    title: "All",
                    open: all,
                    folds: true,
                    toggle: Some(if all { "Hide" } else { "Show every param" }),
                    empty: (all && params.is_empty()).then_some(NO_PARAMS),
                    rows: params,
                },
            ],
            reset: "Reset pose",
        }
    }

    /// Poses one input; `None` clears a live input, or puts a param back
    /// to its default.
    pub fn pose_input(&mut self, input: &PoseInput, value: Option<f32>) {
        match input {
            PoseInput::Control(name) => self.set_control(name, value),
            PoseInput::Expression(name) => self.set_expression_weight(name, value),
            PoseInput::Viseme(name) => self.set_viseme_weight(name, value),
            PoseInput::Param(param) => {
                let value = value.or_else(|| self.model().param(param).map(|p| p.default));
                if let Some(value) = value {
                    self.set_param(param, value);
                }
            }
        }
    }

    /// Opens or folds "All".
    pub fn set_pose_all(&mut self, open: bool) {
        self.panels_mut().pose.all = open;
    }
}

impl Workbench {
    /// The Pose instrument for the model on show.
    #[must_use]
    pub fn pose_view(&self, session: SessionId) -> Option<PoseView> {
        self.shown(session).map(Replica::pose_view)
    }

    /// Poses the model on show, or both sides of a compare while the pose
    /// is linked; never an edit.
    pub fn pose(
        &mut self,
        session: SessionId,
        input: &PoseInput,
        value: Option<f32>,
    ) -> Result<(), Refusal> {
        if self.replica(session).is_none() {
            return Err(crate::panels::official::no_session(session));
        }
        self.each_posed(session, |replica| replica.pose_input(input, value));
        Ok(())
    }
}

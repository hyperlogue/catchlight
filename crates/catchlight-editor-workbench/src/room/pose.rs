//! The Pose instrument: posing by hand for a quick look. The standard
//! controls, the expressions and the visemes come first; every raw param
//! a person poses waits under "All", without the params motion responses
//! write, which follow motion. A search filters every section, and lists
//! a name under "All" only when Controls does not. Controls and params
//! read by the labels a person reads, their ids beside. Posing changes
//! the pose and the live inputs, never the model.

use catchlight_editor_protocol::{
    Command, ExpressionGroup, ParamId, ResponseBody, SessionId, StandardControlInfo,
};

use catchlight_extension_humanoid::names::{control_label, param_label};

use crate::panels::controls::CONTROL_GROUPS;
use crate::panels::expressions::members;
use crate::panels::official::{param_options, read_official};
use crate::replica::Replica;
use crate::workbench::{Refusal, Workbench};

/// The Pose instrument's working state on a replica.
#[derive(Debug, Default)]
pub struct State {
    /// The groups the person opened or folded; "All" starts folded, the
    /// others open.
    pub(crate) open: std::collections::HashMap<PoseKind, bool>,
    /// What the search field holds, kept on the live model's replica.
    pub(crate) search: String,
}

/// What a row poses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PoseInput {
    Control(String),
    Expression(String),
    Viseme(String),
    Param(ParamId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PoseKind {
    Controls,
    Expressions,
    Visemes,
    All,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PoseRow {
    pub input: PoseInput,
    /// As a person reads it, as in "Head turn".
    pub label: String,
    /// What the agent calls it, as in `head_yaw`: the row's tooltip.
    pub id: String,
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
    /// Folded groups show their title alone.
    pub open: bool,
    /// While filtering, groups open on their matches and do not fold.
    pub folds: bool,
    /// The fold button's tooltip.
    pub toggle: &'static str,
    /// Shown while open.
    pub rows: Vec<PoseRow>,
    /// Said in place of rows the model has none of.
    pub empty: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PoseView {
    /// What the search field holds; empty shows every row.
    pub search: String,
    pub search_placeholder: &'static str,
    pub sections: Vec<PoseSection>,
    /// Said while a search matches no row.
    pub no_match: Option<String>,
    pub reset: &'static str,
}

pub const POSE_SEARCH: &str = "Filter controls";

pub const NO_CONTROLS: &str = "No standard controls are mapped on this model yet.";
pub const NO_EXPRESSIONS: &str = "This model has no expressions yet.";
pub const NO_VISEMES: &str = "This model has no visemes yet.";
pub const NO_PARAMS: &str = "This model has no params.";

fn row(
    input: PoseInput,
    label: String,
    id: String,
    live: Option<f32>,
    range: (f32, f32),
) -> PoseRow {
    let value = live.unwrap_or(0.0);
    PoseRow {
        clear_label: format!("Clear {label}"),
        input,
        label,
        id,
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
                control_label(&c.name),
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
                    control_label(&m.control),
                    m.control.clone(),
                    inputs.get(&m.control).copied(),
                    crate::panels::controls::control_range(&m.control),
                )
            }),
    );
    rows
}

/// Whether `text` holds every word of `query`, ignoring case.
pub(crate) fn matches(text: &str, query: &str) -> bool {
    let text = text.to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| text.contains(word))
}

impl Replica {
    /// What the Pose instrument shows now, every row.
    #[must_use]
    pub fn pose_view(&self) -> PoseView {
        self.pose_view_matching("")
    }

    /// What the Pose instrument shows with `search` in its field: only
    /// the rows whose label or id holds it, "All" among them unfolded.
    #[must_use]
    pub fn pose_view_matching(&self, search: &str) -> PoseView {
        let searching = !search.trim().is_empty();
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
        let open = |kind: PoseKind| {
            searching
                || self
                    .panels
                    .pose
                    .open
                    .get(&kind)
                    .copied()
                    .unwrap_or(kind != PoseKind::All)
        };
        let all = open(PoseKind::All);
        let params: Vec<PoseRow> = if all {
            param_options(self)
                .into_iter()
                // A motion response's output follows motion; posing it
                // would only fight the spring.
                .filter(|p| !p.driven)
                .map(|p| {
                    let posed = self.param_value(&p.id);
                    let default = self.model().param(&p.id).map_or(0.0, |m| m.default);
                    PoseRow {
                        set: posed.is_some_and(|v| (v - default).abs() > f32::EPSILON),
                        ..row(
                            PoseInput::Param(p.id.clone()),
                            param_label(&p.name),
                            p.id.to_string(),
                            Some(posed.unwrap_or(default)),
                            (p.min, p.max),
                        )
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        let kept = |rows: Vec<PoseRow>| -> Vec<PoseRow> {
            rows.into_iter()
                .filter(|row| !searching || matches(&row.label, search) || matches(&row.id, search))
                .collect()
        };
        let (controls, expressions, visemes, mut params) = (
            kept(controls(self)),
            kept(expressions),
            kept(visemes),
            kept(params),
        );
        if searching {
            // A control and the param it drives often share a name; found
            // once, under Controls.
            params.retain(|param| !controls.iter().any(|c| c.label == param.label));
        }
        let section = |kind, title, rows: Vec<PoseRow>, empty| {
            let open = open(kind);
            PoseSection {
                kind,
                title,
                open,
                folds: !searching,
                toggle: if open { "Fold" } else { "Open" },
                empty: (open && rows.is_empty() && !searching).then_some(empty),
                rows: if open { rows } else { Vec::new() },
            }
        };
        let found = [&controls, &expressions, &visemes, &params]
            .iter()
            .map(|rows| rows.len())
            .sum::<usize>();
        let mut sections = vec![
            section(PoseKind::Controls, "Controls", controls, NO_CONTROLS),
            section(
                PoseKind::Expressions,
                "Expressions",
                expressions,
                NO_EXPRESSIONS,
            ),
            section(PoseKind::Visemes, "Visemes", visemes, NO_VISEMES),
            section(PoseKind::All, "All", params, NO_PARAMS),
        ];
        if searching {
            sections.retain(|section| !section.rows.is_empty());
        }
        PoseView {
            search: search.to_owned(),
            search_placeholder: POSE_SEARCH,
            sections,
            no_match: (searching && found == 0)
                .then(|| format!("Nothing to pose matches “{}”.", search.trim())),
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
        self.fold_pose_group(PoseKind::All, open);
    }

    /// Opens or folds a group of the Pose instrument.
    pub fn fold_pose_group(&mut self, kind: PoseKind, open: bool) {
        self.panels_mut().pose.open.insert(kind, open);
    }
}

impl Workbench {
    /// The Pose instrument for the model on show, filtered by its search.
    #[must_use]
    pub fn pose_view(&self, session: SessionId) -> Option<PoseView> {
        let search = &self.replica(session)?.panels.pose.search;
        self.shown(session)
            .map(|shown| shown.pose_view_matching(search))
    }

    /// Filters the Pose instrument's rows by `search`.
    pub fn set_pose_search(&mut self, session: SessionId, search: &str) {
        if let Some(replica) = self.replica_mut(session)
            && replica.panels.pose.search != search
        {
            search.clone_into(&mut replica.panels_mut().pose.search);
            self.changes.bump();
        }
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

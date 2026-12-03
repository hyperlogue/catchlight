//! Creating and editing an expression or viseme: the name step, then the
//! draft rows of settings saved as one edit.

use catchlight_editor_protocol::{
    ErrorCode, ExpressionGroup, ExpressionSetting, ParamId, SessionId,
};
use catchlight_extension_humanoid::{CONTROLS, clamp_control, control};

use super::{Members, members, noun};
use crate::panels::official::{ParamOption, Resend, Sent, no_session, param_options};
use crate::replica::Replica;
use crate::workbench::{Refusal, Workbench};

pub const STANDARD_NAMES: &str = "Standard names";
pub const NAME_LABEL: &str = "Name";
/// The name step's button that opens the new member's settings.
pub const CONTINUE: &str = "Continue";
pub const ADD_SETTING: &str = "Add setting";
pub const SETTINGS_HINT: &str =
    "Each setting gives a control or one of the model’s params a value at full weight.";

/// The member being created or edited, with its settings as draft rows.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub group: ExpressionGroup,
    pub name: String,
    pub is_new: bool,
    /// Each row keyed, so a row keeps its identity as others go.
    rows: Vec<(u64, ExpressionSetting)>,
    next: u64,
}

impl Draft {
    const fn new(group: ExpressionGroup, name: String) -> Self {
        Self {
            group,
            name,
            is_new: true,
            rows: Vec::new(),
            next: 0,
        }
    }

    fn editing(group: ExpressionGroup, name: String, settings: Vec<ExpressionSetting>) -> Self {
        let is_new = false;
        let mut draft = Self {
            group,
            name,
            is_new,
            rows: Vec::new(),
            next: 0,
        };
        for setting in settings {
            draft.push(setting);
        }
        draft
    }

    fn push(&mut self, setting: ExpressionSetting) {
        self.rows.push((self.next, setting));
        self.next += 1;
    }

    fn row_mut(&mut self, key: u64) -> Option<&mut ExpressionSetting> {
        self.rows
            .iter_mut()
            .find(|(k, _)| *k == key)
            .map(|(_, s)| s)
    }

    /// The standard controls, then any other name the rows already use, so
    /// it stays choosable.
    fn controls(&self) -> Vec<String> {
        let mut out: Vec<String> = CONTROLS.iter().map(|c| c.name.to_owned()).collect();
        for (_, setting) in &self.rows {
            if let Some(name) = &setting.control
                && control(name).is_none()
                && !out.contains(name)
            {
                out.push(name.clone());
            }
        }
        out
    }

    /// A new row of `kind`: the first param at its max, or the first control
    /// no row uses yet at 1.
    fn fresh(&self, kind: SettingKind, params: &[ParamOption]) -> Option<ExpressionSetting> {
        match kind {
            SettingKind::Param => params.first().map(|p| ExpressionSetting {
                control: None,
                param: Some(p.id.clone()),
                value: p.max,
            }),
            SettingKind::Control => {
                let controls = self.controls();
                let used =
                    |c: &String| self.rows.iter().any(|(_, s)| s.control.as_ref() == Some(c));
                controls
                    .iter()
                    .find(|c| !used(c))
                    .or_else(|| controls.first())
                    .map(|c| ExpressionSetting {
                        control: Some(c.clone()),
                        param: None,
                        value: 1.0,
                    })
            }
        }
    }
}

/// What a setting row targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingKind {
    Control,
    Param,
}

impl SettingKind {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Control => "Control",
            Self::Param => "Param",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingTarget {
    Control(String),
    Param {
        param: ParamId,
        /// The model lacks it: the list offers it as an extra choice.
        removed: bool,
        /// The param's name, or its Id with "(removed)" once the model lacks
        /// it.
        label: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct SettingRow {
    /// What the row's actions take.
    pub key: u64,
    /// From 1, for labels such as "Setting 2 value".
    pub number: usize,
    pub target: SettingTarget,
    pub value: f32,
    /// A control's range; a param's value is not bounded here.
    pub range: Option<(f32, f32)>,
    /// The labels of its value field and its remove button.
    pub value_label: String,
    pub remove_label: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DraftView {
    pub group: ExpressionGroup,
    pub name: String,
    /// As in "New viseme “aa”" or "Edit expression “happy”".
    pub title: String,
    pub hint: &'static str,
    pub rows: Vec<SettingRow>,
    /// The choices of a control row.
    pub controls: Vec<String>,
    /// The choices of a param row.
    pub params: Vec<ParamOption>,
    /// "Add setting": there is a control or a param to set.
    pub can_add: bool,
    /// Which kinds a row may switch to.
    pub control_enabled: bool,
    pub param_enabled: bool,
    pub can_save: bool,
    /// Shown while there are no rows.
    pub empty_hint: Option<String>,
    /// As in "Save viseme".
    pub save_label: String,
}

pub(super) fn draft_view(replica: &Replica, draft: &Draft) -> DraftView {
    let params = param_options(replica);
    let controls = draft.controls();
    let noun = noun(draft.group);
    DraftView {
        group: draft.group,
        name: draft.name.clone(),
        title: format!(
            "{} {noun} “{}”",
            if draft.is_new { "New" } else { "Edit" },
            draft.name
        ),
        hint: SETTINGS_HINT,
        rows: draft
            .rows
            .iter()
            .enumerate()
            .map(|(i, (key, setting))| SettingRow {
                key: *key,
                number: i + 1,
                target: match (&setting.control, &setting.param) {
                    (Some(c), _) => SettingTarget::Control(c.clone()),
                    (None, Some(p)) => {
                        let found = params.iter().find(|o| &o.id == p);
                        SettingTarget::Param {
                            param: p.clone(),
                            removed: found.is_none(),
                            label: found
                                .map_or_else(|| format!("{p} (removed)"), |o| o.name.clone()),
                        }
                    }
                    (None, None) => SettingTarget::Control(String::new()),
                },
                value: setting.value,
                value_label: format!("Setting {} value", i + 1),
                remove_label: format!("Remove setting {}", i + 1),
                range: setting
                    .control
                    .as_ref()
                    .map(|c| crate::panels::controls::control_range(c)),
            })
            .collect(),
        can_add: !controls.is_empty() || !params.is_empty(),
        control_enabled: !controls.is_empty(),
        param_enabled: !params.is_empty(),
        can_save: !draft.rows.is_empty(),
        empty_hint: draft
            .rows
            .is_empty()
            .then(|| format!("Add at least one setting to save this {noun}.")),
        save_label: format!("Save {noun}"),
        controls,
        params,
    }
}

/// The name step of a new member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Naming {
    pub group: ExpressionGroup,
    /// As in "New viseme".
    pub title: String,
    /// The standard names the group lacks, offered as choices.
    pub standard: Vec<String>,
    /// The names the group has.
    pub taken: Vec<String>,
    pub placeholder: &'static str,
    pub hint: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NameProblem {
    #[error("There is already {article} {noun} named “{name}”. Edit it from its row.")]
    Taken {
        article: &'static str,
        noun: &'static str,
        name: String,
    },
}

impl Naming {
    /// The name typed, trimmed, if the group can take it; `Ok(None)`, with
    /// no problem to show, while nothing is typed.
    pub fn check(&self, typed: &str) -> Result<Option<String>, NameProblem> {
        let name = typed.trim();
        if name.is_empty() {
            return Ok(None);
        }
        if self.taken.iter().any(|t| t == name) {
            let (article, noun) = match self.group {
                ExpressionGroup::Expression => ("an", "expression"),
                ExpressionGroup::Viseme => ("a", "viseme"),
            };
            return Err(NameProblem::Taken {
                article,
                noun,
                name: name.to_owned(),
            });
        }
        Ok(Some(name.to_owned()))
    }
}

pub(super) fn naming(members: &Members, group: ExpressionGroup) -> Naming {
    let taken: Vec<String> = members.of(group).iter().map(|m| m.name.clone()).collect();
    let standard = match group {
        ExpressionGroup::Expression => &members.emotion_names,
        ExpressionGroup::Viseme => &members.viseme_names,
    };
    let (placeholder, hint) = match group {
        ExpressionGroup::Expression => (
            "e.g. happy",
            "A standard emotion means the same on every model; any other name is your own.",
        ),
        ExpressionGroup::Viseme => (
            "e.g. aa",
            "A standard name lip sync knows, or one of your own.",
        ),
    };
    Naming {
        group,
        title: format!("New {}", noun(group)),
        standard: standard
            .iter()
            .filter(|n| !taken.contains(n))
            .cloned()
            .collect(),
        taken,
        placeholder,
        hint,
    }
}

fn no_draft() -> Refusal {
    Refusal::new(ErrorCode::BadRequest, "no expression is being edited")
}

impl Replica {
    /// Opens the name step of a new member of `group`.
    pub fn start_naming(&mut self, group: ExpressionGroup) {
        self.panels_mut().expressions.naming = Some(group);
    }

    pub fn cancel_naming(&mut self) {
        self.panels_mut().expressions.naming = None;
    }

    /// Takes the name typed in the name step and opens the new member's
    /// draft. `false` while nothing is typed, or no name step is open.
    pub fn name_member(&mut self, typed: &str) -> Result<bool, NameProblem> {
        let Some(group) = self.panels.expressions.naming else {
            return Ok(false);
        };
        let naming = members(self).map_or_else(
            |_| Naming {
                group,
                title: String::new(),
                standard: Vec::new(),
                taken: Vec::new(),
                placeholder: "",
                hint: "",
            },
            |m| naming(&m, group),
        );
        let Some(name) = naming.check(typed)? else {
            return Ok(false);
        };
        let state = &mut self.panels_mut().expressions;
        state.naming = None;
        state.draft = Some(Draft::new(group, name));
        Ok(true)
    }

    /// Opens a new viseme of a lip sync name the model lacks.
    pub fn add_lip_sync_viseme(&mut self, name: &str) {
        self.panels_mut().expressions.draft =
            Some(Draft::new(ExpressionGroup::Viseme, name.to_owned()));
    }

    /// Opens a member's settings for editing. `false` when the model lacks
    /// it.
    pub fn edit_member(&mut self, group: ExpressionGroup, name: &str) -> bool {
        let Some(member) = members(self)
            .ok()
            .and_then(|m| m.of(group).iter().find(|m| m.name == name).cloned())
        else {
            return false;
        };
        self.panels_mut().expressions.draft =
            Some(Draft::editing(group, member.name, member.settings));
        true
    }

    pub fn cancel_draft(&mut self) {
        self.panels_mut().expressions.draft = None;
    }

    fn with_draft<R>(
        &mut self,
        change: impl FnOnce(&mut Draft, &[ParamOption]) -> R,
    ) -> Result<R, Refusal> {
        let params = param_options(self);
        let draft = self
            .panels_mut()
            .expressions
            .draft
            .as_mut()
            .ok_or_else(no_draft)?;
        Ok(change(draft, &params))
    }

    /// Adds a row: a control if there is one to set, else a param.
    pub fn add_draft_setting(&mut self) -> Result<(), Refusal> {
        self.with_draft(|draft, params| {
            let kind = if draft.controls().is_empty() {
                SettingKind::Param
            } else {
                SettingKind::Control
            };
            if let Some(setting) = draft.fresh(kind, params) {
                draft.push(setting);
            }
        })
    }

    /// Turns a row to a fresh one of `kind`; nothing when there is none to
    /// set.
    pub fn set_draft_kind(&mut self, key: u64, kind: SettingKind) -> Result<(), Refusal> {
        self.with_draft(|draft, params| {
            if let Some(fresh) = draft.fresh(kind, params)
                && let Some(row) = draft.row_mut(key)
            {
                *row = fresh;
            }
        })
    }

    /// Points a row at `name`, its value clamped into the control's range.
    pub fn set_draft_control(&mut self, key: u64, name: &str) -> Result<(), Refusal> {
        self.with_draft(|draft, _| {
            if let Some(row) = draft.row_mut(key) {
                *row = ExpressionSetting {
                    control: Some(name.to_owned()),
                    param: None,
                    value: clamp_control(name, row.value),
                };
            }
        })
    }

    pub fn set_draft_param(&mut self, key: u64, param: ParamId) -> Result<(), Refusal> {
        self.with_draft(|draft, _| {
            if let Some(row) = draft.row_mut(key) {
                *row = ExpressionSetting {
                    control: None,
                    param: Some(param),
                    value: row.value,
                };
            }
        })
    }

    /// A control row's value is clamped into its range.
    pub fn set_draft_value(&mut self, key: u64, value: f32) -> Result<(), Refusal> {
        self.with_draft(|draft, _| {
            if let Some(row) = draft.row_mut(key) {
                row.value = row
                    .control
                    .as_deref()
                    .map_or(value, |c| clamp_control(c, value));
            }
        })
    }

    pub fn remove_draft_setting(&mut self, key: u64) -> Result<(), Refusal> {
        self.with_draft(|draft, _| draft.rows.retain(|(k, _)| *k != key))
    }
}

impl Workbench {
    /// Stores the draft as one edit and closes it. A control outside the
    /// standard asks first; the draft stays open until the edit is stored.
    pub fn save_draft(&mut self, session: SessionId) -> Result<Sent, Refusal> {
        let replica = self.replica(session).ok_or_else(|| no_session(session))?;
        let draft = replica
            .panels
            .expressions
            .draft
            .clone()
            .ok_or_else(no_draft)?;
        if draft.rows.is_empty() {
            return Err(Refusal::new(
                ErrorCode::BadRequest,
                format!(
                    "Add at least one setting to save this {}.",
                    noun(draft.group)
                ),
            ));
        }
        let sent = self.send_official(
            session,
            Resend::Expression {
                group: draft.group,
                name: draft.name.clone(),
                settings: draft.rows.into_iter().map(|(_, s)| s).collect(),
            },
        )?;
        if sent == Sent::Done {
            self.expression_saved(session, draft.group, &draft.name);
        }
        Ok(sent)
    }
}

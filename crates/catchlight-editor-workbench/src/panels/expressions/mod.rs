//! The expressions panel: the model's expressions and visemes, each tried at
//! a live weight and authored as a list of settings, with the visemes lip
//! sync needs and the standard visemes.
//!
//! The React editor's `expressions-panel.tsx` is the record of what it shows
//! and does.

mod draft;

use catchlight_core::extension::Extension;
use catchlight_editor_protocol::{
    Command, ExpressionGroup, ExpressionInfo, ResponseBody, SessionId,
};
use catchlight_extension_expressions::{Expressions, LIP_SYNC_VISEMES};

use super::Question;
use super::official::{ExtensionWarnings, Unread, Warned, no_session, plural, read_official};
use crate::replica::Replica;
use crate::workbench::{Refusal, Workbench};

pub use draft::{
    ADD_SETTING, CONTINUE, DraftView, NAME_LABEL, NameProblem, Naming, STANDARD_NAMES, SettingKind,
    SettingRow, SettingTarget,
};

pub const LIP_SYNC_HELP: &str = "Lip sync drives only these four. From the voice it hears how \
    open the mouth is and whether the sound is spread, rounded or a hiss, then blends ae (open), \
    iy (wide), uw (round) and ss (hiss) by that. Bind all four for lip sync to work; it leaves \
    every other viseme at zero, so those show only when an animation or your code sets them.";

pub const NO_EXPRESSIONS: &str =
    "No expressions yet. An emotion such as happy means the same on every model.";
pub const NO_VISEMES: &str = "No visemes yet. Lip sync fades between them, over the expressions.";
pub const LIP_SYNC_MISSING: &str = "Missing: lip sync cannot show this shape";

pub const EXPRESSIONS_HEADING: &str = "Expressions";
pub const VISEMES_HEADING: &str = "Visemes";
pub const LIP_SYNC_HEADING: &str = "Lip sync";
pub const ADD_EXPRESSION: &str = "Add expression";
pub const ADD_VISEME: &str = "Add viseme";
pub const ADD_STANDARD_VISEMES: &str = "Add standard visemes";
/// A missing lip sync viseme's button that opens it as a new viseme.
pub const ADD_MISSING: &str = "Add";

/// A live weight slider moves in steps of this, over 0..1.
pub const WEIGHT_STEP: f32 = 0.01;

/// The expressions panel's working state on a replica.
#[derive(Debug, Default)]
pub struct State {
    /// The group a new member is being named in.
    pub(crate) naming: Option<ExpressionGroup>,
    pub(crate) draft: Option<draft::Draft>,
    /// What adding the standard visemes did last.
    pub(crate) report: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExpressionsView {
    Unread(Unread),
    Read(Box<ExpressionsPanel>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExpressionsPanel {
    pub warnings: ExtensionWarnings,
    pub expressions: Vec<ExpressionRow>,
    /// Shown below the expressions while there are none.
    pub expressions_hint: Option<&'static str>,
    /// The visemes lip sync drives, in its order, each present or missing.
    pub lip_sync: Vec<LipSyncEntry>,
    pub lip_sync_help: &'static str,
    /// The other visemes.
    pub visemes: Vec<ExpressionRow>,
    /// Shown below the visemes while there are none.
    pub visemes_hint: Option<&'static str>,
    /// What adding the standard visemes did, as in "Standard visemes: 4
    /// added, 0 replaced, 1 skipped."
    pub report: Option<String>,
    /// The name step of a new expression or viseme, when open.
    pub naming: Option<Naming>,
    /// The settings of the member being created or edited, when open.
    pub draft: Option<DraftView>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExpressionRow {
    pub group: ExpressionGroup,
    pub name: String,
    /// `None` while no live weight is set.
    pub live: Option<f32>,
    /// What the slider shows: the live weight, or 0.
    pub weight: f32,
    /// Two decimals.
    pub weight_text: String,
    pub settings: usize,
    /// As in "2 settings".
    pub settings_text: String,
    /// The warnings about its params, for the mark on the row.
    pub warnings: Vec<String>,
    /// The labels of its edit and delete buttons.
    pub edit_label: String,
    pub delete_label: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LipSyncEntry {
    Present(ExpressionRow),
    /// The model lacks it; adding it opens a new viseme of this name.
    Missing {
        name: String,
        text: &'static str,
    },
}

/// Both groups of the model's expressions, and the standard names.
pub(crate) struct Members {
    pub expressions: Vec<ExpressionInfo>,
    pub visemes: Vec<ExpressionInfo>,
    pub emotion_names: Vec<String>,
    pub viseme_names: Vec<String>,
}

impl Members {
    pub fn of(&self, group: ExpressionGroup) -> &[ExpressionInfo] {
        match group {
            ExpressionGroup::Expression => &self.expressions,
            ExpressionGroup::Viseme => &self.visemes,
        }
    }
}

/// `None` when this build cannot read them; `Err` says why.
pub(crate) fn members(replica: &Replica) -> Result<Members, Unread> {
    let session = replica.session();
    let body = read_official(
        replica,
        &Command::ExpressionList { session },
        "expressions and visemes",
    )?;
    Ok(match body.as_deref() {
        Some(ResponseBody::Expressions {
            expressions,
            visemes,
            emotion_names,
            viseme_names,
        }) => Members {
            expressions: expressions.clone(),
            visemes: visemes.clone(),
            emotion_names: emotion_names.clone(),
            viseme_names: viseme_names.clone(),
        },
        _ => Members {
            expressions: Vec::new(),
            visemes: Vec::new(),
            emotion_names: Vec::new(),
            viseme_names: Vec::new(),
        },
    })
}

/// "expression" or "viseme".
pub(crate) const fn noun(group: ExpressionGroup) -> &'static str {
    match group {
        ExpressionGroup::Expression => "expression",
        ExpressionGroup::Viseme => "viseme",
    }
}

impl Replica {
    /// What the expressions panel shows now.
    #[must_use]
    pub fn expressions(&self) -> ExpressionsView {
        let members = match members(self) {
            Ok(members) => members,
            Err(unread) => return ExpressionsView::Unread(unread),
        };
        let warned = Warned::of(self, Expressions::KEY);
        let inputs = self.inputs();
        let row = |group: ExpressionGroup, member: &ExpressionInfo| {
            let weights = match group {
                ExpressionGroup::Expression => &inputs.expressions,
                ExpressionGroup::Viseme => &inputs.visemes,
            };
            let live = weights.get(&member.name).copied();
            let weight = live.unwrap_or(0.0);
            ExpressionRow {
                group,
                name: member.name.clone(),
                live,
                weight,
                weight_text: format!("{weight:.2}"),
                settings: member.settings.len(),
                settings_text: plural(member.settings.len(), "setting"),
                warnings: warned.on(member.settings.iter().filter_map(|s| s.param.as_ref())),
                edit_label: format!("Edit {}", member.name),
                delete_label: format!("Delete {}", member.name),
            }
        };
        let state = &self.panels.expressions;
        ExpressionsView::Read(Box::new(ExpressionsPanel {
            expressions: members
                .expressions
                .iter()
                .map(|m| row(ExpressionGroup::Expression, m))
                .collect(),
            expressions_hint: members.expressions.is_empty().then_some(NO_EXPRESSIONS),
            lip_sync: LIP_SYNC_VISEMES
                .iter()
                .map(|name| {
                    members
                        .visemes
                        .iter()
                        .find(|v| v.name == *name)
                        .map_or_else(
                            || LipSyncEntry::Missing {
                                name: (*name).to_owned(),
                                text: LIP_SYNC_MISSING,
                            },
                            |m| LipSyncEntry::Present(row(ExpressionGroup::Viseme, m)),
                        )
                })
                .collect(),
            lip_sync_help: LIP_SYNC_HELP,
            visemes: members
                .visemes
                .iter()
                .filter(|v| !LIP_SYNC_VISEMES.contains(&v.name.as_str()))
                .map(|m| row(ExpressionGroup::Viseme, m))
                .collect(),
            visemes_hint: members.visemes.is_empty().then_some(NO_VISEMES),
            report: state.report.clone(),
            naming: state.naming.map(|group| draft::naming(&members, group)),
            draft: state.draft.as_ref().map(|d| draft::draft_view(self, d)),
            warnings: warned.list,
        }))
    }

    /// Sets a member's live weight; 0 clears it. Posing, never an edit.
    pub fn set_member_weight(&mut self, group: ExpressionGroup, name: &str, weight: f32) {
        let weight = (weight != 0.0).then_some(weight);
        match group {
            ExpressionGroup::Expression => self.set_expression_weight(name, weight),
            ExpressionGroup::Viseme => self.set_viseme_weight(name, weight),
        }
    }
}

/// "Add the standard visemes" to a model that has visemes already:
/// [`Answer::Keep`] keeps those of a standard name, [`Answer::Replace`]
/// replaces them with the standard settings, [`Answer::Cancel`] adds none.
///
/// [`Answer::Keep`]: crate::Answer::Keep
/// [`Answer::Replace`]: crate::Answer::Replace
/// [`Answer::Cancel`]: crate::Answer::Cancel
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandardVisemes {
    pub title: &'static str,
    pub text: String,
    pub keep: &'static str,
    pub replace: &'static str,
}

impl StandardVisemes {
    fn new(visemes: usize) -> Self {
        Self {
            title: "Add the standard visemes",
            text: format!(
                "This model already has {}. Keep the ones that share a standard name, or \
                 replace them with the standard settings? Every missing standard viseme is \
                 added either way.",
                plural(visemes, "viseme")
            ),
            keep: "Keep mine",
            replace: "Replace them",
        }
    }
}

impl Workbench {
    /// Deletes a member, and its live weight with it.
    pub fn delete_expression(
        &mut self,
        session: SessionId,
        group: ExpressionGroup,
        name: &str,
    ) -> Result<(), Refusal> {
        self.send(Command::ExpressionDelete {
            session,
            group,
            name: name.to_owned(),
        })?;
        if let Some(replica) = self.replica_mut(session) {
            replica.set_member_weight(group, name, 0.0);
        }
        Ok(())
    }

    /// Adds the standard visemes at once to a model with none; otherwise
    /// asks whether to keep or replace those of a standard name.
    pub fn add_standard_visemes(&mut self, session: SessionId) -> Result<(), Refusal> {
        let replica = self.replica(session).ok_or_else(|| no_session(session))?;
        let visemes = members(replica).map_or(0, |m| m.visemes.len());
        if visemes == 0 {
            return self.send_standard_visemes(session, false);
        }
        self.ask(
            session,
            Question::StandardVisemes(StandardVisemes::new(visemes)),
        );
        Ok(())
    }

    pub(crate) fn send_standard_visemes(
        &mut self,
        session: SessionId,
        replace: bool,
    ) -> Result<(), Refusal> {
        let done = self.send(Command::VisemeAddStandard { session, replace })?;
        if let ResponseBody::VisemesAdded {
            added,
            replaced,
            skipped,
        } = done.body
            && let Some(replica) = self.replica_mut(session)
        {
            replica.panels_mut().expressions.report = Some(format!(
                "Standard visemes: {} added, {} replaced, {} skipped.",
                added.len(),
                replaced.len(),
                skipped.len()
            ));
        }
        Ok(())
    }

    /// Closes the draft once what it held is stored.
    pub(crate) fn expression_saved(
        &mut self,
        session: SessionId,
        group: ExpressionGroup,
        name: &str,
    ) {
        let Some(replica) = self.replica_mut(session) else {
            return;
        };
        if replica
            .panels
            .expressions
            .draft
            .as_ref()
            .is_some_and(|d| d.group == group && d.name == name)
        {
            replica.panels_mut().expressions.draft = None;
        }
    }
}

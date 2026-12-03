//! The params panel: posing each param, its settings, new params and the
//! sweep (`ParamsPanel`, `MotionToggle` and `usePoseSweep` in
//! `posing-panel.tsx`; `param-slider.tsx`, `param-list.tsx` and
//! `param-actions.ts`).

pub mod keys;
mod sweep;

use std::collections::HashMap;

use catchlight_editor_protocol::{
    Command, NodeId, ParamId, ParamInfo, ResponseBody, ReviewTarget, SessionId,
};

pub use keys::KeyMarker;
pub use sweep::{SWEEP_FRAME, SWEEP_RADIAN};

use crate::modes::Mode;
use crate::panels::official::EmptyState;
use crate::panels::properties::{NumberRule, shown};
use crate::panels::review::{CommentButton, ReviewBadge, ReviewMarks};
use crate::panels::structure::{MESH_HOLDS, editable, find, root_of, tree_of};
use crate::replica::Replica;
use crate::workbench::{Refusal, Workbench};

pub const NO_PARAMS: EmptyState = EmptyState {
    icon: "settings",
    title: "No params",
    text: "Create a param to drive transforms, opacity, tint, or mesh deform bindings.",
};

pub const NO_MATCHING_PARAMS: EmptyState = EmptyState {
    icon: "search",
    title: "No matching params",
    text: "Try a different name or clear the search to see all params.",
};

pub const DRIVEN_RUNNING: &str = "Motion responses move these. Pause motion to pose them by hand.";
pub const DRIVEN_PAUSED: &str = "Motion is paused, so these pose like any param.";

pub const RANGE_INVERTED: &str = "Maximum must be greater than minimum.";
pub const DEFAULT_OUTSIDE: &str = "Default must be inside the param’s range.";
pub const NEW_PARAM_HINT: &str =
    "Each binding owns its key positions. Recording adds keys where you edit.";
pub const SETTINGS_HINT: &str =
    "Preview the range and default value. Edit key positions on each binding.";

// The panel's tools and groups (`ParamsPanel` in `posing-panel.tsx`).
pub const PARAM_SEARCH_LABEL: &str = "Search params";
pub const PARAM_SEARCH_PLACEHOLDER: &str = "Find a param…";
pub const NEW_PARAM: &str = "New param";
pub const DRIVEN_HEADING: &str = "Driven by motion";
/// Before the driving response's name on a driven card.
pub const DRIVEN_BY: &str = "Driven by";
/// The tooltip of a selected card's reset.
pub const RESET_TITLE: &str = "Restore default pose";

// The new-param form (`NewParamDialog`), whose fields the settings repeat.
pub const NEW_PARAM_TITLE: &str = "Create a param";
pub const NAME_LABEL: &str = "Name";
pub const NAME_PLACEHOLDER: &str = "e.g. Head turn";
pub const RANGE_LABEL: &str = "Range";
pub const MINIMUM_LABEL: &str = "Minimum";
pub const MAXIMUM_LABEL: &str = "Maximum";
pub const MINIMUM_UNIT: &str = "Min";
pub const MAXIMUM_UNIT: &str = "Max";
pub const DEFAULT_LABEL: &str = "Default";
pub const DEFAULT_VALUE_LABEL: &str = "Default value";
pub const CANCEL: &str = "Cancel";
pub const CREATE_PARAM: &str = "Create param";

// A param's settings. The web's `ParamFieldsRoot` is a bare row whose
// delete is "×" with [`ParamSettings::delete_title`]; the native dialog
// lays its fields out as the new-param form does and names the button.
pub const SETTINGS_TITLE: &str = "Param settings";
pub const DELETE_PARAM: &str = "Delete param";

/// A pose this close to the default counts as the default, in param units
/// (`ParamCard`).
const AT_DEFAULT: f32 = 1e-4;

/// The params panel's working state on a replica.
#[derive(Debug, Default)]
pub struct State {
    search: String,
    new_param: Option<NewParam>,
    settings: Option<ParamId>,
    sweep: Option<sweep::Sweep>,
    /// The person paused motion responses; the scene's playback holds the
    /// same, which the UI does not lock the scene to read.
    motion_paused: bool,
}

/// The new-param form's fields as they stand.
#[derive(Debug, Clone, PartialEq)]
pub struct NewParam {
    pub name: String,
    pub min: f32,
    pub max: f32,
    pub default: f32,
}

impl Default for NewParam {
    /// The form's starting values (`NewParamDialog`).
    fn default() -> Self {
        Self {
            name: String::new(),
            min: -1.0,
            max: 1.0,
            default: 0.0,
        }
    }
}

impl NewParam {
    /// Why the form cannot be created as it stands, for a person; a blank
    /// name only disables it.
    #[must_use]
    pub fn problem(&self) -> Option<&'static str> {
        if self.min >= self.max {
            Some(RANGE_INVERTED)
        } else if self.default < self.min || self.default > self.max {
            Some(DEFAULT_OUTSIDE)
        } else {
            None
        }
    }

    #[must_use]
    pub fn valid(&self) -> bool {
        !self.name.trim().is_empty() && self.problem().is_none()
    }
}

/// A number on the new-param form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewParamField {
    Min,
    Max,
    Default,
}

/// A number in a param's settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamBound {
    Min,
    Max,
    Default,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParamsView {
    pub search: String,
    /// Params a person poses.
    pub posed: Vec<ParamCard>,
    /// Params a motion response drives, under "Driven by motion".
    pub driven: Vec<ParamCard>,
    /// Said over the driven group.
    pub driven_hint: Option<&'static str>,
    pub empty: Option<EmptyState>,
    pub new_param: Option<NewParamView>,
    pub settings: Option<ParamSettings>,
    /// Mesh mode holds the panel: it shows but takes nothing.
    pub inert: bool,
    /// Said in place of the params while mesh mode holds the pose.
    pub held: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParamCard {
    pub param: ParamId,
    pub name: String,
    pub selected: bool,
    /// The motion response driving it, to jump to.
    pub driver: Option<Driver>,
    /// "Edit Head turn", the settings button's label.
    pub settings_label: String,
    /// "Head turn value", the number field's label.
    pub value_label: String,
    pub value: f32,
    pub shown: String,
    pub min: f32,
    pub max: f32,
    pub min_shown: String,
    pub max_shown: String,
    /// A running motion response holds it: the slider, the number and reset
    /// are disabled.
    pub held: bool,
    /// "Default" when posed at its default, else "Reset".
    pub reset_label: &'static str,
    /// The number field's limits.
    pub rule: NumberRule,
    /// The open review threads about the param.
    pub review: Option<ReviewBadge>,
    pub comment: CommentButton,
}

/// The motion response a driven param's card names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Driver {
    pub node: NodeId,
    pub name: String,
    /// "Select the motion response “Hair spring”".
    pub title: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NewParamView {
    pub form: NewParam,
    pub can_create: bool,
    pub problem: Option<&'static str>,
    /// The default field takes values inside the range.
    pub default_rule: NumberRule,
}

/// A param's settings dialog.
#[derive(Debug, Clone, PartialEq)]
pub struct ParamSettings {
    pub card: ParamCard,
    pub default: f32,
    /// "Delete Head and its 3 binding(s)".
    pub delete_title: String,
    /// A pose-only strip: the ends and the default.
    pub keys: Vec<KeyMarker>,
}

/// The dock's sweep of the selected param, among the dock's actions
/// whatever tab is open (`data-catchlight-dock-actions` in
/// `CatchlightEditor.tsx`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SweepButton {
    pub enabled: bool,
    pub playing: bool,
    pub label: &'static str,
    /// "pause" while it plays, else "play".
    pub icon: &'static str,
    pub title: Option<&'static str>,
}

impl SweepButton {
    /// The button while no sweep plays.
    pub(crate) const fn stopped(enabled: bool, title: Option<&'static str>) -> Self {
        Self {
            enabled,
            playing: false,
            label: "Play sweep",
            icon: "play",
            title,
        }
    }
}

/// The dock's motion toggle, among its actions while some param is driven
/// (`DrivenMotionToggle` in `CatchlightEditor.tsx`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MotionToggle {
    pub label: &'static str,
    pub icon: &'static str,
    /// Shown pressed.
    pub active: bool,
    pub enabled: bool,
    pub title: &'static str,
}

/// `param_list` at the replica's revision.
pub(crate) fn params_of(replica: &Replica) -> Vec<ParamInfo> {
    with_params(replica, <[ParamInfo]>::to_vec)
}

/// Reads `param_list` at the replica's revision in place, without copying
/// the list as [`params_of`] does.
fn with_params<R>(replica: &Replica, read: impl FnOnce(&[ParamInfo]) -> R) -> R {
    let answer = replica.query(&Command::ParamList {
        session: replica.session(),
    });
    match answer.as_deref() {
        Ok(ResponseBody::Params { params }) => read(params),
        _ => read(&[]),
    }
}

pub(crate) fn param_of(replica: &Replica, param: &ParamId) -> Option<ParamInfo> {
    with_params(replica, |params| {
        params.iter().find(|p| &p.id == param).cloned()
    })
}

impl Replica {
    /// Whether motion responses run now: not paused and not held by an
    /// editing mode. Read from the replica's own record of both, as the
    /// scene's would wait on the render thread.
    #[must_use]
    pub fn motion_responses_running(&self) -> bool {
        self.mode() == Mode::Arrange && !self.panels.params.motion_paused
    }

    /// A running motion response writes this param, so posing it would be
    /// overridden.
    #[must_use]
    pub fn param_held(&self, param: &ParamInfo) -> bool {
        param.driven_by.is_some() && self.motion_responses_running()
    }

    /// A person cannot pose the param now: a running motion response
    /// holds it, or mesh mode holds the whole pose.
    fn pose_frozen(&self, param: &ParamInfo) -> bool {
        self.mode() == Mode::Mesh || self.param_held(param)
    }

    /// Where the param is posed now: its default until something poses it.
    #[must_use]
    pub fn param_now(&self, param: &ParamInfo) -> f32 {
        self.param_value(&param.id).unwrap_or(param.default)
    }

    fn param_card(
        &self,
        param: &ParamInfo,
        value: f32,
        running: bool,
        names: &dyn Fn(&NodeId) -> String,
        marks: &ReviewMarks,
    ) -> ParamCard {
        let target = ReviewTarget::Param {
            param: param.id.clone(),
        };
        ParamCard {
            param: param.id.clone(),
            name: param.name.clone(),
            selected: self.selected_param() == Some(&param.id),
            driver: param.driven_by.as_ref().map(|node| {
                let name = names(node);
                Driver {
                    node: node.clone(),
                    title: format!("Select the motion response “{name}”"),
                    name,
                }
            }),
            settings_label: format!("Edit {}", param.name),
            value_label: format!("{} value", param.name),
            value,
            shown: shown(value),
            min: param.min,
            max: param.max,
            min_shown: shown(param.min),
            max_shown: shown(param.max),
            held: running && param.driven_by.is_some(),
            reset_label: if (value - param.default).abs() < AT_DEFAULT {
                "Default"
            } else {
                "Reset"
            },
            rule: NumberRule::between(param.min, param.max),
            review: marks.badge(&target, &param.name),
            comment: ReviewMarks::comment(target, &param.name),
        }
    }

    pub fn params_panel(&self) -> ParamsView {
        let state = &self.panels.params;
        let marks = self.review_marks();
        let params = params_of(self);
        let tree = tree_of(self);
        let root = tree.as_deref().and_then(root_of);
        let names = |node: &NodeId| {
            root.and_then(|root| find(root, node))
                .map_or_else(|| node.to_string(), |n| n.name.clone())
        };
        let running = self.motion_responses_running();
        // One hold of the scene for every card's pose, not one per card.
        let values: HashMap<ParamId, f32> = {
            let scene = self.scene().lock();
            params
                .iter()
                .map(|p| {
                    (
                        p.id.clone(),
                        scene.view().param_value(&p.id).unwrap_or(p.default),
                    )
                })
                .collect()
        };
        let value = |p: &ParamInfo| values.get(&p.id).copied().unwrap_or(p.default);
        let needle = state.search.trim().to_lowercase();
        let showing: Vec<&ParamInfo> = params
            .iter()
            .filter(|p| p.name.to_lowercase().contains(&needle))
            .collect();
        let (driven, posed): (Vec<&ParamInfo>, Vec<&ParamInfo>) =
            showing.iter().partition(|p| p.driven_by.is_some());
        let empty = if params.is_empty() {
            Some(NO_PARAMS)
        } else if showing.is_empty() {
            Some(NO_MATCHING_PARAMS)
        } else {
            None
        };
        let settings = state
            .settings
            .as_ref()
            .and_then(|id| params.iter().find(|p| &p.id == id))
            .map(|param| {
                let positions = keys::pose_positions(param);
                ParamSettings {
                    card: self.param_card(param, value(param), running, &names, &marks),
                    default: param.default,
                    delete_title: format!(
                        "Delete {} and its {} binding(s)",
                        param.name, param.bindings
                    ),
                    keys: keys::markers(param, &positions, value(param), false, None),
                }
            });
        let mesh = self.mode() == Mode::Mesh;
        ParamsView {
            inert: mesh,
            held: mesh.then_some(MESH_HOLDS),
            search: state.search.clone(),
            posed: posed
                .iter()
                .map(|p| self.param_card(p, value(p), running, &names, &marks))
                .collect(),
            driven_hint: (!driven.is_empty()).then_some(if running {
                DRIVEN_RUNNING
            } else {
                DRIVEN_PAUSED
            }),
            driven: driven
                .iter()
                .map(|p| self.param_card(p, value(p), running, &names, &marks))
                .collect(),
            empty,
            new_param: state.new_param.as_ref().map(|form| NewParamView {
                can_create: form.valid(),
                problem: form.problem(),
                default_rule: NumberRule::between(form.min, form.max),
                form: form.clone(),
            }),
            settings,
        }
    }

    /// The dock's sweep button for the selected param.
    pub(crate) fn sweep_button(&self) -> SweepButton {
        let running = self.motion_responses_running();
        let selected = self.selected_param().and_then(|id| param_of(self, id));
        let held = selected
            .as_ref()
            .is_some_and(|p| running && p.driven_by.is_some());
        let enabled = selected.is_some() && !held && self.mode() == Mode::Arrange;
        let title = held.then_some("A motion response moves this param. Pause motion to sweep it.");
        if self.panels.params.sweep.is_some() {
            SweepButton {
                playing: true,
                label: "Stop sweep",
                icon: "pause",
                ..SweepButton::stopped(enabled, title)
            }
        } else {
            SweepButton::stopped(enabled, title)
        }
    }

    /// The dock's motion toggle; `None` while no param is driven.
    pub(crate) fn motion_toggle(&self) -> Option<MotionToggle> {
        if !with_params(self, |params| params.iter().any(|p| p.driven_by.is_some())) {
            return None;
        }
        let (running, paused) = (
            self.motion_responses_running(),
            self.panels.params.motion_paused,
        );
        // An editing mode holds motion without the person pausing it.
        let hold = self.mode() != Mode::Arrange || (!paused && !running);
        Some(MotionToggle {
            icon: "response",
            label: if hold {
                "Motion paused"
            } else if paused {
                "Resume motion"
            } else {
                "Pause motion"
            },
            active: paused || hold,
            enabled: !hold,
            title: if hold {
                "Motion responses are paused while you edit"
            } else if paused {
                "Let motion responses move their params again"
            } else {
                "Stop motion responses so you can pose their params by hand"
            },
        })
    }

    pub fn set_param_search(&mut self, text: impl Into<String>) {
        self.panels.params.search = text.into();
        self.changed();
    }

    /// Poses a param from its slider, within its range. A param a running
    /// motion response holds is not posed.
    pub fn slide_param(&mut self, param: &ParamId, value: f32) -> bool {
        let Some(info) = param_of(self, param) else {
            return false;
        };
        if self.pose_frozen(&info) || !value.is_finite() {
            return false;
        }
        self.set_param(param, value.clamp(info.min, info.max))
    }

    /// Poses a param from its number field's text; text that is no edit
    /// by the field's rule poses nothing.
    pub fn commit_param_value(&mut self, param: &ParamId, text: &str) -> bool {
        let Some(info) = param_of(self, param) else {
            return false;
        };
        if self.pose_frozen(&info) {
            return false;
        }
        let rule = NumberRule::between(info.min, info.max);
        match rule.accept(text, self.param_now(&info)) {
            Some(value) => self.set_param(param, value),
            None => false,
        }
    }

    /// Back to the param's default pose.
    pub fn reset_param(&mut self, param: &ParamId) -> bool {
        let Some(info) = param_of(self, param) else {
            return false;
        };
        !self.pose_frozen(&info) && self.set_param(param, info.default)
    }

    /// Pauses this tab's motion responses, or lets them run; never an edit.
    pub fn pause_motion(&mut self, paused: bool) {
        self.panels.params.motion_paused = paused;
        self.with_scene(|scene| scene.view_mut().set_motion_paused(paused));
    }

    pub fn open_new_param(&mut self) {
        self.panels.params.new_param = Some(NewParam::default());
        self.changed();
    }

    pub fn close_new_param(&mut self) {
        if self.panels.params.new_param.take().is_some() {
            self.changed();
        }
    }

    /// The name as typed so far: whether the form can be created follows it.
    pub fn set_new_param_name(&mut self, name: impl Into<String>) {
        if let Some(form) = &mut self.panels.params.new_param {
            form.name = name.into();
            self.changed();
        }
    }

    /// Commits a number on the new-param form. The default takes only
    /// values inside the range.
    pub fn commit_new_param_number(&mut self, field: NewParamField, text: &str) {
        let Some(form) = &mut self.panels.params.new_param else {
            return;
        };
        let (rule, slot) = match field {
            NewParamField::Min => (NumberRule::ANY, &mut form.min),
            NewParamField::Max => (NumberRule::ANY, &mut form.max),
            NewParamField::Default => (NumberRule::between(form.min, form.max), &mut form.default),
        };
        if let Some(value) = rule.accept(text, *slot) {
            *slot = value;
            self.changed();
        }
    }

    pub fn open_param_settings(&mut self, param: &ParamId) {
        self.panels.params.settings = Some(param.clone());
        self.changed();
    }

    pub fn close_param_settings(&mut self) {
        if self.panels.params.settings.take().is_some() {
            self.changed();
        }
    }
}

impl Workbench {
    /// Creates the param the form describes, selects it and closes the
    /// form. Refused, with the form's own message, while it is not valid.
    pub fn create_param(&mut self, session: SessionId) -> Result<ParamId, Refusal> {
        let replica = editable(self, session)?;
        let Some(form) = replica.panels.params.new_param.clone() else {
            return Err(Refusal::new(
                catchlight_editor_protocol::ErrorCode::BadRequest,
                "no new param is being made",
            ));
        };
        if !form.valid() {
            return Err(Refusal::new(
                catchlight_editor_protocol::ErrorCode::BadRequest,
                form.problem().unwrap_or("Name the param."),
            ));
        }
        let done = self.send(Command::ParamAdd {
            session,
            name: form.name.trim().to_owned(),
            min: form.min,
            max: form.max,
            default: form.default,
            param: None,
        })?;
        let ResponseBody::Param { param } = done.body else {
            return Err(Refusal::new(
                catchlight_editor_protocol::ErrorCode::BadRequest,
                "the host did not answer with the param it added",
            ));
        };
        if let Some(replica) = self.replica_mut(session) {
            replica.select_param(Some(param.clone()));
            replica.close_new_param();
        }
        Ok(param)
    }

    /// Renames a param; blank or unchanged text sends nothing.
    pub fn rename_param(
        &mut self,
        session: SessionId,
        param: ParamId,
        text: &str,
    ) -> Result<(), Refusal> {
        let Some(info) = param_of(editable(self, session)?, &param) else {
            return Ok(());
        };
        let name = text.trim();
        if name.is_empty() || name == info.name {
            return Ok(());
        }
        self.send(Command::ParamSet {
            session,
            param,
            name: Some(name.to_owned()),
            min: None,
            max: None,
            default: None,
        })
        .map(drop)
    }

    /// Commits a param's minimum, maximum or default. Text that is no
    /// number, or the value it has, sends nothing; the host judges the
    /// range. Key positions are fractions of the range, so they stay put.
    pub fn commit_param_bound(
        &mut self,
        session: SessionId,
        param: ParamId,
        bound: ParamBound,
        text: &str,
    ) -> Result<(), Refusal> {
        let Some(info) = param_of(editable(self, session)?, &param) else {
            return Ok(());
        };
        let current = match bound {
            ParamBound::Min => info.min,
            ParamBound::Max => info.max,
            ParamBound::Default => info.default,
        };
        let Some(value) = NumberRule::ANY.accept(text, current) else {
            return Ok(());
        };
        let field = Some(value);
        self.send(Command::ParamSet {
            session,
            param,
            name: None,
            min: field.filter(|_| bound == ParamBound::Min),
            max: field.filter(|_| bound == ParamBound::Max),
            default: field.filter(|_| bound == ParamBound::Default),
        })
        .map(drop)
    }

    /// Deletes a param and every binding it drives, closing its settings.
    pub fn delete_param(&mut self, session: SessionId, param: ParamId) -> Result<(), Refusal> {
        editable(self, session)?;
        self.send(Command::ParamDelete { session, param })?;
        if let Some(replica) = self.replica_mut(session) {
            replica.close_param_settings();
        }
        Ok(())
    }

    /// Selects the motion response that drives `param`.
    pub fn select_param_driver(
        &mut self,
        session: SessionId,
        param: &ParamId,
    ) -> Result<(), Refusal> {
        let driver = param_of(editable(self, session)?, param).and_then(|p| p.driven_by);
        match driver {
            Some(node) => self.select(session, Some(node)),
            None => Ok(()),
        }
    }
}

//! Manual edits told to the agent. Each edit batch the person makes by
//! hand in manual mode drafts an unsent thread from them on each thing it
//! changed, as in "I changed Shirt's opacity by hand", which they can edit
//! or delete before Send. Later edits to the same thing join its draft
//! while the draft is unsent and still reads as it was written.

use catchlight_editor_protocol::{
    Command, CommandKind, EditOp, ExpressionGroup, NodeId, NodePatch, ParamId, Rename,
    ResponseBody, ReviewTarget, SessionId, ThreadId,
};

use crate::panels::official::{param_options, tree_entries};
use crate::panels::review::is_unsent;
use crate::replica::Replica;
use crate::workbench::Workbench;

/// What one edit did to one thing.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Change {
    /// An aspect of the thing changed, as "opacity".
    Aspect(&'static str),
    /// What the person did, after "I", as "deleted Shirt".
    Act(String),
}

/// One thing a batch changed, named as the model named it before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Touch {
    target: ReviewTarget,
    /// The thing's name, for "Shirt's opacity".
    name: String,
    change: Change,
}

/// The draft written for one thing, to join later edits to.
#[derive(Debug, Clone)]
struct Draft {
    session: SessionId,
    target: ReviewTarget,
    name: String,
    thread: ThreadId,
    comment: u64,
    aspects: Vec<&'static str>,
    acts: Vec<String>,
    body: String,
}

/// The drafts this window wrote, newest last.
#[derive(Debug, Default)]
pub struct Drafted(Vec<Draft>);

fn and_list(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn body(name: &str, aspects: &[&'static str], acts: &[String]) -> String {
    let mut sentences = Vec::new();
    if !aspects.is_empty() {
        sentences.push(format!("I changed {name}'s {} by hand.", and_list(aspects)));
    }
    sentences.extend(acts.iter().map(|act| format!("I {act} by hand.")));
    sentences.join(" ")
}

fn patch_aspects(patch: &NodePatch) -> Vec<&'static str> {
    let NodePatch {
        name,
        translate,
        rotate,
        scale,
        z_order,
        opacity,
        enabled,
        texture,
        lock_to_root,
        blend_mode,
        tint,
        screen_tint,
        mask_threshold,
        propagate_meshgroup,
        mg_translate_children,
    } = patch;
    [
        (name.is_some(), "name"),
        (translate.is_some(), "position"),
        (rotate.is_some(), "rotation"),
        (scale.is_some(), "scale"),
        (z_order.is_some(), "draw order"),
        (opacity.is_some(), "opacity"),
        (enabled.is_some(), "visibility"),
        (texture.is_some(), "artwork"),
        (lock_to_root.is_some(), "lock to the root"),
        (blend_mode.is_some(), "blend mode"),
        (tint.is_some(), "tint"),
        (screen_tint.is_some(), "screen tint"),
        (mask_threshold.is_some(), "mask threshold"),
        (
            propagate_meshgroup.is_some() || mg_translate_children.is_some(),
            "mesh group settings",
        ),
    ]
    .into_iter()
    .filter_map(|(set, aspect)| set.then_some(aspect))
    .collect()
}

/// Names the model's things as they are now, before the edit lands.
struct Names<'a> {
    replica: &'a Replica,
    nodes: Vec<crate::panels::official::TreeEntry>,
    params: Vec<crate::panels::official::ParamOption>,
}

impl<'a> Names<'a> {
    fn of(replica: &'a Replica) -> Self {
        Self {
            replica,
            nodes: tree_entries(replica),
            params: param_options(replica),
        }
    }

    fn node(&self, node: &NodeId) -> String {
        self.nodes
            .iter()
            .find(|e| &e.id == node)
            .map_or_else(|| node.to_string(), |e| e.name.clone())
    }

    fn param(&self, param: &ParamId) -> String {
        self.params
            .iter()
            .find(|p| &p.id == param)
            .map_or_else(|| param.to_string(), |p| p.name.clone())
    }

    fn on_node(&self, node: &NodeId, aspect: &'static str) -> Touch {
        Touch {
            target: ReviewTarget::Node { node: node.clone() },
            name: self.node(node),
            change: Change::Aspect(aspect),
        }
    }

    fn on_param(&self, param: &ParamId, aspect: &'static str) -> Touch {
        Touch {
            target: ReviewTarget::Param {
                param: param.clone(),
            },
            name: format!("the param {}", self.param(param)),
            change: Change::Aspect(aspect),
        }
    }

    fn on_model(&self, act: String) -> Touch {
        Touch {
            target: ReviewTarget::Model,
            name: self.replica.title().to_owned(),
            change: Change::Act(act),
        }
    }

    fn op(&self, op: &EditOp, out: &mut Vec<Touch>) {
        match op {
            EditOp::NodeAdd { name, kind, .. } => out.push(self.on_model(format!(
                "added {}",
                name.clone()
                    .unwrap_or_else(|| format!("a {}", format!("{kind:?}").to_lowercase()))
            ))),
            EditOp::NodeSet { node, patch } => {
                out.extend(
                    patch_aspects(patch)
                        .into_iter()
                        .map(|a| self.on_node(node, a)),
                );
            }
            EditOp::NodeReparent { edit } => {
                out.push(self.on_node(&edit.node, "place in the tree"));
            }
            EditOp::NodeReorder { edit } => out.push(self.on_node(&edit.node, "place in the tree")),
            EditOp::MeshSet { edit } => out.push(self.on_node(&edit.node, "mesh")),
            EditOp::BindingKeyInsert { edit, .. } => out.push(self.on_node(&edit.node, "bindings")),
            EditOp::BindingKeyDelete { edit, .. } => out.push(self.on_node(&edit.node, "bindings")),
            EditOp::BindingKeyMove { edit, .. } => out.push(self.on_node(&edit.node, "bindings")),
            EditOp::BindingAdd { edit, .. } => out.push(self.on_node(&edit.node, "bindings")),
            EditOp::BindingCellsSet { edit, .. } => out.push(self.on_node(&edit.node, "bindings")),
            EditOp::BindingCellsUnset { edit, .. } => {
                out.push(self.on_node(&edit.node, "bindings"));
            }
            EditOp::BindingDelete { edit, .. } => out.push(self.on_node(&edit.node, "bindings")),
            EditOp::BindingInterpolationSet { edit, .. } => {
                out.push(self.on_node(&edit.node, "bindings"));
            }
            EditOp::MaskAdd { edit } => out.push(self.on_node(&edit.node, "masks")),
            EditOp::MaskDelete { edit } => out.push(self.on_node(&edit.node, "masks")),
            EditOp::SlotAdd { node, .. } => out.push(self.on_node(node, "vertex slots")),
            EditOp::SlotFill { edit } => out.push(self.on_node(&edit.node, "vertex slots")),
            EditOp::SlotClear { edit } => out.push(self.on_node(&edit.node, "vertex slots")),
            EditOp::SlotDelete { edit } => out.push(self.on_node(&edit.node, "vertex slots")),
            EditOp::WeldSet { edit } => out.push(self.on_node(&edit.a, "welds")),
            EditOp::WeldDelete { edit } => out.push(self.on_node(&edit.a, "welds")),
            EditOp::NodeDelete { node } => {
                out.push(self.on_model(format!("deleted {}", self.node(node))));
            }
            EditOp::MotionResponseSet { node, .. } => {
                out.push(self.on_node(node, "motion response"));
            }
            EditOp::ParamSet {
                param,
                min,
                max,
                default,
            } => {
                if min.is_some() || max.is_some() {
                    out.push(self.on_param(param, "range"));
                }
                if default.is_some() {
                    out.push(self.on_param(param, "default"));
                }
            }
            EditOp::ClipSet { clip } => {
                out.push(self.on_model(format!("set the clip {}", clip.name)));
            }
            EditOp::ClipRemove { name } => {
                out.push(self.on_model(format!("removed the clip {name}")));
            }
        }
    }

    /// What `command` changes, by thing; `None` for a command that is not
    /// an edit by hand: posing, review, history, versions and sessions.
    fn command(&self, command: &Command) -> Option<Vec<Touch>> {
        if command.kind() != CommandKind::Edit {
            return None;
        }
        let mut out = Vec::new();
        match command {
            Command::EditApply { edits, .. } => {
                for op in edits {
                    self.op(op, &mut out);
                }
            }
            Command::NodeAdd { name, kind, .. } => out.push(self.on_model(format!(
                "added {}",
                name.clone()
                    .unwrap_or_else(|| format!("a {}", format!("{kind:?}").to_lowercase()))
            ))),
            Command::NodeSet { node, patch, .. } => {
                out.extend(
                    patch_aspects(patch)
                        .into_iter()
                        .map(|a| self.on_node(node, a)),
                );
            }
            Command::NodeReparent { edit, .. } => {
                out.push(self.on_node(&edit.node, "place in the tree"));
            }
            Command::NodeReorder { edit, .. } => {
                out.push(self.on_node(&edit.node, "place in the tree"));
            }
            Command::NodeDuplicate { node, .. } => {
                out.push(self.on_model(format!("duplicated {}", self.node(node))));
            }
            Command::NodeDelete { node, .. } => {
                out.push(self.on_model(format!("deleted {}", self.node(node))));
            }
            Command::RenameId { rename, .. } => match rename {
                Rename::Node { from, .. } => out.push(self.on_node(from, "Id")),
                Rename::Param { from, .. } => out.push(self.on_param(from, "Id")),
                Rename::Texture { from, .. } => {
                    out.push(self.on_model(format!("renamed the artwork {from}")));
                }
                Rename::Slot { node, .. } => out.push(self.on_node(node, "vertex slots")),
            },
            Command::MaskAdd { edit, .. } => out.push(self.on_node(&edit.node, "masks")),
            Command::MaskDelete { edit, .. } => out.push(self.on_node(&edit.node, "masks")),
            Command::MotionResponseSet { node, .. } => {
                out.push(self.on_node(node, "motion response"));
            }
            Command::TextureAdd { node, .. } => out.push(self.on_node(node, "artwork")),
            Command::ParamAdd { name, .. } => {
                out.push(self.on_model(format!("added the param {name}")));
            }
            Command::ParamSet {
                param,
                name,
                min,
                max,
                default,
                ..
            } => {
                if name.is_some() {
                    out.push(self.on_param(param, "name"));
                }
                if min.is_some() || max.is_some() {
                    out.push(self.on_param(param, "range"));
                }
                if default.is_some() {
                    out.push(self.on_param(param, "default"));
                }
            }
            Command::ParamDelete { param, .. } => {
                out.push(self.on_model(format!("deleted the param {}", self.param(param))));
            }
            Command::BindingKeyInsert { edit, .. } => {
                out.push(self.on_node(&edit.node, "bindings"));
            }
            Command::BindingKeyDelete { edit, .. } => {
                out.push(self.on_node(&edit.node, "bindings"));
            }
            Command::BindingKeyMove { edit, .. } => out.push(self.on_node(&edit.node, "bindings")),
            Command::BindingCellsSet { edit, .. } => out.push(self.on_node(&edit.node, "bindings")),
            Command::BindingCellsUnset { edit, .. } => {
                out.push(self.on_node(&edit.node, "bindings"));
            }
            Command::BindingAdd { edit, .. } => out.push(self.on_node(&edit.node, "bindings")),
            Command::BindingDelete { edit, .. } => out.push(self.on_node(&edit.node, "bindings")),
            Command::BindingInterpolationSet { edit, .. } => {
                out.push(self.on_node(&edit.node, "bindings"));
            }
            Command::MeshSet { edit, .. } => out.push(self.on_node(&edit.node, "mesh")),
            Command::MeshAuto { node, .. } => out.push(self.on_node(node, "mesh")),
            Command::SlotAdd { node, .. } => out.push(self.on_node(node, "vertex slots")),
            Command::SlotFill { edit, .. } => out.push(self.on_node(&edit.node, "vertex slots")),
            Command::SlotClear { edit, .. } => out.push(self.on_node(&edit.node, "vertex slots")),
            Command::SlotDelete { edit, .. } => out.push(self.on_node(&edit.node, "vertex slots")),
            Command::WeldSet { edit, .. } => out.push(self.on_node(&edit.a, "welds")),
            Command::WeldDelete { edit, .. } => out.push(self.on_node(&edit.a, "welds")),
            Command::ImportJson { .. } => {
                out.push(self.on_model("imported a model structure".to_owned()));
            }
            Command::ExtensionSet { key, .. } | Command::ExtensionDelete { key, .. } => {
                out.push(self.on_model(format!("changed the model's {key} settings")));
            }
            Command::HumanoidMap { control, .. } | Command::HumanoidUnmap { control, .. } => {
                out.push(self.on_model(format!("changed how the control {control} is mapped")));
            }
            Command::HumanoidMarkZone { .. }
            | Command::HumanoidUnmarkZone { .. }
            | Command::HumanoidMarkLandmark { .. }
            | Command::HumanoidUnmarkLandmark { .. } => {
                out.push(self.on_model("changed the camera's zones and landmarks".to_owned()));
            }
            Command::ExpressionSet { group, name, .. } => {
                out.push(self.on_model(format!("changed the {} {name}", noun(*group))));
            }
            Command::ExpressionDelete { group, name, .. } => {
                out.push(self.on_model(format!("deleted the {} {name}", noun(*group))));
            }
            Command::VisemeAddStandard { .. } => {
                out.push(self.on_model("added the standard visemes".to_owned()));
            }
            _ => return None,
        }
        Some(out)
    }
}

const fn noun(group: ExpressionGroup) -> &'static str {
    match group {
        ExpressionGroup::Expression => "expression",
        ExpressionGroup::Viseme => "viseme",
    }
}

impl Workbench {
    /// What `command` would change by hand, to tell the agent once it
    /// lands; `None` outside manual mode, for a session not live here, and
    /// for anything but a model edit.
    pub(crate) fn manual_note(&self, command: &Command) -> Option<Vec<Touch>> {
        if !self.room.manual {
            return None;
        }
        let session = command.session()?;
        let replica = self.replica(session)?;
        if replica.read_only() || replica.viewing_version() {
            return None;
        }
        let touches = Names::of(replica).command(command)?;
        (!touches.is_empty()).then_some(touches)
    }

    /// Tells the agent what an edit by hand changed, once it landed. A
    /// draft that fails to be written fails nothing: the edit stands.
    pub(crate) fn draft_manual(&mut self, session: SessionId, touches: Vec<Touch>) {
        let mut kinds: Vec<String> = Vec::new();
        for touch in &touches {
            let kind = match &touch.change {
                Change::Aspect(aspect) => (*aspect).to_owned(),
                Change::Act(act) => act.split(' ').next().unwrap_or_default().to_owned(),
            };
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
        self.count_manual_edit(session, &kinds);
        let mut grouped: Vec<(ReviewTarget, String, Vec<&'static str>, Vec<String>)> = Vec::new();
        for Touch {
            target,
            name,
            change,
        } in touches
        {
            let at = match grouped.iter().position(|(t, ..)| *t == target) {
                Some(at) => at,
                None => {
                    grouped.push((target, name, Vec::new(), Vec::new()));
                    grouped.len() - 1
                }
            };
            let (_, _, aspects, acts) = &mut grouped[at];
            match change {
                Change::Aspect(aspect) if !aspects.contains(&aspect) => aspects.push(aspect),
                Change::Act(act) if !acts.contains(&act) => acts.push(act),
                Change::Aspect(_) | Change::Act(_) => {}
            }
        }
        for (target, name, aspects, acts) in grouped {
            if let Err(refusal) = self.draft_one(session, target, name, aspects, acts) {
                tracing::debug!(%refusal, "a manual edit's draft was not written");
            }
        }
    }

    fn draft_one(
        &mut self,
        session: SessionId,
        target: ReviewTarget,
        name: String,
        aspects: Vec<&'static str>,
        acts: Vec<String>,
    ) -> Result<(), crate::Refusal> {
        let review = self.review_of(session);
        let joinable = self.room.drafts.0.iter().rposition(|d| {
            d.session == session
                && d.target == target
                && review.threads.iter().any(|t| {
                    t.thread == d.thread
                        && t.comments.len() == 1
                        && t.comments
                            .iter()
                            .any(|c| c.comment == d.comment && is_unsent(c) && c.body == d.body)
                })
        });
        if let Some(at) = joinable {
            let draft = &mut self.room.drafts.0[at];
            for aspect in aspects {
                if !draft.aspects.contains(&aspect) {
                    draft.aspects.push(aspect);
                }
            }
            for act in acts {
                if !draft.acts.contains(&act) {
                    draft.acts.push(act);
                }
            }
            let text = body(&draft.name, &draft.aspects, &draft.acts);
            if text == draft.body {
                return Ok(());
            }
            draft.body.clone_from(&text);
            let (thread, comment) = (draft.thread, draft.comment);
            self.send_quiet(Command::ReviewCommentEdit {
                session,
                thread,
                comment,
                body: text,
                images: Vec::new(),
            })?;
            return Ok(());
        }
        let text = body(&name, &aspects, &acts);
        let pose = self
            .replica(session)
            .map_or_default(|r| r.presence_now().pose);
        let done = self.send_quiet(Command::ReviewThreadAdd {
            session,
            target: target.clone(),
            author: self.author(),
            body: text.clone(),
            pose,
            images: Vec::new(),
            key: None,
            version: None,
            place: None,
            options: Vec::new(),
        })?;
        let ResponseBody::ReviewThread { thread } = done.body else {
            return Ok(());
        };
        let Some(comment) = thread.comments.first().map(|c| c.comment) else {
            return Ok(());
        };
        self.room
            .drafts
            .0
            .retain(|d| !(d.session == session && d.target == target));
        self.room.drafts.0.push(Draft {
            session,
            target,
            name,
            thread: thread.thread,
            comment,
            aspects,
            acts,
            body: text,
        });
        Ok(())
    }

    /// Tells the agent that an aspect of a node changed by hand, for an
    /// edit made on a job rather than through [`Self::send`].
    pub(crate) fn draft_aspect(&mut self, session: SessionId, node: &NodeId, aspect: &'static str) {
        if !self.room.manual {
            return;
        }
        let Some(replica) = self.replica(session) else {
            return;
        };
        let touch = Names::of(replica).on_node(node, aspect);
        self.draft_manual(session, vec![touch]);
    }

    /// Tells the agent about artwork imported by hand.
    pub(crate) fn draft_import(&mut self, session: SessionId, files: &[String]) {
        if !self.room.manual || files.is_empty() {
            return;
        }
        let name = self
            .replica(session)
            .map_or_else(String::new, |r| r.title().to_owned());
        let touch = Touch {
            target: ReviewTarget::Model,
            name,
            change: Change::Act(format!(
                "imported {}",
                and_list(&files.iter().map(String::as_str).collect::<Vec<_>>())
            )),
        };
        self.draft_manual(session, vec![touch]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draft_names_each_aspect_once_in_a_sentence() {
        assert_eq!(
            body("Shirt", &["opacity"], &[]),
            "I changed Shirt's opacity by hand."
        );
        assert_eq!(
            body("Shirt", &["opacity", "position", "tint"], &[]),
            "I changed Shirt's opacity, position and tint by hand."
        );
        assert_eq!(
            body("Lan", &[], &["deleted Hat".to_owned()]),
            "I deleted Hat by hand."
        );
    }
}

//! What the panels over the official extensions share: reading one, the
//! warnings about it, the model's params and nodes as they offer them, and
//! the question a name outside the humanoid standard raises.
//!
//! Wording and rules here are the React editor's, from
//! `packages/editor-web/src/lib/official.tsx`.

use std::collections::HashMap;

use catchlight_editor_protocol::{
    Command, ErrorCode, ExpressionGroup, ExpressionSetting, ExtensionRef, NodeId, NodeKind,
    ParamId, ResponseBody, SessionId, TreeNode,
};

use crate::notices::NoticeLevel;
use crate::panels::Question;
use crate::replica::Replica;
use crate::workbench::{Refusal, Workbench};

/// More warnings than this start folded.
pub const WARNINGS_SHOWN_OPEN: usize = 2;

/// Why a panel shows its extension's data as kept rather than editable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unread {
    pub text: String,
    /// The reader's own reason, capitalized.
    pub why: String,
}

impl Unread {
    /// `what` is plural, as in "humanoid control mappings".
    fn new(what: &str, why: &str) -> Self {
        Self {
            text: format!(
                "This build cannot read the model’s {what}, so they cannot be edited here. \
                 They are kept and saved as they are."
            ),
            why: capitalize(why),
        }
    }
}

/// An official extension's read, or why this build cannot read it. Any
/// other refusal is a bug in the query and reads as empty.
pub(crate) fn read_official(
    replica: &Replica,
    command: &Command,
    what: &str,
) -> Result<Option<std::sync::Arc<ResponseBody>>, Unread> {
    match replica.query(command) {
        Ok(body) => Ok(Some(body)),
        Err(refusal) if refusal.code == ErrorCode::ExtensionUnread => {
            Err(Unread::new(what, &refusal.message))
        }
        Err(refusal) => {
            tracing::warn!(%refusal, "an official extension query was refused");
            Ok(None)
        }
    }
}

/// The findings about one extension, for the folded list atop its panel.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExtensionWarnings {
    /// Capitalized.
    pub messages: Vec<String>,
    /// As in "3 warnings".
    pub summary: String,
    /// Shown unfolded at first.
    pub open: bool,
}

/// The warnings about the extension under `key`, and the messages about
/// each param they concern, for the marks on cards and rows.
pub(crate) struct Warned {
    pub list: ExtensionWarnings,
    params: HashMap<ParamId, Vec<String>>,
}

impl Warned {
    pub fn of(replica: &Replica, key: &str) -> Self {
        let mut list = ExtensionWarnings::default();
        let mut params: HashMap<ParamId, Vec<String>> = HashMap::new();
        let session = replica.session();
        if let Ok(body) = replica.query(&Command::ExtensionWarnings { session })
            && let ResponseBody::ExtensionWarnings { warnings } = &*body
        {
            for warning in warnings.iter().filter(|w| w.key.as_str() == key) {
                list.messages.push(capitalize(&warning.message));
                for subject in &warning.subjects {
                    if let Some(param) = subject_param(subject) {
                        params
                            .entry(param.clone())
                            .or_default()
                            .push(warning.message.clone());
                    }
                }
            }
        }
        if !list.messages.is_empty() {
            list.summary = plural(list.messages.len(), "warning");
            list.open = list.messages.len() <= WARNINGS_SHOWN_OPEN;
        }
        Self { list, params }
    }

    /// The messages about any of `params`, each once, capitalized.
    pub fn on<'a>(&self, params: impl IntoIterator<Item = &'a ParamId>) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for param in params {
            for message in self.params.get(param).into_iter().flatten() {
                let message = capitalize(message);
                if !out.contains(&message) {
                    out.push(message);
                }
            }
        }
        out
    }
}

fn subject_param(subject: &ExtensionRef) -> Option<&ParamId> {
    match subject {
        ExtensionRef::Param(param) => Some(param),
        ExtensionRef::Removed(inner) => subject_param(inner),
        _ => None,
    }
}

/// A panel's placeholder when it has nothing to list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmptyState {
    /// An icon name from the editor's set.
    pub icon: &'static str,
    pub title: &'static str,
    pub text: &'static str,
}

/// One of the model's params, as a choice in a list.
#[derive(Debug, Clone, PartialEq)]
pub struct ParamOption {
    pub id: ParamId,
    pub name: String,
    pub min: f32,
    pub max: f32,
    /// A motion response writes it.
    pub driven: bool,
}

/// The model's params in the model's order.
pub(crate) fn param_options(replica: &Replica) -> Vec<ParamOption> {
    let session = replica.session();
    match replica.query(&Command::ParamList { session }).as_deref() {
        Ok(ResponseBody::Params { params }) => params
            .iter()
            .map(|p| ParamOption {
                id: p.id.clone(),
                name: p.name.clone(),
                min: p.min,
                max: p.max,
                driven: p.driven_by.is_some(),
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// A node of the tree, flattened in tree order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TreeEntry {
    pub id: NodeId,
    pub name: String,
    pub kind: NodeKind,
}

pub(crate) fn tree_entries(replica: &Replica) -> Vec<TreeEntry> {
    fn visit(node: &TreeNode, out: &mut Vec<TreeEntry>) {
        out.push(TreeEntry {
            id: node.id.clone(),
            name: node.name.clone(),
            kind: node.kind,
        });
        for child in &node.children {
            visit(child, out);
        }
    }
    let session = replica.session();
    let mut out = Vec::new();
    if let Ok(body) = replica.query(&Command::NodeTree { session })
        && let ResponseBody::Tree { root } = &*body
    {
        visit(root, &mut out);
    }
    out
}

/// A node named on a row; choosing it selects it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeChip {
    pub node: NodeId,
    /// The node's name, or its Id once the model lacks it.
    pub name: String,
    pub selected: bool,
}

pub(crate) fn chip(entries: &[TreeEntry], node: &NodeId, selected: Option<&NodeId>) -> NodeChip {
    NodeChip {
        node: node.clone(),
        name: entries
            .iter()
            .find(|e| &e.id == node)
            .map_or_else(|| node.to_string(), |e| e.name.clone()),
        selected: selected == Some(node),
    }
}

pub(crate) fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

pub(crate) fn plural(count: usize, one: &str) -> String {
    if count == 1 {
        format!("{count} {one}")
    } else {
        format!("{count} {one}s")
    }
}

/// An edit that may name a control, or key a zone or landmark, outside the
/// humanoid standard: what is resent once the person keeps the name.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Resend {
    Map {
        control: String,
        param: ParamId,
        stops: Option<[f32; 3]>,
        travel: Option<[f32; 2]>,
    },
    Zone {
        zone: String,
        nodes: Vec<NodeId>,
    },
    Landmark {
        landmark: String,
        part: NodeId,
        vertex: u32,
    },
    Expression {
        group: ExpressionGroup,
        name: String,
        settings: Vec<ExpressionSetting>,
    },
}

impl Resend {
    fn command(&self, session: SessionId, nonstandard: bool) -> Command {
        match self.clone() {
            Self::Map {
                control,
                param,
                stops,
                travel,
            } => Command::HumanoidMap {
                session,
                control,
                param,
                stops,
                travel,
                nonstandard,
            },
            Self::Zone { zone, nodes } => Command::HumanoidMarkZone {
                session,
                zone,
                nodes,
                nonstandard,
            },
            Self::Landmark {
                landmark,
                part,
                vertex,
            } => Command::HumanoidMarkLandmark {
                session,
                landmark,
                part,
                vertex,
                nonstandard,
            },
            Self::Expression {
                group,
                name,
                settings,
            } => Command::ExpressionSet {
                session,
                group,
                name,
                settings,
                nonstandard,
            },
        }
    }

    /// How the controls panel remembers a kept name: the control, or the
    /// zone or landmark key after its kind. An expression's control names are
    /// asked about each time, as on the web.
    fn kept_name(&self) -> Option<String> {
        match self {
            Self::Map { control, .. } => Some(control.clone()),
            Self::Zone { zone, .. } => Some(format!("zone {zone}")),
            Self::Landmark { landmark, .. } => Some(format!("landmark {landmark}")),
            Self::Expression { .. } => None,
        }
    }
}

/// "Keep a name outside the standard?": [`Answer::Keep`] resends the edit
/// allowing it, [`Answer::Cancel`] drops it.
///
/// [`Answer::Keep`]: crate::Answer::Keep
/// [`Answer::Cancel`]: crate::Answer::Cancel
#[derive(Debug, Clone, PartialEq)]
pub struct Nonstandard {
    pub title: &'static str,
    pub text: String,
    /// The label of the answer that keeps it.
    pub keep: &'static str,
    pub(crate) resend: Resend,
}

impl Nonstandard {
    fn new(code: ErrorCode, message: &str, resend: Resend) -> Self {
        let key = code == ErrorCode::NonstandardKey;
        let (title, advice) = if key {
            (
                "Keep a key outside the standard?",
                "For a key of your own, cancel and add a dot. Keep this one only if it comes \
                 from a newer standard.",
            )
        } else {
            (
                "Keep a control outside the standard?",
                "Apps that speak the humanoid standard will not drive it.",
            )
        };
        Self {
            title,
            text: format!("{}. {advice}", capitalize(message)),
            keep: "Keep the name",
            resend,
        }
    }
}

/// What an edit that may raise [`Nonstandard`] came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sent {
    Done,
    /// A prompt asks whether to keep the name; the edit waits on it.
    Asking,
}

impl Workbench {
    /// Sends `resend`, allowing a name the person already kept here. A
    /// refusal for a name outside the standard becomes a prompt; any other is
    /// a notice and the error.
    pub(crate) fn send_official(
        &mut self,
        session: SessionId,
        resend: Resend,
    ) -> Result<Sent, Refusal> {
        let kept = resend.kept_name().is_some_and(|name| {
            self.replica(session)
                .is_some_and(|r| r.panels.controls.kept.contains(&name))
        });
        match self.send_quiet(resend.command(session, kept)) {
            Ok(_) => Ok(Sent::Done),
            Err(refusal)
                if !kept
                    && matches!(
                        refusal.code,
                        ErrorCode::NonstandardControl | ErrorCode::NonstandardKey
                    ) =>
            {
                let question = Nonstandard::new(refusal.code, &refusal.message, resend);
                self.ask(session, Question::Nonstandard(question));
                Ok(Sent::Asking)
            }
            Err(refusal) => {
                self.notify(NoticeLevel::Error, Some(session), refusal.message.clone());
                Err(refusal)
            }
        }
    }

    /// The person kept the name: remember it and resend allowing it.
    pub(crate) fn keep_nonstandard(&mut self, session: SessionId, question: Nonstandard) {
        let resend = question.resend;
        if let Some(name) = resend.kept_name()
            && let Some(replica) = self.replica_mut(session)
        {
            replica.panels_mut().controls.kept.insert(name);
        }
        // A refusal is already a notice.
        if self.send(resend.command(session, true)).is_ok()
            && let Resend::Expression { group, name, .. } = &resend
        {
            self.expression_saved(session, *group, name);
        }
    }
}

pub(crate) fn no_session(session: SessionId) -> Refusal {
    Refusal::new(
        ErrorCode::NoSession,
        format!("session {} is not open in the workbench", session.0),
    )
}

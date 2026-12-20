//! What the review panel, its toolbar status and the marks on other panels'
//! rows show.

use std::collections::HashMap;
use std::sync::Arc;

use catchlight_core::ModelNodeKind;
use catchlight_editor_protocol::{
    Command, Kept, NodeId, NodeKind, ResponseBody, Review, ReviewAgent, ReviewAuthor,
    ReviewClipInfo, ReviewDelivery, ReviewTarget, ReviewThread, SessionId, TexId, ThreadId,
    ThreadStatus,
};
use catchlight_extension_humanoid::names::{in_sentence, param_label, part_label};

use super::draft::{Attachment, Draft};
use super::{
    DraftAt, ImageState, Reviewer, State, agent_spoke_last, is_about, is_unsent, is_viewer,
};
use crate::panels::official::{ParamOption, TreeEntry, param_options, plural, tree_entries};
use crate::replica::Replica;
use crate::room::places::PlaceChip;
use crate::room::round::RoundCard;
use crate::workbench::Workbench;

/// `Absent`: no agent heard from lately. `Away`: some were, and none is
/// waiting or holding a thread. `Working`, an agent holding an open thread,
/// wins over `Listening`, an agent waiting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentPhase {
    Absent,
    Away,
    Listening,
    Working,
}

impl AgentPhase {
    fn of(review: &Review) -> Self {
        if review
            .threads
            .iter()
            .any(|t| t.status == ThreadStatus::Open && t.holder.is_some())
        {
            Self::Working
        } else if review.agents.iter().any(|a| a.listening) {
            Self::Listening
        } else if review.agents.is_empty() {
            Self::Absent
        } else {
            Self::Away
        }
    }

    /// The dot beside the agent wherever its state shows: the top bar's
    /// chip, the panel's agent line and the connect card.
    #[must_use]
    pub const fn dot(self) -> AgentDot {
        match self {
            Self::Absent => AgentDot::Grey,
            Self::Away => AgentDot::Amber,
            Self::Listening => AgentDot::Green,
            Self::Working => AgentDot::Accent,
        }
    }

    const fn text(self) -> &'static str {
        match self {
            Self::Absent => "No agent connected",
            Self::Away => "Agent away",
            Self::Listening => "Agent listening",
            Self::Working => "Agent working",
        }
    }
}

/// The colour of the dot an agent's state takes: no agent grey,
/// listening green, working the accent, away amber.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentDot {
    Grey,
    Green,
    Accent,
    Amber,
}

/// Who is attending, in a few words: one agent by name, several by count.
fn agents_label(agents: &[ReviewAgent]) -> Option<String> {
    match agents {
        [] => None,
        [one] => Some(one.name.clone()),
        many => Some(format!("{} agents", many.len())),
    }
}

fn agent_names(agents: &[ReviewAgent]) -> String {
    agents
        .iter()
        .map(|a| a.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// What the review holds for the agent and from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    /// Human comments still held back from the agent, resolved threads'
    /// included: sending delivers those too.
    pub unsent: usize,
    /// Open threads sent and not yet taken by an agent.
    pub waiting: usize,
    /// Open threads whose last word is the agent's.
    pub replied: usize,
}

impl Counts {
    #[must_use]
    pub fn of(review: &Review) -> Self {
        let open = || {
            review
                .threads
                .iter()
                .filter(|t| t.status == ThreadStatus::Open)
        };
        Self {
            unsent: review
                .threads
                .iter()
                .map(|t| t.comments.iter().filter(|c| is_unsent(c)).count())
                .sum(),
            waiting: open()
                .filter(|t| {
                    t.comments
                        .iter()
                        .any(|c| c.delivery == ReviewDelivery::Sent)
                })
                .count(),
            replied: open().filter(|t| agent_spoke_last(t)).count(),
        }
    }
}

/// The agent's state and the send action, small enough for a toolbar, and
/// the count on the panel's tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewStatus {
    pub phase: AgentPhase,
    /// "Connect an agent" while none attends, else who does.
    pub label: String,
    /// What the agent says it is doing, else its state as in "listening";
    /// empty while no agent is around.
    pub detail: String,
    /// No agent attends: choosing the status opens the connect card
    /// ([`WindowAction::ConnectAgent`](crate::chrome::WindowAction::ConnectAgent))
    /// rather than the review.
    pub connect: bool,
    pub title: String,
    /// Open threads with an agent's reply to read, shown as a count.
    pub replied: usize,
    /// "Send · 3", while there is something to send; disabled while a
    /// send is on its way.
    pub send: Option<SendButton>,
    /// The count on the review tab: replies to read and comments to send.
    pub tab_count: usize,
    /// An agent's reply waits to be read.
    pub attention: bool,
}

/// The agent line atop the panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentLine {
    pub phase: AgentPhase,
    pub name: String,
    /// Every agent's name.
    pub title: String,
    pub detail: String,
}

const SEND_TITLE: &str = "Send your comments to the agent";

/// Disabled while a send is on its way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendButton {
    pub label: String,
    pub enabled: bool,
    pub title: &'static str,
}

/// How long comments last, said only when it is not "with the model".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptNote {
    pub kept: Kept,
    pub text: &'static str,
    /// Why what was kept could not be read.
    pub problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadTab {
    pub status: ThreadStatus,
    pub label: &'static str,
    pub count: usize,
    pub active: bool,
}

/// How a target is named on a thread or a choice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetLabel {
    /// An icon name from the editor's set.
    pub icon: &'static str,
    pub kind: &'static str,
    pub name: String,
}

/// The button that opens the composer while it is closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewComment {
    pub target: ReviewTarget,
    /// "Comment on", before the target's name.
    pub label: &'static str,
    pub name: String,
    pub key: &'static str,
    /// The button's text, as in "Comment on Head".
    pub text: String,
    /// With its key, as in "Comment on Head (C)".
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetChoice {
    pub target: ReviewTarget,
    pub icon: &'static str,
    pub name: String,
    /// As in "Node: Head".
    pub title: String,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentView {
    pub index: usize,
    pub image: Attachment,
    /// "Mark up attachment 1"; the image is the button.
    pub label: String,
    pub title: &'static str,
    pub remove: String,
}

/// The parts every form that writes a comment shares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentStrip {
    pub images: Vec<AttachmentView>,
    /// Picking images and capturing the viewport are enabled.
    pub can_attach: bool,
    pub attach_label: &'static str,
    /// The title of the file dialog attaching opens.
    pub attach_dialog: &'static str,
    pub capture_label: &'static str,
    /// The submit button needs text in the field: there is no image.
    pub needs_text: bool,
}

impl AttachmentStrip {
    fn of(draft: &Draft) -> Self {
        Self {
            images: draft
                .attachments()
                .iter()
                .enumerate()
                .map(|(index, image)| AttachmentView {
                    index,
                    image: image.clone(),
                    label: format!("Mark up attachment {}", index + 1),
                    title: "Mark up: box, arrow, draw or crop",
                    remove: format!("Remove attachment {}", index + 1),
                })
                .collect(),
            can_attach: !draft.full(),
            attach_label: "Attach an image (or paste one)",
            attach_dialog: "Attach images",
            capture_label: "Attach a capture of the canvas",
            needs_text: draft.attachments().is_empty(),
        }
    }

    /// The submit button is enabled with `text` typed in the field.
    #[must_use]
    pub fn can_submit(&self, text: &str) -> bool {
        !self.needs_text || !text.trim().is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerView {
    pub target: ReviewTarget,
    /// Where in a clip the comment is about, as a chip.
    pub place: Option<PlaceChip>,
    /// The targets offered: the composer's own first when it is none of the
    /// selection's.
    pub choices: Vec<TargetChoice>,
    /// The field's label, as in "Comment on Head".
    pub field: String,
    pub placeholder: &'static str,
    pub attachments: AttachmentStrip,
    pub submit: &'static str,
    pub cancel: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyView {
    pub field: String,
    pub placeholder: &'static str,
    pub attachments: AttachmentStrip,
    pub submit: &'static str,
    pub cancel: &'static str,
}

/// The saved version a comment points at; choosing it opens the version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionChip {
    pub version: u64,
    /// "v3".
    pub label: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageCell {
    pub image: u64,
    pub media_type: String,
    /// [`ImageState::NotLoaded`] until [`Workbench::load_review_image`].
    pub state: ImageState,
    /// Shown while unavailable.
    pub missing: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentRow {
    pub comment: u64,
    /// An agent's comment shows a spark before its author.
    pub agent: bool,
    /// "You", the author's name, or "Reviewer".
    pub author: String,
    /// "Not sent", "Sent" or "Seen", on a person's comment.
    pub delivery: Option<&'static str>,
    /// Only a person's comment not yet sent can be deleted.
    pub deletable: bool,
    /// The delete button's label.
    pub delete: &'static str,
    /// The viewer's own comment not yet sent can be reworded
    /// ([`Workbench::edit_comment`]).
    pub editable: bool,
    pub edit: &'static str,
    pub body: Option<String>,
    pub version: Option<VersionChip>,
    /// Where in a clip it is about; [`Workbench::show_place`] plays it.
    pub place: Option<PlaceChip>,
    /// The review clips its words name, in the order they come;
    /// [`Workbench::play_review_clip`] plays one.
    pub clips: Vec<ClipLink>,
    pub images: Vec<ImageCell>,
}

/// A review clip a comment names by its title or as "clip 3".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipLink {
    pub clip: u64,
    pub label: String,
    pub title: String,
}

/// The clips of `clips` that `body` names, by title or as "clip N", in the
/// order it names them.
#[must_use]
pub fn clip_links(body: &str, clips: &[ReviewClipInfo]) -> Vec<ClipLink> {
    let text = body.to_lowercase();
    let word = |at: usize, len: usize| {
        let before = text[..at].chars().next_back();
        let after = text[at + len..].chars().next();
        !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
    };
    let first = |needle: &str| {
        text.match_indices(needle)
            .map(|(at, _)| at)
            .find(|&at| word(at, needle.len()))
    };
    let mut named: Vec<(usize, &ReviewClipInfo)> = clips
        .iter()
        .filter_map(|clip| {
            let title = clip.title.trim().to_lowercase();
            let by_title = (title.chars().count() >= 3)
                .then(|| first(&title))
                .flatten();
            let by_number = ["clip ", "clip #"]
                .iter()
                .filter_map(|lead| first(&format!("{lead}{}", clip.clip)))
                .min();
            let at = by_title.into_iter().chain(by_number).min()?;
            Some((at, clip))
        })
        .collect();
    named.sort_by_key(|(at, clip)| (*at, clip.clip));
    named
        .into_iter()
        .map(|(_, clip)| ClipLink {
            clip: clip.clip,
            label: clip.title.clone(),
            title: format!("Play {}", clip.title),
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadCard {
    pub thread: ThreadId,
    pub status: ThreadStatus,
    pub focused: bool,
    /// An agent holds it.
    pub working: bool,
    /// Open, with the agent's word last.
    pub attention: bool,
    /// The model no longer holds what it is about.
    pub missing: bool,
    pub target: TargetLabel,
    /// The target button's title: "Show Head", or that it is gone.
    pub target_title: String,
    /// "removed", or the target's kind.
    pub target_note: &'static str,
    /// It was opened at a pose that can be restored.
    pub has_pose: bool,
    pub comments: Vec<CommentRow>,
    /// "Claude is working on this…"
    pub holder: Option<String>,
    /// The reply form, while open.
    pub reply: Option<ReplyView>,
    /// "Resolve" or "Reopen", with its icon.
    pub resolve: &'static str,
    pub resolve_icon: &'static str,
    /// What resolving or reopening sets.
    pub resolve_to: ThreadStatus,
    /// The button that opens the reply form while it is closed.
    pub open_reply: &'static str,
    /// The restore-pose button's label, while [`Self::has_pose`].
    pub pose: &'static str,
    pub delete: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewPanel {
    /// The character's brief, at the head of the panel.
    pub brief: Option<crate::panels::brief::BriefLine>,
    /// The Brief shows its heading alone ([`Workbench::fold_brief`]).
    pub brief_folded: bool,
    /// The newest round an agent presented, atop the conversation, outside
    /// manual mode.
    pub round: Option<RoundCard>,
    pub agent: AgentLine,
    pub send: SendButton,
    pub kept: Option<KeptNote>,
    /// The app's way to bring an agent in is shown: none listens or works.
    pub connect: bool,
    pub tabs: [ThreadTab; 2],
    /// While the composer is closed.
    pub new_comment: Option<NewComment>,
    pub composer: Option<ComposerView>,
    /// The comment form opened last, to scroll into view whole with its
    /// field focused.
    pub reveal: Option<super::Reveal>,
    /// The tab's threads, most recently commented first.
    pub threads: Vec<ThreadCard>,
    pub empty: Option<&'static str>,
}

/// How many open threads are about a row's target, and the button that
/// starts one; other panels show both on their rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewBadge {
    pub count: usize,
    /// The newest, which choosing the badge focuses.
    pub newest: ThreadId,
    /// An agent's reply waits to be read.
    pub attention: bool,
    pub working: bool,
    /// As in "2 open threads on Head".
    pub label: String,
    /// As in "2 open threads".
    pub title: String,
}

/// The review as rows of other panels mark it, read once per view.
#[derive(Debug, Clone)]
pub struct ReviewMarks {
    review: Arc<Review>,
}

impl ReviewMarks {
    /// `None` while no open thread is about `target`. `label` names the row.
    #[must_use]
    pub fn badge(&self, target: &ReviewTarget, label: &str) -> Option<ReviewBadge> {
        let threads: Vec<&ReviewThread> = self
            .review
            .threads
            .iter()
            .filter(|t| t.status == ThreadStatus::Open && is_about(t, target))
            .collect();
        let newest = threads.last()?;
        let count = threads.len();
        let title = format!(
            "{count} open {}",
            if count == 1 { "thread" } else { "threads" }
        );
        Some(ReviewBadge {
            count,
            newest: newest.thread,
            attention: threads.iter().any(|t| agent_spoke_last(t)),
            working: threads.iter().any(|t| t.holder.is_some()),
            label: format!("{title} on {label}"),
            title,
        })
    }

    /// The button that starts a comment on a row.
    #[must_use]
    pub fn comment(target: ReviewTarget, label: &str) -> CommentButton {
        CommentButton {
            target,
            label: format!("Comment on {label}"),
        }
    }
}

/// Starts a comment on a row's target: choosing it calls
/// [`Workbench::compose`] with `target`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentButton {
    pub target: ReviewTarget,
    pub label: String,
}

impl Replica {
    /// The review as the rows of this replica's panels mark it, from the
    /// review the workbench last read.
    #[must_use]
    pub fn review_marks(&self) -> ReviewMarks {
        ReviewMarks {
            review: self.review(),
        }
    }
}

/// An icon name for a node kind, from the web's `kindIcons`.
#[must_use]
pub const fn kind_icon(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::Group => "group",
        NodeKind::Part => "part",
        NodeKind::Composite => "composite",
        NodeKind::MeshGroup => "mesh",
        NodeKind::MotionResponse => "response",
    }
}

/// The model's names, read once per view.
struct Names {
    tree: Vec<TreeEntry>,
    params: Vec<ParamOption>,
    /// Outside manual mode: parts and params by the labels a person reads
    /// ([`part_label`], [`param_label`]), not the model's own names.
    plain: bool,
    /// Each part that draws a texture, in the tree's order.
    artwork: Vec<(TexId, String)>,
}

impl Names {
    fn of(replica: &Replica, plain: bool) -> Self {
        let tree = tree_entries(replica);
        let model = replica.model();
        let artwork = tree
            .iter()
            .filter_map(|entry| match &model.node(&entry.id)?.kind {
                ModelNodeKind::Part(part) => Some((part.albedo()?.clone(), entry.name.clone())),
                _ => None,
            })
            .collect();
        Self {
            tree,
            params: param_options(replica),
            plain,
            artwork,
        }
    }

    /// A node's name, or its Id when the model no longer has it; outside
    /// manual mode, its [`part_label`], from the Id's last segment once the
    /// node is gone.
    fn node_name(&self, id: &NodeId) -> String {
        let found = self.tree.iter().find(|e| &e.id == id);
        if !self.plain {
            return found.map_or_else(|| id.to_string(), |e| e.name.clone());
        }
        found.map_or_else(
            || part_label(id.as_str().rsplit('/').next().unwrap_or_default()),
            |e| part_label(&e.name),
        )
    }

    /// `name` as it reads after other words: lower-case first outside
    /// manual mode, as the model names it in manual mode.
    fn said(&self, name: &str) -> String {
        if self.plain {
            in_sentence(name)
        } else {
            name.to_owned()
        }
    }

    fn label(&self, target: &ReviewTarget) -> TargetLabel {
        let node = |id| self.tree.iter().find(|e| &e.id == id);
        match target {
            ReviewTarget::Model => TargetLabel {
                icon: "composite",
                kind: "Model",
                name: "Whole model".to_owned(),
            },
            ReviewTarget::Node { node: id } => TargetLabel {
                icon: node(id).map_or("group", |e| kind_icon(e.kind)),
                kind: "Node",
                name: self.node_name(id),
            },
            ReviewTarget::Param { param } => {
                let name = self
                    .params
                    .iter()
                    .find(|p| &p.id == param)
                    .map_or_else(|| param.to_string(), |p| p.name.clone());
                TargetLabel {
                    icon: "settings",
                    kind: "Param",
                    name: if self.plain { param_label(&name) } else { name },
                }
            }
            ReviewTarget::Texture { texture } => TargetLabel {
                icon: "part",
                kind: "Texture",
                name: if self.plain {
                    self.artwork.iter().find(|(t, _)| t == texture).map_or_else(
                        || "Artwork".to_owned(),
                        |(_, part)| format!("{}’s artwork", part_label(part)),
                    )
                } else {
                    texture.to_string()
                },
            },
            ReviewTarget::Slot { node: id, slot } => TargetLabel {
                icon: "link",
                kind: "Vertex slot",
                name: format!(
                    "{} · {slot}",
                    node(id).map_or_else(|| id.to_string(), |e| e.name.clone())
                ),
            },
        }
    }
}

fn kept_note(review: &Review) -> Option<KeptNote> {
    let text = match review.kept {
        Kept::Unreadable => {
            "The comments saved with this model could not be read and were left untouched. New \
             ones last until this editor closes."
        }
        Kept::Stored => return None,
        _ if review.threads.is_empty() => return None,
        Kept::Unsaved => "Save the model to keep these comments.",
    };
    Some(KeptNote {
        kept: review.kept,
        text,
        problem: review.kept_problem.clone(),
    })
}

fn author_name(author: &ReviewAuthor, reviewer: Option<&Reviewer>) -> String {
    match author {
        ReviewAuthor::Agent { name, .. } => name.clone(),
        ReviewAuthor::Human { name, .. } => {
            if is_viewer(author, reviewer) {
                "You".to_owned()
            } else {
                name.clone().unwrap_or_else(|| "Reviewer".to_owned())
            }
        }
    }
}

const fn delivery_text(delivery: ReviewDelivery) -> &'static str {
    match delivery {
        ReviewDelivery::Unsent => "Not sent",
        ReviewDelivery::Sent => "Sent",
        ReviewDelivery::Delivered => "Seen",
    }
}

impl Workbench {
    /// The review as other panels' rows mark it.
    #[must_use]
    pub fn review_marks(&self, session: SessionId) -> ReviewMarks {
        ReviewMarks {
            review: self.review_of(session),
        }
    }

    /// The review's status for the toolbar and the panel's tab.
    #[must_use]
    pub fn review_status(&self, session: SessionId) -> ReviewStatus {
        let review = self.review_of(session);
        let phase = AgentPhase::of(&review);
        let counts = Counts::of(&review);
        let who = agents_label(&review.agents);
        let absent = phase == AgentPhase::Absent;
        let activity = review.agents.iter().rev().find_map(|a| a.activity.clone());
        ReviewStatus {
            phase,
            label: if absent {
                "Connect an agent".to_owned()
            } else {
                who.clone().unwrap_or_else(|| "Agent".to_owned())
            },
            detail: if absent {
                String::new()
            } else {
                activity.unwrap_or_else(|| phase.text().trim_start_matches("Agent ").to_owned())
            },
            connect: matches!(phase, AgentPhase::Absent | AgentPhase::Away),
            title: if who.is_some() {
                format!(
                    "{}: {}",
                    agent_names(&review.agents),
                    phase.text().to_lowercase()
                )
            } else {
                phase.text().to_owned()
            },
            replied: counts.replied,
            send: (counts.unsent > 0).then(|| SendButton {
                label: format!("Send · {}", counts.unsent),
                enabled: !self.review_sending(session),
                title: SEND_TITLE,
            }),
            tab_count: counts.replied + counts.unsent,
            attention: counts.replied > 0,
        }
    }

    /// What the review panel shows now. Empty for a session not open here.
    #[must_use]
    pub fn review_panel(&self, session: SessionId) -> Option<ReviewPanel> {
        let replica = self.replica(session)?;
        // What a comment is aimed at follows the view shown: a version held,
        // or the live model.
        let shown = self.shown(session)?;
        let review = self.review_of(session);
        let state = &replica.panels.review;
        let names = Names::of(shown, !self.manual_mode());
        let phase = AgentPhase::of(&review);
        let counts = Counts::of(&review);
        let clips = self.review_clips(session);
        let chips: HashMap<u64, PlaceChip> = review
            .threads
            .iter()
            .flat_map(|t| &t.comments)
            .filter_map(|c| {
                let agent = matches!(c.author, ReviewAuthor::Agent { .. });
                let chip = self.place_chip(session, c.place.as_ref()?, agent, |id| {
                    names.said(&names.node_name(id))
                })?;
                Some((c.comment, chip))
            })
            .collect();
        let selected = shown
            .selection()
            .filter(|node| names.tree.iter().any(|e| &e.id == *node))
            .map_or(ReviewTarget::Model, |node| ReviewTarget::Node {
                node: node.clone(),
            });
        let mut threads: Vec<&ReviewThread> = review
            .threads
            .iter()
            .filter(|t| t.status == state.tab)
            .collect();
        threads.sort_by_key(|t| std::cmp::Reverse(t.comments.last().map_or(0, |c| c.comment)));
        let count = |status| review.threads.iter().filter(|t| t.status == status).count();
        let tab = |status, label| ThreadTab {
            status,
            label,
            count: count(status),
            active: state.tab == status,
        };
        Some(ReviewPanel {
            brief: self.brief_line(session),
            brief_folded: self.brief_folded(),
            round: if self.manual_mode() {
                None
            } else {
                self.round_card(session)
            },
            agent: AgentLine {
                phase,
                name: agents_label(&review.agents)
                    .unwrap_or_else(|| "No agent connected".to_owned()),
                title: agent_names(&review.agents),
                detail: match phase {
                    AgentPhase::Absent => "Comments wait here until one joins".to_owned(),
                    AgentPhase::Working => "Working on your comments".to_owned(),
                    AgentPhase::Listening if counts.waiting > 0 => {
                        "Picking up your comments…".to_owned()
                    }
                    AgentPhase::Listening => "Listening for comments".to_owned(),
                    AgentPhase::Away if counts.waiting > 0 => format!(
                        "{} waiting to be picked up",
                        plural(counts.waiting, "thread")
                    ),
                    AgentPhase::Away => "Not listening right now".to_owned(),
                },
            },
            send: SendButton {
                label: if counts.unsent > 0 {
                    format!("Send to agent · {}", counts.unsent)
                } else {
                    "Send to agent".to_owned()
                },
                enabled: counts.unsent > 0 && !self.review_sending(session),
                title: if counts.unsent == 0 {
                    "Nothing new to send"
                } else {
                    SEND_TITLE
                },
            },
            kept: kept_note(&review),
            connect: matches!(phase, AgentPhase::Absent | AgentPhase::Away),
            tabs: [
                tab(ThreadStatus::Open, "Open"),
                tab(ThreadStatus::Resolved, "Resolved"),
            ],
            new_comment: state.composing.is_none().then(|| {
                let name = names.label(&selected).name;
                let said = names.said(&name);
                NewComment {
                    text: format!("Comment on {said}"),
                    title: format!("Comment on {said} (C)"),
                    name,
                    target: selected,
                    label: "Comment on",
                    key: "C",
                }
            }),
            composer: state.composing.as_ref().map(|(target, draft)| {
                let place = state.placing.as_ref().and_then(|place| {
                    self.place_chip(session, place, false, |id| names.said(&names.node_name(id)))
                });
                let mut view = composer(shown, &names, target, draft, place);
                // A nudge says it without words.
                view.attachments.needs_text &= state
                    .placing
                    .as_ref()
                    .is_none_or(|place| place.nudge.is_none());
                view
            }),
            reveal: state.reveal,
            empty: (threads.is_empty() && state.composing.is_none()).then_some(
                if state.tab == ThreadStatus::Open {
                    "Select anything in the model and leave a comment. Send them together when \
                     you are ready."
                } else {
                    "Resolved threads collect here."
                },
            ),
            threads: threads
                .into_iter()
                .map(|t| card(t, &names, state, self.reviewer(), &chips, &clips))
                .collect(),
        })
    }
}

/// What the composer offers: the selected node, its texture in manual
/// mode, the selected param and the whole model.
fn offers(replica: &Replica, names: &Names) -> Vec<ReviewTarget> {
    let session = replica.session();
    let node = replica
        .selection()
        .filter(|node| names.tree.iter().any(|e| &e.id == *node));
    let mut offers = Vec::new();
    if let Some(node) = node {
        offers.push(ReviewTarget::Node { node: node.clone() });
        if !names.plain
            && let Ok(body) = replica.query(&Command::NodeInfo {
                session,
                node: node.clone(),
            })
            && let ResponseBody::NodeInfo { node } = &*body
            && let Some(texture) = &node.texture
        {
            offers.push(ReviewTarget::Texture {
                texture: texture.clone(),
            });
        }
    }
    if let Some(param) = replica.selected_param() {
        offers.push(ReviewTarget::Param {
            param: param.clone(),
        });
    }
    offers.push(ReviewTarget::Model);
    offers
}

fn composer(
    replica: &Replica,
    names: &Names,
    target: &ReviewTarget,
    draft: &Draft,
    place: Option<PlaceChip>,
) -> ComposerView {
    let mut choices = offers(replica, names);
    if !choices.contains(target) {
        choices.insert(0, target.clone());
    }
    ComposerView {
        target: target.clone(),
        place,
        choices: choices
            .into_iter()
            .map(|choice| {
                let label = names.label(&choice);
                TargetChoice {
                    active: &choice == target,
                    title: format!("{}: {}", label.kind, label.name),
                    icon: label.icon,
                    name: label.name,
                    target: choice,
                }
            })
            .collect(),
        field: format!("Comment on {}", names.said(&names.label(target).name)),
        placeholder: "What should change?",
        attachments: AttachmentStrip::of(draft),
        submit: "Comment",
        cancel: "Cancel",
    }
}

fn card(
    thread: &ReviewThread,
    names: &Names,
    state: &State,
    reviewer: Option<&Reviewer>,
    chips: &HashMap<u64, PlaceChip>,
    clips: &[ReviewClipInfo],
) -> ThreadCard {
    let label = names.label(&thread.target);
    let resolved = thread.status == ThreadStatus::Resolved;
    ThreadCard {
        thread: thread.thread,
        status: thread.status,
        focused: state.focused == Some(thread.thread),
        working: thread.holder.is_some(),
        attention: !resolved && agent_spoke_last(thread),
        missing: thread.target_missing,
        target_title: if thread.target_missing {
            format!("{} is no longer in the model", label.name)
        } else {
            format!("Show {}", names.said(&label.name))
        },
        target_note: if thread.target_missing {
            "removed"
        } else {
            label.kind
        },
        has_pose: !thread.pose.is_empty(),
        comments: thread
            .comments
            .iter()
            .map(|comment| {
                let agent = matches!(comment.author, ReviewAuthor::Agent { .. });
                CommentRow {
                    comment: comment.comment,
                    agent,
                    author: author_name(&comment.author, reviewer),
                    delivery: (!agent).then(|| delivery_text(comment.delivery)),
                    deletable: is_unsent(comment),
                    delete: "Delete comment",
                    editable: is_unsent(comment) && is_viewer(&comment.author, reviewer),
                    edit: "Edit comment",
                    body: (!comment.body.is_empty()).then(|| comment.body.clone()),
                    version: comment.version.map(|version| VersionChip {
                        version,
                        label: format!("v{version}"),
                        title: format!("Open saved version {version}"),
                    }),
                    place: chips.get(&comment.comment).cloned(),
                    clips: clip_links(&comment.body, clips),
                    images: comment
                        .images
                        .iter()
                        .map(|image| ImageCell {
                            image: image.image,
                            media_type: image.media_type.clone(),
                            state: state
                                .images
                                .get(&image.image)
                                .cloned()
                                .unwrap_or(ImageState::NotLoaded),
                            missing: "Image unavailable",
                        })
                        .collect(),
                }
            })
            .collect(),
        holder: thread
            .holder
            .as_ref()
            .map(|holder| format!("{} is working on this…", holder.name)),
        reply: state
            .draft(DraftAt::Reply(thread.thread))
            .map(|draft| ReplyView {
                field: format!("Reply on {}", names.said(&label.name)),
                placeholder: "Reply…",
                attachments: AttachmentStrip::of(draft),
                submit: "Reply",
                cancel: "Cancel",
            }),
        open_reply: "Reply",
        pose: "Restore the pose this was written at",
        delete: "Delete thread",
        resolve_to: if resolved {
            ThreadStatus::Open
        } else {
            ThreadStatus::Resolved
        },
        resolve: if resolved { "Reopen" } else { "Resolve" },
        resolve_icon: if resolved { "undo" } else { "check" },
        target: label,
    }
}

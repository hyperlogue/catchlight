//! The connect card: how the person attaches the coding agent they already
//! use. The Editor only shows how; it never starts an agent or holds one.

use std::path::PathBuf;

use catchlight_editor_protocol::{Command, Reply, ResponseBody};

use crate::Workbench;
use crate::host::{by_person, timed};

/// The skill that teaches an agent to author a character in rounds.
pub const SKILL: &str = "author-catchlight-character";

/// The command that installs [`SKILL`] for every supported harness.
pub const SKILL_INSTALL: &str =
    "npx skills add hyperlogue/catchlight --skill author-catchlight-character --global";

/// What opens the card, where no agent attends.
pub const OPEN: &str = "Connect an agent…";

/// The harnesses the card names.
pub const HARNESSES: [&str; 3] = ["Claude Code", "Codex", "Antigravity"];

/// Where agents reach this Editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoorAddress {
    /// As in `http://127.0.0.1:7123`.
    pub url: String,
    /// The connection file `catchlight-editor-cli` reads to find the door.
    pub connection: PathBuf,
}

/// Something the person copies: a label over the text, and the copy
/// button's label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyBlock {
    pub heading: String,
    pub text: String,
    pub copy: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectCard {
    pub title: &'static str,
    pub text: String,
    /// Installing the skill, once.
    pub skill: CopyBlock,
    /// What to paste into the agent.
    pub prompt: CopyBlock,
    /// Where the door is, for a person checking by hand.
    pub door_heading: &'static str,
    /// "Address", then the URL; "Connection file", then its path. Empty
    /// when the door is closed.
    pub door: Vec<(&'static str, String)>,
    /// Said when the door is closed.
    pub door_closed: Option<&'static str>,
    /// The person's taste note, read only.
    pub taste: Option<TasteNote>,
    pub footnote: &'static str,
    pub close: &'static str,
}

/// The person's taste note as the card shows it: what agents read at the
/// start of every character. Agents propose additions as questions; the
/// person changes it with `catchlight-editor-cli taste`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TasteNote {
    pub heading: &'static str,
    /// Empty while the person has none.
    pub text: String,
    pub empty: &'static str,
    pub hint: &'static str,
}

/// What to paste into the agent, naming the model on show.
fn prompt(title: Option<&str>) -> String {
    let model = title.map_or_else(
        || "the character open in my Catchlight Editor".to_owned(),
        |title| format!("“{title}”, which is open in my Catchlight Editor"),
    );
    format!(
        "Use the {SKILL} skill to work on {model}. Run `catchlight-editor-cli guide` first, read \
         the brief and my taste note, then `catchlight-editor-cli review listen`. Show your work \
         as rounds of review clips and act on the comments I send you."
    )
}

impl Workbench {
    /// Where agents reach this Editor, which the card shows; `None` while
    /// no door is open.
    pub fn set_door(&mut self, door: Option<DoorAddress>) {
        self.room.door = door;
        self.changes.bump();
    }

    pub fn open_connect(&mut self) {
        self.room.connecting = true;
        let reply = timed("taste_get", || {
            self.host().handle(by_person(0, Command::TasteGet))
        });
        self.room.taste = match reply {
            Reply::Ok {
                body: ResponseBody::Taste { note },
                ..
            } => Some(note),
            other => {
                tracing::debug!(?other, "the host keeps no taste note");
                None
            }
        };
        self.changes.bump();
    }

    pub fn close_connect(&mut self) {
        if self.room.connecting {
            self.room.connecting = false;
            self.changes.bump();
        }
    }

    /// The card, while it is open.
    #[must_use]
    pub fn connect_card(&self) -> Option<ConnectCard> {
        if !self.room.connecting {
            return None;
        }
        let title = self
            .active()
            .and_then(|session| self.tab(session).ok())
            .map(|tab| tab.title.as_str());
        let [first, second, third] = HARNESSES;
        let door = self.room.door.as_ref();
        Some(ConnectCard {
            title: "Connect an agent",
            text: format!(
                "Catchlight works with the coding agent you already use: {first}, {second} or \
                 {third}. It edits the character while you watch, and answers your comments."
            ),
            skill: CopyBlock {
                heading: "1. Install the skill, once".to_owned(),
                text: SKILL_INSTALL.to_owned(),
                copy: "Copy command",
            },
            prompt: CopyBlock {
                heading: format!("2. Paste this into {first}, {second} or {third}"),
                text: prompt(title),
                copy: "Copy prompt",
            },
            door_heading: "Where it connects",
            door: door.map_or_else(Vec::new, |door| {
                vec![
                    ("Address", door.url.clone()),
                    ("Connection file", door.connection.display().to_string()),
                ]
            }),
            door_closed: door
                .is_none()
                .then_some("This Editor is not listening for agents right now."),
            taste: self.room.taste.as_ref().map(|note| TasteNote {
                heading: "Your taste note",
                text: note.clone(),
                empty: "No taste note yet. When you correct the same thing twice, your agent \
                        asks to add it here.",
                hint: "Agents read this at the start of every character, and ask before they \
                       add to it.",
            }),
            footnote: "The Editor never starts an agent itself. Your agent runs on your own \
                       subscription and finds this Editor by its connection file.",
            close: "Close",
        })
    }
}

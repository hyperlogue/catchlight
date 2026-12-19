//! The connect card: how the person attaches the coding agent they already
//! use. The Editor only shows how; it never starts an agent or holds one.
//! This is the card a page shows; the native Editor's also checks what
//! this machine has installed.

use serde::Serialize;

/// The skill that carries the same text as `catchlight-editor-cli guide`.
pub const SKILL: &str = "author-catchlight-character";

/// The command that installs [`SKILL`] for every supported harness. It
/// needs Node.js, and reads the same in every shell.
pub const SKILL_INSTALL: &str =
    "npx skills add hyperlogue/catchlight --skill author-catchlight-character --global";

/// What opens the card, where no agent attends.
pub const OPEN: &str = "Connect an agent…";

/// The harnesses the card names.
pub const HARNESSES: [&str; 3] = ["Claude Code", "Codex", "Antigravity"];

/// Something the person copies: a label over the text, and the copy
/// button's label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CopyBlock {
    pub heading: String,
    pub text: String,
    pub copy: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConnectCard {
    pub title: &'static str,
    pub text: String,
    /// What to paste into the agent.
    pub prompt: CopyBlock,
    /// Installing the skill, which is optional.
    pub skill: CopyBlock,
    /// Where the door is, for a person checking by hand.
    pub door_heading: &'static str,
    /// "Address", then the URL; "Connection file", then its path. Empty
    /// when the door is closed.
    pub door: Vec<(&'static str, String)>,
    /// Said when the door is closed.
    pub door_closed: Option<&'static str>,
    /// The person's design preferences, read only.
    pub preferences: Option<PreferencesView>,
    pub footnote: &'static str,
    pub close: &'static str,
}

/// The person's design preferences as the card shows them: what agents
/// read at the start of every character. Agents propose additions as
/// questions; the person changes them with `catchlight-editor-cli
/// preferences`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PreferencesView {
    pub heading: &'static str,
    /// Empty while the person has none.
    pub text: String,
    pub empty: &'static str,
    pub hint: &'static str,
}

/// Where agents reach this Editor: its address and the connection file
/// `catchlight-editor-cli` reads to find it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Door<'a> {
    pub url: &'a str,
    pub connection: &'a str,
}

/// What to paste into the agent, naming the model on show.
#[must_use]
pub fn prompt(title: Option<&str>) -> String {
    let name = title.unwrap_or("the character");
    format!(
        "Work on “{name}”, which is open in my Catchlight Editor. Run `catchlight-editor-cli \
         guide` first and follow it, read the brief and my design preferences, then \
         `catchlight-editor-cli review listen`. Show your work as rounds of review clips and act \
         on the comments I send you."
    )
}

/// The card for the model titled `title`, reached at `door` while one is
/// open, with the person's design preferences when the host keeps them.
#[must_use]
pub fn card(title: Option<&str>, door: Option<Door<'_>>, preferences: Option<&str>) -> ConnectCard {
    let [first, second, third] = HARNESSES;
    ConnectCard {
        title: "Connect an agent",
        text: format!(
            "Catchlight works with the coding agent you already use: {first}, {second} or \
             {third}. It edits the character while you watch, and answers your comments."
        ),
        prompt: CopyBlock {
            heading: format!("Paste this into {first}, {second} or {third}"),
            text: prompt(title),
            copy: "Copy prompt",
        },
        skill: CopyBlock {
            heading: "Optional: your agent can load the guide as a skill".to_owned(),
            text: SKILL_INSTALL.to_owned(),
            copy: "Copy command",
        },
        door_heading: "Where it connects",
        door: door.map_or_else(Vec::new, |door| {
            vec![
                ("Address", door.url.to_owned()),
                ("Connection file", door.connection.to_owned()),
            ]
        }),
        door_closed: door
            .is_none()
            .then_some("This Editor is not listening for agents right now."),
        preferences: preferences.map(|text| PreferencesView {
            heading: "Your design preferences",
            text: text.to_owned(),
            empty: "No design preferences yet. When you correct the same thing twice, your \
                    agent asks to add it here.",
            hint: "Agents read these at the start of every character, and ask before they add \
                   to them.",
        }),
        footnote: "The Editor never starts an agent itself. Your agent runs on your own \
                   subscription and finds this Editor by its connection file.",
        close: "Close",
    }
}

//! The connect card: how the person attaches the coding agent they already
//! use. The Editor only shows how; it never starts an agent or holds one.
//! It says whether `catchlight-editor-cli` and the skill are installed, with
//! the command that installs each, worded for the platform it runs on.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use catchlight_editor_protocol::{CONNECTION_ENV, Command, Reply, ResponseBody};

use crate::Workbench;
use crate::host::{by_person, timed};
use crate::panels::review::AgentPhase;

/// The skill that teaches an agent to author a character in rounds.
pub const SKILL: &str = "author-catchlight-character";

/// The command that installs [`SKILL`] for every supported harness. It
/// needs Node.js, and reads the same in every shell.
pub const SKILL_INSTALL: &str =
    "npx skills add hyperlogue/catchlight --skill author-catchlight-character --global";

/// The client agents drive the Editor with.
pub const CLI: &str = "catchlight-editor-cli";

/// Installs the Editor and [`CLI`] on macOS and Linux, into `~/.local/bin`.
pub const CLI_INSTALL_SH: &str =
    "curl -fsSL https://github.com/hyperlogue/catchlight/releases/latest/download/install.sh | sh";

/// Installs them on Windows from PowerShell, into
/// `%LOCALAPPDATA%\catchlight\bin`, which it adds to the user's `PATH`.
pub const CLI_INSTALL_PS1: &str =
    "irm https://github.com/hyperlogue/catchlight/releases/latest/download/install.ps1 | iex";

/// What opens the card, where no agent attends.
pub const OPEN: &str = "Connect an agent…";

/// The harnesses the card names.
pub const HARNESSES: [&str; 3] = ["Claude Code", "Codex", "Antigravity"];

/// The platforms the card words its commands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    Windows,
    Linux,
}

impl Platform {
    /// The one this Editor was built for.
    #[must_use]
    pub const fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Linux
        }
    }

    const fn exe(self) -> &'static str {
        match self {
            Self::Windows => "catchlight-editor-cli.exe",
            Self::MacOs | Self::Linux => CLI,
        }
    }

    const fn path_separator(self) -> char {
        match self {
            Self::Windows => ';',
            Self::MacOs | Self::Linux => ':',
        }
    }

    /// The command that installs the CLI, in the platform's own terminal.
    #[must_use]
    pub const fn cli_install(self) -> &'static str {
        match self {
            Self::Windows => CLI_INSTALL_PS1,
            Self::MacOs | Self::Linux => CLI_INSTALL_SH,
        }
    }

    const fn terminal(self) -> &'static str {
        match self {
            Self::Windows => "PowerShell",
            Self::MacOs => "Terminal",
            Self::Linux => "a terminal",
        }
    }

    /// `text` as one word for the platform's shell: single quotes, which
    /// both POSIX shells and PowerShell read literally.
    #[must_use]
    pub fn quote(self, text: &str) -> String {
        match self {
            Self::Windows => format!("'{}'", text.replace('\'', "''")),
            Self::MacOs | Self::Linux => format!("'{}'", text.replace('\'', r"'\''")),
        }
    }

    /// Runs `command` with the connection file named, in the platform's
    /// shell.
    fn with_connection(self, connection: &str, command: &str) -> String {
        let quoted = self.quote(connection);
        match self {
            Self::Windows => format!("$env:{CONNECTION_ENV} = {quoted}; {command}"),
            Self::MacOs | Self::Linux => format!("{CONNECTION_ENV}={quoted} {command}"),
        }
    }
}

/// Where the card looks for the CLI and the skill: the environment the
/// Editor was started in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Environment {
    pub platform: Platform,
    /// The person's home folder.
    pub home: Option<PathBuf>,
    /// `PATH`, as the Editor was started with it.
    pub path: Option<OsString>,
    /// Where the installer puts the CLI, and the Editor's own folder: a
    /// Finder or Start menu launch does not see a terminal's `PATH`.
    pub install_dirs: Vec<PathBuf>,
    /// `CLAUDE_CONFIG_DIR`, where Claude Code keeps its skills when set.
    pub claude_dir: Option<PathBuf>,
    /// `CODEX_HOME`, where Codex keeps its skills when set.
    pub codex_dir: Option<PathBuf>,
}

impl Default for Environment {
    fn default() -> Self {
        Self::here()
    }
}

impl Environment {
    /// This process's.
    #[must_use]
    pub fn here() -> Self {
        let platform = Platform::current();
        let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
        let home = match platform {
            Platform::Windows => var("USERPROFILE"),
            Platform::MacOs | Platform::Linux => var("HOME"),
        };
        let mut install_dirs = Vec::new();
        match platform {
            Platform::Windows => {
                if let Some(local) = var("LOCALAPPDATA") {
                    install_dirs.push(local.join("catchlight").join("bin"));
                }
            }
            Platform::MacOs | Platform::Linux => {
                if let Some(home) = &home {
                    install_dirs.push(home.join(".local").join("bin"));
                }
            }
        }
        if let Some(own) = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
        {
            install_dirs.push(own);
        }
        Self {
            platform,
            home,
            path: std::env::var_os("PATH"),
            install_dirs,
            claude_dir: var("CLAUDE_CONFIG_DIR"),
            codex_dir: var("CODEX_HOME"),
        }
    }

    /// Where the CLI is, on `PATH` or where the installer puts it.
    #[must_use]
    pub fn find_cli(&self) -> Option<PathBuf> {
        let on_path = self.path.as_ref().map_or_else(Vec::new, |path| {
            path.to_string_lossy()
                .split(self.platform.path_separator())
                .filter(|dir| !dir.is_empty())
                .map(PathBuf::from)
                .collect()
        });
        on_path
            .iter()
            .chain(&self.install_dirs)
            .map(|dir| dir.join(self.platform.exe()))
            .find(|exe| exe.is_file())
    }

    /// Each harness's folders of skills: Antigravity's CLI reads
    /// `~/.gemini/config/skills`, its app `~/.gemini/antigravity/skills`.
    fn skill_dirs(&self) -> Vec<(&'static str, PathBuf)> {
        let Some(home) = &self.home else {
            return Vec::new();
        };
        let [claude, codex, antigravity] = HARNESSES;
        vec![
            (
                claude,
                self.claude_dir
                    .clone()
                    .unwrap_or_else(|| home.join(".claude"))
                    .join("skills"),
            ),
            (
                codex,
                self.codex_dir
                    .clone()
                    .unwrap_or_else(|| home.join(".codex"))
                    .join("skills"),
            ),
            (
                antigravity,
                home.join(".gemini").join("config").join("skills"),
            ),
            (
                antigravity,
                home.join(".gemini").join("antigravity").join("skills"),
            ),
        ]
    }

    /// The harnesses [`SKILL`] is installed for, in [`HARNESSES`]' order.
    #[must_use]
    pub fn skill_installed_for(&self) -> Vec<&'static str> {
        let mut found: Vec<&'static str> = Vec::new();
        for (harness, dir) in self.skill_dirs() {
            if !found.contains(&harness) && dir.join(SKILL).join("SKILL.md").is_file() {
                found.push(harness);
            }
        }
        found
    }
}

/// What the card found installed, as it opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub cli: Option<PathBuf>,
    pub skill: Vec<&'static str>,
}

/// Where agents reach this Editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoorAddress {
    /// As in `http://127.0.0.1:7123`.
    pub url: String,
    /// The connection file `catchlight-editor-cli` reads to find the door.
    pub connection: PathBuf,
    /// The CLI finds the connection file without being told: it is where
    /// the CLI looks by default.
    pub found_by_default: bool,
}

/// Something the person copies: a label over the text, and the copy
/// button's label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyBlock {
    pub heading: String,
    pub text: String,
    pub copy: &'static str,
}

/// A step that needs something installed: done, or the fix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallStep {
    pub heading: String,
    /// Installed: what was found, as in "Found at /usr/local/bin/…".
    pub done: Option<String>,
    /// Not installed: as in "CLI not found".
    pub missing: Option<&'static str>,
    /// The command that installs it, to copy.
    pub fix: CopyBlock,
    /// Where to run it, and what to do after.
    pub hint: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectCard {
    pub title: &'static str,
    pub text: String,
    /// Who is connected to the model on show, as in "Connected: Claude,
    /// listening";
    /// `None` while no agent is.
    pub connected: Option<String>,
    /// Said while no agent is connected: none ever was, or those that
    /// were stopped listening.
    pub not_connected: String,
    /// Installing the CLI, once.
    pub cli: InstallStep,
    /// Installing the skill, once.
    pub skill: InstallStep,
    /// What to paste into the agent.
    pub prompt: CopyBlock,
    /// Where the door is, for a person checking by hand.
    pub door_heading: &'static str,
    /// "Address", then the URL; "Connection file", then its path; "Check",
    /// then the command that lists this Editor's models. Empty when the
    /// door is closed.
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

/// As in "Claude Code, Codex and Antigravity".
fn and_list(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// What to paste into the agent, naming the model on show, and the
/// connection file when the CLI would not find it by itself.
fn prompt(title: Option<&str>, door: Option<&DoorAddress>) -> String {
    let model = title.map_or_else(
        || "the character open in my Catchlight Editor".to_owned(),
        |title| format!("“{title}”, which is open in my Catchlight Editor"),
    );
    let mut text = format!(
        "Use the {SKILL} skill to work on {model}. Run `{CLI} guide` first, read the brief and \
         my taste note, then `{CLI} review listen`. Show your work as rounds of review clips and \
         act on the comments I send you."
    );
    if let Some(door) = door.filter(|door| !door.found_by_default) {
        text.push_str(&format!(
            " My Editor's connection file is `{}`: set the environment variable \
             {CONNECTION_ENV} to that path for every {CLI} command.",
            door.connection.display()
        ));
    }
    text
}

impl Workbench {
    /// Where agents reach this Editor, which the card shows; `None` while
    /// no door is open.
    pub fn set_door(&mut self, door: Option<DoorAddress>) {
        self.room.door = door;
        self.changes.bump();
    }

    /// Where the card looks for the CLI and the skill, and the platform it
    /// words its commands for.
    pub fn set_environment(&mut self, environment: Environment) {
        self.room.setup = environment;
        self.room.found = None;
        self.changes.bump();
    }

    /// Opens the card, looking again for the CLI and the skill, which the
    /// person may have installed since.
    pub fn open_connect(&mut self) {
        self.room.connecting = true;
        let setup = &self.room.setup;
        self.room.found = Some(Found {
            cli: setup.find_cli(),
            skill: setup.skill_installed_for(),
        });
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
        let active = self.active();
        let title = active
            .and_then(|session| self.tab(session).ok())
            .map(|tab| tab.title.as_str());
        let status = active.map(|session| self.review_status(session));
        let phase = status.as_ref().map_or(AgentPhase::Absent, |s| s.phase);
        let connected = status
            .as_ref()
            .filter(|_| matches!(phase, AgentPhase::Listening | AgentPhase::Working))
            .map(|status| format!("Connected: {}, {}", status.label, status.detail));
        let not_connected = match (&status, phase) {
            (Some(status), AgentPhase::Away) => {
                format!("Not listening right now: {}", status.label)
            }
            _ => "No agent is connected yet.".to_owned(),
        };
        let [first, second, third] = HARNESSES;
        let platform = self.room.setup.platform;
        let door = self.room.door.as_ref();
        let found = self.room.found.clone().unwrap_or(Found {
            cli: None,
            skill: Vec::new(),
        });
        let terminal = platform.terminal();
        let cli = InstallStep {
            heading: format!("1. Install {CLI}, once"),
            done: found
                .cli
                .as_ref()
                .map(|path| format!("Found at {}", path.display())),
            missing: found.cli.is_none().then_some("CLI not found"),
            fix: CopyBlock {
                heading: format!("Run in {terminal}:"),
                text: platform.cli_install().to_owned(),
                copy: "Copy command",
            },
            hint: match platform {
                Platform::Windows => {
                    "It installs the Editor and the CLI and adds them to your PATH. Open a new \
                     terminal and agent afterwards."
                        .to_owned()
                }
                Platform::MacOs | Platform::Linux => {
                    "It installs the Editor and the CLI into ~/.local/bin; add that to your PATH \
                     if it says so. Open a new terminal and agent afterwards."
                        .to_owned()
                }
            },
        };
        let skill = InstallStep {
            heading: "2. Install the skill, once".to_owned(),
            done: (!found.skill.is_empty())
                .then(|| format!("Installed for {}", and_list(&found.skill))),
            missing: found.skill.is_empty().then_some("Skill not installed"),
            fix: CopyBlock {
                heading: format!("Run in {terminal}:"),
                text: SKILL_INSTALL.to_owned(),
                copy: "Copy command",
            },
            hint: format!(
                "It needs Node.js, and installs the {SKILL} skill for {first}, {second} and \
                 {third}. Start a new agent session afterwards."
            ),
        };
        let check = door.map(|door| {
            let list = format!("{CLI} session list");
            if door.found_by_default {
                list
            } else {
                platform.with_connection(&door.connection.display().to_string(), &list)
            }
        });
        Some(ConnectCard {
            title: "Connect an agent",
            text: format!(
                "Catchlight works with the coding agent you already use: {first}, {second} or \
                 {third}. It edits the character while you watch, and answers your comments."
            ),
            connected,
            not_connected,
            cli,
            skill,
            prompt: CopyBlock {
                heading: format!("3. Paste this into {first}, {second} or {third}"),
                text: prompt(title, door),
                copy: "Copy prompt",
            },
            door_heading: "Where it connects",
            door: door.map_or_else(Vec::new, |door| {
                vec![
                    ("Address", door.url.clone()),
                    ("Connection file", door.connection.display().to_string()),
                    ("Check", check.unwrap_or_default()),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_keeps_a_path_one_word_in_each_shell() {
        assert_eq!(Platform::Linux.quote("/tmp/a b"), "'/tmp/a b'");
        assert_eq!(
            Platform::MacOs.quote("/Users/o'neil/x"),
            r"'/Users/o'\''neil/x'"
        );
        assert_eq!(
            Platform::Windows.quote(r"C:\Users\o'neil\x"),
            r"'C:\Users\o''neil\x'"
        );
    }
}

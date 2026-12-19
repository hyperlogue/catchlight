//! `brief`: what the person asks of a character, kept with its review; and
//! `preferences`, the person's own design preferences.

use std::fmt::Write as _;

use super::*;

#[derive(clap::Args)]
pub struct BriefArgs {
    #[command(subcommand)]
    action: BriefCmd,
}

#[derive(Subcommand)]
enum BriefCmd {
    /// Print the brief: the art the person handed over and their words.
    Get,
    /// Change the brief; what is not given stays.
    Set {
        /// The art handed over: the character job's `drawing` or `layers/`,
        /// as `drawing@2` or `layers/@1` for one that is not current.
        #[arg(long, value_name = "KEY[@VERSION]")]
        art: Option<String>,
        /// A few words on the character, such as "shy, lively hair".
        #[arg(long)]
        words: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum PreferencesCmd {
    /// Print the person's design preferences. Read them at the start of
    /// every character. No other command prints them.
    Get,
    /// Replace them with TEXT, or with a file's text by `--file`; a blank
    /// one clears them. Only when the person asks you to. Prints how many
    /// lines they hold, not the text.
    Set {
        #[arg(required_unless_present = "file", conflicts_with = "file")]
        text: Option<String>,
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// Add LINE to the end of them, once the person agreed to it. Prints
    /// how many lines they hold, not the text.
    Add { line: String },
}

/// `KEY[@VERSION]`.
fn art_of(text: &str) -> Result<(String, Option<u32>)> {
    match text.rsplit_once('@') {
        Some((key, version)) => {
            let version = version
                .parse()
                .map_err(|_| anyhow!("--art {text:?}: the version after @ is a number"))?;
            Ok((key.to_owned(), Some(version)))
        }
        None => Ok((text.to_owned(), None)),
    }
}

pub fn run(cli: &Cli, args: &BriefArgs, stream: &mut transport::Transport) -> Result<i32> {
    let session = resolve_session(cli)?;
    let command = match &args.action {
        BriefCmd::Get => Command::BriefGet { session },
        BriefCmd::Set { art, words } => {
            let (art, art_version) = match art {
                Some(art) => {
                    let (key, version) = art_of(art)?;
                    (Some(key), version)
                }
                None => (None, None),
            };
            Command::BriefSet {
                session,
                art,
                art_version,
                words: words.clone(),
            }
        }
    };
    let reply = stream.call(Request::new(1, command), serde_json::Map::new())?;
    print_reply(cli, &reply);
    Ok(i32::from(matches!(reply, Reply::Err { .. })))
}

pub fn preferences(
    cli: &Cli,
    action: &PreferencesCmd,
    stream: &mut transport::Transport,
) -> Result<i32> {
    let command = match action {
        PreferencesCmd::Get => Command::PreferencesGet,
        PreferencesCmd::Set { text, file } => {
            let text = match (text, file) {
                (Some(text), _) => text.clone(),
                (None, Some(file)) => std::fs::read_to_string(file)
                    .with_context(|| format!("reading {}", file.display()))?,
                (None, None) => bail!("give the text, or --file"),
            };
            Command::PreferencesSet { text }
        }
        PreferencesCmd::Add { line } => Command::PreferencesAdd { line: line.clone() },
    };
    let reply = stream.call(Request::new(1, command), serde_json::Map::new())?;
    print_reply(cli, &reply);
    Ok(i32::from(matches!(reply, Reply::Err { .. })))
}

/// A brief or the design preferences as text.
pub fn describe(body: &ResponseBody) -> String {
    match body {
        ResponseBody::Brief { brief: None } => {
            "(no brief: the person has not briefed this character)\n".into()
        }
        ResponseBody::Brief { brief: Some(brief) } => {
            let mut out = String::new();
            let art = brief.art.as_ref().map_or_else(
                || "none named".to_owned(),
                |art| {
                    let name = brief
                        .art_name
                        .as_ref()
                        .map_or_else(String::new, |name| format!(", given as {name}"));
                    if art.key == "drawing" {
                        format!("drawing version {}{name}", art.version)
                    } else {
                        format!("layer set {}{name}", art.version)
                    }
                },
            );
            let _ = writeln!(out, "art: {art}");
            let words = if brief.words.is_empty() {
                "(none)"
            } else {
                brief.words.as_str()
            };
            let _ = writeln!(out, "words: {words}");
            out
        }
        ResponseBody::Preferences { text } if text.trim().is_empty() => {
            "(no design preferences yet)\n".into()
        }
        ResponseBody::Preferences { text } => format!("{text}\n"),
        ResponseBody::PreferencesSaved { lines: 0 } => "Design preferences cleared.\n".into(),
        ResponseBody::PreferencesSaved { lines: 1 } => "Design preferences saved: 1 line.\n".into(),
        ResponseBody::PreferencesSaved { lines } => {
            format!("Design preferences saved: {lines} lines.\n")
        }
        other => serde_json::to_string_pretty(other).unwrap_or_default() + "\n",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn art_takes_a_version_after_an_at() {
        assert_eq!(art_of("drawing").unwrap(), ("drawing".into(), None));
        assert_eq!(art_of("layers/@3").unwrap(), ("layers/".into(), Some(3)));
        assert!(art_of("drawing@x").is_err());
    }
}

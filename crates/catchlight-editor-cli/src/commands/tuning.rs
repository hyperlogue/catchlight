//! `tuning`: the session's tuning controls, read and updated as
//! `catchlight-cli project tuning` does on a closed Project, through the
//! editor that holds it open.

use anyhow::{Result, anyhow, bail};
use catchlight_editor_protocol::Command;
use clap::Subcommand;
use serde_json::Value;

use super::model::RenderArgs;
use crate::args::{absolute, read_json};
use crate::cli::{Cli, resolve_session};
use crate::route::{Call, Route};

#[derive(Subcommand)]
pub enum TuningCmd {
    /// Print the controls, their selections and the manual edits that pause
    /// them, with the session's `revision`, as JSON.
    Get {
        /// Include the targets and all samples of one control.
        #[arg(long)]
        definition: Option<String>,
    },
    /// Apply a JSON update as one undoable edit: `if_revision`, optional
    /// `edits`, `keep_offsets` and `selections`. A null selection resets that
    /// tuning; other controls stay as they are. `-` reads stdin.
    Update { file: String },
    /// Print what `update` would leave, its conflicts included, changing
    /// nothing. With `--out`, also render the model it would leave.
    Preview {
        file: String,
        /// Where the PNG is written.
        #[arg(long)]
        out: Option<String>,
        #[command(flatten)]
        render: RenderArgs,
    },
}

pub fn route(action: &TuningCmd) -> Route<'_> {
    match action {
        TuningCmd::Get { definition } => Route::on_session(move |session| Command::TuningGet {
            session,
            definition: definition.clone(),
        }),
        TuningCmd::Update { file } => Route::plain(move |cli| {
            let (if_rev, update) = guarded(cli, file)?;
            Ok(Command::TuningUpdate {
                session: resolve_session(cli)?,
                if_rev,
                update,
            })
        }),
        TuningCmd::Preview { file, out, render } => Route::plain(move |cli| {
            let (if_rev, update) = guarded(cli, file)?;
            let command = Command::TuningPreview {
                session: resolve_session(cli)?,
                if_rev,
                update,
                render: out.is_some().then(|| render.options()),
            };
            Ok(match out {
                Some(out) => Call::from(command).sibling("out", absolute(out)?),
                None => Call::from(command),
            })
        }),
    }
}

/// The update in `file`, and the revision it is guarded by: its
/// `if_revision`, as `catchlight-cli project tuning` takes it, or `--if-rev`.
fn guarded(cli: &Cli, file: &str) -> Result<(u64, Value)> {
    let mut update: Value = serde_json::from_str(&read_json(file)?)?;
    let fields = update
        .as_object_mut()
        .ok_or_else(|| anyhow!("a tuning update is a JSON object"))?;
    let given = match fields.remove("if_revision") {
        Some(rev) => Some(
            rev.as_u64()
                .ok_or_else(|| anyhow!("if_revision is a revision number, not {rev}"))?,
        ),
        None => None,
    };
    let if_rev = match (given, cli.if_rev) {
        (Some(given), Some(flag)) if given != flag => {
            bail!("if_revision {given} and --if-rev {flag} disagree")
        }
        (Some(rev), _) | (None, Some(rev)) => rev,
        (None, None) => bail!(
            "a tuning update needs `if_revision`, the `revision` that `tuning get` printed, \
             or --if-rev"
        ),
    };
    Ok((if_rev, update))
}

#[cfg(test)]
mod tests {
    use catchlight_editor_protocol::Command;
    use clap::Parser;

    use crate::build_command;
    use crate::cli::Cli;

    fn update_file(name: &str, json: &str) -> String {
        let path = std::env::temp_dir().join(format!("tuning-{}-{name}.json", std::process::id()));
        std::fs::write(&path, json).unwrap();
        path.to_str().unwrap().to_owned()
    }

    fn built(args: &[&str]) -> anyhow::Result<Command> {
        let mut argv = vec!["cli", "--session", "1", "tuning"];
        argv.extend(args);
        build_command(&Cli::try_parse_from(argv).unwrap())
    }

    #[test]
    fn an_update_takes_its_guard_from_the_file_as_catchlight_cli_does() {
        let path = &update_file(
            "guarded",
            r#"{"if_revision": 7, "selections": {"shift": {"slider": 1}}}"#,
        );
        match built(&["update", path]).unwrap() {
            Command::TuningUpdate { if_rev, update, .. } => {
                assert_eq!(if_rev, 7);
                assert_eq!(
                    update,
                    serde_json::json!({"selections": {"shift": {"slider": 1}}})
                );
            }
            other => panic!("{other:?}"),
        }
        let bare = &update_file("bare", r#"{"selections": {}}"#);
        let error = built(&["update", bare]).unwrap_err();
        assert!(error.to_string().contains("if_revision"), "{error}");
        let mut argv = vec!["cli", "--session", "1", "--if-rev", "3", "tuning", "update"];
        argv.push(bare);
        match build_command(&Cli::try_parse_from(argv).unwrap()).unwrap() {
            Command::TuningUpdate { if_rev, .. } => assert_eq!(if_rev, 3),
            other => panic!("{other:?}"),
        }
        let argv = [
            "cli",
            "--session",
            "1",
            "--if-rev",
            "3",
            "tuning",
            "update",
            path,
        ];
        let error = build_command(&Cli::try_parse_from(argv).unwrap()).unwrap_err();
        assert!(error.to_string().contains("disagree"), "{error}");
    }

    #[test]
    fn a_preview_renders_only_with_an_out_path() {
        let path = &update_file("preview", r#"{"if_revision": 2}"#);
        match built(&["preview", path]).unwrap() {
            Command::TuningPreview { render, .. } => assert!(render.is_none()),
            other => panic!("{other:?}"),
        }
        match built(&["preview", path, "--out", "t.png", "--size", "64x64"]).unwrap() {
            Command::TuningPreview { render, .. } => {
                assert_eq!(render.unwrap().size, Some([64, 64]));
            }
            other => panic!("{other:?}"),
        }
        assert!(
            Cli::try_parse_from(["cli", "tuning", "preview", path, "--size", "64x64"]).is_err(),
            "a render flag needs --out"
        );
    }
}

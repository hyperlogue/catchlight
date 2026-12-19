//! `catchlight-editor-cli` — the client agents drive a running editor with.

use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;

mod args;
mod brief;
mod changes;
mod character_job;
mod checks;
mod cli;
mod clips;
mod commands;
mod compose;
mod current;
mod discovery;
mod extension;
#[cfg(unix)]
mod listen;
mod official;
mod print;
mod renders;
mod review;
mod route;
mod transport;
mod usage;
mod version;

// `review`, `version`, `extension` and `official` take these through
// `use super::*`.
use anyhow::{Context as _, Result, anyhow, bail};
use catchlight_editor_protocol::*;
use clap::{ArgMatches, Subcommand};

use args::{MAX_COMMAND_BYTES, absolute, parse_floats, parse_vec2};
use cli::{Cli, Cmd, resolve_session};
use commands::{
    binding, deform, mask, mesh, model, node, param, presence, rename, session, slot, texture,
    tuning, weld,
};
use print::{code_name, print_body, print_reply};
use route::{Reached, Route};

pub use discovery::default_connection_path;
#[cfg(unix)]
pub use discovery::default_socket_path;

/// Shipped in the binary so it always matches the commands it names.
const GUIDE: &str = include_str!("guide.md");

#[must_use]
pub fn command_names() -> Vec<String> {
    use clap::CommandFactory;
    Cli::command()
        .get_subcommands()
        .map(|c| c.get_name().to_owned())
        .collect()
}

/// `args` starts with the program name; `name` replaces it in help and errors.
///
/// With no flag naming an editor, a command reaches the one the connection
/// file records, else the default Unix socket.
pub fn run<I, T>(name: &'static str, args: I) -> Result<ExitCode>
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    use clap::{CommandFactory, FromArgMatches};
    let matches = Cli::command()
        .name(name)
        .bin_name(name)
        .get_matches_from(args);
    let mut cli = Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());

    let code = match route(&cli.cmd, &matches) {
        Route::Local(local) => local(&cli)?,
        Route::Remember(session) => {
            let (mut transport, endpoint) = connect(&cli)?;
            current::write_current(&mut transport, &endpoint, session)?;
            println!("using session {}", session.0);
            0
        }
        Route::Typed(typed) => {
            let (mut transport, endpoint) = connect(&cli)?;
            (cli.session, cli.closed) = targeted(cli.session, &mut transport, &endpoint)?;
            let reached = Reached {
                program: name,
                endpoint: &endpoint,
            };
            typed(&cli, &mut transport, &reached)?
        }
        Route::Composed(compose) => {
            let (mut transport, endpoint) = connect(&cli)?;
            (cli.session, cli.closed) = targeted(cli.session, &mut transport, &endpoint)?;
            let sent = composed(&cli, compose, &mut transport)?;
            answer(&cli, sent, &mut transport, &endpoint)?
        }
        Route::Plain(build) => {
            let (mut transport, endpoint) = connect(&cli)?;
            (cli.session, cli.closed) = targeted(cli.session, &mut transport, &endpoint)?;
            let sent = plain(&cli, build, &mut transport)?;
            answer(&cli, sent, &mut transport, &endpoint)?
        }
    };
    Ok(exit_code(code))
}

/// Every command's route.
fn route<'a>(cmd: &'a Cmd, matches: &'a ArgMatches) -> Route<'a> {
    let set_matches = |group: &str| {
        matches
            .subcommand_matches(group)
            .and_then(|m| m.subcommand_matches("set"))
    };
    match cmd {
        Cmd::Guide => Route::local(|_| {
            print!("{GUIDE}");
            Ok(0)
        }),
        Cmd::Request {
            file,
            attachments,
            out,
        } => model::request(file, attachments, out.as_deref()),
        Cmd::Edit { file, validate } => model::edit(file, *validate),
        Cmd::History => model::history(),
        Cmd::Goto { revision } => model::goto(*revision),
        Cmd::Diff { from, to } => model::diff(*from, *to),
        Cmd::Export { out } => model::export(out),
        Cmd::ExportClm { path } => Route::on_session(move |session| Command::ExportClm {
            session,
            path: path.clone(),
        }),
        Cmd::Structure { action } => model::structure(action),
        Cmd::Geometry(args) => model::geometry(args),
        Cmd::Session { action } => session::route(action),
        Cmd::Save { path } => Route::on_session(move |session| Command::Save {
            session,
            path: path.clone(),
        }),
        Cmd::ExportManifest { path } => Route::on_session(move |session| Command::ExportManifest {
            session,
            path: path.clone(),
        }),
        Cmd::Status => Route::on_session(|session| Command::Status { session }),
        Cmd::Check { what: None } => Route::on_session(|session| Command::Check { session }),
        Cmd::Check { what: Some(what) } => checks::route(what),
        Cmd::Node { action } => node::route(action),
        Cmd::Rename { action } => rename::route(action),
        Cmd::Texture { action } => texture::route(action),
        Cmd::Param { action } => param::route(action),
        Cmd::Binding { action } => binding::route(action),
        Cmd::Mask { action } => mask::route(action),
        Cmd::Mesh { action } => mesh::route(action),
        Cmd::Slot { action } => slot::route(action),
        Cmd::Weld { action } => weld::route(action),
        Cmd::Deform { action } => deform::route(action),
        Cmd::Undo => model::undo(),
        Cmd::Redo => model::redo(),
        Cmd::Presence { action } => presence::route(action),
        Cmd::Review(args) => review::route(args),
        Cmd::Version(args) => Route::typed(move |cli, stream, _| version::run(cli, args, stream)),
        Cmd::Brief(args) => Route::typed(move |cli, stream, _| brief::run(cli, args, stream)),
        Cmd::Usage { action } => match action {
            usage::UsageCmd::Show => Route::local(|cli| usage::show(cli.json)),
        },
        Cmd::Preferences { action } => {
            Route::typed(move |cli, stream, _| brief::preferences(cli, action, stream))
        }
        Cmd::CharacterJob { action } => {
            Route::typed(move |cli, stream, _| character_job::run(cli, action, stream))
        }
        Cmd::Extension { action } => {
            Route::typed(move |cli, stream, _| extension::run(cli, action, stream))
        }
        Cmd::Scene { action } => match action {
            cli::SceneCmd::Get => Route::on_session(|session| Command::SceneGet { session }),
            cli::SceneCmd::Panel { selection } => {
                Route::on_session(move |session| Command::ScenePanel {
                    session,
                    selection: selection.clone(),
                })
            }
            cli::SceneCmd::Apply { file, if_rev } => Route::plain(move |cli| {
                Ok(Command::SceneApply {
                    session: resolve_session(cli)?,
                    if_rev: *if_rev,
                    change: serde_json::from_str(&args::read_json(file)?)?,
                })
            }),
            cli::SceneCmd::Asset { model, if_rev, out } => Route::plain(move |cli| {
                let command = Command::SceneAsset {
                    session: resolve_session(cli)?,
                    model: model.clone(),
                    if_rev: *if_rev,
                };
                Ok(route::Call::from(command).sibling("out", absolute(out)?))
            }),
            cli::SceneCmd::Set { file, if_rev } => Route::plain(move |cli| {
                Ok(Command::SceneSet {
                    session: resolve_session(cli)?,
                    if_rev: *if_rev,
                    layout: serde_json::from_str(&args::read_json(file)?)?,
                })
            }),
        },
        Cmd::Cast { action } => match action {
            cli::CastCmd::Get => Route::on_session(|session| Command::CastGet { session }),
            cli::CastCmd::Update { file } => Route::plain(move |cli| {
                Ok(Command::CastUpdate {
                    session: resolve_session(cli)?,
                    update: serde_json::from_str(&args::read_json(file)?)?,
                })
            }),
        },
        Cmd::Humanoid { action } => {
            Route::typed(move |cli, stream, _| official::humanoid(cli, action, stream))
        }
        Cmd::Expression { action } => {
            let set = set_matches("expression");
            Route::typed(move |cli, stream, _| {
                official::expression(cli, ExpressionGroup::Expression, action, set, stream)
            })
        }
        Cmd::Viseme { action } => {
            let set = set_matches("viseme");
            Route::typed(move |cli, stream, _| official::viseme(cli, action, set, stream))
        }
        Cmd::Clip { action } => {
            Route::typed(move |cli, stream, _| official::clip(cli, action, stream))
        }
        Cmd::Tuning { action } => tuning::route(action),
        Cmd::Preview {
            out,
            version,
            render,
        } => model::preview(out, *version, render),
    }
}

/// A reply, and whether the session it names becomes the default.
struct Sent {
    reply: Reply,
    remember: bool,
}

fn composed(
    cli: &Cli,
    compose: route::Compose,
    transport: &mut transport::Transport,
) -> Result<Sent> {
    let mut remote = compose::CapturedClient::new(cli, transport)?;
    let call = compose(&mut remote)?;
    Ok(Sent {
        reply: remote.send(call.command, call.siblings)?,
        remember: call.remember,
    })
}

fn plain(cli: &Cli, build: route::Build, transport: &mut transport::Transport) -> Result<Sent> {
    let call = build(cli)?;
    let request = Request::new(1, call.command);
    Ok(Sent {
        reply: transport.call(request, call.siblings)?,
        remember: call.remember,
    })
}

/// Prints the reply; the exit code.
fn answer(
    cli: &Cli,
    sent: Sent,
    transport: &mut transport::Transport,
    endpoint: &transport::Endpoint,
) -> Result<i32> {
    if sent.remember
        && let Reply::Ok {
            body: ResponseBody::Session { session, .. } | ResponseBody::SessionFork { session, .. },
            ..
        } = &sent.reply
    {
        current::write_current(transport, endpoint, *session)?;
    }
    print_reply(cli, &sent.reply);
    Ok(i32::from(matches!(sent.reply, Reply::Err { .. })))
}

fn connect(cli: &Cli) -> Result<(transport::Transport, transport::Endpoint)> {
    let (transport, endpoint) = transport::resolve(&transport::Target {
        server: cli.server.clone(),
        token: cli.token.clone(),
        socket: cli.socket.clone(),
    })?;
    Ok((transport.stamped(stamp(cli)), endpoint))
}

/// Edits are this agent's, as its review comments are, with `--note`.
/// The name is `CATCHLIGHT_AGENT`'s: a global `--name` would take the
/// value of every subcommand's own `name`, such as `param add <NAME>`.
fn stamp(cli: &Cli) -> EditStamp {
    let name = std::env::var("CATCHLIGHT_AGENT").ok();
    let who = review::agent(name.as_deref());
    EditStamp {
        author: Some(ReviewAuthor::Agent {
            id: who.id,
            name: who.name,
        }),
        note: cli.note.clone(),
    }
}

/// `--session`, else the session remembered for the editor reached; with
/// neither, why, when the remembered one has been closed.
fn targeted(
    session: Option<u64>,
    transport: &mut transport::Transport,
    endpoint: &transport::Endpoint,
) -> Result<(Option<u64>, Option<String>)> {
    if session.is_some() {
        return Ok((session, None));
    }
    Ok(match current::remembered(transport, endpoint)? {
        Ok(session) => (session.map(|s| s.0), None),
        Err(closed) => (None, Some(closed)),
    })
}

/// A status the platform cannot represent fails rather than passing as 0.
fn exit_code(code: i32) -> ExitCode {
    u8::try_from(code).map_or(ExitCode::FAILURE, ExitCode::from)
}

/// The command a plain route sends.
#[cfg(test)]
fn build_command(cli: &Cli) -> Result<Command> {
    match route(&cli.cmd, &ArgMatches::default()) {
        Route::Plain(build) => Ok(build(cli)?.command),
        _ => bail!("not a plain command"),
    }
}

/// The reply to what a composed or plain route sends; `None` for the others.
#[cfg(test)]
#[cfg(unix)]
fn execute(cli: &Cli, transport: &mut transport::Transport) -> Result<Option<Reply>> {
    Ok(match route(&cli.cmd, &ArgMatches::default()) {
        Route::Composed(compose) => Some(composed(cli, compose, transport)?.reply),
        Route::Plain(build) => Some(plain(cli, build, transport)?.reply),
        Route::Local(_) | Route::Remember(_) | Route::Typed(_) => None,
    })
}

// It drives a fake editor over the Unix socket.
#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_command_returns_failure_to_the_caller() {
        use std::io::{BufRead, Write};
        let dir = std::env::temp_dir().join(format!("clirun{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("e.sock");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let editor = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            std::io::BufReader::new(&stream)
                .read_line(&mut line)
                .unwrap();
            let reply = Reply::Err {
                id: 1,
                code: ErrorCode::NoNode,
                message: "no node".into(),
                op_index: None,
                limit: None,
            };
            writeln!(&stream, "{}", serde_json::to_string(&reply).unwrap()).unwrap();
        });
        let socket = path.to_str().unwrap();
        let args = [
            "cli",
            "--socket",
            socket,
            "--session",
            "1",
            "node",
            "delete",
            "x",
        ];
        let code = run("cli", args).unwrap();
        editor.join().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(code, ExitCode::FAILURE);
    }
}

/// Otherwise the guide teaches an agent to fail.
#[cfg(test)]
mod guide_tests {
    use super::*;

    /// The word after each `program ` in the guide, unless it is a flag or
    /// a path.
    fn named(program: &str) -> Vec<String> {
        let mut words = Vec::new();
        for line in GUIDE.lines() {
            for (index, _) in line.match_indices(program) {
                let rest = &line[index + program.len()..];
                let word: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                    .collect();
                if !word.is_empty() && !word.starts_with('-') && !rest.starts_with('/') {
                    words.push(word);
                }
            }
        }
        words
    }

    #[test]
    fn the_guide_names_only_real_commands() {
        let commands = command_names();
        let client = named("catchlight-editor-cli ");
        for word in &client {
            assert!(
                commands.contains(word) || word == "help",
                "the guide names `catchlight-editor-cli {word}`, which is no command"
            );
        }
        assert!(
            client.len() > 10,
            "only {} commands in the guide",
            client.len()
        );
        for word in named("catchlight-editor ") {
            assert!(
                matches!(word.as_str(), "split" | "rig" | "config" | "gc"),
                "the guide names `catchlight-editor {word}`, which the app has not"
            );
        }
    }
}

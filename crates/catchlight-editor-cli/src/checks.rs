//! `check rest|seams|motion|all|show`: the checks an agent runs on its own
//! work before a round, and what they found.

use std::fmt::Write as _;

use anyhow::{Result, bail};
use catchlight_editor_protocol::*;
use clap::{Args, Subcommand};
use serde_json::json;

use crate::args::absolute;
use crate::cli::{Cli, resolve_session};
use crate::clip_ref::{self, ClipRef};
use crate::compose::CapturedClient;
use crate::print::print_reply;
use crate::route::{Call, Route};
use crate::{timing, transport};

#[derive(Subcommand)]
pub enum CheckCmd {
    /// The rest pose against the character job's drawing, or `--image`:
    /// the share of the character's pixels that differ after a 1 px
    /// allowance, and the parts that draw them; then the same over the
    /// face, eyes, brows and mouth alone.
    Rest {
        #[command(flatten)]
        model: CheckModel,
        #[command(flatten)]
        drawing: CheckDrawing,
        #[command(flatten)]
        sheet: CheckSheet,
    },
    /// Gaps, tears and detached pieces over every frame of a review clip or
    /// animation, or over the standard poses when neither is given.
    Seams {
        #[command(flatten)]
        model: CheckModel,
        #[command(flatten)]
        clip: CheckClip,
        #[command(flatten)]
        sheet: CheckSheet,
    },
    /// Jitter, motion that never settles and parts that jump over a review
    /// clip or animation, held at its end for three seconds; with neither,
    /// over the newest round's clips.
    Motion {
        #[command(flatten)]
        model: CheckModel,
        #[command(flatten)]
        clip: CheckClip,
        #[command(flatten)]
        sheet: CheckSheet,
    },
    /// Every check. With `--version`, what it finds is kept beside that
    /// version and shown on the person's round card. Without `--clip`, it
    /// plays the review clips written for that version, or for the newest
    /// version when it checks the live model; for a version none are
    /// written for, the round's before it, and says so. Each problem names
    /// the clip it is in. First says how long the last one took on this
    /// model, then each stage as it begins.
    All {
        #[command(flatten)]
        model: CheckModel,
        /// A review clip, by Id or name; repeatable.
        #[arg(long = "clip", value_parser = clip_ref::parse)]
        clips: Vec<ClipRef>,
        /// One of the model's animations; repeatable.
        #[arg(long = "animation")]
        animations: Vec<String>,
        #[command(flatten)]
        drawing: CheckDrawing,
        #[command(flatten)]
        sheet: CheckSheet,
    },
    /// What `check all` kept beside a version.
    Show {
        #[arg(long)]
        version: u64,
    },
}

#[derive(Args)]
pub struct CheckModel {
    /// Check this saved version rather than the live model.
    #[arg(long)]
    version: Option<u64>,
}

#[derive(Args)]
pub struct CheckDrawing {
    /// The drawing to hold the rest pose against, when the session has no
    /// character job.
    #[arg(long)]
    image: Option<String>,
    /// Where the image lies in the world, `x,y,width,height` of its
    /// bottom-left corner; by default one pixel a unit, centred on the
    /// origin, as the auto-rig places a drawing.
    #[arg(
        long,
        allow_hyphen_values = true,
        value_parser = parse_rect,
        value_name = "X,Y,W,H",
        requires = "image"
    )]
    rect: Option<[f32; 4]>,
}

#[derive(Args)]
pub struct CheckClip {
    /// A review clip, by Id or by name such as `head`.
    #[arg(long, conflicts_with = "animation", value_parser = clip_ref::parse)]
    clip: Option<ClipRef>,
    /// One of the model's animations.
    #[arg(long)]
    animation: Option<String>,
}

#[derive(Args)]
pub struct CheckSheet {
    /// Write a review sheet of the problems here: each at its frame, boxed.
    #[arg(long)]
    sheet: Option<String>,
}

fn parse_rect(text: &str) -> Result<[f32; 4], String> {
    let values: Vec<f32> = text
        .split(',')
        .map(|v| v.trim().parse::<f32>().map_err(|e| e.to_string()))
        .collect::<Result<_, _>>()?;
    <[f32; 4]>::try_from(values).map_err(|_| "a rect is x,y,width,height".to_owned())
}

/// `call` with the drawing attached and the sheet's path.
fn with_files(mut call: Call, drawing: Option<&CheckDrawing>, sheet: &CheckSheet) -> Result<Call> {
    if let Some(path) = drawing.and_then(|d| d.image.as_deref()) {
        call = call.sibling("files", json!({ "image": absolute(path)? }));
    }
    if let Some(path) = &sheet.sheet {
        call = call.sibling("out", absolute(path)?);
    }
    Ok(call)
}

/// The Id `clip` names, read through `remote` when it is a name.
fn clip_id(remote: &mut CapturedClient<'_>, clip: Option<&ClipRef>) -> Result<Option<u64>> {
    let Some(clip) = clip else {
        return Ok(None);
    };
    let session = remote.session;
    let id = clip.resolve(session, &mut |command| {
        remote.send(command, serde_json::Map::new())
    })?;
    Ok(Some(id))
}

/// `check all`: said how long the last took, then each stage, then what
/// it found; the exit code.
pub fn all(cli: &Cli, what: &CheckCmd, stream: &mut transport::Transport) -> Result<i32> {
    let CheckCmd::All {
        model,
        clips,
        animations,
        drawing,
        sheet,
    } = what
    else {
        bail!("not check all");
    };
    let session = resolve_session(cli)?;
    let mut send = |command| stream.call(Request::new(1, command), serde_json::Map::new());
    let clips = clips
        .iter()
        .map(|clip| clip.resolve(session, &mut send))
        .collect::<Result<Vec<_>>>()?;
    let call = with_files(
        Call::from(Command::CheckAll {
            session,
            version: model.version,
            clips,
            animations: animations.clone(),
            image: drawing.image.is_some(),
            rect: drawing.rect,
            sheet: sheet.sheet.is_some(),
        }),
        Some(drawing),
        sheet,
    )?;
    let timed = timing::begin(cli, stream, session, "check all");
    let reply = stream.call(Request::new(1, call.command), call.siblings);
    let failed = !matches!(reply, Ok(Reply::Ok { .. }));
    timed.end(stream, !failed)?;
    let reply = reply?;
    print_reply(cli, &reply);
    Ok(i32::from(failed))
}

pub fn route(what: &CheckCmd) -> Route<'_> {
    match what {
        CheckCmd::All { .. } => {
            return Route::typed(move |cli, stream, _| all(cli, what, stream));
        }
        CheckCmd::Seams { model, clip, sheet } => {
            return Route::composed(move |remote| {
                let id = clip_id(remote, clip.clip.as_ref())?;
                with_files(
                    Call::from(Command::CheckSeams {
                        session: remote.session,
                        version: model.version,
                        clip: id,
                        animation: clip.animation.clone(),
                        sheet: sheet.sheet.is_some(),
                    }),
                    None,
                    sheet,
                )
            });
        }
        CheckCmd::Motion { model, clip, sheet } => {
            return Route::composed(move |remote| {
                let id = clip_id(remote, clip.clip.as_ref())?;
                with_files(
                    Call::from(Command::CheckMotion {
                        session: remote.session,
                        version: model.version,
                        clip: id,
                        animation: clip.animation.clone(),
                        sheet: sheet.sheet.is_some(),
                    }),
                    None,
                    sheet,
                )
            });
        }
        CheckCmd::Rest { .. } | CheckCmd::Show { .. } => {}
    }
    Route::plain(move |cli| {
        let session = resolve_session(cli)?;
        match what {
            CheckCmd::Rest {
                model,
                drawing,
                sheet,
            } => with_files(
                Call::from(Command::CheckRest {
                    session,
                    version: model.version,
                    image: drawing.image.is_some(),
                    rect: drawing.rect,
                    sheet: sheet.sheet.is_some(),
                }),
                Some(drawing),
                sheet,
            ),
            CheckCmd::Show { version } => Ok(Call::from(Command::CheckGet {
                session,
                version: *version,
            })),
            CheckCmd::Seams { .. } | CheckCmd::Motion { .. } | CheckCmd::All { .. } => {
                bail!("routed above")
            }
        }
    })
}

const fn level(level: CheckLevel) -> &'static str {
    match level {
        CheckLevel::Pass => "pass",
        CheckLevel::Warn => "warn",
        CheckLevel::Fail => "fail",
    }
}

fn source(source: &CheckSource) -> String {
    match source {
        CheckSource::Clip { clip, revision } => format!("review clip {clip} (revision {revision})"),
        CheckSource::Animation { name } => format!("animation {name}"),
        CheckSource::Poses => "the standard poses".to_owned(),
    }
}

fn runs(runs: &[CheckedRun]) -> String {
    runs.iter()
        .map(|run| format!("{} ({} frames)", source(&run.source), run.frames))
        .collect::<Vec<_>>()
        .join(", ")
}

fn problems(text: &mut String, problems: &[CheckProblem]) {
    for problem in problems {
        let _ = writeln!(
            text,
            "  {}  {}  box {:.0},{:.0} to {:.0},{:.0}",
            level(problem.level),
            problem.line,
            problem.min[0],
            problem.min[1],
            problem.max[0],
            problem.max[1]
        );
    }
}

fn rest(text: &mut String, check: &RestCheck) {
    let against = match check.against {
        RestReference::Drawing => "the drawing",
        RestReference::Image => "the image",
    };
    let _ = writeln!(
        text,
        "rest {}: {:.2} % of the character differs from {against} ({:.2} % without the 1 px allowance)",
        level(check.level),
        check.differs,
        check.differs_unshifted
    );
    for region in &check.regions {
        let _ = writeln!(
            text,
            "  {} {}: {:.2} % of its {} pixels differ, box {:.0},{:.0} to {:.0},{:.0}",
            region.name,
            level(region.level),
            region.differs,
            region.character_pixels,
            region.min[0],
            region.min[1],
            region.max[0],
            region.max[1]
        );
    }
    problems(text, &check.problems);
}

fn seams(text: &mut String, check: &SeamsCheck) {
    let _ = writeln!(
        text,
        "seams {}: {} gaps, {} tears, {} detached over {}",
        level(check.level),
        check.gaps,
        check.tears,
        check.detached,
        runs(&check.runs)
    );
    problems(text, &check.problems);
}

fn motion(text: &mut String, check: &MotionCheck) {
    let _ = writeln!(
        text,
        "motion {}: {} jitter, {} unsettled, {} jumps over {}",
        level(check.level),
        check.jitters,
        check.unsettled,
        check.jumps,
        runs(&check.runs)
    );
    problems(text, &check.problems);
}

fn sheet(text: &mut String, cells: &[CheckSheetCell]) {
    if !cells.is_empty() {
        let _ = writeln!(
            text,
            "sheet: {} cells, one a problem, in the order listed",
            cells.len()
        );
    }
}

/// A check's reply for a person; `None` for any other reply.
pub fn describe(body: &ResponseBody) -> Option<String> {
    let mut text = String::new();
    match body {
        ResponseBody::CheckRest { check } => rest(&mut text, check),
        ResponseBody::CheckSeams {
            check,
            sheet: cells,
        } => {
            seams(&mut text, check);
            sheet(&mut text, cells);
        }
        ResponseBody::CheckMotion {
            check,
            sheet: cells,
        } => {
            motion(&mut text, check);
            sheet(&mut text, cells);
        }
        ResponseBody::CheckRun { run, sheet: cells } => {
            let Some(run) = run else {
                return Some(
                    "no checks kept for that version; run `check all --version <n>`\n".into(),
                );
            };
            let at = match (run.version, run.rev) {
                (Some(version), _) => format!("version {version}"),
                (None, Some(rev)) => format!("the live model at revision {rev}"),
                (None, None) => "the live model".to_owned(),
            };
            let _ = writeln!(text, "checks of {at}: {} ({})", run.line, level(run.level));
            if let (Some(version), Some(from)) = (run.version, run.clips_from) {
                let _ = writeln!(
                    text,
                    "no review clips are written for version {version}: played version \
                     {from}'s, the round's before it"
                );
            }
            match (&run.rest, &run.rest_skipped) {
                (Some(check), _) => rest(&mut text, check),
                (None, Some(why)) => {
                    let _ = writeln!(text, "rest skipped: {why}");
                }
                (None, None) => {}
            }
            seams(&mut text, &run.seams);
            match (&run.motion, &run.motion_skipped) {
                (Some(check), _) => motion(&mut text, check),
                (None, Some(why)) => {
                    let _ = writeln!(text, "motion skipped: {why}");
                }
                (None, None) => {}
            }
            sheet(&mut text, cells);
        }
        _ => return None,
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use crate::cli::{Cli, Cmd};

    use super::CheckCmd;

    #[test]
    fn a_bare_check_is_still_the_model_check() {
        let Ok(cli) = Cli::try_parse_from(["cli", "check"]) else {
            panic!("check parses");
        };
        assert!(matches!(cli.cmd, Cmd::Check { what: None }));
        let Ok(cli) = Cli::try_parse_from([
            "cli",
            "check",
            "all",
            "--version",
            "3",
            "--clip",
            "1",
            "--clip",
            "2",
        ]) else {
            panic!("check all parses");
        };
        assert!(matches!(
            cli.cmd,
            Cmd::Check { what: Some(CheckCmd::All { ref clips, .. }) } if clips == &[crate::clip_ref::ClipRef::Id(1), crate::clip_ref::ClipRef::Id(2)]
        ));
        assert!(
            Cli::try_parse_from(["cli", "check", "rest", "--rect", "0,0,1,1"]).is_err(),
            "a rect needs an image"
        );
    }
}

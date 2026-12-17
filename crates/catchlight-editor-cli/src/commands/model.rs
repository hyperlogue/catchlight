//! The top-level commands on a session's model as a whole.

use anyhow::{anyhow, bail};
use catchlight_editor_protocol::{
    Camera, Command, LiveInput, ModelAt, NodeId, ParamPose, PreviewBackground, PreviewOptions,
};
use serde_json::Map;

use crate::args::{
    absolute, parse_background, parse_camera, parse_input, parse_param, parse_size, read_json,
};
use crate::cli::resolve_session;
use crate::route::{Call, Route};

/// `request`: any typed command, sent as the JSON gives it.
pub fn request<'a>(file: &'a str, attachments: &'a [String], out: Option<&'a str>) -> Route<'a> {
    Route::plain(move |_| {
        let command: Command = serde_json::from_str(&read_json(file)?)?;
        let mut files = Map::new();
        for attachment in attachments {
            let (name, path) = attachment
                .split_once('=')
                .ok_or_else(|| anyhow!("attachment must be NAME=PATH"))?;
            if name.is_empty() || files.insert(name.into(), absolute(path)?.into()).is_some() {
                bail!("attachment names must be nonempty and unique");
            }
        }
        let mut call = Call::from(command);
        if !files.is_empty() {
            call = call.sibling("files", files);
        }
        Ok(match out {
            Some(path) => call.sibling("out", absolute(path)?),
            None => call,
        })
    })
}

pub fn edit(file: &str, validate: bool) -> Route<'_> {
    Route::composed(move |remote| {
        let edits = serde_json::from_str(&read_json(file)?)?;
        let session = remote.session;
        let if_rev = remote.guard()?;
        Ok(if validate {
            Command::EditValidate {
                session,
                if_rev,
                edits,
            }
        } else {
            Command::EditApply {
                session,
                if_rev,
                edits,
            }
        })
    })
}

pub fn history() -> Route<'static> {
    Route::plain(|cli| {
        Ok(Command::EditHistoryGet {
            session: resolve_session(cli)?,
            if_rev: cli.if_rev,
        })
    })
}

pub fn diff(from: ModelAt, to: Option<ModelAt>) -> Route<'static> {
    Route::plain(move |cli| {
        Ok(Command::ModelDiff {
            session: resolve_session(cli)?,
            from,
            to,
        })
    })
}

pub fn goto(revision: u64) -> Route<'static> {
    Route::composed(move |remote| {
        Ok(Command::EditGoto {
            session: remote.session,
            if_rev: remote.guard()?,
            revision,
        })
    })
}

pub fn export(out: &str) -> Route<'_> {
    Route::composed(move |remote| {
        let command = Command::ModelExport {
            session: remote.session,
            if_rev: remote.guard()?,
        };
        Ok(Call::from(command).sibling("out", absolute(out)?))
    })
}

pub fn undo() -> Route<'static> {
    Route::composed(|remote| {
        Ok(Command::Undo {
            session: remote.session,
            if_rev: remote.guard()?,
        })
    })
}

pub fn redo() -> Route<'static> {
    Route::composed(|remote| {
        Ok(Command::Redo {
            session: remote.session,
            if_rev: remote.guard()?,
        })
    })
}

/// How a preview poses and draws the model, as `catchlight-cli render`'s
/// flags say.
#[derive(clap::Args, Debug, Clone, Default)]
#[group(id = "render", multiple = true, requires = "out")]
pub struct RenderArgs {
    /// Pose a param: `--param <id>=0.5` (repeatable).
    #[arg(long = "param", value_parser = parse_param, value_name = "id=value")]
    params: Vec<ParamPose>,
    /// A humanoid control the model maps, within the control's range
    /// (repeatable).
    #[arg(long = "control", allow_hyphen_values = true, value_parser = parse_input,
          value_name = "name=value")]
    controls: Vec<LiveInput>,
    /// One of the model's expressions at a weight in 0..1 (repeatable).
    #[arg(long = "expression", value_parser = parse_input, value_name = "name=weight")]
    expressions: Vec<LiveInput>,
    /// One of the model's visemes at a weight in 0..1, which play over the
    /// expressions (repeatable).
    #[arg(long = "viseme", value_parser = parse_input, value_name = "name=weight")]
    visemes: Vec<LiveInput>,
    /// Draw only these parts, over transparency unless `--background` says
    /// otherwise.
    #[arg(long, value_delimiter = ',', value_name = "part,...")]
    keep: Option<Vec<NodeId>>,
    /// `white` (the default without `--keep`), `transparent`, `#rrggbb` or
    /// `#rrggbbaa`.
    #[arg(long, value_parser = parse_background)]
    background: Option<PreviewBackground>,
    /// Output size, e.g. `512x512`.
    #[arg(long, value_parser = parse_size)]
    size: Option<[u32; 2]>,
    /// What to frame, in world units: the centre and the height shown.
    /// Without it, the origin at the editor's default height.
    #[arg(long, allow_hyphen_values = true, value_parser = parse_camera,
          value_name = "cx,cy,height")]
    camera: Option<Camera>,
}

impl RenderArgs {
    pub fn options(&self) -> PreviewOptions {
        PreviewOptions {
            pose: self.params.clone(),
            controls: self.controls.clone(),
            expressions: self.expressions.clone(),
            visemes: self.visemes.clone(),
            keep: self.keep.clone(),
            background: self.background,
            size: self.size,
            camera: self.camera,
        }
    }
}

pub fn preview<'a>(out: &'a str, render: &'a RenderArgs) -> Route<'a> {
    Route::plain(move |cli| {
        let command = Command::Preview {
            session: resolve_session(cli)?,
            options: render.options(),
        };
        Ok(Call::from(command).sibling("out", absolute(out)?))
    })
}

//! `review clip` and `clip render`: the clips an agent writes to show its
//! work, and frames drawn from them or from the model's own animations.

use std::fmt::Write as _;

use serde::Deserialize;
use serde_json::{Map, Value};

use super::*;

#[derive(Subcommand)]
pub enum ReviewClipCmd {
    /// Write a review clip from JSON, or with `--clip` replace one whole,
    /// its sound included. The JSON is what `review clip get` prints:
    /// `title`, `timestep`, `length`, `lanes` as `clip list` shows a
    /// model's, and optionally `camera`, `note`, `version` and `clip`.
    Put {
        /// The JSON file; `-` or nothing reads stdin.
        #[arg(default_value = "-")]
        file: String,
        /// Replace this clip rather than write a new one.
        #[arg(long, value_name = "ID")]
        clip: Option<u64>,
        /// A WAV file to play with it, its lip sync moving the mouth: 16-bit
        /// or float PCM, mono or stereo.
        #[arg(long, value_name = "FILE.wav")]
        sound: Option<PathBuf>,
        /// Repeating the put with the same key writes nothing new and prints
        /// the clip it wrote; the same key with other content is refused.
        #[arg(long, value_name = "KEY")]
        key: Option<String>,
    },
    /// Print one clip as JSON, keyframes and all.
    Get {
        clip: u64,
    },
    /// Print every clip: its revision, length, sound and note.
    List,
    Remove {
        clip: u64,
    },
    /// Save a clip's sound as a WAV file.
    Sound {
        clip: u64,
        #[arg(long, value_name = "FILE.wav")]
        out: String,
    },
}

/// A review clip as `put` reads it. What the editor sets is ignored, so
/// what `get` printed goes back as it is.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClipFile {
    #[serde(default)]
    clip: Option<u64>,
    title: String,
    timestep: f32,
    length: u32,
    #[serde(default)]
    lanes: Vec<ClipLane>,
    #[serde(default)]
    camera: Vec<CameraKey>,
    #[serde(default)]
    version: Option<u64>,
    #[serde(default)]
    note: Option<String>,
    #[serde(default, rename = "revision")]
    _revision: Option<Value>,
    #[serde(default, rename = "author")]
    _author: Option<Value>,
    #[serde(default, rename = "sound")]
    _sound: Option<Value>,
}

fn files(name: &str, path: &std::path::Path) -> Result<Value> {
    let path = path
        .to_str()
        .ok_or_else(|| anyhow!("{}: not a UTF-8 path", path.display()))?;
    let mut files = Map::new();
    files.insert(name.into(), Value::String(absolute(path)?));
    Ok(Value::Object(files))
}

/// The command `put` sends, from the file's JSON.
fn put_command(
    session: SessionId,
    json: &str,
    clip: Option<u64>,
    author: ReviewAuthor,
    key: Option<String>,
) -> Result<Command> {
    let file: ClipFile = serde_json::from_str(json).context("reading the clip's JSON")?;
    Ok(Command::ReviewClipPut {
        session,
        clip: clip.or(file.clip),
        title: file.title,
        timestep: file.timestep,
        length: file.length,
        lanes: file.lanes,
        camera: file.camera,
        author,
        version: file.version,
        note: file.note,
        key,
    })
}

pub fn review_clip(
    cli: &Cli,
    client: &mut review::Client<'_>,
    session: SessionId,
    author: ReviewAuthor,
    action: &ReviewClipCmd,
) -> Result<i32> {
    let reply = match action {
        ReviewClipCmd::Put {
            file,
            clip,
            sound,
            key,
        } => {
            let json = args::read_json(file)?;
            let command = put_command(session, &json, *clip, author, key.clone())?;
            match sound {
                Some(path) => client.send_with(command, "files", files("sound", path)?)?,
                None => client.send(command)?,
            }
        }
        ReviewClipCmd::Get { clip } => client.send(Command::ReviewClipGet {
            session,
            clip: *clip,
        })?,
        ReviewClipCmd::List => client.send(Command::ReviewClipList { session })?,
        ReviewClipCmd::Remove { clip } => client.send(Command::ReviewClipRemove {
            session,
            clip: *clip,
        })?,
        ReviewClipCmd::Sound { clip, out } => client.send_with(
            Command::ReviewClipSoundGet {
                session,
                clip: *clip,
            },
            "out",
            Value::String(absolute(out)?),
        )?,
    };
    let out = match action {
        ReviewClipCmd::Sound { out, .. } => Some(out.as_str()),
        _ => None,
    };
    match &reply {
        Reply::Ok { body, .. } if !cli.json => match describe(body, out) {
            Some(text) => print!("{text}"),
            None => print_reply(cli, &reply),
        },
        _ => print_reply(cli, &reply),
    }
    Ok(i32::from(matches!(reply, Reply::Err { .. })))
}

fn seconds(frames: u32, timestep: f32) -> f32 {
    frames as f32 * timestep
}

fn describe_sound(sound: &ReviewSound) -> String {
    format!(
        "sound {:.2} s at {} Hz, {}",
        sound.duration,
        sound.sample_rate,
        if sound.channels == 1 {
            "mono"
        } else {
            "stereo"
        }
    )
}

/// `None` for a body that is not about clips. `out` is where a payload went.
pub fn describe(body: &ResponseBody, out: Option<&str>) -> Option<String> {
    let mut text = String::new();
    match body {
        ResponseBody::ReviewClipPut { clip, revision } => {
            let _ = writeln!(text, "clip {clip} revision {revision}");
        }
        ResponseBody::ReviewClip { clip } => {
            let _ = writeln!(text, "{}", serde_json::to_string_pretty(clip).ok()?);
        }
        ResponseBody::ReviewClips { clips } => {
            if clips.is_empty() {
                let _ = writeln!(text, "(no review clips)");
            }
            for clip in clips {
                let _ = write!(
                    text,
                    "clip {} revision {}  {:?}  {:.2} s ({} frames at {:.0} fps), {} lane(s)",
                    clip.clip,
                    clip.revision,
                    clip.title,
                    seconds(clip.length, clip.timestep),
                    clip.length,
                    1.0 / clip.timestep,
                    clip.lanes.len()
                );
                if !clip.camera.is_empty() {
                    let _ = write!(text, ", a moving camera");
                }
                if let Some(sound) = &clip.sound {
                    let _ = write!(text, ", {}", describe_sound(sound));
                }
                if let Some(version) = clip.version {
                    let _ = write!(text, ", for version {version}");
                }
                let _ = writeln!(text);
                if let Some(note) = &clip.note {
                    let _ = writeln!(text, "  {note}");
                }
            }
        }
        ResponseBody::ReviewClipSound { clip, sound } => {
            let _ = writeln!(
                text,
                "clip {clip}'s {} -> {}",
                describe_sound(sound),
                out.unwrap_or("?")
            );
        }
        ResponseBody::ClipRender { render } => {
            let what = match render.revision {
                Some(revision) => format!("revision {revision}, "),
                None => String::new(),
            };
            let _ = writeln!(
                text,
                "{}{} frame(s) of {}x{} in {} column(s), {}x{} in all -> {}",
                what,
                render.cells.len(),
                render.cell[0],
                render.cell[1],
                render.columns,
                render.width,
                render.height,
                out.unwrap_or("?")
            );
            for cell in &render.cells {
                let _ = writeln!(
                    text,
                    "  {:.3} s  frame {}  at x {} y {}  camera centre {:.1},{:.1} height {:.1}",
                    cell.time,
                    cell.frame,
                    cell.x,
                    cell.y,
                    cell.camera.center[0],
                    cell.camera.center[1],
                    cell.camera.height
                );
            }
        }
        _ => return None,
    }
    Some(text)
}

#[derive(clap::Args)]
#[group(id = "clip_render_source", required = true, multiple = false)]
pub struct RenderSource {
    /// A review clip.
    #[arg(long, value_name = "ID")]
    clip: Option<u64>,
    /// One of the model's own animations, by name.
    #[arg(long, value_name = "NAME")]
    animation: Option<String>,
}

#[derive(clap::Args)]
pub struct RenderArgs {
    #[command(flatten)]
    source: RenderSource,
    /// Where the PNG is written.
    #[arg(long)]
    out: String,
    /// One frame, this many seconds from the clip's start.
    #[arg(long, value_name = "T", conflicts_with_all = ["times", "frames"])]
    at: Option<f32>,
    /// A review sheet of these times, `T,T,...`, in reading order.
    #[arg(
        long,
        value_name = "T,T,...",
        value_delimiter = ',',
        allow_hyphen_values = true,
        conflicts_with = "frames"
    )]
    times: Vec<f32>,
    /// A review sheet of this many frames spread evenly over `--from`
    /// to `--to`, both included; over the whole clip without them.
    #[arg(long, value_name = "N")]
    frames: Option<u32>,
    /// Where the sheet's span starts, in seconds; the clip's start without it.
    #[arg(long, value_name = "T", requires = "frames")]
    from: Option<f32>,
    /// Where it ends, in seconds; the clip's last frame without it.
    #[arg(long, value_name = "T", requires = "frames")]
    to: Option<f32>,
    /// Draw this saved version's model rather than the live one.
    #[arg(long, value_name = "N")]
    version: Option<u64>,
    /// Each frame's size, e.g. `512x512`.
    #[arg(long, value_parser = args::parse_size)]
    size: Option<[u32; 2]>,
    /// Frames per row of a sheet; about square without it.
    #[arg(long, value_name = "N")]
    columns: Option<u32>,
    /// Orthographic height in world units, in place of the clip's camera.
    /// Without either, each frame is framed on what the clip's first frame
    /// draws.
    #[arg(long = "camera-height", value_name = "H")]
    camera_height: Option<f32>,
    /// Camera centre, e.g. `0,120`. Needs `--camera-height`.
    #[arg(
        long = "camera-center",
        value_name = "X,Y",
        allow_hyphen_values = true,
        value_parser = args::parse_vec2,
        requires = "camera_height"
    )]
    camera_center: Option<[f32; 2]>,
    /// Draw over transparency rather than white.
    #[arg(long)]
    transparent: bool,
}

impl RenderArgs {
    fn frames(&self) -> ClipFrames {
        if let Some(time) = self.at {
            ClipFrames::At { time }
        } else if !self.times.is_empty() {
            ClipFrames::Times {
                times: self.times.clone(),
            }
        } else {
            ClipFrames::Span {
                from: self.from,
                to: self.to,
                count: self.frames.unwrap_or(1),
            }
        }
    }

    fn command(&self, session: SessionId) -> Command {
        Command::ClipRender {
            session,
            clip: self.source.clip,
            animation: self.source.animation.clone(),
            frames: self.frames(),
            version: self.version,
            revision: None,
            camera: self.camera_height.map(|height| Camera {
                center: self.camera_center.unwrap_or([0.0, 0.0]),
                height,
            }),
            size: self.size,
            columns: self.columns,
            transparent: self.transparent,
        }
    }
}

pub fn render(cli: &Cli, args: &RenderArgs, stream: &mut transport::Transport) -> Result<i32> {
    let session = resolve_session(cli)?;
    let mut siblings = Map::new();
    siblings.insert("out".into(), Value::String(absolute(&args.out)?));
    let reply = stream.call(Request::new(1, args.command(session)), siblings)?;
    match &reply {
        Reply::Ok { body, .. } if !cli.json => {
            print!("{}", describe(body, Some(&args.out)).unwrap_or_default());
        }
        _ => print_reply(cli, &reply),
    }
    Ok(i32::from(matches!(reply, Reply::Err { .. })))
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    fn parse(args: &[&str]) -> std::result::Result<Cmd, clap::Error> {
        let mut full = vec!["cli", "--session", "1"];
        full.extend_from_slice(args);
        Cli::try_parse_from(full).map(|cli| cli.cmd)
    }

    fn render(args: &[&str]) -> std::result::Result<Command, clap::Error> {
        let mut full = vec!["clip", "render", "--out", "o.png"];
        full.extend_from_slice(args);
        match parse(&full)? {
            Cmd::Clip {
                action: official::ClipCmd::Render(args),
            } => Ok(args.command(SessionId(1))),
            _ => panic!("parsed as something else"),
        }
    }

    #[test]
    fn a_render_names_one_clip_and_one_way_to_pick_frames() {
        let Ok(Command::ClipRender {
            clip: Some(3),
            animation: None,
            frames:
                ClipFrames::Span {
                    from: Some(1.0),
                    to: Some(2.5),
                    count: 6,
                },
            ..
        }) = render(&["--clip", "3", "--frames", "6", "--from", "1", "--to", "2.5"])
        else {
            panic!("a span of six frames");
        };
        assert!(matches!(
            render(&["--animation", "idle", "--times", "0,0.5,1"]),
            Ok(Command::ClipRender { frames: ClipFrames::Times { times }, .. }) if times == [0.0, 0.5, 1.0]
        ));
        assert!(matches!(
            render(&["--clip", "3", "--at", "1.4", "--transparent", "--version", "2"]),
            Ok(Command::ClipRender {
                frames: ClipFrames::At { time },
                transparent: true,
                version: Some(2),
                ..
            }) if time == 1.4
        ));
        assert!(render(&["--at", "1"]).is_err(), "no clip");
        assert!(render(&["--clip", "1", "--animation", "idle", "--at", "1"]).is_err());
        assert!(render(&["--clip", "1", "--at", "1", "--frames", "3"]).is_err());
        assert!(
            render(&["--clip", "1", "--from", "1"]).is_err(),
            "a span counts"
        );
    }

    #[test]
    fn a_put_reads_what_get_prints() {
        let clip = ReviewClip {
            clip: 4,
            title: "head turn".into(),
            revision: 2,
            timestep: 1.0 / 60.0,
            length: 180,
            lanes: Vec::new(),
            camera: vec![CameraKey {
                frame: 0,
                center: [0.0, 900.0],
                height: 1200.0,
            }],
            sound: Some(ReviewSound {
                byte_length: 44,
                sample_rate: 16_000,
                channels: 1,
                duration: 3.0,
            }),
            author: ReviewAuthor::Agent {
                id: "claude:s1".into(),
                name: "claude".into(),
            },
            version: Some(3),
            note: Some("watch the fringe".into()),
        };
        let printed = describe(&ResponseBody::ReviewClip { clip }, None).unwrap();
        let human = ReviewAuthor::Human {
            id: None,
            name: None,
        };
        let Ok(Command::ReviewClipPut {
            clip: Some(4),
            length: 180,
            version: Some(3),
            camera,
            ..
        }) = put_command(SessionId(1), &printed, None, human.clone(), None)
        else {
            panic!("what get prints is put back");
        };
        assert_eq!(camera.len(), 1);
        assert!(matches!(
            put_command(SessionId(1), &printed, Some(9), human.clone(), None),
            Ok(Command::ReviewClipPut { clip: Some(9), .. })
        ));
        assert!(put_command(SessionId(1), r#"{"title":"x"}"#, None, human, None).is_err());
        assert!(matches!(
            parse(&[
                "review", "clip", "put", "c.json", "--sound", "v.wav", "--key", "k"
            ]),
            Ok(Cmd::Review(_))
        ));
        assert!(parse(&["review", "clip", "remove"]).is_err());
    }
}

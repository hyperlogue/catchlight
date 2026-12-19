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
        /// Replace this clip, by Id or name, rather than write a new one.
        /// It keeps its sound unless `--sound` or `--no-sound` says else.
        #[arg(long, value_name = "ID|NAME", value_parser = clip_ref::parse)]
        clip: Option<ClipRef>,
        /// A WAV file to play with it, its lip sync moving the mouth: 16-bit
        /// or float PCM, mono or stereo.
        #[arg(long, value_name = "FILE.wav")]
        sound: Option<PathBuf>,
        /// Drop the sound of the clip `--clip` replaces.
        #[arg(long, requires = "clip", conflicts_with = "sound")]
        no_sound: bool,
        /// Repeating the put with the same key writes nothing new and prints
        /// the clip it wrote; the same key with other content is refused.
        #[arg(long, value_name = "KEY")]
        key: Option<String>,
    },
    /// Print one clip as JSON, keyframes and all.
    Get {
        #[command(flatten)]
        clip: ClipId,
        /// An earlier revision the review keeps, such as the one a comment
        /// names.
        #[arg(long, value_name = "N")]
        revision: Option<u64>,
    },
    /// Print every clip: its revision, length, camera, sound, the version
    /// it was written for and its note. A clip written for an older
    /// version than the newest any clip names is marked as such.
    List,
    Remove {
        #[command(flatten)]
        clip: ClipId,
    },
    /// Save a clip's sound as a WAV file.
    Sound {
        #[command(flatten)]
        clip: ClipId,
        #[arg(long, value_name = "FILE.wav")]
        out: String,
    },
    /// Write the standard clips for a version: rest hold, head sweep, eyes
    /// and brows, visemes, expressions, body and arms, hair and clothes in
    /// motion, and the idle. Each plays only the controls, expressions and
    /// visemes the model has, to their extremes, through a camera on the
    /// face or the body. Prints each clip with the moments worth a frame.
    Standard {
        /// Only these, comma-separated: rest, head, eyes, visemes,
        /// expressions, body, motion, idle.
        #[arg(
            long,
            value_name = "NAMES",
            value_delimiter = ',',
            value_parser = args::wire_enum::<StandardClip>
        )]
        only: Vec<StandardClip>,
        #[command(flatten)]
        made: MadeArgs,
    },
    /// Write a clip that talks to a WAV file: lip sync reads its visemes
    /// into lanes, and the clip carries the sound. Catchlight has no speech
    /// synthesiser: record or synthesise the WAV yourself.
    Talk {
        #[arg(long, value_name = "FILE.wav")]
        sound: PathBuf,
        /// An expression over a span, in seconds: `happy@0.5-3`, to the
        /// end with `happy@0.5`, at a weight with `happy@0.5-3:0.8`.
        /// Repeat it for more.
        #[arg(long = "expression", value_name = "NAME@FROM[-TO][:WEIGHT]", value_parser = parse_cue)]
        expressions: Vec<ExpressionCue>,
        /// The clip's title; "Talking" without it. (`--name` is the name
        /// the person sees on your comments.)
        #[arg(long)]
        title: Option<String>,
        /// What the sound says, kept as the clip's note.
        #[arg(long)]
        text: Option<String>,
        #[command(flatten)]
        made: MadeArgs,
    },
    /// Write one general template of the character in use: talking (to
    /// `--sound` when given), idling, glancing and with an expression or
    /// two, waist up, 20 s. `get` it, edit it to the brief and `put` it
    /// back with `--clip`.
    Use {
        /// Its length, 2 to 600; with `--sound`, the sound's.
        #[arg(long, value_name = "N")]
        seconds: Option<f32>,
        #[arg(long, value_name = "FILE.wav")]
        sound: Option<PathBuf>,
        #[command(flatten)]
        made: MadeArgs,
    },
    /// Write a clip that moves like a person in a short reference video:
    /// the face in each frame is tracked on the editor's machine, as Stage
    /// tracks a camera, and written as lanes on the controls the model
    /// maps. Prints the share of frames a face was tracked in; fewer than
    /// half is refused.
    Video {
        /// The video, in any format ffmpeg reads.
        #[arg(long, value_name = "FILE")]
        file: PathBuf,
        /// Seconds into the video to start at; its start without it.
        #[arg(long, value_name = "S")]
        from: Option<f32>,
        /// Seconds into the video to end at, at most 60 after `--from`; its
        /// end without it.
        #[arg(long, value_name = "S")]
        to: Option<f32>,
        /// Follow the face: eyes, brows, mouth and the head's turn. With
        /// neither `--face` nor `--body`, both.
        #[arg(long)]
        face: bool,
        /// Follow the body's move, as the head's travel shows it: the
        /// tracker sees no torso or arms.
        #[arg(long)]
        body: bool,
        /// Carry the video's sound, and write the visemes lip sync hears
        /// in it over the tracked mouth.
        #[arg(long)]
        sound: bool,
        /// The clip's title; "From a video" without it.
        #[arg(long)]
        title: Option<String>,
        #[command(flatten)]
        made: MadeArgs,
    },
    /// Put clips again for a new version, so the person compares them with
    /// the old: those named, with `--commented` each clip the person
    /// commented on in an open thread, and with `--all` every clip of the
    /// round before, to show nothing else changed. Each camera is framed
    /// again on what it framed, as the new version's model has it. A clip
    /// already replayed for the version is skipped.
    Replay {
        /// Clips to put again, by Id or name.
        #[arg(value_parser = clip_ref::parse)]
        clips: Vec<ClipRef>,
        /// Also each clip the person commented on at a moment, in a thread
        /// still open.
        #[arg(long, required_unless_present_any = ["clips", "all"])]
        commented: bool,
        /// Also every clip written for the newest version before this one.
        #[arg(long)]
        all: bool,
        #[command(flatten)]
        made: MadeArgs,
    },
}

/// A review clip, by Id or by name such as `head` or `use`, given bare or
/// as `--clip`, as `clip render` takes it.
#[derive(clap::Args)]
#[group(required = true, multiple = false)]
pub struct ClipId {
    #[arg(value_name = "ID|NAME", value_parser = clip_ref::parse)]
    id: Option<ClipRef>,
    #[arg(long = "clip", value_name = "ID|NAME", value_parser = clip_ref::parse)]
    flag: Option<ClipRef>,
}

impl ClipId {
    fn get(&self) -> ClipRef {
        self.id
            .clone()
            .or_else(|| self.flag.clone())
            .unwrap_or(ClipRef::Id(0))
    }
}

#[derive(clap::Args)]
pub struct MadeArgs {
    /// The version the clips are for and made from; the newest without
    /// it, else the live model.
    #[arg(long, value_name = "N")]
    version: Option<u64>,
    /// Print what would be written, and write nothing.
    #[arg(long)]
    list: bool,
}

/// `NAME@FROM[-TO][:WEIGHT]`.
fn parse_cue(s: &str) -> std::result::Result<ExpressionCue, String> {
    let shape = || format!("{s:?} is not NAME@FROM[-TO][:WEIGHT], e.g. happy@0.5-3:0.8");
    let (name, times) = s.split_once('@').ok_or_else(shape)?;
    let (times, weight) = match times.split_once(':') {
        Some((times, weight)) => (times, Some(weight.parse::<f32>().map_err(|_| shape())?)),
        None => (times, None),
    };
    let (from, to) = match times.split_once('-') {
        Some((from, to)) => (from, Some(to.parse::<f32>().map_err(|_| shape())?)),
        None => (times, None),
    };
    if name.is_empty() {
        return Err(shape());
    }
    Ok(ExpressionCue {
        name: name.to_owned(),
        from: from.parse().map_err(|_| shape())?,
        to,
        weight,
    })
}

/// The command a clip library subcommand sends, and the file it attaches
/// under its name.
fn make_command(
    session: SessionId,
    author: ReviewAuthor,
    action: &ReviewClipCmd,
    replayed: Vec<u64>,
) -> Option<(Command, Option<(&'static str, &PathBuf)>)> {
    let (recipe, sound, made) = match action {
        ReviewClipCmd::Standard { only, made } => {
            (ClipRecipe::Standard { only: only.clone() }, None, made)
        }
        ReviewClipCmd::Video {
            file,
            from,
            to,
            face,
            body,
            sound,
            title,
            made,
        } => {
            let both = !face && !body;
            let recipe = ClipRecipe::Video {
                title: title.clone(),
                from: *from,
                to: *to,
                face: *face || both,
                body: *body || both,
                sound: *sound,
            };
            return Some((
                Command::ReviewClipMake {
                    session,
                    recipe,
                    author,
                    version: made.version,
                    dry_run: made.list,
                },
                Some(("video", file)),
            ));
        }
        ReviewClipCmd::Talk {
            sound,
            expressions,
            title,
            text,
            made,
        } => (
            ClipRecipe::Talk {
                title: title.clone(),
                text: text.clone(),
                expressions: expressions.clone(),
            },
            Some(sound),
            made,
        ),
        ReviewClipCmd::Use {
            seconds,
            sound,
            made,
        } => (ClipRecipe::Use { seconds: *seconds }, sound.as_ref(), made),
        ReviewClipCmd::Replay {
            commented,
            all,
            made,
            ..
        } => (
            ClipRecipe::Replay {
                clips: replayed,
                commented: *commented,
                all: *all,
            },
            None,
            made,
        ),
        _ => return None,
    };
    Some((
        Command::ReviewClipMake {
            session,
            recipe,
            author,
            version: made.version,
            dry_run: made.list,
        },
        sound.map(|path| ("sound", path)),
    ))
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
    /// A put is never a replay, so what `get` printed of one is dropped.
    #[serde(default, rename = "replays")]
    _replays: Option<Value>,
    /// The editor keeps the name of a clip a put replaces.
    #[serde(default, rename = "name")]
    _name: Option<Value>,
}

pub fn files(name: &str, path: &std::path::Path) -> Result<Value> {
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
    no_sound: bool,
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
        no_sound,
    })
}

pub fn review_clip(
    cli: &Cli,
    client: &mut review::Client<'_>,
    session: SessionId,
    author: ReviewAuthor,
    action: &ReviewClipCmd,
) -> Result<i32> {
    let mut send = |command: Command| client.send(command);
    let mut resolve = |clip: &ClipRef| clip.resolve(session, &mut send);
    let replayed = match action {
        ReviewClipCmd::Replay { clips, .. } => {
            clips.iter().map(&mut resolve).collect::<Result<Vec<_>>>()?
        }
        _ => Vec::new(),
    };
    let named = match action {
        ReviewClipCmd::Get { clip, .. }
        | ReviewClipCmd::Remove { clip }
        | ReviewClipCmd::Sound { clip, .. } => Some(resolve(&clip.get())?),
        ReviewClipCmd::Put { clip, .. } => clip.as_ref().map(&mut resolve).transpose()?,
        _ => None,
    };
    let id = named.unwrap_or_default();
    let reply = match action {
        ReviewClipCmd::Standard { .. }
        | ReviewClipCmd::Talk { .. }
        | ReviewClipCmd::Use { .. }
        | ReviewClipCmd::Video { .. }
        | ReviewClipCmd::Replay { .. } => match make_command(session, author, action, replayed) {
            Some((command, Some((name, path)))) => {
                client.send_with(command, "files", files(name, path)?)?
            }
            Some((command, None)) => client.send(command)?,
            None => bail!("not a clip library command"),
        },
        ReviewClipCmd::Put {
            file,
            sound,
            key,
            no_sound,
            ..
        } => {
            let json = args::read_json(file)?;
            let command = put_command(session, &json, named, author, key.clone(), *no_sound)?;
            match sound {
                Some(path) => client.send_with(command, "files", files("sound", path)?)?,
                None => client.send(command)?,
            }
        }
        ReviewClipCmd::Get { revision, .. } => client.send(Command::ReviewClipGet {
            session,
            clip: id,
            revision: *revision,
        })?,
        ReviewClipCmd::List => client.send(Command::ReviewClipList { session })?,
        ReviewClipCmd::Remove { .. } => {
            client.send(Command::ReviewClipRemove { session, clip: id })?
        }
        ReviewClipCmd::Sound { out, .. } => client.send_with(
            Command::ReviewClipSoundGet { session, clip: id },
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

/// The most frames one review sheet draws, as `clip render` takes them.
const MAX_SHEET_TIMES: usize = 64;

fn describe_made(text: &mut String, clip: &MadeClip) {
    let _ = match (clip.clip, clip.revision) {
        (Some(id), Some(revision)) if clip.wrote => write!(text, "clip {id} revision {revision}"),
        (Some(id), Some(revision)) => {
            write!(text, "clip {id} revision {revision}, already written")
        }
        _ => write!(text, "would write"),
    };
    let _ = write!(
        text,
        "  {:?} ({})  {:.2} s, {} lane(s)",
        clip.title,
        clip.name,
        seconds(clip.length, clip.timestep),
        clip.lanes.len()
    );
    if clip.sound {
        let _ = write!(text, ", with its sound");
    }
    if let Some(version) = clip.version {
        let _ = write!(text, ", for version {version}");
    }
    let _ = writeln!(text);
    if let Some(replays) = clip.replays {
        let threads: Vec<String> = clip.threads.iter().map(|t| t.0.to_string()).collect();
        let _ = write!(
            text,
            "  replays clip {} revision {}",
            replays.clip, replays.revision
        );
        if !threads.is_empty() {
            let _ = write!(text, ", commented on in thread(s) {}", threads.join(", "));
        }
        let _ = writeln!(text);
    }
    if let Some(camera) = clip.camera.first() {
        let _ = writeln!(
            text,
            "  camera centre {:.1},{:.1} height {:.1}",
            camera.center[0], camera.center[1], camera.height
        );
    }
    if let Some(note) = &clip.note {
        let _ = writeln!(text, "  {note}");
    }
    for mark in &clip.marks {
        let _ = writeln!(text, "  {:7.3} s  {}", mark.time, mark.label);
    }
    if let (Some(id), false) = (clip.clip, clip.marks.is_empty()) {
        let times: Vec<String> = clip
            .marks
            .iter()
            .take(MAX_SHEET_TIMES)
            .map(|m| m.time.to_string())
            .collect();
        let version = clip.version.map_or_default(|v| format!(" --version {v}"));
        let _ = writeln!(
            text,
            "  sheet: catchlight-editor-cli clip render --clip {id}{version} --times {} --size {}x{} --out {}.png",
            times.join(","),
            clip.cell[0],
            clip.cell[1],
            clip.name
        );
    }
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
            let newest = clips.iter().filter_map(|c| c.version).max();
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
                let _ = match clip.camera.as_slice() {
                    [] => Ok(()),
                    [_] => write!(text, ", a fixed camera"),
                    [first, rest @ ..]
                        if rest
                            .iter()
                            .all(|k| k.center == first.center && k.height == first.height) =>
                    {
                        write!(text, ", a fixed camera")
                    }
                    keys => write!(text, ", a moving camera ({} keys)", keys.len()),
                };
                if let Some(sound) = &clip.sound {
                    let _ = write!(text, ", {}", describe_sound(sound));
                }
                if let Some(version) = clip.version {
                    let _ = write!(text, ", for version {version}");
                    if let Some(newest) = newest.filter(|n| *n > version) {
                        let _ = write!(text, " (older: the newest clips are for {newest})");
                    }
                }
                if let Some(replays) = clip.replays {
                    let _ = write!(
                        text,
                        ", replaying clip {} revision {}",
                        replays.clip, replays.revision
                    );
                }
                let _ = writeln!(text);
                if let Some(note) = &clip.note {
                    let _ = writeln!(text, "  {note}");
                }
            }
        }
        ResponseBody::ReviewClipsMade { clips, skipped } => {
            if clips.is_empty() {
                let _ = writeln!(text, "(no clips to write)");
            }
            for clip in clips {
                describe_made(&mut text, clip);
            }
            for skip in skipped {
                let _ = writeln!(text, "skipped {}: {}", skip.name, skip.why);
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
            let mut what = match render.revision {
                Some(revision) => format!("revision {revision}, "),
                None => String::new(),
            };
            if let Some(zone) = &render.focus {
                let _ = write!(what, "framed on zone {zone}, ");
            }
            if let Some(other) = render.beside {
                let drawn = render
                    .version
                    .map_or_else(|| "live".to_owned(), |v| format!("version {v}"));
                let _ = write!(what, "a row each for {drawn} and version {other}, ");
            }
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
                let drawn = cell
                    .version
                    .map_or_else(String::new, |v| format!("version {v}  "));
                let _ = writeln!(
                    text,
                    "  {drawn}{:.3} s  frame {}  at x {} y {}  camera centre {:.1},{:.1} height {:.1}",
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
    /// A review clip, as `--clip` or bare, as `review clip get` takes it.
    #[arg(value_name = "ID|NAME", value_parser = clip_ref::parse)]
    id: Option<ClipRef>,
    /// A review clip, by Id or by name such as `head` or `use`: the newest
    /// round's of that name.
    #[arg(long, value_name = "ID|NAME", value_parser = clip_ref::parse)]
    clip: Option<ClipRef>,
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
    /// Draw this earlier revision of the review clip, such as the one a
    /// comment was made on (`review show` names it), not its latest.
    #[arg(long = "clip-revision", value_name = "N")]
    clip_revision: Option<u64>,
    /// Frame every frame on what a humanoid zone draws at the clip's start:
    /// `head` for a close-up of the head, `face` for a closer one,
    /// `full_body`, or a model's own zone. In place of the clip's camera.
    #[arg(long, value_name = "ZONE", conflicts_with = "camera_height")]
    focus: Option<String>,
    /// Hold motion responses (hair, cloth and other lag and sway) still, to
    /// compare a moment with and without them.
    #[arg(long)]
    still: bool,
    /// Leave a sheet's cells bare: by default each one's time is written in
    /// its top-left corner.
    #[arg(long)]
    no_labels: bool,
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
    /// Draw the same moments on a saved version too: `version:N`. Each
    /// version's frames take a row, labelled with the version.
    #[arg(long, value_parser = parse_beside_version, value_name = "version:N",
          conflicts_with = "columns")]
    beside: Option<u64>,
    /// Draw only these parts, as `preview --keep` names them: a group or
    /// other node stands for every part under it, a zone's name for the
    /// parts it marks. Masks still clip them.
    #[arg(
        long,
        value_delimiter = ',',
        allow_hyphen_values = true,
        value_name = "node|zone,..."
    )]
    keep: Option<Vec<NodeId>>,
}

fn parse_beside_version(s: &str) -> Result<u64> {
    s.strip_prefix("version:")
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| anyhow!("a clip is drawn beside `version:N`, got {s:?}"))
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

    fn clip(&self) -> Option<&ClipRef> {
        self.source.clip.as_ref().or(self.source.id.as_ref())
    }

    fn command(&self, session: SessionId, clip: Option<u64>) -> Command {
        let sheet =
            self.at.is_none() && (self.times.len() > 1 || self.frames.is_some_and(|n| n > 1));
        Command::ClipRender {
            session,
            clip,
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
            clip_revision: self.clip_revision,
            focus: self.focus.clone(),
            still: self.still,
            labels: sheet && !self.no_labels,
            beside: self.beside,
            keep: self.keep.clone(),
        }
    }
}

pub fn render(cli: &Cli, args: &RenderArgs, stream: &mut transport::Transport) -> Result<i32> {
    let session = resolve_session(cli)?;
    let mut siblings = Map::new();
    siblings.insert("out".into(), Value::String(absolute(&args.out)?));
    let clip = match args.clip() {
        Some(clip) => Some(clip.resolve(session, &mut |command| {
            stream.call(Request::new(1, command), Map::new())
        })?),
        None => None,
    };
    let command = args.command(session, clip);
    let reply = stream.call(Request::new(1, command.clone()), siblings)?;
    if let (
        Command::ClipRender {
            clip: Some(clip), ..
        },
        Reply::Ok {
            body: ResponseBody::ClipRender { render },
            ..
        },
    ) = (&command, &reply)
    {
        renders::remember(session, *clip, render);
    }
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
            } => {
                let clip = args.clip().map(|c| c.among(&[]).unwrap_or_default());
                Ok(args.command(SessionId(1), clip))
            }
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
            Ok(Command::ClipRender { frames: ClipFrames::Times { times }, labels: true, .. }) if times == [0.0, 0.5, 1.0]
        ));
        assert!(matches!(
            render(&["--clip", "2", "--frames", "4", "--no-labels", "--still", "--focus", "head", "--clip-revision", "1"]),
            Ok(Command::ClipRender { labels: false, still: true, focus: Some(zone), clip_revision: Some(1), .. }) if zone == "head"
        ));
        assert!(
            render(&[
                "--clip",
                "2",
                "--at",
                "1",
                "--focus",
                "head",
                "--camera-height",
                "300"
            ])
            .is_err(),
            "a zone or a camera"
        );
        assert!(matches!(
            render(&["--clip", "3", "--at", "1.4", "--transparent", "--version", "2"]),
            Ok(Command::ClipRender {
                frames: ClipFrames::At { time },
                transparent: true,
                version: Some(2),
                labels: false,
                ..
            }) if time == 1.4
        ));
        assert!(render(&["--at", "1"]).is_err(), "no clip");
        assert!(
            matches!(
                render(&["5", "--at", "1"]),
                Ok(Command::ClipRender { clip: Some(5), .. })
            ),
            "a bare id as review clip get takes it"
        );
        assert!(render(&["5", "--clip", "6", "--at", "1"]).is_err());
        for args in [
            &["review", "clip", "get", "4"][..],
            &["review", "clip", "get", "--clip", "4"],
        ] {
            assert!(parse(args).is_ok(), "{args:?}");
        }
        assert!(parse(&["review", "clip", "get"]).is_err());
        assert!(parse(&["review", "clip", "get", "4", "--clip", "5"]).is_err());
        assert!(render(&["--clip", "1", "--animation", "idle", "--at", "1"]).is_err());
        assert!(render(&["--clip", "1", "--at", "1", "--frames", "3"]).is_err());
        assert!(
            render(&["--clip", "1", "--from", "1"]).is_err(),
            "a span counts"
        );
    }

    #[test]
    fn a_render_draws_beside_a_version_and_keeps_a_few_parts() {
        assert!(matches!(
            render(&["--clip", "7", "--times", "0.7,2.1", "--beside", "version:2"]),
            Ok(Command::ClipRender {
                beside: Some(2),
                keep: None,
                ..
            })
        ));
        let Ok(Command::ClipRender {
            keep: Some(keep), ..
        }) = render(&[
            "--clip",
            "6",
            "--at",
            "8.4",
            "--keep",
            "upper-arm-l,forearm-l",
        ])
        else {
            panic!("two parts kept");
        };
        assert_eq!(keep.len(), 2);
        for bad in [
            &["--clip", "7", "--at", "1", "--beside", "drawing"][..],
            &["--clip", "7", "--at", "1", "--beside", "version:x"],
            &[
                "--clip",
                "7",
                "--times",
                "1,2",
                "--beside",
                "version:2",
                "--columns",
                "1",
            ],
        ] {
            assert!(render(bad).is_err(), "{bad:?}");
        }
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
            replays: Some(ClipReplay {
                clip: 2,
                revision: 1,
            }),
            name: Some("head".into()),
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
        }) = put_command(SessionId(1), &printed, None, human.clone(), None, false)
        else {
            panic!("what get prints is put back");
        };
        assert_eq!(camera.len(), 1);
        assert!(matches!(
            put_command(SessionId(1), &printed, Some(9), human.clone(), None, false),
            Ok(Command::ReviewClipPut { clip: Some(9), .. })
        ));
        assert!(put_command(SessionId(1), r#"{"title":"x"}"#, None, human, None, false).is_err());
        assert!(matches!(
            parse(&[
                "review", "clip", "put", "c.json", "--sound", "v.wav", "--key", "k"
            ]),
            Ok(Cmd::Review(_))
        ));
        assert!(parse(&["review", "clip", "remove"]).is_err());
    }

    #[derive(Parser)]
    struct Clip {
        #[command(subcommand)]
        action: ReviewClipCmd,
    }

    fn made(args: &[&str]) -> std::result::Result<Command, clap::Error> {
        let mut full = vec!["clip"];
        full.extend_from_slice(args);
        let action = Clip::try_parse_from(full)?.action;
        let author = ReviewAuthor::Human {
            id: None,
            name: None,
        };
        let replayed = match &action {
            ReviewClipCmd::Replay { clips, .. } => {
                clips.iter().map(|c| c.among(&[]).unwrap()).collect()
            }
            _ => Vec::new(),
        };
        Ok(make_command(SessionId(1), author, &action, replayed)
            .expect("a clip library command")
            .0)
    }

    #[test]
    fn the_library_commands_name_their_recipe() {
        let Ok(Command::ReviewClipMake {
            recipe: ClipRecipe::Standard { only },
            version: Some(2),
            dry_run: true,
            ..
        }) = made(&[
            "standard",
            "--only",
            "head,body",
            "--version",
            "2",
            "--list",
        ])
        else {
            panic!("the standard clips named");
        };
        assert_eq!(only, [StandardClip::Head, StandardClip::Body]);
        assert!(made(&["standard", "--only", "hands"]).is_err());

        let Ok(Command::ReviewClipMake {
            recipe:
                ClipRecipe::Talk {
                    title: Some(title),
                    expressions,
                    ..
                },
            ..
        }) = made(&[
            "talk",
            "--sound",
            "line.wav",
            "--title",
            "hello",
            "--expression",
            "happy@0.5-3:0.8",
            "--expression",
            "sad@4",
        ])
        else {
            panic!("a talk clip with its expressions");
        };
        assert_eq!(title, "hello");
        assert_eq!(
            expressions,
            [
                ExpressionCue {
                    name: "happy".into(),
                    from: 0.5,
                    to: Some(3.0),
                    weight: Some(0.8),
                },
                ExpressionCue {
                    name: "sad".into(),
                    from: 4.0,
                    to: None,
                    weight: None,
                },
            ]
        );
        assert!(made(&["talk"]).is_err(), "a talk clip needs its sound");
        assert!(made(&["talk", "--sound", "a.wav", "--expression", "happy"]).is_err());

        assert!(matches!(
            made(&["use", "--seconds", "8"]),
            Ok(Command::ReviewClipMake {
                recipe: ClipRecipe::Use { seconds: Some(8.0) },
                ..
            })
        ));
        assert!(made(&["use", "--for", "game"]).is_err());

        assert!(matches!(
            made(&["replay", "--commented"]),
            Ok(Command::ReviewClipMake {
                recipe: ClipRecipe::Replay { commented: true, ref clips, .. },
                ..
            }) if clips.is_empty()
        ));
        assert!(matches!(
            made(&["replay", "3", "5"]),
            Ok(Command::ReviewClipMake {
                recipe: ClipRecipe::Replay { commented: false, ref clips, .. },
                ..
            }) if clips == &[3, 5]
        ));
        assert!(made(&["replay"]).is_err(), "nothing to replay");
        assert!(matches!(
            made(&["replay", "--all", "--commented"]),
            Ok(Command::ReviewClipMake {
                recipe: ClipRecipe::Replay {
                    commented: true,
                    all: true,
                    ..
                },
                ..
            })
        ));
    }

    #[test]
    fn a_video_clip_follows_face_and_body_unless_one_is_named() {
        let mut full = vec!["clip", "video", "--file", "ref.mp4", "--from", "1.5"];
        let action = Clip::try_parse_from(&full).unwrap().action;
        let author = ReviewAuthor::Human {
            id: None,
            name: None,
        };
        let (command, attached) = make_command(SessionId(1), author, &action, Vec::new()).unwrap();
        assert_eq!(attached, Some(("video", &PathBuf::from("ref.mp4"))));
        assert!(matches!(
            command,
            Command::ReviewClipMake {
                recipe: ClipRecipe::Video {
                    from: Some(1.5),
                    to: None,
                    face: true,
                    body: true,
                    sound: false,
                    ..
                },
                ..
            }
        ));
        full.extend(["--face", "--sound", "--to", "4"]);
        assert!(matches!(
            made(&full[1..]),
            Ok(Command::ReviewClipMake {
                recipe: ClipRecipe::Video {
                    to: Some(4.0),
                    face: true,
                    body: false,
                    sound: true,
                    ..
                },
                ..
            })
        ));
        assert!(made(&["video"]).is_err(), "a video clip needs its file");
    }

    #[test]
    fn a_render_beside_a_version_names_the_version_it_draws_first() {
        let said = |version: Option<u64>| {
            let render = ClipRenderInfo {
                width: 10,
                height: 22,
                columns: 1,
                cell: [10, 10],
                revision: None,
                focus: None,
                cells: Vec::new(),
                beside: Some(1),
                version,
            };
            describe(&ResponseBody::ClipRender { render }, Some("o.png")).unwrap()
        };
        assert!(said(Some(4)).starts_with("a row each for version 4 and version 1"));
        assert!(said(None).starts_with("a row each for live and version 1"));
    }
}

#[cfg(test)]
mod listed {
    use super::*;

    fn info(clip: u64, camera: Vec<CameraKey>, version: Option<u64>) -> ReviewClipInfo {
        ReviewClipInfo {
            clip,
            title: format!("clip {clip}"),
            revision: 1,
            timestep: 1.0 / 30.0,
            length: 30,
            lanes: Vec::new(),
            camera,
            sound: None,
            author: ReviewAuthor::Agent {
                id: "a".into(),
                name: "a".into(),
            },
            version,
            note: None,
            replays: None,
            name: None,
        }
    }

    fn key(frame: u32, height: f32) -> CameraKey {
        CameraKey {
            frame,
            center: [0.0, 100.0],
            height,
        }
    }

    #[test]
    fn a_list_tells_a_fixed_camera_and_an_older_version() {
        let clips = vec![
            info(1, vec![key(0, 400.0)], Some(3)),
            info(2, vec![key(0, 400.0), key(20, 400.0)], Some(5)),
            info(3, vec![key(0, 400.0), key(20, 200.0)], Some(5)),
            info(4, Vec::new(), None),
        ];
        let text = describe(&ResponseBody::ReviewClips { clips }, None).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert!(
            lines[0]
                .contains(", a fixed camera, for version 3 (older: the newest clips are for 5)"),
            "{text}"
        );
        assert!(
            lines[1].contains(", a fixed camera, for version 5"),
            "{text}"
        );
        assert!(!lines[1].contains("older"), "{text}");
        assert!(lines[2].contains(", a moving camera (2 keys)"), "{text}");
        assert!(!lines[3].contains("camera"), "{text}");
    }
}

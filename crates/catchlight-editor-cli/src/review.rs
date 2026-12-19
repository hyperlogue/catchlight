//! `review`: the thread a person and an agent keep about a session's model.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use serde_json::Value;

use super::*;
use crate::args::{parse_camera, read_json};

/// `review watch` ran out its `--timeout` with nothing sent. Apart from 1
/// (a refused command or failed delivery) and 2 (clap's usage error).
pub const TIMED_OUT: i32 = 3;
/// What `fetch` or `watch` printed changed before it was acknowledged: the
/// comments were deleted or taken by another agent meanwhile.
pub const SUPERSEDED: i32 = 4;

const POLL_INTERVAL: Duration = Duration::from_secs(1);

/// Who an agent is when its harness says nothing and
/// `CATCHLIGHT_AGENT_SESSION` is unset: every such agent is the same one.
const DEFAULT_AGENT: &str = "agent";

#[derive(clap::Args)]
pub struct ReviewArgs {
    /// The name the person sees on your comments. Defaults to your harness
    /// (claude, codex, antigravity), else "agent". Who you are is separate:
    /// the harness session, or `CATCHLIGHT_AGENT_SESSION`.
    #[arg(long, global = true, env = "CATCHLIGHT_AGENT")]
    name: Option<String>,
    #[command(subcommand)]
    action: ReviewCmd,
}

/// The harness's name for an agent and its session id, as r3 reads them.
fn harness(env: &dyn Fn(&str) -> Option<String>) -> Option<(&'static str, String)> {
    let value = |name: &str| {
        env(name)
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    };
    if let Some(id) = value("CLAUDE_CODE_SESSION_ID") {
        return Some(("claude", format!("claude:{id}")));
    }
    if let Some(id) = value("ANTIGRAVITY_CONVERSATION_ID") {
        return Some(("antigravity", format!("antigravity:{id}")));
    }
    value("CODEX_THREAD_ID")
        .or_else(|| value("CODEX_SESSION_ID"))
        .map(|id| ("codex", format!("codex:{id}")))
}

/// The agent this process writes as, from its harness and environment.
pub fn agent(name: Option<&str>) -> ReviewIdentity {
    identity(name, &|name| std::env::var(name).ok())
}

fn identity(name: Option<&str>, env: &dyn Fn(&str) -> Option<String>) -> ReviewIdentity {
    // As r3 decides: the harness `listen` would notify names the agent, so
    // the worker polls as the identity the agent fetches with; only without
    // one does the first harness id found count.
    #[cfg(unix)]
    let listening = listen::detected_session(env).and_then(|id| {
        let label = ["claude", "codex", "antigravity"]
            .into_iter()
            .find(|h| id.strip_prefix(h).is_some_and(|r| r.starts_with(':')))?;
        Some((label, id))
    });
    #[cfg(not(unix))]
    let listening = None;
    let detected = listening.or_else(|| harness(env));
    let id = env("CATCHLIGHT_AGENT_SESSION")
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .or_else(|| detected.as_ref().map(|(_, id)| id.clone()))
        .unwrap_or_else(|| DEFAULT_AGENT.into());
    let name = name
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .or_else(|| detected.map(|(label, _)| label))
        .unwrap_or(DEFAULT_AGENT);
    ReviewIdentity {
        id,
        name: name.to_owned(),
    }
}

#[derive(Subcommand)]
#[command(defer = true)]
enum ReviewCmd {
    /// Print the open threads; `--all` adds the resolved ones.
    List {
        #[arg(long)]
        all: bool,
        /// Save the threads' images here and print each one's path.
        #[arg(long, value_name = "DIR")]
        attachments_dir: Option<PathBuf>,
    },
    /// Print one thread, open or resolved, with every comment on it.
    Show {
        thread: u64,
        /// Save the thread's images here and print each one's path.
        #[arg(long, value_name = "DIR")]
        attachments_dir: Option<PathBuf>,
    },
    /// Wait until the person sends comments, then print and acknowledge
    /// them. Exits 0 once they are delivered, 3 if `--timeout` passes first,
    /// 4 if they changed before the acknowledgment (fetch again), 1 if they
    /// could not be saved, printed or acknowledged (they stay pending).
    /// With `--human`, wait as the person: until an agent presents a round
    /// or replies after the person's last comment, then print those threads.
    Watch {
        /// Give up after this many seconds; without it, wait indefinitely.
        #[arg(long)]
        timeout: Option<u64>,
        /// Wait for an agent's round or reply, as the person reviewing.
        #[arg(long, conflicts_with = "attachments_dir")]
        human: bool,
        /// Save the threads' images here and print each one's path.
        #[arg(long, value_name = "DIR")]
        attachments_dir: Option<PathBuf>,
    },
    /// Have each new batch of sent comments announced in your harness
    /// session (Claude Code, Codex, Antigravity) by a background worker,
    /// then return at once. Exit 0: registered; 5: no notification adapter
    /// here, use `watch`. Listening again replaces your registration.
    Listen,
    /// End what `listen` set up for this session.
    Unlisten,
    /// The background process behind `listen`, one per user.
    Worker {
        #[command(subcommand)]
        action: WorkerAction,
    },
    /// Print and acknowledge the comments sent so far, without waiting.
    /// Exits as `watch` does.
    Fetch {
        /// Save the threads' images here and print each one's path.
        #[arg(long, value_name = "DIR")]
        attachments_dir: Option<PathBuf>,
    },
    /// Reply on a thread. The message is read from stdin when `-m` is absent
    /// and nothing is attached. With no version, place or option given, an
    /// agent's reply points as `round present --reply` does: at the round's
    /// version, beside the one the person commented on, at the replay of
    /// the clip and moment they commented on.
    Reply {
        thread: u64,
        #[arg(short, long)]
        message: Option<String>,
        /// A PNG, JPEG or WebP to show with the comment; up to four.
        #[arg(long, value_name = "IMAGE")]
        attach: Vec<PathBuf>,
        /// Write as the person rather than as the agent.
        #[arg(long)]
        human: bool,
        #[command(flatten)]
        key: KeyArg,
        #[command(flatten)]
        version: VersionRef,
        #[command(flatten)]
        place: Box<PlaceArgs>,
        /// Offer this saved version as one answer to pick (repeatable),
        /// which makes the comment a question.
        #[arg(long = "option", value_name = "N")]
        options: Vec<u64>,
    },
    /// Start a thread on a node, param, texture, vertex slot or the whole model.
    Open {
        #[command(flatten)]
        target: TargetArg,
        #[arg(short, long)]
        message: Option<String>,
        /// A PNG, JPEG or WebP to show with the comment; up to four.
        #[arg(long, value_name = "IMAGE")]
        attach: Vec<PathBuf>,
        /// Write as the person rather than as the agent.
        #[arg(long)]
        human: bool,
        #[command(flatten)]
        key: KeyArg,
        #[command(flatten)]
        version: VersionRef,
        #[command(flatten)]
        place: Box<PlaceArgs>,
        /// As for `reply`.
        #[arg(long = "option", value_name = "N")]
        options: Vec<u64>,
        /// The pose the thread is about, kept with it: a JSON array of
        /// `{"param", "value"}` from a file, or `-` for stdin, as `presence
        /// set --pose` takes.
        #[arg(long, value_name = "FILE|-")]
        pose: Option<String>,
    },
    /// Take or renew a 60-minute claim on threads: the person sees you
    /// working on them, and other agents leave them to you.
    Claim {
        #[arg(required = true)]
        threads: Vec<u64>,
    },
    /// Give up your claims on threads. A reply releases its thread itself.
    Release {
        #[arg(required = true)]
        threads: Vec<u64>,
    },
    /// Hand the person's unsent comments to the agent, as their Send button does.
    Send,
    /// Mark a thread resolved. The person's call, not the agent's.
    Resolve { thread: u64 },
    /// Open a resolved thread again.
    Reopen { thread: u64 },
    /// Delete a thread, or one of its comments, by its place in the thread
    /// as listed (1 for the first) or by `--comment <id>`; deleting a
    /// thread's only comment deletes the thread.
    Delete {
        thread: u64,
        /// The comment's place in the thread, as `review show` numbers it.
        #[arg(value_name = "N", conflicts_with = "comment")]
        position: Option<usize>,
        /// The comment's Id, as `review show` prints it.
        #[arg(long, value_name = "ID")]
        comment: Option<u64>,
    },
    /// Change the words of the person's comment while it is not yet sent:
    /// the one at place N in the thread as listed, the one `--comment`
    /// names by Id, or else the person's last unsent comment on it. The
    /// message is read from stdin when `-m` is absent.
    Edit {
        thread: u64,
        /// The comment's place in the thread, as `review show` numbers it.
        #[arg(value_name = "N", conflicts_with = "comment")]
        position: Option<usize>,
        /// The comment's Id, as `review show` prints it.
        #[arg(long, value_name = "ID")]
        comment: Option<u64>,
        #[arg(short, long)]
        message: Option<String>,
    },
    /// Review clips: short clips you write to show your work, played on the
    /// character. The person comments on a moment or a span of one.
    Clip {
        #[command(subcommand)]
        action: clips::ReviewClipCmd,
    },
    /// Say in one line what you are doing, such as "Fitting hair sway, 3 of
    /// 5". The person sees it beside your name until you stop listening.
    /// Without a line, print the one shown now.
    Status {
        line: Option<String>,
        /// Take the line away.
        #[arg(long, conflicts_with = "line")]
        clear: bool,
    },
    /// The person's nudges: the shape they dragged the art into at a
    /// moment, to build properly as a deform key, a tuning change or a new
    /// drawing.
    Nudge {
        #[command(subcommand)]
        action: NudgeCmd,
    },
}

#[derive(Subcommand)]
enum NudgeCmd {
    /// Draw a thread's nudge beside the frame it was made on: that frame at
    /// the left, with the nudge at the right. Changes nothing.
    Show {
        thread: u64,
        /// The comment holding it, by Id; the thread's first nudge when
        /// absent.
        #[arg(long, value_name = "ID")]
        comment: Option<u64>,
        #[arg(long, default_value = "nudge.png")]
        out: String,
        /// Of each frame; 768x768 when absent.
        #[arg(long, value_name = "WxH", value_parser = crate::args::parse_size)]
        size: Option<[u32; 2]>,
        /// In place of the comment's camera: its centre and the height it
        /// shows, in world units.
        #[arg(long, value_name = "cx,cy,height", allow_hyphen_values = true,
              value_parser = parse_camera)]
        camera: Option<Camera>,
        /// Also write each part's offsets here as `<node>.json`, the array
        /// `deform vertices --file` reads.
        #[arg(long, value_name = "DIR")]
        offsets: Option<PathBuf>,
    },
}

#[cfg(unix)]
use crate::listen::WorkerCmd as WorkerAction;

/// Only so the command parses everywhere; it is refused off unix.
#[cfg(not(unix))]
#[derive(Subcommand)]
enum WorkerAction {
    Status,
    Start,
    Stop,
    #[command(hide = true)]
    Run,
}

#[derive(clap::Args)]
struct KeyArg {
    /// Repeating the command with the same key writes nothing new and prints
    /// the original result; the same key with other content is refused.
    #[arg(long, value_name = "KEY")]
    key: Option<String>,
}

// The saved version a comment points at, such as the one holding the fix.
#[derive(clap::Args)]
struct VersionRef {
    /// Point at this saved version; the person can open it from the comment.
    #[arg(long, value_name = "N")]
    version: Option<u64>,
    /// Save the model as a new version first, with this label if given, and
    /// point at it. With `--key`, a retry saves nothing twice.
    #[arg(long, value_name = "LABEL", num_args = 0..=1, default_missing_value = "")]
    save_version: Option<String>,
}

impl VersionRef {
    /// The version to point at, saving it first when asked; `Err(reply)`
    /// when the save was refused.
    fn resolve(
        &self,
        client: &mut Client,
        session: SessionId,
        author: &ReviewAuthor,
        key: Option<&str>,
    ) -> Result<std::result::Result<Option<u64>, Reply>> {
        let Some(label) = &self.save_version else {
            return Ok(Ok(self.version));
        };
        if let Some(version) = self.version {
            bail!(
                "--save-version saves the model as a new version and points at it, and \
                 --version {version} points at one saved already: drop --version {version} to \
                 point at the new one, or drop --save-version to point at version {version}"
            );
        }
        let reply = client.send(Command::VersionSave {
            session,
            label: Some(label.clone()).filter(|l| !l.trim().is_empty()),
            summary: None,
            author: author.clone(),
            key: key.map(str::to_owned),
        })?;
        Ok(match reply {
            Reply::Ok {
                body: ResponseBody::Version { version },
                ..
            } => Ok(Some(version.version)),
            other => Err(other),
        })
    }
}

// Where in a review clip, and at what spot, a comment is.
#[derive(clap::Args)]
struct PlaceArgs {
    /// The review clip the comment is about, by Id or by name such as
    /// `head`: a moment with `--at`, or a span with `--from` and `--to`.
    #[arg(long, value_name = "ID|NAME", value_parser = clip_ref::parse)]
    clip: Option<ClipRef>,
    /// Seconds from the clip's start.
    #[arg(long, value_name = "T", requires = "clip", conflicts_with = "from")]
    at: Option<f32>,
    /// Seconds from the clip's start to where the span begins.
    #[arg(long, value_name = "T", requires_all = ["clip", "to"])]
    from: Option<f32>,
    /// Seconds from the clip's start to where the span ends.
    #[arg(long, value_name = "T", requires = "from")]
    to: Option<f32>,
    /// A point on the frame, in world units: `X,Y`.
    #[arg(long, value_name = "X,Y", allow_hyphen_values = true, value_parser = parse_vec2,
          conflicts_with = "area")]
    spot: Option<[f32; 2]>,
    /// A box on the frame, in world units: `X0,Y0,X1,Y1`.
    #[arg(long = "box", value_name = "X0,Y0,X1,Y1", allow_hyphen_values = true,
          value_parser = parse_box, conflicts_with = "pixel")]
    area: Option<[f32; 4]>,
    /// A point as a pixel of a rendered frame, `X,Y` from its top-left
    /// corner. Without `--camera`, of the PNG the last `clip render` of
    /// `--clip` wrote, frame or whole sheet: the cell it falls in gives the
    /// camera. With `--camera`, of one frame drawn through it. Stands for
    /// `--spot`.
    #[arg(long, value_name = "X,Y", allow_hyphen_values = true, value_parser = parse_vec2,
          conflicts_with_all = ["spot", "pixel_box"])]
    pixel: Option<[f32; 2]>,
    /// A box as pixels of a rendered frame, `X0,Y0,X1,Y1`, as `--pixel`.
    /// Stands for `--box`.
    #[arg(long = "pixel-box", value_name = "X0,Y0,X1,Y1", allow_hyphen_values = true,
          value_parser = parse_box, conflicts_with_all = ["spot", "area"])]
    pixel_box: Option<[f32; 4]>,
    /// The size of the frame `--pixel` counts in with `--camera`; the last
    /// render of `--clip`'s, else 512x512.
    #[arg(long = "frame-size", value_name = "WxH", value_parser = crate::args::parse_size,
          requires = "camera")]
    frame_size: Option<[u32; 2]>,
    /// A part the comment is about (repeatable): with `--spot` or `--box`,
    /// what lies under it, front to back; else on its own, as on a span.
    #[arg(long = "part", value_name = "NODE")]
    parts: Vec<NodeId>,
    /// The camera the frame was seen through: its centre and the height it
    /// shows, in world units.
    #[arg(long, value_name = "cx,cy,height", allow_hyphen_values = true,
          value_parser = parse_camera)]
    camera: Option<Camera>,
    /// A saved version to compare with: the person's "Show" plays the
    /// clip on it beside the comment's `--version`, or beside the live
    /// model.
    #[arg(long, value_name = "N")]
    compare: Option<u64>,
    /// The shape the art should take there: a JSON object `{"nodes":
    /// [...]}` from a file, as `review show --json` prints a comment's
    /// nudge. Each node's `offsets` move its vertices in its own frame;
    /// `translate`, `rotate` and `scale` change its transform.
    #[arg(long, value_name = "FILE")]
    nudge: Option<String>,
}

fn parse_box(s: &str) -> Result<[f32; 4]> {
    parse_floats::<4>(s)
}

/// The world point under pixel `at`, from the top-left of a `size` frame
/// drawn through `camera`, whose height spans the frame's and whose Y is up.
fn world_of(camera: Camera, size: [u32; 2], at: [f32; 2]) -> [f32; 2] {
    let per_pixel = camera.height / size[1].max(1) as f32;
    [
        camera.center[0] + (at[0] - size[0] as f32 / 2.0) * per_pixel,
        camera.center[1] + (size[1] as f32 / 2.0 - at[1]) * per_pixel,
    ]
}

impl PlaceArgs {
    /// The place, its clip's revision read from the editor; `Err(reply)`
    /// when the clip was refused.
    fn place(
        &self,
        client: &mut Client,
        session: SessionId,
    ) -> Result<std::result::Result<Option<ReviewPlace>, Reply>> {
        let clip = match &self.clip {
            Some(clip) => Some(clip.resolve(session, &mut |command| client.send(command))?),
            None => None,
        };
        let moment = match (clip, self.at, self.from) {
            (None, ..) => None,
            (Some(_), None, None) => bail!("--clip needs --at T, or --from T --to T"),
            (Some(clip), at, from) => {
                let reply = client.send(Command::ReviewClipGet {
                    session,
                    clip,
                    revision: None,
                })?;
                let Reply::Ok {
                    body: ResponseBody::ReviewClip { clip: found },
                    ..
                } = reply
                else {
                    return Ok(Err(reply));
                };
                Some(ClipMoment {
                    clip,
                    revision: found.revision,
                    from: at.or(from).unwrap_or_default(),
                    to: at.is_none().then_some(self.to).flatten(),
                })
            }
        };
        let pixels = self.pixel.map(|[x, y]| [x, y, x, y]).or(self.pixel_box);
        let rendered = clip.and_then(|clip| renders::recall(session, clip));
        let mut camera = self.camera;
        let world = match pixels {
            None => None,
            Some([x0, y0, x1, y1]) => {
                let (through, size, [ox, oy]) = match self.camera {
                    Some(given) => {
                        let size = self
                            .frame_size
                            .or_else(|| rendered.as_ref().map(|r| r.cell))
                            .unwrap_or([512, 512]);
                        (given, size, [0.0, 0.0])
                    }
                    None => {
                        let Some(rendered) = &rendered else {
                            bail!(
                                "--pixel needs --camera, or a `clip render` of --clip to count \
                                 its pixels in"
                            );
                        };
                        let (cell, size, [x, y]) = renders::cell_at(rendered, [x0, y0])
                            .ok_or_else(|| {
                                anyhow!(
                                    "pixel {x0},{y0} is in no frame of the last render of clip {}",
                                    clip.unwrap_or_default()
                                )
                            })?;
                        camera = Some(cell);
                        (cell, size, [x0 - x, y0 - y])
                    }
                };
                let [a0, a1] = world_of(through, size, [x0 - ox, y0 - oy]);
                let [b0, b1] = world_of(through, size, [x1 - ox, y1 - oy]);
                Some([a0.min(b0), a1.min(b1), a0.max(b0), a1.max(b1)])
            }
        };
        let spot = self
            .spot
            .map(|[x, y]| [x, y, x, y])
            .or(self.area)
            .or(world)
            .map(|[x0, y0, x1, y1]| ReviewSpot {
                min: [x0, y0],
                max: [x1, y1],
                parts: self.parts.clone(),
            });
        let parts = if spot.is_none() {
            self.parts.clone()
        } else {
            Vec::new()
        };
        let nudge = self
            .nudge
            .as_deref()
            .map(|file| {
                serde_json::from_str::<ReviewNudge>(&read_json(file)?).context(
                    "a nudge is a JSON object {\"nodes\": [{\"node\": <id>, \"offsets\": [[x, y], \
                     ...]}]}",
                )
            })
            .transpose()?;
        let somewhere = moment.is_some()
            || spot.is_some()
            || !parts.is_empty()
            || camera.is_some()
            || self.compare.is_some()
            || nudge.is_some();
        Ok(Ok(somewhere.then_some(ReviewPlace {
            moment,
            camera,
            spot,
            parts,
            compare: self.compare,
            nudge,
        })))
    }
}

#[derive(clap::Args)]
#[group(required = true, multiple = false)]
struct TargetArg {
    #[arg(long)]
    node: Option<NodeId>,
    #[arg(long)]
    param: Option<ParamId>,
    #[arg(long)]
    texture: Option<TexId>,
    /// A slot is named with its part: `--slot <node> <slot>`.
    #[arg(long, num_args = 2, value_names = ["NODE", "SLOT"])]
    slot: Option<Vec<String>>,
    /// The model as a whole.
    #[arg(long)]
    model: bool,
}

impl TargetArg {
    fn target(&self) -> Result<ReviewTarget> {
        if let Some(node) = &self.node {
            return Ok(ReviewTarget::Node { node: node.clone() });
        }
        if let Some(param) = &self.param {
            return Ok(ReviewTarget::Param {
                param: param.clone(),
            });
        }
        if let Some(texture) = &self.texture {
            return Ok(ReviewTarget::Texture {
                texture: texture.clone(),
            });
        }
        if let Some([node, slot]) = self.slot.as_deref() {
            return Ok(ReviewTarget::Slot {
                node: node.parse().map_err(|e| anyhow!("--slot node: {e}"))?,
                slot: slot.parse().map_err(|e| anyhow!("--slot slot: {e}"))?,
            });
        }
        Ok(ReviewTarget::Model)
    }
}

pub struct Client<'a> {
    stream: &'a mut transport::Transport,
    next_id: u64,
}

impl<'a> Client<'a> {
    pub(crate) const fn new(stream: &'a mut transport::Transport) -> Self {
        Self { stream, next_id: 1 }
    }
}

impl Client<'_> {
    pub fn send(&mut self, command: Command) -> Result<Reply> {
        let id = self.next_id;
        self.next_id += 1;
        self.stream
            .call(Request::new(id, command), serde_json::Map::new())
    }

    pub fn send_with(&mut self, command: Command, sibling: &str, value: Value) -> Result<Reply> {
        let id = self.next_id;
        self.next_id += 1;
        let mut siblings = serde_json::Map::new();
        siblings.insert(sibling.into(), value);
        self.stream.call(Request::new(id, command), siblings)
    }

    /// The images' ids, or the reply that refused one.
    fn upload(
        &mut self,
        session: SessionId,
        paths: &[PathBuf],
    ) -> Result<std::result::Result<Vec<u64>, Reply>> {
        let mut ids = Vec::new();
        for path in paths {
            let path = path
                .to_str()
                .ok_or_else(|| anyhow!("{}: not a UTF-8 path", path.display()))?;
            let files = serde_json::json!({ "image": absolute(path)? });
            match self.send_with(Command::ReviewImageAdd { session }, "files", files)? {
                Reply::Ok {
                    body: ResponseBody::ReviewImage { image },
                    ..
                } => ids.push(image.image),
                other => return Ok(Err(other)),
            }
        }
        Ok(Ok(ids))
    }

    /// Saves every image on `threads` under `dir`.
    fn download(
        &mut self,
        session: SessionId,
        dir: &Path,
        threads: &[&ReviewThread],
    ) -> Result<Saved> {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        let dir = dir
            .to_str()
            .ok_or_else(|| anyhow!("{}: not a UTF-8 path", dir.display()))?;
        let dir = PathBuf::from(absolute(dir)?);
        let mut saved = Saved::new();
        for thread in threads {
            for comment in &thread.comments {
                for image in &comment.images {
                    let ext = match image.media_type.as_str() {
                        "image/png" => "png",
                        "image/jpeg" => "jpg",
                        "image/webp" => "webp",
                        _ => "bin",
                    };
                    let path = dir.join(format!(
                        "thread-{}-comment-{}-{}.{ext}",
                        thread.thread.0, comment.comment, image.image
                    ));
                    let out = Value::String(path.to_string_lossy().into_owned());
                    let get = Command::ReviewImageGet {
                        session,
                        image: image.image,
                    };
                    match self.send_with(get, "out", out)? {
                        Reply::Ok { .. } => {}
                        Reply::Err { message, .. } => bail!(
                            "image {} on thread {}: {message}",
                            image.image,
                            thread.thread.0
                        ),
                        Reply::Event(_) => bail!("image {}: no reply", image.image),
                    }
                    verify(&path, image)?;
                    saved.insert(image.image, path);
                }
            }
        }
        Ok(saved)
    }
}

/// Where each downloaded image landed.
type Saved = BTreeMap<u64, PathBuf>;

/// The file holds what the comment lists: an agent must not be told to look
/// at a truncated or foreign file.
fn verify(path: &Path, image: &ReviewImage) -> Result<()> {
    let bytes = std::fs::read(path).with_context(|| format!("reading back {}", path.display()))?;
    let magic: &[u8] = match image.media_type.as_str() {
        "image/png" => b"\x89PNG\r\n\x1a\n",
        "image/jpeg" => &[0xff, 0xd8, 0xff],
        "image/webp" => b"RIFF",
        _ => b"",
    };
    if bytes.len() != image.byte_length as usize || !bytes.starts_with(magic) {
        bail!(
            "{}: not the {} of {} bytes that image {} is",
            path.display(),
            image.media_type,
            image.byte_length,
            image.image
        );
    }
    Ok(())
}

fn author(who: &ReviewIdentity, human: bool) -> ReviewAuthor {
    if human {
        ReviewAuthor::Human {
            id: None,
            name: None,
        }
    } else {
        ReviewAuthor::Agent {
            id: who.id.clone(),
            name: who.name.clone(),
        }
    }
}

fn threads(ids: &[u64]) -> Vec<ThreadId> {
    ids.iter().copied().map(ThreadId).collect()
}

fn listed(ids: &[ThreadId]) -> String {
    ids.iter()
        .map(|t| t.0.to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

fn message(given: &Option<String>, attach: &[PathBuf]) -> Result<String> {
    match given {
        Some(text) => Ok(text.clone()),
        None if !attach.is_empty() => Ok(String::new()),
        None => {
            let mut text = String::new();
            std::io::stdin()
                .lock()
                .take(MAX_COMMAND_BYTES as u64)
                .read_to_string(&mut text)?;
            Ok(text)
        }
    }
}

/// `--pose`'s params; stdin holds the message unless `-m` or an
/// attachment stands in for it.
fn thread_pose(pose: Option<&str>, message_given: bool) -> Result<Vec<ParamPose>> {
    match pose {
        None => Ok(Vec::new()),
        Some("-") if !message_given => {
            bail!("`--pose -` reads the pose from stdin, so give the message with -m")
        }
        Some(file) => serde_json::from_str(&read_json(file)?)
            .context("a pose is a JSON array of {\"param\": <id>, \"value\": <number>}"),
    }
}

pub fn route(args: &ReviewArgs) -> Route<'_> {
    match &args.action {
        ReviewCmd::List {
            all,
            attachments_dir,
        } => remote(args, move |review, _| {
            let command = Command::ReviewGet {
                session: review.session,
            };
            review.answer(command, *all, attachments_dir.as_deref())
        }),
        ReviewCmd::Show {
            thread,
            attachments_dir,
        } => remote(args, move |review, _| {
            review.show(ThreadId(*thread), attachments_dir.as_deref())
        }),
        ReviewCmd::Watch {
            timeout,
            human: true,
            ..
        } => remote(args, move |review, _| review.watch_as_person(*timeout)),
        ReviewCmd::Watch {
            timeout,
            attachments_dir,
            human: false,
        } => remote(args, move |review, _| {
            review.watch(*timeout, attachments_dir)
        }),
        #[cfg(unix)]
        ReviewCmd::Listen => remote(args, subscribe),
        #[cfg(unix)]
        ReviewCmd::Unlisten => Route::typed(move |cli, _, _| {
            let editor = match (&cli.socket, &cli.server) {
                (Some(socket), _) => {
                    Some(transport::Endpoint::Socket(std::path::absolute(socket)?))
                }
                (None, Some(url)) => Some(transport::Endpoint::Http {
                    url: url.clone(),
                    token: String::new(),
                }),
                (None, None) => None,
            };
            let who = identity(args.name.as_deref(), &|name| std::env::var(name).ok());
            listen::unlisten(editor.as_ref(), resolve_session(cli)?, &who, cli.json)
        }),
        #[cfg(unix)]
        ReviewCmd::Worker { action } => {
            Route::local(move |cli| listen::worker_command(action, cli.json))
        }
        #[cfg(not(unix))]
        ReviewCmd::Listen | ReviewCmd::Unlisten | ReviewCmd::Worker { .. } => Route::local(|_| {
            eprintln!(
                "`review listen` is not supported on this platform; run `review watch` in the \
                 background instead"
            );
            Ok(UNSUPPORTED)
        }),
        ReviewCmd::Fetch { attachments_dir } => remote(args, move |review, _| {
            let delivered = deliver(
                review.cli,
                &mut review.client,
                review.session,
                &review.who,
                attachments_dir,
                true,
            )?;
            Ok(delivered.unwrap_or(0))
        }),
        ReviewCmd::Reply {
            thread,
            message: text,
            attach,
            human,
            key,
            version,
            place,
            options,
        } => remote(args, move |review, _| {
            let body = message(text, attach)?;
            let author = author(&review.who, *human);
            let mut place = match place.place(&mut review.client, review.session)? {
                Ok(place) => place,
                Err(refused) => return Ok(finish(review.cli, &refused, true, None)),
            };
            let mut version = match version.resolve(
                &mut review.client,
                review.session,
                &author,
                key.key.as_deref(),
            )? {
                Ok(version) => version,
                Err(refused) => return Ok(finish(review.cli, &refused, true, None)),
            };
            if !*human && version.is_none() && place.is_none() && options.is_empty() {
                let rounds = round::Rounds::read(&mut review.client, review.session)?;
                if let (Some((round, _)), Some(found)) =
                    (rounds.current(), rounds.thread(ThreadId(*thread)))
                {
                    place = rounds.reply_place(found, round);
                    version = Some(round);
                }
            }
            let images = match review.client.upload(review.session, attach)? {
                Ok(images) => images,
                Err(refused) => return Ok(finish(review.cli, &refused, true, None)),
            };
            let command = Command::ReviewCommentAdd {
                session: review.session,
                thread: ThreadId(*thread),
                author,
                body,
                images,
                key: key.key.clone(),
                version,
                place,
                options: options.clone(),
            };
            review.answer(command, true, None)
        }),
        ReviewCmd::Open {
            target,
            message: text,
            attach,
            human,
            key,
            version,
            place,
            options,
            pose,
        } => remote(args, move |review, _| {
            let target = target.target()?;
            let pose = thread_pose(pose.as_deref(), text.is_some() || !attach.is_empty())?;
            let body = message(text, attach)?;
            let author = author(&review.who, *human);
            let place = match place.place(&mut review.client, review.session)? {
                Ok(place) => place,
                Err(refused) => return Ok(finish(review.cli, &refused, true, None)),
            };
            let version = match version.resolve(
                &mut review.client,
                review.session,
                &author,
                key.key.as_deref(),
            )? {
                Ok(version) => version,
                Err(refused) => return Ok(finish(review.cli, &refused, true, None)),
            };
            let images = match review.client.upload(review.session, attach)? {
                Ok(images) => images,
                Err(refused) => return Ok(finish(review.cli, &refused, true, None)),
            };
            let command = Command::ReviewThreadAdd {
                session: review.session,
                target,
                author,
                body,
                pose,
                images,
                key: key.key.clone(),
                version,
                place,
                options: options.clone(),
            };
            review.answer(command, true, None)
        }),
        ReviewCmd::Claim { threads: ids } => remote(args, move |review, _| {
            let command = Command::ReviewClaim {
                session: review.session,
                agent: review.who.clone(),
                threads: threads(ids),
            };
            review.answer(command, true, None)
        }),
        ReviewCmd::Release { threads: ids } => remote(args, move |review, _| {
            let reply = review.client.send(Command::ReviewRelease {
                session: review.session,
                agent: review.who.clone(),
                threads: threads(ids),
            })?;
            if matches!(reply, Reply::Ok { .. }) && !review.cli.json {
                println!("released thread {}", listed(&threads(ids)));
                return Ok(0);
            }
            Ok(finish(review.cli, &reply, true, None))
        }),
        ReviewCmd::Send => remote(args, |review, _| {
            let command = Command::ReviewSubmit {
                session: review.session,
            };
            review.answer(command, true, None)
        }),
        ReviewCmd::Resolve { thread } => remote(args, move |review, _| {
            let command = Command::ReviewThreadSet {
                session: review.session,
                thread: ThreadId(*thread),
                status: ThreadStatus::Resolved,
            };
            review.answer(command, true, None)
        }),
        ReviewCmd::Reopen { thread } => remote(args, move |review, _| {
            let command = Command::ReviewThreadSet {
                session: review.session,
                thread: ThreadId(*thread),
                status: ThreadStatus::Open,
            };
            review.answer(command, true, None)
        }),
        ReviewCmd::Delete {
            thread,
            position,
            comment,
        } => remote(args, move |review, _| {
            let thread = ThreadId(*thread);
            let comment = match (position, comment) {
                (None, None) => None,
                (_, Some(id)) => Some(*id),
                (Some(at), None) => match review.comment_at(thread, Pick::At(*at))? {
                    Ok(id) => Some(id),
                    Err(refused) => return Ok(finish(review.cli, &refused, true, None)),
                },
            };
            let command = match comment {
                Some(comment) => Command::ReviewCommentDelete {
                    session: review.session,
                    thread,
                    comment,
                },
                None => Command::ReviewThreadDelete {
                    session: review.session,
                    thread,
                },
            };
            review.answer(command, true, None)
        }),
        ReviewCmd::Edit {
            thread,
            position,
            comment,
            message: text,
        } => remote(args, move |review, _| {
            let thread = ThreadId(*thread);
            let comment = match comment {
                Some(id) => *id,
                None => {
                    let pick = position.map_or(Pick::LastUnsent, Pick::At);
                    match review.comment_at(thread, pick)? {
                        Ok(id) => id,
                        Err(refused) => return Ok(finish(review.cli, &refused, true, None)),
                    }
                }
            };
            let command = Command::ReviewCommentEdit {
                session: review.session,
                thread,
                comment,
                body: message(text, &[])?,
                images: Vec::new(),
            };
            review.answer(command, true, None)
        }),
        ReviewCmd::Clip { action } => remote(args, move |review, _| {
            let author = author(&review.who, false);
            clips::review_clip(
                review.cli,
                &mut review.client,
                review.session,
                author,
                action,
            )
        }),
        ReviewCmd::Status {
            line: None,
            clear: false,
        } => remote(args, |review, _| {
            let reply = review.client.send(Command::ReviewGet {
                session: review.session,
            })?;
            let Reply::Ok {
                body: ResponseBody::Review { review: got },
                ..
            } = &reply
            else {
                print_reply(review.cli, &reply);
                return Ok(1);
            };
            let activity = got
                .agents
                .iter()
                .find(|agent| agent.id == review.who.id)
                .and_then(|agent| agent.activity.as_deref());
            if review.cli.json {
                println!("{}", serde_json::json!({ "activity": activity }));
            } else {
                match activity {
                    Some(line) => println!("now: {line}"),
                    None => println!("(no status line; `review status \"…\"` sets one)"),
                }
            }
            Ok(0)
        }),
        ReviewCmd::Status { line, .. } => remote(args, move |review, _| {
            let command = Command::ReviewStatus {
                session: review.session,
                agent: review.who.clone(),
                activity: line.clone(),
            };
            review.answer(command, true, None)
        }),
        ReviewCmd::Nudge {
            action:
                NudgeCmd::Show {
                    thread,
                    comment,
                    out,
                    size,
                    camera,
                    offsets,
                },
        } => remote(args, move |review, _| {
            let thread = ThreadId(*thread);
            let command = Command::ReviewNudgeRender {
                session: review.session,
                thread,
                comment: *comment,
                camera: *camera,
                size: *size,
            };
            let reply = review
                .client
                .send_with(command, "out", Value::String(absolute(out)?))?;
            let Reply::Ok {
                body: ResponseBody::NudgeRender { render },
                ..
            } = &reply
            else {
                return Ok(finish(review.cli, &reply, true, None));
            };
            let written = match offsets {
                Some(dir) => review.write_offsets(thread, render.comment, dir)?,
                None => Vec::new(),
            };
            if review.cli.json {
                print::emit(&reply);
            } else {
                print!("{}", describe_nudge_render(render, thread, out, &written));
            }
            Ok(0)
        }),
    }
}

/// What `review nudge show` drew, and where it wrote each part's offsets.
fn describe_nudge_render(
    render: &NudgeRenderInfo,
    thread: ThreadId,
    out: &str,
    written: &[(NodeId, PathBuf)],
) -> String {
    let mut text = String::new();
    let [w, h] = render.cell;
    let _ = writeln!(
        text,
        "the nudge on comment {} of thread {} -> {out}",
        render.comment, thread.0
    );
    let _ = writeln!(
        text,
        "  {}x{}: the frame it was made on at the left, nudged at the right, each {w}x{h}",
        render.width, render.height
    );
    let camera = render.camera;
    let _ = writeln!(
        text,
        "  camera centre {:.1},{:.1} height {:.1}",
        camera.center[0], camera.center[1], camera.height
    );
    if !render.skipped.is_empty() {
        let skipped: Vec<String> = render.skipped.iter().map(ToString::to_string).collect();
        let _ = writeln!(
            text,
            "  drawn unmoved, the model lacking them or their mesh changed: {}",
            skipped.join(", ")
        );
    }
    for (node, path) in written {
        let _ = writeln!(text, "  offsets of {node} -> {}", path.display());
    }
    text
}

impl Reviewer<'_> {
    /// Writes each node's offsets from the nudge on `comment` as
    /// `<node>.json` under `dir`.
    fn write_offsets(
        &mut self,
        thread: ThreadId,
        comment: u64,
        dir: &Path,
    ) -> Result<Vec<(NodeId, PathBuf)>> {
        let review = match self.read()? {
            Ok(review) => review,
            Err(refused) => bail!("reading the review: {refused:?}"),
        };
        let nudge = review
            .threads
            .iter()
            .find(|t| t.thread == thread)
            .and_then(|t| t.comments.iter().find(|c| c.comment == comment))
            .and_then(|c| c.place.as_ref()?.nudge.clone())
            .ok_or_else(|| anyhow!("comment {comment} holds no nudge"))?;
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        let mut written = Vec::new();
        for nudged in nudge.nodes.iter().filter(|n| !n.offsets.is_empty()) {
            // An Id may hold a slash; the line printed names the node.
            let name = nudged.node.to_string().replace('/', "_");
            let path = dir.join(format!("{name}.json"));
            std::fs::write(&path, serde_json::to_string(&nudged.offsets)?)
                .with_context(|| format!("writing {}", path.display()))?;
            written.push((nudged.node.clone(), path));
        }
        Ok(written)
    }
}

#[cfg(not(unix))]
const UNSUPPORTED: i32 = 5;

/// Prints a refusal; the exit code.
#[cfg(unix)]
pub fn refused(reply: &Reply) -> i32 {
    match reply {
        Reply::Err { code, message, .. } => eprintln!("[{}] {message}", code_name(*code)),
        other => eprintln!("unexpected reply: {other:?}"),
    }
    1
}

/// A review command that reaches the editor: the session it targets and the
/// agent it acts as.
struct Reviewer<'a> {
    cli: &'a Cli,
    session: SessionId,
    who: ReviewIdentity,
    client: Client<'a>,
}

/// Reaches the editor as the agent `args` names; `run` returns the exit code.
fn remote<'a>(
    args: &'a ReviewArgs,
    run: impl FnOnce(&mut Reviewer<'_>, &Reached<'_>) -> Result<i32> + 'a,
) -> Route<'a> {
    Route::typed(move |cli, stream, reached| {
        let session = resolve_session(cli)?;
        let who = identity(args.name.as_deref(), &|name| std::env::var(name).ok());
        let mut review = Reviewer {
            cli,
            session,
            who,
            client: Client { stream, next_id: 1 },
        };
        run(&mut review, reached)
    })
}

/// Which comment of a thread a command means.
#[derive(Debug, Clone, Copy)]
enum Pick {
    /// Its place in the thread as listed, from 1.
    At(usize),
    /// The person's last comment not yet sent.
    LastUnsent,
}

/// The Id of the comment `pick` names on `thread`, or why there is none.
fn pick_comment(thread: &ReviewThread, pick: Pick) -> std::result::Result<u64, String> {
    let id = thread.thread.0;
    match pick {
        Pick::At(at) => at
            .checked_sub(1)
            .and_then(|i| thread.comments.get(i))
            .map(|c| c.comment)
            .ok_or_else(|| {
                format!(
                    "thread {id} has comments 1 to {}; `review show {id}` numbers them",
                    thread.comments.len()
                )
            }),
        Pick::LastUnsent => thread
            .comments
            .iter()
            .rev()
            .find(|c| {
                matches!(c.author, ReviewAuthor::Human { .. })
                    && c.delivery == ReviewDelivery::Unsent
            })
            .map(|c| c.comment)
            .ok_or_else(|| {
                format!(
                    "thread {id} holds no unsent comment of the person's; only those can be edited"
                )
            }),
    }
}

impl Reviewer<'_> {
    /// The review, or the reply that refused it.
    fn read(&mut self) -> Result<std::result::Result<Review, Reply>> {
        let reply = self.client.send(Command::ReviewGet {
            session: self.session,
        })?;
        Ok(match reply {
            Reply::Ok {
                body: ResponseBody::Review { review },
                ..
            } => Ok(review),
            other => Err(other),
        })
    }

    fn show(&mut self, thread: ThreadId, save_to: Option<&Path>) -> Result<i32> {
        let review = match self.read()? {
            Ok(review) => review,
            Err(refused) => return Ok(finish(self.cli, &refused, true, None)),
        };
        let Some(found) = review.threads.into_iter().find(|t| t.thread == thread) else {
            bail!("no thread {}; `review list --all` lists them", thread.0);
        };
        let saved = save_to
            .map(|dir| self.client.download(self.session, dir, &[&found]))
            .transpose()?;
        let body = ResponseBody::ReviewThread { thread: found };
        if self.cli.json {
            print::emit_body(&body);
        } else {
            print!(
                "{}",
                describe(&body, true, saved.as_ref()).unwrap_or_default()
            );
        }
        Ok(0)
    }

    /// The Id of the comment `pick` names, read from the review; `Err` is
    /// the reply that refused the read.
    fn comment_at(
        &mut self,
        thread: ThreadId,
        pick: Pick,
    ) -> Result<std::result::Result<u64, Reply>> {
        let review = match self.read()? {
            Ok(review) => review,
            Err(refused) => return Ok(Err(refused)),
        };
        let found = review
            .threads
            .iter()
            .find(|t| t.thread == thread)
            .ok_or_else(|| anyhow!("no thread {}; `review list --all` lists them", thread.0))?;
        Ok(Ok(pick_comment(found, pick).map_err(|why| anyhow!(why))?))
    }

    /// Sends `command`, saves the images of the threads it shows under
    /// `save_to` and prints the reply; the exit code.
    fn answer(&mut self, command: Command, all: bool, save_to: Option<&Path>) -> Result<i32> {
        let reply = self.client.send(command)?;
        let saved = match (save_to, &reply) {
            (Some(dir), Reply::Ok { body, .. }) => {
                Some(self.client.download(self.session, dir, &shown(body, all))?)
            }
            _ => None,
        };
        Ok(finish(self.cli, &reply, all, saved.as_ref()))
    }

    /// Waits as the person for an agent's comment after their own last
    /// one, such as a round presented or a reply; prints its threads.
    fn watch_as_person(&mut self, timeout: Option<u64>) -> Result<i32> {
        let deadline = timeout.map(|s| Instant::now() + Duration::from_secs(s));
        let mut seen: Option<usize> = None;
        loop {
            let review = match self.read()? {
                Ok(review) => review,
                Err(refused) => return Ok(finish(self.cli, &refused, true, None)),
            };
            let answered = answered_since_person(&review);
            let count: usize = answered.iter().map(|(_, new)| *new).sum();
            // A round's comment and its replies are posted one by one:
            // print once a poll finds no more than the last.
            if count > 0 && seen == Some(count) {
                for (thread, _) in answered {
                    let body = ResponseBody::ReviewThread {
                        thread: thread.clone(),
                    };
                    if self.cli.json {
                        print::emit_body(&body);
                    } else {
                        print!("{}", describe(&body, true, None).unwrap_or_default());
                    }
                }
                return Ok(0);
            }
            seen = Some(count);
            if deadline.is_some_and(|at| Instant::now() >= at) {
                eprintln!(
                    "no agent presented a round or replied before the timeout; run `review watch \
                     --human` again to keep waiting"
                );
                return Ok(TIMED_OUT);
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    }

    fn watch(&mut self, timeout: Option<u64>, attachments_dir: &Option<PathBuf>) -> Result<i32> {
        let deadline = timeout.map(|s| Instant::now() + Duration::from_secs(s));
        loop {
            let reply = self.client.send(Command::ReviewPoll {
                session: self.session,
                agent: self.who.clone(),
            })?;
            match reply {
                Reply::Ok {
                    body: ResponseBody::ReviewPending { pending, .. },
                    ..
                } => {
                    // Another agent may take what was waiting between
                    // the poll and the fetch; then keep waiting.
                    if pending > 0
                        && let Some(code) = deliver(
                            self.cli,
                            &mut self.client,
                            self.session,
                            &self.who,
                            attachments_dir,
                            false,
                        )?
                    {
                        return Ok(code);
                    }
                }
                other => return Ok(finish(self.cli, &other, true, None)),
            }
            if deadline.is_some_and(|at| Instant::now() >= at) {
                eprintln!(
                    "no comments were sent before the timeout; run `review watch` again to keep waiting"
                );
                return Ok(TIMED_OUT);
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    }
}

#[cfg(unix)]
fn subscribe(review: &mut Reviewer<'_>, reached: &Reached<'_>) -> Result<i32> {
    let mut reach = Vec::new();
    if let Some(socket) = &review.cli.socket {
        reach.push("--socket".into());
        reach.push(std::path::absolute(socket)?.to_string_lossy().into_owned());
    } else if let Some(server) = &review.cli.server {
        reach.push("--server".into());
        reach.push(server.clone());
    }
    let how = listen::Listening {
        program: reached.program,
        reach,
        endpoint: reached.endpoint,
        session: review.session,
        who: &review.who,
        json: review.cli.json,
    };
    listen::listen(&how, review.client.stream)
}

/// Fetches, saves every image, prints and flushes, and only then
/// acknowledges: whatever fails before the acknowledgment leaves the comments
/// pending. `None` when nothing waited and `empty_too` is unset.
fn deliver(
    cli: &Cli,
    client: &mut Client,
    session: SessionId,
    who: &ReviewIdentity,
    save_to: &Option<PathBuf>,
    empty_too: bool,
) -> Result<Option<i32>> {
    let reply = client.send(Command::ReviewFetch {
        session,
        agent: who.clone(),
    })?;
    let (threads, batch) = match &reply {
        Reply::Ok {
            body: ResponseBody::ReviewFetched { threads, batch },
            ..
        } => (threads, batch.clone()),
        other => return Ok(Some(finish(cli, other, true, None))),
    };
    let Some(batch) = batch else {
        return Ok(empty_too.then(|| finish(cli, &reply, true, None)));
    };
    const PENDING: &str = "the comments stay pending: fix this and fetch again";
    let saved = save_to
        .as_deref()
        .map(|dir| client.download(session, dir, &threads.iter().collect::<Vec<_>>()))
        .transpose()
        .context(PENDING)?;
    finish(cli, &reply, true, saved.as_ref());
    std::io::stdout().flush().context(PENDING)?;

    let acked = client
        .send(Command::ReviewAck {
            session,
            agent: who.clone(),
            batch,
        })
        .context("acknowledging what was printed; the comments stay pending: fetch again")?;
    if cli.json {
        print_reply(cli, &acked);
    }
    Ok(Some(match &acked {
        Reply::Ok {
            body: body @ ResponseBody::ReviewAcked { .. },
            ..
        } => {
            if !cli.json {
                print!("{}", describe(body, true, None).unwrap_or_default());
            }
            0
        }
        Reply::Err {
            code: ErrorCode::BatchStale,
            ..
        } => {
            eprintln!(
                "these comments changed or another agent took them before they were acknowledged; \
                 disregard them and run `review fetch` again"
            );
            SUPERSEDED
        }
        Reply::Err { code, message, .. } => {
            eprintln!(
                "acknowledging failed [{}]: {message}; the comments stay pending: fetch again",
                code_name(*code)
            );
            1
        }
        Reply::Ok { .. } | Reply::Event(_) => {
            bail!("acknowledging: an unexpected reply; the comments stay pending: fetch again")
        }
    }))
}

/// Each thread with an agent's comments after the person's last comment
/// anywhere, and how many.
fn answered_since_person(review: &Review) -> Vec<(&ReviewThread, usize)> {
    let comments = || review.threads.iter().flat_map(|t| &t.comments);
    let person = comments()
        .filter(|c| matches!(c.author, ReviewAuthor::Human { .. }))
        .map(|c| c.comment)
        .max()
        .unwrap_or(0);
    review
        .threads
        .iter()
        .map(|thread| {
            let new = thread
                .comments
                .iter()
                .filter(|c| matches!(c.author, ReviewAuthor::Agent { .. }) && c.comment > person)
                .count();
            (thread, new)
        })
        .filter(|(_, new)| *new > 0)
        .collect()
}

/// The threads [`describe`] prints for `body`.
fn shown(body: &ResponseBody, all: bool) -> Vec<&ReviewThread> {
    match body {
        ResponseBody::Review { review } => review
            .threads
            .iter()
            .filter(|t| all || t.status == ThreadStatus::Open)
            .collect(),
        ResponseBody::ReviewThread { thread } => vec![thread],
        ResponseBody::ReviewFetched { threads, .. } => threads.iter().collect(),
        _ => Vec::new(),
    }
}

fn finish(cli: &Cli, reply: &Reply, all: bool, saved: Option<&Saved>) -> i32 {
    let failed = matches!(reply, Reply::Err { .. });
    match reply {
        Reply::Ok { body, .. } if !cli.json => match describe(body, all, saved) {
            Some(text) => print!("{text}"),
            None => print_body(body),
        },
        _ => print_reply(cli, reply),
    }
    i32::from(failed)
}

/// `None` for a body that is not a review's. `saved` is `None` when no
/// `--attachments-dir` was given.
pub fn describe(body: &ResponseBody, all: bool, saved: Option<&Saved>) -> Option<String> {
    let mut out = String::new();
    match body {
        ResponseBody::Review { review } => {
            let shown = shown(body, all);
            for agent in &review.agents {
                let state = if agent.listening { "is" } else { "is not" };
                let _ = write!(out, "agent {} ({}) {state} listening", agent.name, agent.id);
                let _ = match &agent.activity {
                    Some(activity) => writeln!(out, "; now: {activity}"),
                    None => writeln!(out),
                };
            }
            if review.kept == Kept::Unreadable {
                let _ = writeln!(
                    out,
                    "the review kept with this model could not be read ({}); it is left as it is, and comments made now last until the session closes",
                    review.kept_problem.as_deref().unwrap_or("no reason given")
                );
            }
            if shown.is_empty() {
                let hidden = review.threads.len();
                let _ = if hidden > 0 {
                    writeln!(out, "(no open threads; {hidden} resolved, shown by --all)")
                } else {
                    writeln!(out, "(no threads)")
                };
            }
            for thread in shown {
                describe_thread(&mut out, thread, false, saved);
            }
        }
        ResponseBody::ReviewThread { thread } => describe_thread(&mut out, thread, false, saved),
        ResponseBody::ReviewFetched { threads, .. } => {
            if threads.is_empty() {
                let _ = writeln!(out, "(nothing sent to you)");
            }
            for thread in threads {
                describe_thread(&mut out, thread, true, saved);
            }
            if !threads.is_empty() {
                let _ = writeln!(
                    out,
                    "Make the changes, then answer each thread with\n\
                     `review reply <thread> -m \"<what changed, or your question>\"`; the reply ends\n\
                     your claim on it. Resolving is the person's call. Unless you listen\n\
                     (`review listen`), run `review watch` again to wait for more."
                );
                if threads.iter().any(|t| t.status == ThreadStatus::Resolved) {
                    let _ = writeln!(
                        out,
                        "A resolved thread brings the person's last words on it; it needs no reply."
                    );
                }
                if threads
                    .iter()
                    .flat_map(|t| &t.comments)
                    .any(|c| !c.images.is_empty())
                {
                    let _ = match saved {
                        Some(_) => writeln!(
                            out,
                            "Open each image file listed above before answering: the comment is about\n\
                             what it shows."
                        ),
                        None => writeln!(
                            out,
                            "Some comments carry images. Save them with `review list --attachments-dir\n\
                             <dir>` and open each file before answering."
                        ),
                    };
                }
            }
        }
        ResponseBody::ReviewImage { image } => {
            let _ = writeln!(out, "image {}", describe_image(image));
        }
        ResponseBody::ReviewAcked { claimed, held } => {
            if !claimed.is_empty() {
                let _ = writeln!(out, "delivered; claimed thread {}", listed(claimed));
            }
            for held in held {
                let _ = writeln!(
                    out,
                    "thread {} is claimed by {} ({}): its comments were left for them; leave it to them",
                    held.thread.0, held.holder.name, held.holder.id
                );
            }
        }
        ResponseBody::ReviewClaimed {
            threads,
            lease_seconds,
        } => {
            let _ = writeln!(
                out,
                "claimed thread {} for {} minutes; claim again to renew",
                listed(threads),
                lease_seconds / 60
            );
        }
        ResponseBody::ReviewPending { pending, .. } => {
            let _ = writeln!(
                out,
                "{pending} thread(s) waiting; `review fetch` takes them"
            );
        }
        _ => return None,
    }
    Some(out)
}

fn describe_target(target: &ReviewTarget) -> String {
    match target {
        ReviewTarget::Model => "the model".into(),
        ReviewTarget::Node { node } => format!("node {node}"),
        ReviewTarget::Param { param } => format!("param {param}"),
        ReviewTarget::Texture { texture } => format!("texture {texture}"),
        ReviewTarget::Slot { node, slot } => format!("vertex slot {slot} on node {node}"),
    }
}

fn describe_place(out: &mut String, place: &ReviewPlace) {
    if let Some(moment) = &place.moment {
        let _ = match moment.to {
            Some(to) => writeln!(
                out,
                "    over review clip {} (revision {}) from {:.2} s to {to:.2} s",
                moment.clip, moment.revision, moment.from
            ),
            None => writeln!(
                out,
                "    at review clip {} (revision {}), {:.2} s",
                moment.clip, moment.revision, moment.from
            ),
        };
    }
    if let Some(spot) = &place.spot {
        let _ = if spot.min == spot.max {
            write!(out, "    spot at ({}, {})", spot.min[0], spot.min[1])
        } else {
            write!(
                out,
                "    box from ({}, {}) to ({}, {})",
                spot.min[0], spot.min[1], spot.max[0], spot.max[1]
            )
        };
        let parts: Vec<String> = spot.parts.iter().map(ToString::to_string).collect();
        let _ = match parts.as_slice() {
            [] => writeln!(out),
            parts => writeln!(out, " over {}", parts.join(", ")),
        };
    }
    if !place.parts.is_empty() {
        let parts: Vec<String> = place.parts.iter().map(ToString::to_string).collect();
        let _ = writeln!(out, "    about {}", parts.join(", "));
    }
    if let Some(camera) = &place.camera {
        let _ = writeln!(
            out,
            "    seen through a camera at ({}, {}), {} high",
            camera.center[0], camera.center[1], camera.height
        );
    }
    if let Some(version) = place.compare {
        let _ = writeln!(out, "    compared with version {version}");
    }
    for nudged in place.nudge.iter().flat_map(|n| &n.nodes) {
        let _ = writeln!(out, "    nudged {}", describe_nudged(nudged));
    }
}

/// How far a nudge moved one node, in its own units.
fn describe_nudged(nudged: &NudgedNode) -> String {
    let mut said = Vec::new();
    if !nudged.offsets.is_empty() {
        let moved: Vec<f32> = nudged.offsets.iter().map(|[x, y]| x.hypot(*y)).collect();
        let count = moved.iter().filter(|d| **d > 1e-3).count();
        let most = moved.iter().copied().fold(0.0, f32::max);
        said.push(format!(
            "{count} of {} vertices moved, up to {most:.1}",
            moved.len()
        ));
    }
    if let Some([x, y]) = nudged.translate {
        said.push(format!("moved {x:.1},{y:.1}"));
    }
    if let Some(turn) = nudged.rotate {
        said.push(format!("turned {:.1}°", turn.to_degrees()));
    }
    if let Some([x, y]) = nudged.scale {
        said.push(if (x - y).abs() < 1e-6 {
            format!("scaled {x:.2}×")
        } else {
            format!("scaled {x:.2}×{y:.2}")
        });
    }
    if let Some(group) = &nudged.approximate_under {
        said.push(format!(
            "approximate: mesh group {group} warps it after the nudge"
        ));
    }
    format!("{}: {}", nudged.node, said.join(", "))
}

fn describe_image(image: &ReviewImage) -> String {
    let size = match image.byte_length {
        bytes if bytes < 1024 => format!("{bytes} B"),
        bytes => format!("{} KiB", bytes.div_ceil(1024)),
    };
    format!("{} ({}, {size})", image.image, image.media_type)
}

/// `fetched`: the comments this fetch delivered still read `sent`.
fn describe_thread(out: &mut String, thread: &ReviewThread, fetched: bool, saved: Option<&Saved>) {
    let status = match thread.status {
        ThreadStatus::Open => "open",
        ThreadStatus::Resolved => "resolved",
    };
    let _ = write!(
        out,
        "thread {} on {} [{status}]",
        thread.thread.0,
        describe_target(&thread.target)
    );
    if let Some(holder) = thread.holder.as_ref().filter(|_| !fetched) {
        let _ = write!(out, " ({} is working on it)", holder.name);
    }
    let _ = writeln!(out);
    if thread.target_missing {
        let _ = writeln!(out, "  target missing: the model no longer holds it");
    }
    if !thread.pose.is_empty() {
        let pose: Vec<String> = thread
            .pose
            .iter()
            .map(|p| format!("{}={}", p.param, p.value))
            .collect();
        let _ = writeln!(out, "  opened at pose: {}", pose.join(" "));
    }
    for (at, comment) in thread.comments.iter().enumerate() {
        let who = match &comment.author {
            ReviewAuthor::Human { name: None, .. } => "[human]".to_owned(),
            ReviewAuthor::Human {
                name: Some(name), ..
            } => format!("[human: {name}]"),
            ReviewAuthor::Agent { name, .. } => format!("[agent: {name}]"),
        };
        let mark = match (comment.delivery, fetched) {
            (ReviewDelivery::Sent, true) => " (new)",
            (ReviewDelivery::Sent, false) => " (sent, not yet taken)",
            (ReviewDelivery::Unsent, _) => " (not sent yet)",
            (ReviewDelivery::Delivered, _) => "",
        };
        let _ = match comment.version {
            Some(version) => writeln!(
                out,
                "  {}. {who}{mark} at rev {}, comment {}, pointing at version {version}:",
                at + 1,
                comment.rev,
                comment.comment
            ),
            None => writeln!(
                out,
                "  {}. {who}{mark} at rev {}, comment {}:",
                at + 1,
                comment.rev,
                comment.comment
            ),
        };
        if let Some(place) = &comment.place {
            describe_place(out, place);
            if place.nudge.is_some() {
                let _ = writeln!(
                    out,
                    "    `review nudge show {} --comment {}` draws it beside the frame; `--json` \
                     holds its offsets",
                    thread.thread.0, comment.comment
                );
            }
        }
        for line in comment.body.lines() {
            let _ = writeln!(out, "    {line}");
        }
        if !comment.options.is_empty() {
            let options: Vec<String> = comment
                .options
                .iter()
                .map(|v| format!("version {v}"))
                .collect();
            let _ = writeln!(
                out,
                "    a question with options {}: the pick is a reply with `--version N`",
                options.join(", ")
            );
        }
        for image in &comment.images {
            let _ = match saved.and_then(|s| s.get(&image.image)) {
                Some(path) => writeln!(out, "    image: {}", path.display()),
                None => writeln!(
                    out,
                    "    image {}: fetch with --attachments-dir <dir>",
                    describe_image(image)
                ),
            };
        }
    }
    let _ = writeln!(out);
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    const HUMAN: ReviewAuthor = ReviewAuthor::Human {
        id: None,
        name: None,
    };

    fn claude() -> ReviewIdentity {
        ReviewIdentity {
            id: "claude:s1".into(),
            name: "claude".into(),
        }
    }

    fn comment(
        id: u64,
        author: ReviewAuthor,
        body: &str,
        delivery: ReviewDelivery,
    ) -> ReviewComment {
        ReviewComment {
            comment: id,
            author,
            body: body.into(),
            delivery,
            rev: 4,
            images: Vec::new(),
            version: None,
            place: None,
            options: Vec::new(),
        }
    }

    fn thread() -> ReviewThread {
        ReviewThread {
            thread: ThreadId(3),
            target: ReviewTarget::Node {
                node: "head/part-1".parse().unwrap(),
            },
            target_missing: true,
            status: ThreadStatus::Open,
            pose: vec![ParamPose {
                param: "head_yaw".parse().unwrap(),
                value: 0.5,
            }],
            comments: vec![
                comment(1, HUMAN, "old", ReviewDelivery::Delivered),
                comment(
                    2,
                    ReviewAuthor::Agent {
                        id: "claude:s1".into(),
                        name: "claude".into(),
                    },
                    "done",
                    ReviewDelivery::Delivered,
                ),
                comment(3, HUMAN, "still torn\nat the ear", ReviewDelivery::Sent),
            ],
            holder: Some(claude()),
        }
    }

    #[test]
    fn a_fetch_marks_what_is_new_and_says_how_to_answer() {
        let text = describe(
            &ResponseBody::ReviewFetched {
                threads: vec![thread()],
                batch: Some("3".into()),
            },
            false,
            None,
        )
        .unwrap();
        let (threads, advice) = text.split_once("\n\n").expect("threads, then advice");
        let lines: Vec<&str> = threads.lines().collect();
        assert!(
            lines[0].starts_with("thread 3 on node head/part-1"),
            "{text}"
        );
        assert!(threads.contains("target missing"), "{text}");
        assert!(threads.contains("head_yaw=0.5"), "{text}");
        let new: Vec<usize> = (0..lines.len())
            .filter(|&i| lines[i].contains("(new)"))
            .collect();
        assert_eq!(new.len(), 1, "only the unread comment is new: {text}");
        assert_eq!(lines[new[0] + 1].trim(), "still torn", "{text}");
        assert!(advice.contains("`review reply <thread>"), "{advice}");
    }

    #[test]
    fn a_comment_names_the_version_it_points_at() {
        let mut thread = thread();
        thread.comments.truncate(1);
        thread.comments[0].version = Some(3);
        let text = describe(&ResponseBody::ReviewThread { thread }, true, None).unwrap();
        assert!(
            text.contains("1. [human] at rev 4, comment 1, pointing at version 3:\n"),
            "{text}"
        );
    }

    #[test]
    fn a_list_hides_resolved_threads_unless_asked() {
        let mut resolved = thread();
        resolved.status = ThreadStatus::Resolved;
        let body = ResponseBody::Review {
            review: Review {
                threads: vec![resolved],
                agents: vec![
                    ReviewAgent {
                        id: "claude:s1".into(),
                        name: "claude".into(),
                        listening: true,
                        activity: Some("Fitting hair sway, 3 of 5".into()),
                    },
                    ReviewAgent {
                        id: "codex:t1".into(),
                        name: "codex".into(),
                        listening: false,
                        activity: None,
                    },
                ],
                kept: Kept::Stored,
                kept_problem: None,
            },
        };
        let open = describe(&body, false, None).unwrap();
        assert!(
            open.contains(
                "agent claude (claude:s1) is listening; now: Fitting hair sway, 3 of 5\n"
            ),
            "{open}"
        );
        assert!(
            open.contains("agent codex (codex:t1) is not listening\n"),
            "{open}"
        );
        assert!(
            open.contains("(no open threads; 1 resolved, shown by --all)"),
            "{open}"
        );
        let all = describe(&body, true, None).unwrap();
        assert!(
            all.contains("thread 3 on node head/part-1 [resolved]"),
            "{all}"
        );
        assert!(all.contains("(sent, not yet taken)"), "{all}");
        assert!(
            all.contains("[resolved] (claude is working on it)"),
            "{all}"
        );
    }

    #[test]
    fn an_image_prints_its_saved_path_or_how_to_get_it() {
        let mut thread = thread();
        thread.comments.truncate(1);
        thread.comments[0].body.clear();
        thread.comments[0].images = vec![
            ReviewImage {
                image: 7,
                media_type: "image/png".into(),
                byte_length: 2049,
            },
            ReviewImage {
                image: 8,
                media_type: "image/webp".into(),
                byte_length: 900,
            },
        ];
        let body = ResponseBody::ReviewFetched {
            threads: vec![thread],
            batch: Some("1".into()),
        };
        let bare = describe(&body, false, None).unwrap();
        assert!(
            bare.contains(
                "\x20 1. [human] at rev 4, comment 1:\n\
                 \x20   image 7 (image/png, 3 KiB): fetch with --attachments-dir <dir>\n\
                 \x20   image 8 (image/webp, 900 B): fetch with --attachments-dir <dir>\n"
            ),
            "{bare}"
        );
        let saved = Saved::from([(7, PathBuf::from("/shots/thread-3-comment-1-7.png"))]);
        let fetched = describe(&body, false, Some(&saved)).unwrap();
        assert!(
            fetched.contains("\x20   image: /shots/thread-3-comment-1-7.png\n"),
            "{fetched}"
        );
        assert!(fetched.contains("Open each image file"), "{fetched}");
        assert!(bare.contains("review list --attachments-dir"), "{bare}");
    }

    #[test]
    fn an_attachment_stands_in_for_the_message() {
        let parse = |args: &[&str]| {
            let mut full = vec!["cli", "--session", "1", "review"];
            full.extend_from_slice(args);
            Cli::try_parse_from(full).map(|cli| cli.cmd)
        };
        let Ok(Cmd::Review(ReviewArgs {
            action:
                ReviewCmd::Reply {
                    message: text,
                    attach,
                    ..
                },
            ..
        })) = parse(&["reply", "2", "--attach", "a.png", "--attach", "b.jpg"])
        else {
            panic!("--attach repeats");
        };
        assert_eq!(attach.len(), 2);
        assert_eq!(message(&text, &attach).unwrap(), "");
        assert!(matches!(
            parse(&["watch", "--attachments-dir", "shots"]),
            Ok(Cmd::Review(ReviewArgs {
                action: ReviewCmd::Watch {
                    attachments_dir: Some(_),
                    ..
                },
                ..
            }))
        ));
        assert!(parse(&["fetch", "--attachments-dir", "shots"]).is_ok());
        assert!(parse(&["list", "--all", "--attachments-dir", "shots"]).is_ok());
    }

    #[test]
    fn a_thread_names_exactly_one_target() {
        let parse = |args: &[&str]| {
            let mut full = vec!["cli", "--session", "1", "review", "open", "-m", "x"];
            full.extend_from_slice(args);
            Cli::try_parse_from(full)
        };
        let Ok(cli) = parse(&["--slot", "arm", "wrist"]) else {
            panic!("a slot is a node and a slot");
        };
        let Cmd::Review(ReviewArgs {
            action: ReviewCmd::Open { target, .. },
            ..
        }) = &cli.cmd
        else {
            panic!("parsed as something else");
        };
        assert_eq!(
            target.target().unwrap(),
            ReviewTarget::Slot {
                node: "arm".parse().unwrap(),
                slot: "wrist".parse().unwrap(),
            }
        );
        assert!(parse(&[]).is_err());
        assert!(parse(&["--model", "--node", "arm"]).is_err());
        assert!(parse(&["--slot", "arm"]).is_err());
    }

    #[test]
    fn an_agent_is_its_harness_session_and_shown_by_name() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| (*v).to_owned())
            }
        };
        let id = |name: Option<&str>, pairs| {
            let who = identity(name, &env(pairs));
            (who.id, who.name)
        };
        assert_eq!(id(None, &[]), ("agent".into(), "agent".into()));
        // Only a platform that can listen prefers the harness it would notify.
        #[cfg(unix)]
        assert_eq!(
            id(
                None,
                &[("CLAUDE_CODE_SESSION_ID", "s1"), ("CODEX_THREAD_ID", "t1")]
            ),
            ("codex:t1".into(), "codex".into()),
            "without its messaging socket Claude cannot be notified; Codex can"
        );
        assert_eq!(
            id(
                None,
                &[
                    ("CLAUDE_CODE_SESSION_ID", "s1"),
                    ("CLAUDE_CODE_MESSAGING_SOCKET", "/tmp/cc-socks/1.sock"),
                    ("CLAUDE_CODE_MESSAGING_TOKEN", "k"),
                    ("CODEX_THREAD_ID", "t1")
                ]
            ),
            ("claude:s1".into(), "claude".into())
        );
        assert_eq!(
            id(None, &[("CLAUDE_CODE_SESSION_ID", "s1")]),
            ("claude:s1".into(), "claude".into())
        );
        assert_eq!(
            id(Some("Ada"), &[("CODEX_SESSION_ID", " t2 ")]),
            ("codex:t2".into(), "Ada".into())
        );
        #[cfg(unix)]
        assert_eq!(
            id(
                None,
                &[
                    ("ANTIGRAVITY_CONVERSATION_ID", "c1"),
                    ("CODEX_THREAD_ID", "t1")
                ]
            ),
            ("codex:t1".into(), "codex".into()),
            "an Antigravity id without its connection cannot be notified"
        );
        assert_eq!(
            id(None, &[("ANTIGRAVITY_CONVERSATION_ID", "c1")]),
            ("antigravity:c1".into(), "antigravity".into())
        );
        assert_eq!(
            id(
                None,
                &[
                    ("CATCHLIGHT_AGENT_SESSION", "b"),
                    ("CLAUDE_CODE_SESSION_ID", "s1")
                ]
            ),
            ("b".into(), "claude".into()),
            "the override names who, not what it is called"
        );
    }

    #[test]
    fn a_claim_and_a_key_parse() {
        let parse = |args: &[&str]| {
            let mut full = vec!["cli", "--session", "1", "review"];
            full.extend_from_slice(args);
            Cli::try_parse_from(full).map(|cli| cli.cmd)
        };
        assert!(matches!(
            parse(&["claim", "1", "2"]),
            Ok(Cmd::Review(ReviewArgs { action: ReviewCmd::Claim { threads }, .. })) if threads == [1, 2]
        ));
        assert!(parse(&["claim"]).is_err());
        assert!(parse(&["release"]).is_err());
        assert!(matches!(
            parse(&["reply", "1", "-m", "x", "--key", "k", "--name", "Ada"]),
            Ok(Cmd::Review(ReviewArgs {
                name: Some(name),
                action: ReviewCmd::Reply { key: KeyArg { key: Some(key) }, .. },
            })) if name == "Ada" && key == "k"
        ));
        assert!(parse(&["open", "--model", "-m", "x", "--key", "k"]).is_ok());
        assert!(
            parse(&["watch", "--agent", "x"]).is_err(),
            "--agent is gone"
        );
    }

    #[test]
    fn an_ack_and_a_claim_say_what_is_held() {
        let acked = describe(
            &ResponseBody::ReviewAcked {
                claimed: vec![ThreadId(1)],
                held: vec![ReviewHeld {
                    thread: ThreadId(2),
                    holder: claude(),
                }],
            },
            true,
            None,
        )
        .unwrap();
        let lines: Vec<&str> = acked.lines().collect();
        assert_eq!(lines.len(), 2, "{acked}");
        assert!(lines[0].contains("claimed thread 1"), "{acked}");
        assert!(
            lines[1].starts_with("thread 2 ") && lines[1].contains("claude (claude:s1)"),
            "{acked}"
        );
        let claimed = describe(
            &ResponseBody::ReviewClaimed {
                threads: vec![ThreadId(1), ThreadId(4)],
                lease_seconds: 3600,
            },
            true,
            None,
        )
        .unwrap();
        assert!(claimed.contains("thread 1 4 "), "{claimed}");
        assert!(claimed.contains("60 minutes"), "{claimed}");
    }

    #[test]
    fn a_comment_prints_its_place_and_its_options() {
        let mut thread = thread();
        thread.comments.truncate(1);
        thread.comments[0].place = Some(ReviewPlace {
            moment: Some(ClipMoment {
                clip: 2,
                revision: 3,
                from: 1.2,
                to: Some(1.8),
            }),
            camera: None,
            spot: Some(ReviewSpot {
                min: [10.0, 20.0],
                max: [10.0, 20.0],
                parts: vec!["hair/fringe".parse().unwrap()],
            }),
            parts: Vec::new(),
            compare: Some(6),
            nudge: Some(ReviewNudge {
                nodes: vec![
                    NudgedNode {
                        node: "hair/fringe".parse().unwrap(),
                        offsets: vec![[0.0, 0.0], [3.0, -4.0], [0.6, 0.8]],
                        translate: None,
                        rotate: None,
                        scale: None,
                        approximate_under: None,
                    },
                    NudgedNode {
                        node: "arm".parse().unwrap(),
                        offsets: Vec::new(),
                        translate: Some([2.0, -1.5]),
                        rotate: Some(std::f32::consts::FRAC_PI_6),
                        scale: Some([1.5, 1.5]),
                        approximate_under: Some("body/mg-arm".parse().unwrap()),
                    },
                ],
            }),
        });
        thread.comments[0].options = vec![7, 8];
        let text = describe(&ResponseBody::ReviewThread { thread }, true, None).unwrap();
        assert!(
            text.contains("nudged hair/fringe: 2 of 3 vertices moved, up to 5.0\n"),
            "{text}"
        );
        assert!(
            text.contains("nudged arm: moved 2.0,-1.5, turned 30.0°, scaled 1.50×, approximate: mesh group body/mg-arm warps it after the nudge\n"),
            "{text}"
        );
        assert!(
            text.contains("`review nudge show 3 --comment 1` draws it beside the frame"),
            "{text}"
        );
        assert!(
            text.contains("over review clip 2 (revision 3) from 1.20 s to 1.80 s\n"),
            "{text}"
        );
        assert!(
            text.contains("spot at (10, 20) over hair/fringe\n"),
            "{text}"
        );
        assert!(text.contains("compared with version 6\n"), "{text}");
        assert!(
            text.contains("options version 7, version 8: the pick is a reply with `--version N`"),
            "{text}"
        );
    }

    #[test]
    fn a_place_names_a_moment_or_a_span_and_a_spot_or_a_box() {
        let parse = |args: &[&str]| {
            let mut full = vec!["cli", "--session", "1", "review"];
            full.extend_from_slice(args);
            Cli::try_parse_from(full).map(|cli| cli.cmd)
        };
        let Ok(Cmd::Review(ReviewArgs {
            action: ReviewCmd::Reply { place, options, .. },
            ..
        })) = parse(&[
            "reply",
            "1",
            "-m",
            "x",
            "--clip",
            "4",
            "--from",
            "1.2",
            "--to",
            "1.8",
            "--box",
            "0,0,10,20",
            "--option",
            "3",
            "--option",
            "5",
            "--compare",
            "2",
        ])
        else {
            panic!("a span, a box, two options and a version to compare");
        };
        assert_eq!(
            (place.clip, place.from, place.to, place.area),
            (
                Some(ClipRef::Id(4)),
                Some(1.2),
                Some(1.8),
                Some([0.0, 0.0, 10.0, 20.0])
            )
        );
        assert_eq!(options, [3, 5]);
        assert_eq!(place.compare, Some(2));
        assert!(
            parse(&[
                "open", "--model", "-m", "x", "--clip", "4", "--at", "2", "--spot", "1,2"
            ])
            .is_ok()
        );
        assert!(
            parse(&["reply", "1", "-m", "x", "--at", "2"]).is_err(),
            "a time needs a clip"
        );
        assert!(
            parse(&["reply", "1", "-m", "x", "--clip", "4", "--from", "1"]).is_err(),
            "a span ends"
        );
        assert!(
            parse(&[
                "reply", "1", "-m", "x", "--clip", "4", "--at", "1", "--from", "1", "--to", "2"
            ])
            .is_err()
        );
        assert!(
            parse(&["reply", "1", "-m", "x", "--spot", "1,2", "--box", "0,0,1,1"]).is_err(),
            "a spot is a point or a box"
        );
        assert!(parse(&["reply", "1", "-m", "x", "--box", "0,0,1"]).is_err());
        assert!(matches!(
            parse(&["status", "Fitting hair sway"]),
            Ok(Cmd::Review(ReviewArgs { action: ReviewCmd::Status { line: Some(line), clear: false }, .. }))
                if line == "Fitting hair sway"
        ));
        assert!(matches!(
            parse(&["status"]),
            Ok(Cmd::Review(ReviewArgs {
                action: ReviewCmd::Status {
                    line: None,
                    clear: false
                },
                ..
            }))
        ));
        assert!(matches!(
            parse(&["status", "--clear"]),
            Ok(Cmd::Review(ReviewArgs {
                action: ReviewCmd::Status {
                    line: None,
                    clear: true
                },
                ..
            }))
        ));
    }

    #[test]
    fn a_person_opens_a_thread_at_a_pose_seen_through_a_camera() {
        let parse = |args: &[&str]| {
            let mut full = vec!["cli", "--session", "1", "review"];
            full.extend_from_slice(args);
            Cli::try_parse_from(full).map(|cli| cli.cmd)
        };
        let file = std::env::temp_dir().join(format!("cl-review-pose-{}.json", std::process::id()));
        std::fs::write(&file, r#"[{"param": "head.x", "value": -0.5}]"#).unwrap();
        let Ok(Cmd::Review(ReviewArgs {
            action:
                ReviewCmd::Open {
                    human: true,
                    pose,
                    place,
                    ..
                },
            ..
        })) = parse(&[
            "open",
            "--model",
            "-m",
            "x",
            "--human",
            "--pose",
            file.to_str().unwrap(),
            "--spot",
            "-10,5",
            "--part",
            "hair/fringe",
            "--camera",
            "-10,120,800",
        ])
        else {
            panic!("a pose, a spot left of the origin with a part, and a camera");
        };
        let posed = thread_pose(pose.as_deref(), true).unwrap();
        std::fs::remove_file(&file).unwrap();
        let posed: Vec<_> = posed.iter().map(|p| (p.param.as_str(), p.value)).collect();
        assert_eq!(posed, [("head.x", -0.5)]);
        assert_eq!(place.spot, Some([-10.0, 5.0]));
        assert_eq!(place.parts, ["hair/fringe".parse::<NodeId>().unwrap()]);
        let camera = place.camera.map(|c| (c.center, c.height));
        assert_eq!(camera, Some(([-10.0, 120.0], 800.0)));
        assert!(
            thread_pose(Some("-"), false).is_err(),
            "stdin holds the message"
        );
        assert!(
            parse(&["reply", "1", "-m", "x", "--pose", "p.json"]).is_err(),
            "a thread keeps the pose it was opened at; a reply has none"
        );
        assert!(matches!(
            parse(&["delete", "3", "--comment", "9"]),
            Ok(Cmd::Review(ReviewArgs {
                action: ReviewCmd::Delete {
                    thread: 3,
                    position: None,
                    comment: Some(9)
                },
                ..
            }))
        ));
        assert!(matches!(
            parse(&["edit", "3", "2", "-m", "x"]),
            Ok(Cmd::Review(ReviewArgs {
                action: ReviewCmd::Edit {
                    thread: 3,
                    position: Some(2),
                    comment: None,
                    ..
                },
                ..
            }))
        ));
        assert!(
            parse(&["edit", "3", "2", "--comment", "9", "-m", "x"]).is_err(),
            "a comment is named by its place or its Id, not both"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_place_keeps_its_camera_and_may_name_parts_alone() {
        let (near, _far) = std::os::unix::net::UnixStream::pair().unwrap();
        let mut stream = transport::Transport::socket(std::io::BufReader::new(near));
        let mut client = Client {
            stream: &mut stream,
            next_id: 1,
        };
        let parse = |args: &[&str]| -> PlaceArgs {
            let mut full = vec!["cli", "--session", "1", "review", "reply", "1", "-m", "x"];
            full.extend_from_slice(args);
            match Cli::try_parse_from(full).unwrap().cmd {
                Cmd::Review(ReviewArgs {
                    action: ReviewCmd::Reply { place, .. },
                    ..
                }) => *place,
                _ => panic!("not a reply"),
            }
        };
        let session = SessionId(1);
        let place = parse(&["--camera", "0,1,2"])
            .place(&mut client, session)
            .unwrap()
            .unwrap()
            .expect("a camera alone is a place");
        assert!(place.moment.is_none() && place.spot.is_none());
        assert_eq!(place.camera.map(|c| c.height), Some(2.0));
        let named = parse(&["--part", "hair"])
            .place(&mut client, session)
            .unwrap()
            .unwrap()
            .expect("a part alone is a place");
        assert!(named.spot.is_none());
        assert_eq!(named.parts, ["hair".parse::<NodeId>().unwrap()]);

        assert!(
            parse(&[])
                .place(&mut client, session)
                .unwrap()
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_saved_image_must_be_what_the_comment_lists() {
        let dir = std::env::temp_dir().join(format!("cl-review-verify-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.png");
        let png = b"\x89PNG\r\n\x1a\nrest";
        std::fs::write(&path, png).unwrap();
        let image = |media_type: &str, byte_length| ReviewImage {
            image: 1,
            media_type: media_type.into(),
            byte_length,
        };
        assert!(verify(&path, &image("image/png", png.len() as u32)).is_ok());
        assert!(verify(&path, &image("image/png", 3)).is_err());
        assert!(verify(&path, &image("image/jpeg", png.len() as u32)).is_err());
        assert!(verify(&dir.join("missing.png"), &image("image/png", 1)).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod picks {
    use super::*;

    fn said(comment: u64, author: ReviewAuthor, delivery: ReviewDelivery) -> ReviewComment {
        ReviewComment {
            comment,
            author,
            body: "x".into(),
            delivery,
            rev: 1,
            images: Vec::new(),
            version: None,
            place: None,
            options: Vec::new(),
        }
    }

    #[test]
    fn a_comment_is_picked_by_its_place_or_as_the_last_unsent() {
        let human = ReviewAuthor::Human {
            id: None,
            name: None,
        };
        let agent = ReviewAuthor::Agent {
            id: "a".into(),
            name: "a".into(),
        };
        let thread = ReviewThread {
            thread: ThreadId(5),
            target: ReviewTarget::Model,
            target_missing: false,
            status: ThreadStatus::Open,
            pose: Vec::new(),
            comments: vec![
                said(11, human.clone(), ReviewDelivery::Delivered),
                said(14, human, ReviewDelivery::Unsent),
                said(20, agent, ReviewDelivery::Delivered),
            ],
            holder: None,
        };
        assert_eq!(pick_comment(&thread, Pick::At(1)), Ok(11));
        assert_eq!(pick_comment(&thread, Pick::At(3)), Ok(20));
        assert_eq!(pick_comment(&thread, Pick::LastUnsent), Ok(14));
        let past = pick_comment(&thread, Pick::At(4)).unwrap_err();
        assert!(past.contains("comments 1 to 3"), "{past}");
        assert!(pick_comment(&thread, Pick::At(0)).is_err());
        let mut sent = thread;
        sent.comments[1].delivery = ReviewDelivery::Sent;
        assert!(pick_comment(&sent, Pick::LastUnsent).is_err());
    }
}

#[cfg(test)]
mod pixels {
    use super::*;

    #[test]
    fn a_pixel_of_a_frame_is_the_world_point_its_camera_shows() {
        let camera = Camera {
            center: [10.0, 900.0],
            height: 400.0,
        };
        assert_eq!(world_of(camera, [512, 512], [256.0, 256.0]), [10.0, 900.0]);
        assert_eq!(world_of(camera, [512, 512], [0.0, 0.0]), [-190.0, 1100.0]);
        assert_eq!(
            world_of(camera, [1024, 512], [1024.0, 512.0]),
            [410.0, 700.0]
        );
    }
}

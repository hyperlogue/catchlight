//! `round prepare`, `round present` and `round show`: a round in two
//! commands. A round is a saved version, the review clips written for it,
//! its checks and the replies pointing at it; each command prints every
//! step it takes.

use std::fmt::Write as _;
use std::path::Path;

use serde_json::Value;

use super::*;

#[derive(Subcommand)]
pub enum RoundCmd {
    /// Save the model as the round's version and write its clips: in the
    /// first round the standard clips and the use clip; later, a replay of
    /// every clip of the round last presented, each from its latest replay,
    /// sound kept. Then run every check over them, kept beside the version
    /// for the person's round card, and with `--sheets` draw a review sheet
    /// of each clip at the clip library's moments. Run again before
    /// presenting, it saves a new version, moves the round's clips to it,
    /// and marks the version it replaces automatic, out of the person's
    /// list.
    Prepare {
        /// A short name, such as "Round 2".
        #[arg(short, long)]
        label: String,
        /// One line on what changed, the round card's summary.
        #[arg(short = 'm', long = "summary")]
        summary: String,
        /// A line the character says, for the first round's use clip.
        #[arg(long, value_name = "FILE.wav")]
        sound: Option<PathBuf>,
        /// Draw each clip's review sheet here as `<name>-<id>.png`, and the
        /// checks' as `checks.png`.
        #[arg(long, value_name = "DIR")]
        sheets: Option<PathBuf>,
    },
    /// Present the round prepared: its comment on the model, pointing at
    /// its version; a reply on each thread named, pointing at the version
    /// beside the one the person commented on, at the replay of the clip
    /// and moment they commented on; and the status line. Repeating it
    /// writes nothing new.
    Present {
        /// What changed and what to look at.
        #[arg(short, long)]
        message: String,
        /// A reply, as `THREAD=TEXT`; repeatable.
        #[arg(long = "reply", value_name = "THREAD=TEXT", value_parser = parse_reply)]
        replies: Vec<(u64, String)>,
    },
    /// The round in preparation, or the one presented last: its version,
    /// clips and checks, and the open threads with no reply yet.
    Show,
}

fn parse_reply(text: &str) -> std::result::Result<(u64, String), String> {
    let shape = || format!("{text:?} is not THREAD=TEXT, such as 4=\"Both lines closed\"");
    let (thread, said) = text.split_once('=').ok_or_else(shape)?;
    let thread = thread.trim().parse().map_err(|_| shape())?;
    if said.trim().is_empty() {
        return Err(shape());
    }
    Ok((thread, said.to_owned()))
}

/// What the rounds are made of, as the editor holds it.
pub struct Rounds {
    versions: Vec<VersionInfo>,
    clips: Vec<ReviewClipInfo>,
    review: Review,
}

const fn human(author: &ReviewAuthor) -> bool {
    matches!(author, ReviewAuthor::Human { .. })
}

impl Rounds {
    pub fn read(client: &mut review::Client<'_>, session: SessionId) -> Result<Self> {
        let versions = match ok(client.send(Command::VersionList { session })?)? {
            ResponseBody::Versions { versions, .. } => versions,
            other => bail!("version_list answered {other:?}"),
        };
        let clips = clip_ref::list(session, &mut |command| client.send(command))?;
        let review = match ok(client.send(Command::ReviewGet { session })?)? {
            ResponseBody::Review { review } => review,
            other => bail!("review_get answered {other:?}"),
        };
        Ok(Self {
            versions,
            clips,
            review,
        })
    }

    fn version(&self, version: u64) -> Option<&VersionInfo> {
        self.versions.iter().find(|v| v.version == version)
    }

    fn clips_of(&self, version: u64) -> Vec<&ReviewClipInfo> {
        self.clips
            .iter()
            .filter(|c| c.version == Some(version))
            .collect()
    }

    /// An agent's comment points at it: it has been shown the person.
    fn pointed(&self, version: u64) -> bool {
        self.review
            .threads
            .iter()
            .flat_map(|t| &t.comments)
            .any(|c| !human(&c.author) && c.version == Some(version))
    }

    /// The newest version presented with clips.
    fn presented(&self) -> Option<u64> {
        self.versions
            .iter()
            .map(|v| v.version)
            .filter(|&v| self.pointed(v) && !self.clips_of(v).is_empty())
            .max()
    }

    /// An agent's rounds saved since the last presented, with clips, which
    /// nothing points at yet, oldest first.
    fn preparing(&self) -> Vec<u64> {
        let after = self.presented().unwrap_or(0);
        self.versions
            .iter()
            .filter(|v| v.version > after && !v.automatic && !human(&v.author))
            .map(|v| v.version)
            .filter(|&v| !self.pointed(v) && !self.clips_of(v).is_empty())
            .collect()
    }

    /// The round in preparation, else the one presented last; and whether
    /// it was presented.
    pub fn current(&self) -> Option<(u64, bool)> {
        match self.preparing().last() {
            Some(&version) => Some((version, false)),
            None => self.presented().map(|version| (version, true)),
        }
    }

    pub fn thread(&self, thread: ThreadId) -> Option<&ReviewThread> {
        self.review.threads.iter().find(|t| t.thread == thread)
    }

    fn clip(&self, clip: u64) -> Option<&ReviewClipInfo> {
        self.clips.iter().find(|c| c.clip == clip)
    }

    /// The first clip `clip` replays, through its replays' replays.
    fn origin(&self, mut clip: u64) -> u64 {
        for _ in 0..self.clips.len() {
            match self.clip(clip).and_then(|c| c.replays) {
                Some(replayed) if self.clip(replayed.clip).is_some() => clip = replayed.clip,
                _ => break,
            }
        }
        clip
    }

    /// The clip written for `version` that plays `clip` again.
    fn replay_of(&self, clip: u64, version: u64) -> Option<&ReviewClipInfo> {
        let origin = self.origin(clip);
        self.clips_of(version)
            .into_iter()
            .find(|c| self.origin(c.clip) == origin)
    }

    /// Where a reply on `thread` for `version` points: the replay of the
    /// clip and moment the person last commented on, and the version they
    /// saw it on to compare with.
    pub fn reply_place(&self, thread: &ReviewThread, version: u64) -> Option<ReviewPlace> {
        let said = thread
            .comments
            .iter()
            .rev()
            .find(|c| human(&c.author) && c.delivery != ReviewDelivery::Unsent)?;
        let seen = said.place.as_ref();
        let moment = seen.and_then(|p| p.moment);
        let compare = said
            .version
            .or_else(|| self.clip(moment?.clip)?.version)
            .filter(|seen| *seen != version);
        let moment = moment.map(|m| match self.replay_of(m.clip, version) {
            Some(replay) => ClipMoment {
                clip: replay.clip,
                revision: replay.revision,
                ..m
            },
            None => m,
        });
        (moment.is_some() || compare.is_some()).then(|| ReviewPlace {
            moment,
            camera: None,
            spot: seen.and_then(|p| p.spot.clone()),
            parts: Vec::new(),
            compare,
            nudge: None,
        })
    }

    /// Open threads whose last word is the person's.
    fn waiting(&self) -> Vec<&ReviewThread> {
        self.review
            .threads
            .iter()
            .filter(|t| t.status == ThreadStatus::Open)
            .filter(|t| {
                t.comments
                    .last()
                    .is_some_and(|c| human(&c.author) && c.delivery != ReviewDelivery::Unsent)
            })
            .collect()
    }
}

fn ok(reply: Reply) -> Result<ResponseBody> {
    match reply {
        Reply::Ok { body, .. } => Ok(body),
        Reply::Err { code, message, .. } => bail!("[{}] {message}", code_name(code)),
        Reply::Event(_) => bail!("an event in place of a reply"),
    }
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}

fn named(version: Option<&VersionInfo>, number: u64) -> String {
    match version.and_then(|v| v.label.as_deref()) {
        Some(label) => format!("version {number} \"{label}\""),
        None => format!("version {number}"),
    }
}

fn describe_place(place: Option<&ReviewPlace>, rounds: &Rounds) -> String {
    let mut out = String::new();
    let Some(place) = place else {
        return out;
    };
    if let Some(m) = place.moment {
        let what = rounds
            .clip(m.clip)
            .and_then(|c| c.name.clone())
            .map_or_else(
                || format!("clip {}", m.clip),
                |n| format!("clip {} ({n})", m.clip),
            );
        let _ = match m.to {
            Some(to) => write!(out, " at {what} {:.2}-{to:.2} s", m.from),
            None => write!(out, " at {what} {:.2} s", m.from),
        };
    }
    if let Some(compare) = place.compare {
        let _ = write!(out, ", beside version {compare}");
    }
    out
}

fn clip_line(clip: &MadeClip) -> String {
    let mut line = format!(
        "clip {}  {}  \"{}\"  {:.1} s",
        clip.clip.unwrap_or_default(),
        clip.name,
        clip.title,
        clip.length as f32 * clip.timestep
    );
    if clip.sound {
        line.push_str(", with its sound");
    }
    if let Some(replays) = clip.replays {
        let _ = write!(line, ", replays clip {}", replays.clip);
    }
    line
}

/// The pixels a sheet of all its cells may hold, so an image reader that
/// shrinks a larger picture keeps a lash line.
const SHEET_PIXELS: f32 = 1_500_000.0;
/// No cell is drawn smaller on its longer side.
const SMALLEST_CELL: f32 = 256.0;

/// `cell` scaled down so `count` of them fill about [`SHEET_PIXELS`].
fn fitted(cell: [u32; 2], count: usize) -> [u32; 2] {
    let [w, h] = cell.map(|side| side.max(1) as f32);
    let by_area = (SHEET_PIXELS / (count.max(1) as f32 * w * h)).sqrt();
    let scale = by_area.max(SMALLEST_CELL / w.max(h)).min(1.0);
    [(w * scale).round() as u32, (h * scale).round() as u32]
}

/// Draws `clip`'s review sheet at its marks, or six frames over it.
fn sheet(
    client: &mut review::Client<'_>,
    session: SessionId,
    version: u64,
    clip: &MadeClip,
    dir: &Path,
) -> Result<String> {
    let id = clip.clip.unwrap_or_default();
    let times: Vec<f32> = clip.marks.iter().take(64).map(|m| m.time).collect();
    let frames = if times.len() > 1 {
        ClipFrames::Times { times }
    } else {
        ClipFrames::Span {
            from: None,
            to: None,
            count: 6,
        }
    };
    let cells = match &frames {
        ClipFrames::Times { times } => times.len(),
        _ => 6,
    };
    let out = dir.join(format!("{}-{id}.png", clip.name));
    let out = out
        .to_str()
        .ok_or_else(|| anyhow!("{}: not a UTF-8 path", out.display()))?
        .to_owned();
    let command = Command::ClipRender {
        session,
        clip: Some(id),
        animation: None,
        frames,
        version: Some(version),
        revision: None,
        camera: None,
        size: Some(fitted(clip.cell, cells)),
        columns: None,
        transparent: false,
        clip_revision: None,
        focus: None,
        still: false,
        labels: true,
        beside: None,
        keep: None,
    };
    let reply = client.send_with(command, "out", Value::String(absolute(&out)?))?;
    if let ResponseBody::ClipRender { render } = ok(reply)? {
        renders::remember(session, id, &render);
    }
    Ok(out)
}

pub fn run(cli: &Cli, action: &RoundCmd, stream: &mut transport::Transport) -> Result<i32> {
    let session = resolve_session(cli)?;
    let who = review::agent(std::env::var("CATCHLIGHT_AGENT").ok().as_deref());
    let author = ReviewAuthor::Agent {
        id: who.id.clone(),
        name: who.name.clone(),
    };
    match action {
        RoundCmd::Prepare {
            label,
            summary,
            sound,
            sheets,
        } => prepare(cli, stream, session, &author, label, summary, sound, sheets),
        RoundCmd::Present { message, replies } => {
            let mut client = review::Client::new(stream);
            present(&mut client, session, &who, &author, message, replies)
        }
        RoundCmd::Show => show(&mut review::Client::new(stream), session),
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "the command's flags and what it acts as"
)]
fn prepare(
    cli: &Cli,
    stream: &mut transport::Transport,
    session: SessionId,
    author: &ReviewAuthor,
    label: &str,
    summary: &str,
    sound: &Option<PathBuf>,
    sheets: &Option<PathBuf>,
) -> Result<i32> {
    let mut client = review::Client::new(stream);
    let rounds = Rounds::read(&mut client, session)?;
    let presented = rounds.presented();
    let preparing = rounds.preparing();
    let saved = match ok(client.send(Command::VersionSave {
        session,
        label: Some(label.to_owned()),
        summary: Some(summary.to_owned()),
        author: author.clone(),
        key: None,
    })?)? {
        ResponseBody::Version { version } => version.version,
        other => bail!("version_save answered {other:?}"),
    };
    println!("saved version {saved} \"{label}\"");

    let mut made: Vec<MadeClip> = Vec::new();
    let moving: Vec<u64> = preparing
        .iter()
        .flat_map(|&v| rounds.clips_of(v))
        .map(|c| c.clip)
        .collect();
    if !moving.is_empty() {
        if let ResponseBody::ReviewClipsMade { clips, .. } =
            ok(client.send(Command::ReviewClipMove {
                session,
                clips: moving,
                version: saved,
            })?)?
        {
            println!(
                "moved {} clip(s) of the round not yet presented to version {saved}",
                clips.len()
            );
            made.extend(clips);
        }
        if sound.is_some() {
            println!("the use clip keeps the sound it was first written with");
        }
    }
    let mut recipes: Vec<(ClipRecipe, Option<&PathBuf>)> = Vec::new();
    match presented {
        Some(last) => {
            let clips = rounds.clips_of(last).iter().map(|c| c.clip).collect();
            recipes.push((
                ClipRecipe::Replay {
                    clips,
                    commented: false,
                    all: false,
                },
                None,
            ));
        }
        None if made.is_empty() => {
            recipes.push((ClipRecipe::Standard { only: Vec::new() }, None));
            recipes.push((ClipRecipe::Use { seconds: None }, sound.as_ref()));
        }
        None => {}
    }
    for (recipe, sound) in recipes {
        let replay = matches!(recipe, ClipRecipe::Replay { .. });
        let command = Command::ReviewClipMake {
            session,
            recipe,
            author: author.clone(),
            version: Some(saved),
            dry_run: false,
        };
        let reply = match sound {
            Some(path) => client.send_with(command, "files", clips::files("sound", path)?)?,
            None => client.send(command)?,
        };
        if let ResponseBody::ReviewClipsMade { clips, skipped } = ok(reply)? {
            if let (true, Some(last)) = (replay && !clips.is_empty(), presented) {
                println!(
                    "replayed {} clip(s) of version {last}, the round presented last",
                    clips.len()
                );
            }
            made.extend(clips);
            for skip in skipped.iter().filter(|_| !replay) {
                println!("skipped {}: {}", skip.name, skip.why);
            }
        }
    }
    for &version in &preparing {
        ok(client.send(Command::VersionSupersede { session, version })?)?;
        println!("version {version} was not presented: now automatic, out of the person's list");
    }

    println!("the round's clips, for version {saved}:");
    if let Some(dir) = sheets {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    for clip in &made {
        println!("  {}", clip_line(clip));
        if let Some(dir) = sheets {
            let out = sheet(&mut client, session, saved, clip, dir)?;
            println!("    sheet: {out}");
        }
    }

    let mut siblings = serde_json::Map::new();
    if let Some(dir) = sheets {
        let out = dir.join("checks.png");
        let out = out.to_str().ok_or_else(|| anyhow!("not a UTF-8 path"))?;
        siblings.insert("out".into(), Value::String(absolute(out)?));
    }
    let check = Command::CheckAll {
        session,
        version: Some(saved),
        clips: Vec::new(),
        animations: Vec::new(),
        image: false,
        rect: None,
        sheet: sheets.is_some(),
    };
    let timed = timing::begin(cli, stream, session, "check all");
    let reply = stream.call(Request::new(1, check), siblings);
    timed.end(stream, matches!(reply, Ok(Reply::Ok { .. })))?;
    let body = ok(reply?)?;
    print!("{}", checks::describe(&body).unwrap_or_default());
    if let Some(dir) = sheets {
        println!("  sheet: {}", dir.join("checks.png").display());
    }
    println!("next: open every sheet, fix what they show and prepare again, or `round present`");
    Ok(0)
}

fn present(
    client: &mut review::Client<'_>,
    session: SessionId,
    who: &ReviewIdentity,
    author: &ReviewAuthor,
    message: &str,
    replies: &[(u64, String)],
) -> Result<i32> {
    let rounds = Rounds::read(client, session)?;
    let Some((version, _)) = rounds.current() else {
        bail!("no round to present: run `round prepare` first");
    };
    let label = rounds.version(version).and_then(|v| v.label.clone());
    let opened = ok(client.send(Command::ReviewThreadAdd {
        session,
        target: ReviewTarget::Model,
        author: author.clone(),
        body: message.to_owned(),
        pose: Vec::new(),
        images: Vec::new(),
        key: Some(format!("round-v{version}")),
        version: Some(version),
        place: None,
        options: Vec::new(),
    })?)?;
    if let ResponseBody::ReviewThread { thread } = opened {
        println!(
            "the round's comment is thread {}, pointing at {}",
            thread.thread.0,
            named(rounds.version(version), version)
        );
    }
    for (id, text) in replies {
        let thread = rounds
            .review
            .threads
            .iter()
            .find(|t| t.thread.0 == *id)
            .ok_or_else(|| anyhow!("no thread {id}; `round show` lists those waiting"))?;
        let place = rounds.reply_place(thread, version);
        ok(client.send(Command::ReviewCommentAdd {
            session,
            thread: ThreadId(*id),
            author: author.clone(),
            body: text.clone(),
            images: Vec::new(),
            key: Some(format!("round-v{version}-t{id}")),
            version: Some(version),
            place: place.clone(),
            options: Vec::new(),
        })?)?;
        println!(
            "replied on thread {id}, pointing at version {version}{}",
            describe_place(place.as_ref(), &rounds)
        );
    }
    let status = format!("{} ready", label.as_deref().unwrap_or("Round"));
    ok(client.send(Command::ReviewStatus {
        session,
        agent: who.clone(),
        activity: Some(status.clone()),
    })?)?;
    println!("status: {status}");
    for thread in rounds.waiting() {
        if !replies.iter().any(|(id, _)| *id == thread.thread.0) {
            let said = thread.comments.last().map_or("", |c| first_line(&c.body));
            println!("no reply yet on thread {}: \"{said}\"", thread.thread.0);
        }
    }
    Ok(0)
}

fn show(client: &mut review::Client<'_>, session: SessionId) -> Result<i32> {
    let rounds = Rounds::read(client, session)?;
    let Some((version, presented)) = rounds.current() else {
        println!("no round yet: `round prepare -l \"Round 1\" -m <summary>` makes one");
        return Ok(0);
    };
    let info = rounds.version(version);
    println!(
        "{}, {}",
        named(info, version),
        if presented {
            "presented"
        } else {
            "in preparation, not presented yet"
        }
    );
    if let Some(summary) = info.and_then(|v| v.summary.as_deref()) {
        println!("  {summary}");
    }
    println!("clips:");
    for clip in rounds.clips_of(version) {
        let mut line = format!(
            "  clip {}  {}  \"{}\"",
            clip.clip,
            clip.name.as_deref().unwrap_or("-"),
            clip.title
        );
        if let Some(replays) = clip.replays {
            let _ = write!(line, ", replays clip {}", replays.clip);
        }
        println!("{line}");
    }
    match ok(client.send(Command::CheckGet { session, version })?)? {
        ResponseBody::CheckRun { run: Some(run), .. } => println!("checks: {}", run.line),
        _ => println!("checks: not run; `check all --version {version}`"),
    }
    let waiting = rounds.waiting();
    if waiting.is_empty() {
        println!("no open thread waits for a reply");
    } else {
        println!("waiting for a reply:");
    }
    for thread in waiting {
        let said = thread.comments.last().map_or("", |c| first_line(&c.body));
        let place = rounds.reply_place(thread, version);
        println!(
            "  thread {}: \"{said}\"; a reply points{}",
            thread.thread.0,
            if place.is_some() {
                describe_place(place.as_ref(), &rounds)
            } else {
                format!(" at version {version}")
            }
        );
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent() -> ReviewAuthor {
        ReviewAuthor::Agent {
            id: "claude:s1".into(),
            name: "claude".into(),
        }
    }

    fn person() -> ReviewAuthor {
        ReviewAuthor::Human {
            id: None,
            name: None,
        }
    }

    fn version(version: u64, automatic: bool) -> VersionInfo {
        VersionInfo {
            version,
            label: Some(format!("v{version}")),
            summary: None,
            author: agent(),
            time: 0,
            rev: 0,
            byte_length: 0,
            sha256: String::new(),
            automatic,
        }
    }

    fn clip(clip: u64, version: u64, replays: Option<u64>) -> ReviewClipInfo {
        ReviewClipInfo {
            clip,
            title: format!("clip {clip}"),
            revision: 1,
            timestep: 1.0 / 60.0,
            length: 60,
            lanes: Vec::new(),
            camera: Vec::new(),
            sound: None,
            author: agent(),
            version: Some(version),
            note: None,
            replays: replays.map(|clip| ClipReplay { clip, revision: 1 }),
            name: Some("head".into()),
        }
    }

    fn comment(
        comment: u64,
        author: ReviewAuthor,
        version: Option<u64>,
        place: Option<ReviewPlace>,
    ) -> ReviewComment {
        ReviewComment {
            comment,
            author,
            body: format!("comment {comment}"),
            delivery: ReviewDelivery::Delivered,
            rev: 0,
            images: Vec::new(),
            version,
            place,
            options: Vec::new(),
        }
    }

    fn thread(thread: u64, comments: Vec<ReviewComment>) -> ReviewThread {
        ReviewThread {
            thread: ThreadId(thread),
            target: ReviewTarget::Model,
            target_missing: false,
            status: ThreadStatus::Open,
            pose: Vec::new(),
            comments,
            holder: None,
        }
    }

    #[test]
    fn a_reply_points_at_the_replay_of_the_moment_beside_the_version_seen() {
        let moment = ReviewPlace {
            moment: Some(ClipMoment {
                clip: 1,
                revision: 1,
                from: 1.4,
                to: None,
            }),
            camera: None,
            spot: None,
            parts: Vec::new(),
            compare: None,
            nudge: None,
        };
        let rounds = Rounds {
            versions: vec![version(1, false), version(2, true), version(3, false)],
            clips: vec![clip(1, 1, None), clip(2, 3, Some(1))],
            review: Review {
                threads: vec![
                    thread(1, vec![comment(1, agent(), Some(1), None)]),
                    thread(2, vec![comment(2, person(), None, Some(moment))]),
                ],
                agents: Vec::new(),
                kept: Kept::default(),
                kept_problem: None,
            },
        };
        assert_eq!(rounds.presented(), Some(1));
        assert_eq!(rounds.preparing(), [3], "an automatic version is no round");
        assert_eq!(rounds.current(), Some((3, false)));
        let place = rounds
            .reply_place(&rounds.review.threads[1], 3)
            .expect("a place");
        let at = place.moment.unwrap();
        assert_eq!(
            (at.clip, at.from),
            (2, 1.4),
            "the replay, at the same moment"
        );
        assert_eq!(place.compare, Some(1), "beside the clip's version");
        assert_eq!(rounds.waiting().len(), 1);
    }

    #[test]
    fn a_sheet_stays_near_a_megapixel_and_its_cells_legible() {
        assert_eq!(fitted([768, 768], 2), [768, 768]);
        let [w, h] = fitted([768, 768], 9);
        assert!((w * h * 9) as f32 <= SHEET_PIXELS * 1.01, "{w}x{h}");
        assert_eq!(fitted([768, 768], 64), [256, 256]);
    }

    #[test]
    fn a_reply_is_thread_equals_text() {
        assert_eq!(parse_reply("4=Both closed"), Ok((4, "Both closed".into())));
        assert!(parse_reply("four=x").is_err());
        assert!(parse_reply("4=").is_err());
    }
}

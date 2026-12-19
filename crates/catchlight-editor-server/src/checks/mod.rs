//! Checks an agent runs on its own work before a person sees it: the rest
//! pose against the drawing, gaps and tears over every frame, and unsteady
//! motion. Frames are drawn on the CPU, on every core at once; only the rest
//! pose and review sheets use the renderer.

mod motion;
mod play;
mod poses;
pub mod rest;
mod seams;
mod sheet;
#[cfg(test)]
mod tests;
mod tuning;

use std::collections::HashSet;

use catchlight_core::{Model, ModelNodeKind, NodeId, NodeIdx, Puppet, Vec2};
use catchlight_editor_protocol::*;
use catchlight_extension_animations::{Animations, Clip};
use catchlight_player::{ClipSeek, Coverage, Paint, Raster, drawn_bounds, read_wav};

use crate::editor::{Attachments, lock};
use crate::session::Captured;
use crate::{Editor, EditorError, Payload};

use poses::StandardPose;
pub use tuning::Tuning;

/// One alpha value per this many texels each way, as a mip level keeps:
/// finer than any crack a person sees at the size a frame is checked at.
const DETAIL: u32 = 1;
/// The most problems a check lists; the counts include the rest.
const MAX_PROBLEMS: usize = 24;

fn bad(why: impl Into<String>) -> EditorError {
    EditorError::BadRequest(why.into())
}

/// Where [`Command::CheckAll`] keeps what it found for `version`.
fn kept_name(version: u64) -> String {
    format!("versions/checks/{version}.json")
}

/// A model to check and how big its character is.
pub struct Subject {
    pub model: Model,
    pub paint: Paint,
    /// The rest pose's drawn box.
    pub rest_min: Vec2,
    pub rest_max: Vec2,
    /// Node Ids by puppet slot.
    names: Vec<Option<NodeId>>,
    /// By puppet slot: a motion response moves the part, as it does hair,
    /// so it may part from what it lay against.
    free: Vec<bool>,
    /// By puppet slot: the arm, 0 left or 1 right, whose shoulder swing
    /// carries the part.
    arms: Vec<Option<u8>>,
    pub tuning: Tuning,
}

impl Subject {
    fn new(model: Model) -> Result<Self, EditorError> {
        let mut puppet = Puppet::new(&model);
        puppet.set_motion_responses_enabled(false);
        puppet.tick(&model, 0.0);
        let bounds =
            drawn_bounds(&model, &puppet).ok_or_else(|| bad("the model draws nothing to check"))?;
        let names: Vec<Option<NodeId>> = (0..puppet.len())
            .map(|slot| puppet.node_id(NodeIdx(slot as u32)).cloned())
            .collect();
        let free = free_slots(&model, &names);
        let paint = Paint::new(&model, DETAIL);
        let mut subject = Self {
            model,
            paint,
            rest_min: bounds.min,
            rest_max: bounds.max,
            names,
            free,
            arms: Vec::new(),
            tuning: Tuning::default(),
        };
        subject.arms = arm_slots(&subject.model, subject.names.len(), subject.unit());
        Ok(subject)
    }

    /// The arm whose shoulder swing carries the part in `slot`, if any.
    pub fn arm(&self, slot: u32) -> Option<u8> {
        self.arms.get(slot as usize).copied().flatten()
    }

    /// Whether a motion response moves the part in `slot`.
    pub fn free(&self, slot: u32) -> bool {
        self.free.get(slot as usize).copied().unwrap_or(false)
    }

    /// The character's height in thousandths: about a pixel when a person
    /// sees the whole character on screen.
    pub fn unit(&self) -> f32 {
        ((self.rest_max - self.rest_min).max_element() / 1000.0).max(1e-3)
    }

    pub fn names(&self, slots: &[u32]) -> Vec<NodeId> {
        slots
            .iter()
            .filter_map(|&slot| self.names.get(slot as usize).cloned().flatten())
            .collect()
    }

    pub fn rest_puppet(&self) -> Puppet {
        let mut puppet = Puppet::new(&self.model);
        StandardPose::rest().pose(&self.model, &mut puppet);
        puppet
    }
}

/// By slot: a node a motion response's output drives, or one under it.
fn free_slots(model: &Model, names: &[Option<NodeId>]) -> Vec<bool> {
    let mut driven: HashSet<NodeId> = HashSet::new();
    for id in model.nodes_in_order() {
        if let Some(node) = model.node(&id)
            && let ModelNodeKind::MotionResponse(response) = &node.kind
            && let Some(param) = &response.output_param
        {
            driven.extend(model.bindings_of_param(param).map(|b| b.node().clone()));
        }
    }
    names
        .iter()
        .map(|id| {
            let mut at = id.as_ref();
            while let Some(id) = at {
                if driven.contains(id) {
                    return true;
                }
                at = model.node(id).and_then(|node| node.parent());
            }
            false
        })
        .collect()
}

/// By puppet slot, the arm whose shoulder swing carries the part: moves
/// some point of it at least [`CARRIED`] at either end, as it moves the
/// upper arm's elbow end, the forearm and the hand, and not the torso the
/// arm hangs beside.
fn arm_slots(model: &Model, slots: usize, unit: f32) -> Vec<Option<u8>> {
    const SAMPLES: usize = 16;
    let posed = |pose: &StandardPose| {
        let mut puppet = Puppet::new(model);
        pose.pose(model, &mut puppet);
        catchlight_player::part_points(model, &puppet, SAMPLES)
    };
    let was = posed(&StandardPose::rest());
    let mut arms = vec![None; slots];
    for (arm, control) in [(0, "shoulder_left_swing"), (1, "shoulder_right_swing")] {
        for value in [-1.0, 1.0] {
            for part in posed(&StandardPose::of_controls(&[(control, value)])) {
                let Some(before) = was.iter().find(|w| w.slot == part.slot) else {
                    continue;
                };
                let carried = part
                    .points
                    .iter()
                    .zip(&before.points)
                    .any(|(now, then)| now.distance(*then) >= CARRIED * unit);
                if carried && let Some(slot) = arms.get_mut(part.slot as usize) {
                    *slot = Some(arm);
                }
            }
        }
    }
    arms
}

/// How far, in thousandths of the character's height, a shoulder swing at
/// its end moves a point of a part it carries.
const CARRIED: f32 = 10.0;

/// A clip, or the standard poses, a check plays a model through.
pub enum Played {
    Clip {
        source: CheckSource,
        /// What a person calls it: a review clip's title, an animation's name.
        title: String,
        seek: Box<ClipSeek>,
        /// Frames after the clip's own, held on its last values.
        held: u32,
    },
    Poses(Vec<StandardPose>),
}

impl Played {
    pub fn source(&self) -> CheckSource {
        match self {
            Self::Clip { source, .. } => source.clone(),
            Self::Poses(_) => CheckSource::Poses,
        }
    }

    /// The frames the clip itself has, before any held on.
    pub fn own_len(&self) -> u32 {
        match self {
            Self::Clip { seek, held, .. } => seek.clip().length - held,
            Self::Poses(poses) => poses.len() as u32,
        }
    }

    pub fn time(&self, frame: u32) -> Option<f32> {
        match self {
            Self::Clip { seek, .. } => Some(seek.time_of(frame)),
            Self::Poses(_) => None,
        }
    }

    pub const fn timestep(&self) -> f32 {
        match self {
            Self::Clip { seek, .. } => seek.clip().timestep,
            Self::Poses(_) => 0.0,
        }
    }

    pub fn pose(&self, frame: u32) -> Option<&StandardPose> {
        match self {
            Self::Clip { .. } => None,
            Self::Poses(poses) => poses.get(frame as usize),
        }
    }

    /// The puppet at `frame`.
    pub fn puppet(&mut self, model: &Model, frame: u32) -> Puppet {
        match self {
            Self::Clip { seek, .. } => seek.seek(model, frame).clone(),
            Self::Poses(poses) => {
                let mut puppet = Puppet::new(model);
                if let Some(pose) = poses.get(frame as usize) {
                    pose.pose(model, &mut puppet);
                }
                puppet
            }
        }
    }
}

/// What a check found at one frame, before it is told as a [`CheckProblem`].
#[derive(Debug, Clone)]
pub struct Finding {
    pub kind: CheckProblemKind,
    pub level: CheckLevel,
    /// Without the time or pose, which [`told`] adds.
    pub line: String,
    pub parts: Vec<NodeId>,
    pub min: Vec2,
    pub max: Vec2,
    pub size: f32,
    /// Which run and frame it is worst at; `None` for the rest pose.
    pub at: Option<(usize, u32)>,
    pub first: u32,
    pub last: u32,
}

/// `finding` as the wire tells it.
fn told(finding: &Finding, runs: &[Played]) -> CheckProblem {
    let mut problem = CheckProblem {
        kind: finding.kind,
        level: finding.level,
        line: finding.line.clone(),
        source: None,
        time: None,
        span: None,
        controls: Vec::new(),
        params: Vec::new(),
        parts: finding.parts.clone(),
        min: finding.min.into(),
        max: finding.max.into(),
        size: finding.size,
    };
    let Some((run, frame)) = finding.at else {
        return problem;
    };
    let played = &runs[run];
    problem.source = Some(played.source());
    if let Played::Clip { source, title, .. } = played {
        let named = match source {
            CheckSource::Clip { clip, .. } => format!("review clip {clip} {title:?}"),
            _ => format!("animation {title:?}"),
        };
        problem.line = format!("{}, in {named}", problem.line);
    }
    if let Some(time) = played.time(frame) {
        problem.time = Some(time);
        let (first, last) = (played.time(finding.first), played.time(finding.last));
        if let (Some(first), Some(last)) = (first, last)
            && finding.first != finding.last
        {
            problem.span = Some([first, last]);
            problem.line = format!("{}, {first:.2} s to {last:.2} s", problem.line);
        } else {
            problem.line = format!("{}, at {time:.2} s", problem.line);
        }
    }
    if let Some(pose) = played.pose(frame) {
        problem.controls.clone_from(&pose.controls);
        problem.params.clone_from(&pose.params);
        problem.line = format!("{}, at {}", problem.line, pose.label());
    }
    problem
}

fn worst(levels: impl IntoIterator<Item = CheckLevel>) -> CheckLevel {
    levels.into_iter().max().unwrap_or(CheckLevel::Pass)
}

fn ordered(mut findings: Vec<Finding>) -> Vec<Finding> {
    findings.sort_by(|a, b| b.level.cmp(&a.level).then(b.size.total_cmp(&a.size)));
    findings
}

/// The rest-check line of a run, as the round card shows it.
fn summary(rest: Option<&RestCheck>, seams: &SeamsCheck, motion: Option<&MotionCheck>) -> String {
    let flag = |level: CheckLevel| match level {
        CheckLevel::Pass => String::new(),
        CheckLevel::Warn => " warn".to_owned(),
        CheckLevel::Fail => " fail".to_owned(),
    };
    let mut parts = Vec::new();
    if let Some(rest) = rest {
        let face = rest
            .regions
            .iter()
            .find(|r| r.name == "face")
            .map_or_else(String::new, |face| format!(" (face {:.1} %)", face.differs));
        parts.push(format!(
            "rest {:.1} %{face}{}",
            rest.differs,
            flag(rest.level)
        ));
    }
    let found = seams.gaps + seams.tears + seams.detached;
    parts.push(format!("seams {found}{}", flag(seams.level)));
    if let Some(motion) = motion {
        let found = motion.jitters + motion.unsettled + motion.jumps;
        parts.push(format!("motion {found}{}", flag(motion.level)));
    }
    parts.join(", ")
}

/// Seams over `seam_runs`, whose first is the standard poses and the rest
/// the clips of `motion_runs` without their held frames, and motion over
/// `motion_runs`: each clip played once, every frame drawn once for both.
fn together(
    subject: &Subject,
    reference: &seams::Reference,
    seam_runs: &mut [Played],
    motion_runs: &mut [Played],
) -> (SeamsCheck, Vec<Finding>, Option<MotionCheck>, Vec<Finding>) {
    let looking = seams::Looking::new(subject, reference);
    let looked = seam_runs.len();
    let mut clips = motion_runs.iter_mut();
    let mut playing = Vec::with_capacity(looked + clips.len());
    for (at, played) in seam_runs.iter_mut().enumerate() {
        // A clip's seams are looked for as its motion is followed.
        playing.push(match at.checked_sub(1).and_then(|_| clips.next()) {
            Some(clip) => play::Run {
                played: clip,
                look: true,
                follow: true,
            },
            None => play::Run {
                played,
                look: true,
                follow: false,
            },
        });
    }
    playing.extend(clips.map(|played| play::Run {
        played,
        look: false,
        follow: true,
    }));
    let follows: Vec<bool> = playing.iter().map(|run| run.follow).collect();
    let shown = play::play(subject, Some(&looking), playing);
    let mut seen = Vec::with_capacity(looked);
    let mut followed = Vec::new();
    for ((at, run), follow) in shown.into_iter().enumerate().zip(follows) {
        if at < looked {
            seen.push(run.seen);
        }
        if follow {
            followed.push(run.followed);
        }
    }
    let (seams, seam_findings) = seams::judge(&looking, seam_runs, seen);
    if motion_runs.is_empty() {
        return (seams, seam_findings, None, Vec::new());
    }
    let (motion, motion_findings) = motion::judge(subject, motion_runs, followed);
    (seams, seam_findings, Some(motion), motion_findings)
}

/// What one command asks the checks.
struct Ask {
    session: SessionId,
    version: Option<u64>,
    sheet: bool,
}

impl Editor {
    pub(crate) fn check(
        &self,
        command: Command,
        attachments: &mut Attachments,
        payload: &mut Option<Payload>,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        match command {
            Command::CheckRest {
                session,
                version,
                image,
                rect,
                sheet,
            } => {
                let ask = Ask {
                    session,
                    version,
                    sheet,
                };
                let (subject, rev) = self.subject(&ask)?;
                let drawing = self.drawing(session, image, rect, attachments)?;
                let drawing = drawing.map_err(bad)?;
                let (check, _, picture) = self.check_rest(session, &subject, &drawing, sheet)?;
                if let Some(png) = picture {
                    *payload = Some(png_payload(png));
                }
                Ok(Captured {
                    value: ResponseBody::CheckRest {
                        check: Box::new(check),
                    },
                    rev,
                })
            }
            Command::CheckSeams {
                session,
                version,
                clip,
                animation,
                sheet,
            } => {
                let ask = Ask {
                    session,
                    version,
                    sheet,
                };
                let (subject, rev) = self.subject(&ask)?;
                let played = match self.played(session, &subject.model, clip, animation, 0)? {
                    Some(played) => played,
                    None => Played::Poses(poses::standard_poses(&subject.model)),
                };
                let reference = self.reference(session, &subject, None);
                let mut runs = vec![played];
                let (check, findings) = seams::check(&subject, &mut runs, &reference);
                let cells = self.sheet_of(&ask, &subject, &mut runs, &findings, 0, payload)?;
                Ok(Captured {
                    value: ResponseBody::CheckSeams {
                        check: Box::new(check),
                        sheet: cells,
                    },
                    rev,
                })
            }
            Command::CheckMotion {
                session,
                version,
                clip,
                animation,
                sheet,
            } => {
                let ask = Ask {
                    session,
                    version,
                    sheet,
                };
                let (subject, rev) = self.subject(&ask)?;
                let mut runs = Vec::new();
                match self.played(session, &subject.model, clip, animation, motion::HOLD)? {
                    Some(played) => runs.push(played),
                    None => {
                        let (clips, _) = self.round_clips(session, version)?;
                        for clip in clips {
                            if let Some(played) = self.played(
                                session,
                                &subject.model,
                                Some(clip),
                                None,
                                motion::HOLD,
                            )? {
                                runs.push(played);
                            }
                        }
                    }
                }
                if runs.is_empty() {
                    return Err(bad(
                        "no review clip is written for a version yet: name a clip or an \
                         animation, or write the round's clips first",
                    ));
                }
                let (check, findings) = motion::check(&subject, &mut runs);
                let cells = self.sheet_of(&ask, &subject, &mut runs, &findings, 0, payload)?;
                Ok(Captured {
                    value: ResponseBody::CheckMotion {
                        check: Box::new(check),
                        sheet: cells,
                    },
                    rev,
                })
            }
            Command::CheckAll {
                session,
                version,
                clips,
                animations,
                image,
                rect,
                sheet,
            } => {
                let ask = Ask {
                    session,
                    version,
                    sheet,
                };
                self.check_all(&ask, clips, animations, image, rect, attachments, payload)
            }
            Command::CheckGet { session, version } => self.with_session_captured(session, |s| {
                if !s.versions.has(version) {
                    return Err(EditorError::RevisionUnavailable(version));
                }
                let run = s
                    .files
                    .read(&kept_name(version))?
                    .and_then(|bytes| serde_json::from_slice::<Box<CheckRun>>(&bytes).ok());
                Ok(ResponseBody::CheckRun {
                    run,
                    sheet: Vec::new(),
                })
            }),
            _ => Err(bad("not a check")),
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the command's fields, which only this reads"
    )]
    fn check_all(
        &self,
        ask: &Ask,
        clips: Vec<u64>,
        animations: Vec<String>,
        image: bool,
        rect: Option<[f32; 4]>,
        attachments: &mut Attachments,
        payload: &mut Option<Payload>,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        let session = ask.session;
        let tracker = self.progress.track(session, "check all", self.clock);
        tracker.stage("reading the model");
        let (subject, rev) = self.subject(ask)?;
        let asked = !(clips.is_empty() && animations.is_empty());
        let (clips, written_for, clips_from) = if asked {
            (clips, None, None)
        } else {
            // The live model is checked over the newest round's clips; a
            // version none are written for, over the round's before it.
            let version = match ask.version {
                Some(version) => Some(version),
                None => self.with_session(session, |s| Ok(s.versions.newest()))?,
            };
            let (clips, round) = self.round_clips(session, version)?;
            let from = round.filter(|round| Some(*round) != version);
            (clips, version, from)
        };
        tracker.stage("the rest pose against the drawing");
        let drawing = self.drawing(session, image, rect, attachments)?;
        let (rest, rest_skipped, rest_findings) = match &drawing {
            Ok(drawing) => {
                let (check, findings, _) = self.check_rest(session, &subject, drawing, false)?;
                (Some(check), None, findings)
            }
            Err(why) => (None, Some(why.clone()), Vec::new()),
        };
        let reference = self.reference(session, &subject, drawing.as_ref().ok());

        let mut seam_runs = vec![Played::Poses(poses::standard_poses(&subject.model))];
        let mut motion_runs = Vec::new();
        for clip in &clips {
            for (runs, held) in [(&mut seam_runs, 0), (&mut motion_runs, motion::HOLD)] {
                if let Some(played) =
                    self.played(session, &subject.model, Some(*clip), None, held)?
                {
                    runs.push(played);
                }
            }
        }
        for name in &animations {
            for (runs, held) in [(&mut seam_runs, 0), (&mut motion_runs, motion::HOLD)] {
                if let Some(played) =
                    self.played(session, &subject.model, None, Some(name.clone()), held)?
                {
                    runs.push(played);
                }
            }
        }
        tracker.stage(&format!(
            "seams and motion over the standard poses and {} clip(s)",
            motion_runs.len()
        ));
        let (seams, seam_findings, motion, motion_findings) =
            together(&subject, &reference, &mut seam_runs, &mut motion_runs);
        let motion_skipped = motion.is_none().then(|| match written_for {
            _ if asked => "none of the clips or animations named could be played".to_owned(),
            Some(version) => format!(
                "no review clips are written for version {version} or one before it: \
                 write them with `round prepare`, or name them with --clip"
            ),
            None => "no version is saved, so no review clips are written for one: \
                     save a version and write its clips, or name them with --clip"
                .to_owned(),
        });
        let level = worst(
            rest.iter()
                .map(|r| r.level)
                .chain([seams.level])
                .chain(motion.iter().map(|m| m.level)),
        );
        let run = CheckRun {
            clips_from,
            version: ask.version,
            rev: ask.version.is_none().then_some(rev).flatten(),
            time: (self.clock)(),
            level,
            line: summary(rest.as_ref(), &seams, motion.as_ref()),
            rest,
            rest_skipped,
            seams,
            motion,
            motion_skipped,
        };
        let mut cells = Vec::new();
        if ask.sheet {
            let mut parts: Vec<sheet::Shown> = rest_findings
                .iter()
                .map(|f| sheet::Shown::rest(f.clone()))
                .collect();
            parts.extend(
                seam_findings
                    .iter()
                    .map(|f| sheet::Shown::run(f.clone(), 0)),
            );
            parts.extend(
                motion_findings
                    .iter()
                    .map(|f| sheet::Shown::run(f.clone(), 1)),
            );
            tracker.stage("the review sheet");
            let mut groups = [seam_runs, motion_runs];
            let (png, drawn) = self.draw_sheet(session, &subject, &mut groups, &parts)?;
            cells = drawn;
            *payload = png.map(png_payload);
        }
        if let Some(version) = ask.version {
            let document = serde_json::to_vec(&run).map_err(|e| bad(e.to_string()))?;
            self.with_session(session, |s| {
                s.writable()?;
                if !s.versions.has(version) {
                    return Err(EditorError::RevisionUnavailable(version));
                }
                s.files.write(&kept_name(version), document.as_slice())?;
                s.hand_files_to_project();
                Ok(())
            })?;
            self.notify(Event::VersionsChanged { session });
        }
        Ok(Captured {
            value: ResponseBody::CheckRun {
                run: Some(Box::new(run)),
                sheet: cells,
            },
            rev,
        })
    }

    /// The review clips of the newest version, at or before `version` when
    /// given, that has clips written for it; and that version.
    fn round_clips(
        &self,
        session: SessionId,
        version: Option<u64>,
    ) -> Result<(Vec<u64>, Option<u64>), EditorError> {
        self.with_session(session, |s| {
            let clips = s.review.clip_list();
            let round = clips
                .iter()
                .filter_map(|clip| clip.version)
                .filter(|v| version.is_none_or(|at| *v <= at))
                .max();
            let ids = clips
                .iter()
                .filter(|clip| round.is_some() && clip.version == round)
                .map(|clip| clip.clip)
                .collect();
            Ok((ids, round))
        })
    }

    /// The model `ask` names, and the session's revision when it was read.
    fn subject(&self, ask: &Ask) -> Result<(Subject, Option<u64>), EditorError> {
        let live = self.with_session_captured(ask.session, |s| match ask.version {
            None => Ok(Some(s.model.clone())),
            Some(_) => Ok(None),
        })?;
        let model = match (live.value, ask.version) {
            (Some(model), _) => model,
            (None, Some(version)) => {
                let (_, bytes) =
                    self.with_session(ask.session, |s| s.versions.bytes(&s.files, version))?;
                Model::from_clm_bytes(&bytes)?
            }
            (None, None) => return Err(bad("no model to check")),
        };
        Ok((Subject::new(model)?, live.rev))
    }

    /// Review clip `clip` or animation `animation` on `model`, with `held`
    /// frames held on at its end; `None` when neither is named.
    fn played(
        &self,
        session: SessionId,
        model: &Model,
        clip: Option<u64>,
        animation: Option<String>,
        held: u32,
    ) -> Result<Option<Played>, EditorError> {
        let (mut played, voice, source) = match (clip, animation) {
            (None, None) => return Ok(None),
            (Some(_), Some(_)) => return Err(bad("check a review clip or an animation, not both")),
            (Some(clip), None) => {
                let (clip, sound) =
                    self.with_session(session, |s| Self::review_clip(s, clip, None))?;
                let voice = sound
                    .map(|bytes| read_wav(&bytes))
                    .transpose()
                    .map_err(|e| bad(format!("the clip's sound: {e}")))?;
                let played = Clip {
                    name: clip.title.clone(),
                    timestep: clip.timestep,
                    length: clip.length,
                    lead_in: None,
                    lead_out: None,
                    lanes: crate::review::lanes_of(&clip.lanes)?,
                };
                let source = CheckSource::Clip {
                    clip: clip.clip,
                    revision: clip.revision,
                };
                (played, voice, source)
            }
            (None, Some(name)) => {
                let played = model
                    .extension::<Animations>()
                    .ok()
                    .and_then(|a| a.clip(&name))
                    .filter(|c| c.length > 0 && c.timestep > 0.0)
                    .ok_or_else(|| EditorError::NoAnimation(name.clone()))?;
                (played, None, CheckSource::Animation { name })
            }
        };
        if played.length == 0 || played.timestep.is_nan() || played.timestep <= 0.0 {
            return Err(bad("the clip has no frames"));
        }
        // Past its last key every lane holds its last value.
        let held = if held == 0 {
            0
        } else {
            (held as f32 / 60.0 / played.timestep).ceil() as u32
        };
        played.length += held;
        Ok(Some(Played::Clip {
            source,
            title: played.name.clone(),
            seek: Box::new(ClipSeek::new(model, played, voice)),
            held,
        }))
    }

    /// The image the rest pose is held against: attachment `image` when
    /// asked for, else the character job's drawing. `Err` says why there is
    /// none.
    fn drawing(
        &self,
        session: SessionId,
        image: bool,
        rect: Option<[f32; 4]>,
        attachments: &mut Attachments,
    ) -> Result<Result<rest::Drawing, String>, EditorError> {
        let (bytes, against) = if image {
            let bytes = attachments
                .take("image")
                .ok_or_else(|| bad("attach the image to check against as `image`"))?;
            (bytes, RestReference::Image)
        } else {
            match self.character_jobs().drawing(session) {
                Ok(Some(bytes)) => (bytes, RestReference::Drawing),
                Ok(None) | Err(_) => {
                    return Ok(Err(
                        "the session has no character job drawing; pass the drawing as an image"
                            .to_owned(),
                    ));
                }
            }
        };
        rest::Drawing::decode(&bytes, rect, against).map(Ok)
    }

    /// Where the drawing had paint: `drawing` when it matches the rest pose,
    /// else the session job's drawing likewise, else the rest pose itself.
    fn reference(
        &self,
        session: SessionId,
        subject: &Subject,
        drawing: Option<&rest::Drawing>,
    ) -> seams::Reference {
        let rest = seams::rest_coverage(subject);
        let job = || {
            let bytes = self.character_jobs().drawing(session).ok()??;
            rest::Drawing::decode(&bytes, None, RestReference::Drawing).ok()
        };
        let found = drawing.cloned().or_else(job);
        if let Some(drawing) = found {
            let reference = drawing.reference();
            if reference.agreement(&rest) >= seams::AGREEMENT {
                return reference.eroded(subject.unit());
            }
        }
        seams::Reference::of_coverage(&rest).eroded(subject.unit())
    }

    /// With `ask.sheet`, a review sheet of `findings` from `runs` as the
    /// payload; the cells it drew.
    fn sheet_of(
        &self,
        ask: &Ask,
        subject: &Subject,
        runs: &mut Vec<Played>,
        findings: &[Finding],
        group: usize,
        payload: &mut Option<Payload>,
    ) -> Result<Vec<CheckSheetCell>, EditorError> {
        if !ask.sheet {
            return Ok(Vec::new());
        }
        let shown: Vec<sheet::Shown> = findings
            .iter()
            .map(|f| sheet::Shown::run(f.clone(), group))
            .collect();
        let mut groups = [std::mem::take(runs)];
        let (png, cells) = self.draw_sheet(ask.session, subject, &mut groups, &shown)?;
        *runs = std::mem::take(&mut groups[0]);
        *payload = png.map(png_payload);
        Ok(cells)
    }
}

const fn png_payload(bytes: Vec<u8>) -> Payload {
    Payload {
        content_type: "image/png",
        bytes,
    }
}

/// Reads `raster`'s pixel `index`'s world centre.
pub fn centre_of(raster: Raster, index: usize) -> Vec2 {
    raster.centre(index % raster.width, index / raster.width)
}

/// `coverage`'s owner at `world`, a slot, if any part is in front there.
pub fn owner_at(coverage: &Coverage, world: Vec2) -> Option<u32> {
    let (col, row) = coverage.raster.pixel(world)?;
    let owner = coverage.owner()[row * coverage.raster.width + col];
    (owner != catchlight_player::NO_PART).then_some(owner)
}

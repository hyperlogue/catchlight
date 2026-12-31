//! A clip's lanes written as moves on a timeline: each target eased from
//! where it is to a value and held, or keyed at a time of its own. Every
//! lane is linear between keys, so a hold holds and nothing overshoots.

use std::collections::BTreeMap;

use catchlight_editor_protocol::{ClipKeyframe, ClipLane, ClipMark, LaneInterpolation};
use catchlight_extension_humanoid::Blink;

use super::{Cast, RATE};

/// What a lane drives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Control(String),
    Expression(String),
    Viseme(String),
}

impl Target {
    pub fn control(name: &str) -> Self {
        Self::Control(name.to_owned())
    }

    fn name(&self) -> &str {
        match self {
            Self::Control(name) | Self::Expression(name) | Self::Viseme(name) => name,
        }
    }
}

#[derive(Debug)]
struct Track {
    target: Target,
    keys: BTreeMap<u32, f32>,
}

impl Track {
    /// Linear between keys, held past the last.
    fn value_at(&self, frame: u32) -> f32 {
        let before = self.keys.range(..=frame).next_back();
        let after = self.keys.range(frame..).next();
        match (before, after) {
            (Some((&a, &va)), Some((&b, &vb))) if b > a => {
                va + (vb - va) * (frame - a) as f32 / (b - a) as f32
            }
            (Some((_, &v)), _) | (None, Some((_, &v))) => v,
            (None, None) => 0.0,
        }
    }
}

/// The frame nearest `seconds` from the clip's start.
pub fn frames(seconds: f32) -> u32 {
    (seconds * RATE).round().max(0.0) as u32
}

/// Seconds from the clip's start to `frame`, to the millisecond, which
/// picks the same frame back at 60 a second.
pub fn time(frame: u32) -> f32 {
    (frame as f32 / RATE * 1000.0).round() / 1000.0
}

/// `t` in 0..1 eased in and out.
fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// Keys from `start` with `from` to `start + n` with `to`, eased.
fn ease(keys: &mut BTreeMap<u32, f32>, start: u32, n: u32, from: f32, to: f32) {
    keys.insert(start, from);
    let steps = match n {
        8.. => 4,
        4..8 => 2,
        _ => 1,
    };
    for k in 1..=steps {
        let t = k as f32 / steps as f32;
        let frame = start + (n as f32 * t).round() as u32;
        keys.insert(frame, from + (to - from) * smooth(t));
    }
}

#[derive(Debug)]
pub struct Score<'c> {
    cast: &'c Cast,
    /// The cursor, in frames.
    at: u32,
    /// In the order first written.
    tracks: Vec<Track>,
    marks: Vec<ClipMark>,
}

impl<'c> Score<'c> {
    pub const fn new(cast: &'c Cast) -> Self {
        Self {
            cast,
            at: 0,
            tracks: Vec::new(),
            marks: Vec::new(),
        }
    }

    /// The gaze of a full look on the model.
    pub const fn look(&self) -> f32 {
        self.cast.look
    }

    /// The cursor, in seconds from the start.
    pub fn seconds(&self) -> f32 {
        self.at as f32 / RATE
    }

    /// Whether the model plays `target` at `value`: a control it maps that
    /// moves that way, or an expression or viseme it has.
    pub fn plays(&self, target: &Target, value: f32) -> bool {
        match target {
            Target::Control(name) => self.cast.moves(name, value),
            Target::Expression(name) => self.cast.has_expression(name),
            Target::Viseme(name) => self.cast.has_viseme(name),
        }
    }

    fn track(&mut self, target: &Target) -> &mut Track {
        let at = match self.tracks.iter().position(|t| t.target == *target) {
            Some(at) => at,
            None => {
                self.tracks.push(Track {
                    target: target.clone(),
                    keys: BTreeMap::from([(0, 0.0)]),
                });
                self.tracks.len() - 1
            }
        };
        &mut self.tracks[at]
    }

    /// Where `target` is at the cursor; 0, its neutral, when unwritten.
    fn value(&self, target: &Target) -> f32 {
        self.tracks
            .iter()
            .find(|t| t.target == *target)
            .map_or(0.0, |t| t.value_at(self.at))
    }

    /// Eases each target the model plays from where it is to its value over
    /// `seconds`, and moves the cursor past; false, doing nothing, when it
    /// plays none of them.
    pub fn go(&mut self, moves: &[(Target, f32)], seconds: f32) -> bool {
        let played: Vec<(Target, f32)> = moves
            .iter()
            .filter(|(target, value)| self.plays(target, *value))
            .cloned()
            .collect();
        if played.is_empty() {
            return false;
        }
        let n = frames(seconds).max(1);
        let start = self.at;
        for (target, to) in played {
            let from = self.value(&target);
            ease(&mut self.track(&target).keys, start, n, from, to);
        }
        self.at += n;
        true
    }

    pub fn hold(&mut self, seconds: f32) {
        self.at += frames(seconds);
    }

    pub fn mark(&mut self, label: impl Into<String>) {
        self.mark_at(self.seconds(), label);
    }

    pub fn mark_at(&mut self, seconds: f32, label: impl Into<String>) {
        self.marks.push(ClipMark {
            time: time(frames(seconds)),
            label: label.into(),
        });
    }

    /// Goes to `moves` over `go` seconds and holds them for `hold`, marking
    /// the hold's middle with what it holds, after `label` when there is
    /// one; false, doing nothing, when the model plays none of them.
    pub fn pose(
        &mut self,
        label: Option<&str>,
        moves: &[(Target, f32)],
        go: f32,
        hold: f32,
    ) -> bool {
        let held: Vec<String> = moves
            .iter()
            .filter(|(target, value)| *value != 0.0 && self.plays(target, *value))
            .map(|(target, value)| match target {
                Target::Control(_) => format!("{} {value:+}", target.name()),
                Target::Expression(_) | Target::Viseme(_) if *value == 1.0 => {
                    target.name().to_owned()
                }
                Target::Expression(_) | Target::Viseme(_) => format!("{} {value}", target.name()),
            })
            .collect();
        if !self.go(moves, go) {
            return false;
        }
        let n = frames(hold);
        self.at += n / 2;
        let held = held.join(", ");
        self.mark(match label {
            Some(label) => format!("{label} ({held})"),
            None => held,
        });
        self.at += n - n / 2;
        true
    }

    /// Everything written back to neutral over `seconds`.
    pub fn rest(&mut self, seconds: f32) -> bool {
        let moves: Vec<(Target, f32)> = self
            .tracks
            .iter()
            .filter(|t| t.value_at(self.at) != 0.0)
            .map(|t| (t.target.clone(), 0.0))
            .collect();
        self.go(&moves, seconds)
    }

    /// Keys `target` at frames of its own, leaving the cursor; false, doing
    /// nothing, when the model does not play it. A key on a frame already
    /// keyed replaces it.
    pub fn key(&mut self, target: &Target, keys: &[(u32, f32)]) -> bool {
        let peak = keys.iter().fold(0.0_f32, |a, (_, v)| a.max(v.abs()));
        let value = keys
            .iter()
            .map(|(_, v)| *v)
            .find(|v| v.abs() == peak)
            .unwrap_or(0.0);
        if keys.is_empty() || !self.plays(target, value) {
            return false;
        }
        let track = self.track(target);
        for &(frame, value) in keys {
            track.keys.insert(frame, value);
        }
        true
    }

    /// `target` eased from neutral to `peak` over `ramp` seconds from
    /// `from`, held, and eased back by `to`, in seconds from the start.
    pub fn swell(&mut self, target: &Target, from: f32, to: f32, peak: f32, ramp: f32) -> bool {
        if !self.plays(target, peak) {
            return false;
        }
        let (a, b) = (frames(from), frames(to));
        let n = frames(ramp).max(1).min((b.saturating_sub(a)) / 2).max(1);
        let track = self.track(target);
        ease(&mut track.keys, a, n, 0.0, peak);
        ease(
            &mut track.keys,
            b.saturating_sub(n).max(a + n),
            n,
            peak,
            0.0,
        );
        true
    }

    /// Both eyes shut and open again at `at` seconds, as in a [`Blink`].
    pub fn blink(&mut self, at: f32) -> bool {
        let start = frames(at);
        let end = ((Blink::SECONDS * RATE).ceil() as u32).next_multiple_of(2);
        let shut: Vec<(u32, f32)> = (0..=end)
            .step_by(2)
            // Taken from 0, so that an open eye is 0 and not -0.
            .map(|n| (start + n, 0.0 - Blink::shut_after(n as f32 / RATE)))
            .collect();
        let left = self.key(&Target::control("eye_left_open"), &shut);
        let right = self.key(&Target::control("eye_right_open"), &shut);
        left || right
    }

    /// The lanes, the length in frames, `tail` seconds past the last key or
    /// the cursor, whichever is later, and the marks.
    pub fn finish(mut self, tail: f32) -> (Vec<ClipLane>, u32, Vec<ClipMark>) {
        self.marks.sort_by(|a, b| a.time.total_cmp(&b.time));
        let last = self
            .tracks
            .iter()
            .filter_map(|t| t.keys.keys().next_back().copied())
            .fold(self.at, u32::max);
        let length = last + frames(tail) + 1;
        let lanes = self
            .tracks
            .into_iter()
            .map(|track| {
                let (control, expression, viseme) = match track.target {
                    Target::Control(name) => (Some(name), None, None),
                    Target::Expression(name) => (None, Some(name), None),
                    Target::Viseme(name) => (None, None, Some(name)),
                };
                ClipLane {
                    param: None,
                    control,
                    expression,
                    viseme,
                    interpolation: LaneInterpolation::Linear,
                    keyframes: track
                        .keys
                        .into_iter()
                        .map(|(frame, value)| ClipKeyframe { frame, value })
                        .collect(),
                }
            })
            .collect();
        (lanes, length, self.marks)
    }
}

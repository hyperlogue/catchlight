//! A clip played once from its start, with its voice, on the fixed 60 Hz
//! response clock, so the puppet at a frame is the same whichever frames were
//! asked for before it.

use catchlight_core::{Model, Puppet, ResponseClock};
use catchlight_extension_animations::{AnimationPlayer, Clip, LiveInputs, Rig};
use catchlight_extension_expressions::{LipSync, Weights};

use crate::Voice;

/// The most kept states a seek holds, so a long clip cannot hold a puppet
/// for every second of it.
const MAX_KEPT: usize = 600;

/// Everything that carries from one frame to the next.
#[derive(Debug, Clone)]
struct State {
    frame: u32,
    puppet: Puppet,
    player: AnimationPlayer,
    sync: Option<LipSync>,
    /// How many of the voice's samples the lip sync has heard.
    heard: usize,
    /// What lip sync gave each viseme at `frame`.
    visemes: Weights,
}

/// Seeks one clip on one model. A state is kept about every second, so a
/// frame late in a long clip is simulated from the last second before it,
/// never from the start again.
#[derive(Debug, Clone)]
pub struct ClipSeek {
    clip: Clip,
    voice: Option<Voice>,
    /// Frames between kept states.
    every: u32,
    /// `kept[i]` is the state at frame `i * every`.
    kept: Vec<State>,
    at: State,
}

impl ClipSeek {
    /// The puppet at the clip's first frame. Its param lanes start where
    /// they begin, and motion responses run on the fixed 60 Hz clock.
    #[must_use]
    pub fn new(model: &Model, clip: Clip, voice: Option<Voice>) -> Self {
        Self::with_motion_responses(model, clip, voice, true)
    }

    /// As [`Self::new`]; with `motion_responses` off they hold still, so a
    /// frame shows only the pose the clip sets.
    #[must_use]
    pub fn with_motion_responses(
        model: &Model,
        clip: Clip,
        voice: Option<Voice>,
        motion_responses: bool,
    ) -> Self {
        let mut puppet = Puppet::new(model);
        puppet.set_response_clock(ResponseClock::Fixed60);
        puppet.set_motion_responses_enabled(motion_responses);
        for lane in &clip.lanes {
            if let Some(param) = lane.param() {
                puppet.set_param_value(param, lane.value_at(0.0));
            }
        }
        let mut player = AnimationPlayer::new(vec![clip.clone()]);
        player.play(&clip.name);
        let sync = voice.as_ref().map(|v| LipSync::new(v.sample_rate));
        let every = if clip.timestep > 0.0 && clip.timestep.is_finite() {
            ((1.0 / clip.timestep).round() as u32).max(1)
        } else {
            1
        };
        let mut seek = Self {
            clip,
            voice,
            every,
            kept: Vec::new(),
            at: State {
                frame: 0,
                puppet,
                player,
                sync,
                heard: 0,
                visemes: Weights::default(),
            },
        };
        seek.step(model, 0.0);
        seek.kept.push(seek.at.clone());
        seek
    }

    #[must_use]
    pub const fn clip(&self) -> &Clip {
        &self.clip
    }

    /// The frame nearest `seconds` from the clip's start, within the clip.
    #[must_use]
    pub fn frame_at(&self, seconds: f32) -> u32 {
        let last = self.clip.length.saturating_sub(1);
        if self.clip.timestep <= 0.0 || self.clip.timestep.is_nan() || !seconds.is_finite() {
            return 0;
        }
        let frame = (seconds / self.clip.timestep).round();
        if frame <= 0.0 {
            0
        } else {
            (frame as u32).min(last)
        }
    }

    /// Seconds from the clip's start to `frame`, to the microsecond, so a
    /// sixtieth's rounding error does not show as 1.5000001.
    #[must_use]
    pub fn time_of(&self, frame: u32) -> f32 {
        let micros = (f64::from(frame) * f64::from(self.clip.timestep) * 1e6).round();
        (micros / 1e6) as f32
    }

    /// The puppet at `frame`, clamped to the clip, ticked against `model`,
    /// which must be the model the seek was made for.
    pub fn seek(&mut self, model: &Model, frame: u32) -> &Puppet {
        let frame = frame.min(self.clip.length.saturating_sub(1));
        let from = (frame / self.every) as usize;
        let start = self.kept.len().saturating_sub(1).min(from);
        if self.at.frame > frame || self.at.frame < self.kept[start].frame {
            self.at = self.kept[start].clone();
        }
        while self.at.frame < frame {
            self.step(model, self.clip.timestep);
            let next = self.at.frame;
            if next.is_multiple_of(self.every)
                && self.kept.len() == (next / self.every) as usize
                && self.kept.len() < MAX_KEPT
            {
                self.kept.push(self.at.clone());
            }
        }
        &self.at.puppet
    }

    /// The puppet as the last seek left it.
    #[must_use]
    pub const fn puppet(&self) -> &Puppet {
        &self.at.puppet
    }

    /// The frame the last seek reached.
    #[must_use]
    pub const fn frame(&self) -> u32 {
        self.at.frame
    }

    /// What lip sync gave each viseme at that frame; empty without a voice.
    #[must_use]
    pub const fn heard_visemes(&self) -> &Weights {
        &self.at.visemes
    }

    /// Advances one frame of `dt` seconds; `0` poses the first.
    fn step(&mut self, model: &Model, dt: f32) {
        let State {
            frame,
            puppet,
            player,
            sync,
            heard,
            visemes,
        } = &mut self.at;
        if dt > 0.0 {
            *frame += 1;
        }
        let mut inputs = LiveInputs::default();
        if let (Some(sync), Some(voice)) = (sync, &self.voice) {
            // The voice is known ahead of time, so the mouth is shown its
            // latency early rather than lagging the sound.
            let latency = LipSync::latency(voice.sample_rate);
            let until = (*frame as f32 * self.clip.timestep + latency) * voice.sample_rate as f32;
            let until = (until.max(0.0) as usize).min(voice.samples.len());
            if until > *heard {
                sync.push(&voice.samples[*heard..until]);
                *heard = until;
            }
            sync.raise_visemes(&mut inputs.visemes);
        }
        visemes.clone_from(&inputs.visemes);
        player.advance_with(puppet, dt, Rig::of(model), &inputs);
        puppet.tick(model, dt);
    }
}

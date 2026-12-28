//! One model posed by live inputs, a clip and a voice.

use std::collections::BTreeMap;

use catchlight_core::geometry::{Bounds2, EvaluatedGeometry};
use catchlight_core::{LoadError, Model, ModelFormat, ParamId, Puppet, Vec2, load_model};
use catchlight_extension_animations::{AnimationPlayer, Animations, LiveInputs, Rig};
use catchlight_extension_expressions::{Expressions, Fades, Group, LipSync, ShapeReader};
use catchlight_extension_humanoid::{Blink, Body, Gaze, Humanoid};
use serde::{Deserialize, Serialize};

use crate::readout::{MotionResponseSample, Readout, drawables, posed};

/// The clip that plays and where it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Playing {
    pub name: String,
    /// Seconds from the clip's start.
    pub time: f32,
    /// Fractional.
    pub frame: f32,
}

/// What the heard voice gives its mouth.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HeardVoice {
    /// How loud the voice is, 0..1, against the room and the speaker.
    pub level: f32,
    /// The weight lip sync gives each viseme it plays.
    pub visemes: BTreeMap<String, f32>,
}

/// The live inputs a puppet is posed with, by name.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LiveInputValues {
    pub controls: BTreeMap<String, f32>,
    pub expressions: BTreeMap<String, f32>,
    pub visemes: BTreeMap<String, f32>,
}

/// A param a page can set, and the values it takes.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ParamInfo {
    pub id: ParamId,
    pub name: String,
    pub min: f32,
    pub max: f32,
    pub default: f32,
}

/// What a gaze is measured from.
#[derive(Debug, Clone, Copy)]
pub struct Head {
    center: Vec2,
    /// How far from `center` a point is that a full look goes to.
    reach: f32,
}

impl Head {
    pub fn measure(head: Option<Bounds2>, full_body: Option<Bounds2>) -> Option<Self> {
        let head = match (head, full_body) {
            (Some(head), _) => {
                let size = head.max - head.min;
                Self {
                    center: (head.min + head.max) * 0.5,
                    reach: size.max_element() * GAZE_REACH,
                }
            }
            // About where a head is on a standing figure.
            (None, Some(body)) => {
                let size = body.max - body.min;
                Self {
                    center: Vec2::new((body.min.x + body.max.x) * 0.5, body.max.y - size.y * 0.12),
                    reach: size.y * 0.2 * GAZE_REACH,
                }
            }
            (None, None) => return None,
        };
        (head.reach > 0.0 && head.reach.is_finite()).then_some(head)
    }
}

/// A point this many times the head's size from its centre is as far as a look
/// goes.
const GAZE_REACH: f32 = 1.5;

/// A model and its puppet. Live inputs and the playing clip are never
/// written to the model.
pub struct Playback {
    root: catchlight_core::Mat4,
    model: Model,
    puppet: Puppet,
    /// The last tick's animation-frame timestamp, in milliseconds.
    last_frame_ms: Option<f64>,
    /// Whether that tick left the puppet still moving, replayed to every later
    /// caller framing at the same timestamp.
    moving: bool,
    player: AnimationPlayer,
    inputs: LiveInputs,
    /// The voice the mouth follows.
    voice: Option<LipSync>,
    /// The expression shown by [`Self::express`].
    fades: Fades,
    gaze: Gaze,
    blink: Option<Blink>,
    /// Where the head is at rest, which a gaze is measured from, and the
    /// model generation it was measured in.
    head: Option<(u64, Option<Head>)>,
    /// `inputs` with what the voice, the shown expression, the gaze and the
    /// blink give raised over them, for one tick.
    driven: LiveInputs,
    held: bool,
    motion_paused: bool,
    readout: Readout,
}

/// The model is left out.
impl std::fmt::Debug for Playback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Playback")
            .field("puppet", &self.puppet)
            .field("last_frame_ms", &self.last_frame_ms)
            .field("moving", &self.moving)
            .field("held", &self.held)
            .field("motion_paused", &self.motion_paused)
            .finish_non_exhaustive()
    }
}

impl Default for Playback {
    fn default() -> Self {
        Self::new()
    }
}

impl Playback {
    /// Plays an empty model, until [`Self::update_model`] fills it.
    #[must_use]
    pub fn new() -> Self {
        register_extensions();
        Self::of(Model::new())
    }

    pub fn from_clm(bytes: &[u8]) -> Result<Self, LoadError> {
        register_extensions();
        let mut playback = Self::of(load_model(bytes, ModelFormat::Clm)?);
        // A page measures the rest pose to frame it before any frame runs.
        playback.tick(0.0);
        Ok(playback)
    }

    #[must_use]
    pub fn from_model(model: Model) -> Self {
        let mut playback = Self::of(model);
        playback.tick(0.);
        playback
    }

    pub(crate) fn configure(
        &mut self,
        root: catchlight_core::Mat4,
        enabled: BTreeMap<catchlight_core::NodeId, bool>,
    ) {
        self.root = root;
        self.puppet.set_enabled_overrides(&self.model, enabled);
        self.head = None;
        self.tick(0.);
    }

    fn of(model: Model) -> Self {
        let puppet = Puppet::new(&model);
        let mut playback = Self {
            root: catchlight_core::Mat4::IDENTITY,
            model,
            puppet,
            last_frame_ms: None,
            moving: false,
            player: AnimationPlayer::default(),
            inputs: LiveInputs::default(),
            voice: None,
            fades: Fades::default(),
            gaze: Gaze::default(),
            blink: None,
            head: None,
            driven: LiveInputs::default(),
            held: false,
            motion_paused: false,
            readout: Readout::default(),
        };
        playback.model_changed();
        playback
    }

    pub const fn model(&self) -> &Model {
        &self.model
    }

    pub const fn puppet(&self) -> &Puppet {
        &self.puppet
    }

    /// For scratch edits, which live on the puppet and never in the model.
    pub const fn puppet_mut(&mut self) -> &mut Puppet {
        &mut self.puppet
    }

    /// The model the puppet was last baked against, which the render cache's
    /// generation gate checks.
    pub const fn model_and_puppet(&self) -> (&Model, &Puppet) {
        (&self.model, &self.puppet)
    }

    /// Changes the model in place, keeping the pose and the playing clip.
    pub fn update_model<T>(&mut self, update: impl FnOnce(&mut Model) -> T) -> T {
        let updated = update(&mut self.model);
        self.model_changed();
        updated
    }

    fn model_changed(&mut self) {
        // Eagerly: `node_idx` answers off the bake, and a caller may pose a
        // node the update just added before any frame runs.
        self.puppet.sync(&self.model);
        let clips = self
            .model
            .extension::<Animations>()
            .map_or_default(|animations| animations.clips().collect::<Vec<_>>());
        self.player.replace_clips(clips);
    }

    pub fn clips(&self) -> Vec<String> {
        self.model
            .extension::<Animations>()
            .map_or_default(|a| a.names().map(str::to_owned).collect())
    }

    pub fn expressions(&self) -> Vec<String> {
        self.expression_names(Group::Expression)
    }

    pub fn visemes(&self) -> Vec<String> {
        self.expression_names(Group::Viseme)
    }

    fn expression_names(&self, group: Group) -> Vec<String> {
        self.model
            .extension::<Expressions>()
            .map_or_default(|e| e.names(group).map(str::to_owned).collect())
    }

    /// The controls mapped onto a param.
    pub fn controls(&self) -> Vec<String> {
        self.model
            .extension::<Humanoid>()
            .map_or_default(|h| h.mappings().map(|(name, _)| name.to_owned()).collect())
    }

    pub fn params(&self) -> Vec<ParamInfo> {
        let param = |id: &ParamId| {
            let param = self.model.param(id)?;
            Some(ParamInfo {
                id: id.clone(),
                name: param.name.to_string(),
                min: param.min,
                max: param.max,
                default: param.default,
            })
        };
        self.model.param_ids().iter().filter_map(param).collect()
    }

    /// The zones the model marks; `full_body` can be measured unmarked.
    pub fn zones(&self) -> Vec<String> {
        self.model
            .extension::<Humanoid>()
            .map_or_default(|h| h.zones().map(|(name, _)| name.to_owned()).collect())
    }

    /// Where a zone is in the pose of the last tick; `None` when it is
    /// unmarked or draws nothing.
    pub fn zone_bounds(&self, zone: &str) -> Option<Bounds2> {
        let geometry = EvaluatedGeometry::new(&self.model, &self.puppet).ok()?;
        Body::zone_named(&self.model, &geometry, zone).ok()?
    }

    /// Holds motion responses still and stops the playing clip, apart from
    /// [`Self::set_motion_paused`]. Live inputs stay.
    pub fn set_held(&mut self, held: bool) {
        self.held = held;
        if held {
            self.player.stop();
        }
        self.apply_motion();
    }

    pub fn set_param(&mut self, id: &ParamId, value: f32) -> bool {
        if !self.puppet.param_ids().any(|p| p == id) {
            return false;
        }
        self.puppet.set_param_value(id, value);
        // The slider wins over a live control mapped onto the same param.
        if let Ok(humanoid) = self.model.extension::<Humanoid>() {
            for control in humanoid.controls_for(id) {
                self.inputs.controls.remove(control);
            }
        }
        true
    }

    /// Sets or, with `None`, clears one control's live value, clamped to
    /// the control's range. Applied at once, so reads that follow see it.
    pub fn set_control(&mut self, name: &str, value: Option<f32>) {
        match value {
            Some(value) => self.inputs.controls.set(name, value),
            None => {
                self.inputs.controls.remove(name);
            }
        }
        self.tick(0.0);
    }

    /// Sets or clears one expression's live weight, clamped to 0..1.
    pub fn set_expression_weight(&mut self, name: &str, weight: Option<f32>) {
        match weight {
            Some(weight) => self.inputs.expressions.set(name, weight),
            None => {
                self.inputs.expressions.remove(name);
            }
        }
        self.tick(0.0);
    }

    /// Sets or clears one viseme's live weight, clamped to 0..1.
    pub fn set_viseme_weight(&mut self, name: &str, weight: Option<f32>) {
        self.queue_viseme_weight(name, weight);
        self.tick(0.0);
    }

    /// Like [`Self::set_viseme_weight`], applied on the next tick so a host
    /// can crossfade several mouth shapes in one puppet evaluation.
    pub fn queue_viseme_weight(&mut self, name: &str, weight: Option<f32>) {
        match weight {
            Some(weight) => self.inputs.visemes.set(name, weight),
            None => {
                self.inputs.visemes.remove(name);
            }
        }
    }

    pub fn clear_inputs(&mut self) {
        self.inputs = LiveInputs::default();
        self.tick(0.0);
    }

    /// Hears a mono voice's next `samples` at `sample_rate` Hz, its shapes
    /// read by `reader`; the mouth follows it from the next tick, its visemes
    /// raised over the live ones, and the puppet keeps moving until
    /// [`Self::clear_voice`]. A new rate or reader starts the voice afresh; a
    /// rate that is not a positive number is ignored.
    pub fn push_voice(&mut self, samples: &[f32], sample_rate: f32, reader: ShapeReader) {
        if !(sample_rate >= 1.0 && sample_rate <= u32::MAX as f32) {
            return;
        }
        let rate = sample_rate.round() as u32;
        let voice = match &mut self.voice {
            Some(voice) if voice.sample_rate() == rate && voice.reader() == reader => voice,
            slot => slot.insert(LipSync::with_reader(rate, reader)),
        };
        voice.push(samples);
    }

    /// What the voice gives the mouth now; `None` with no voice.
    pub fn voice(&self) -> Option<HeardVoice> {
        let voice = self.voice.as_ref()?;
        Some(HeardVoice {
            level: voice.level(),
            visemes: voice.visemes().map(|(n, w)| (n.into(), w)).collect(),
        })
    }

    /// Stops following the voice; the mouth returns at once.
    pub fn clear_voice(&mut self) {
        self.voice = None;
        self.tick(0.0);
    }

    /// Shows the expression `name`, eased over `seconds` to `weight` as the
    /// one shown before it eases out; with `hold` it eases out again after
    /// that many seconds. `None` eases out whatever is shown. Raised over
    /// the live weights and never one of [`Self::inputs`]; the puppet keeps
    /// moving until it has arrived. `false`, with nothing changed, when the
    /// model has no such expression.
    pub fn express(
        &mut self,
        name: Option<&str>,
        weight: f32,
        seconds: f32,
        hold: Option<f32>,
    ) -> bool {
        match name {
            Some(name) => {
                let known = self
                    .model
                    .extension::<Expressions>()
                    .is_ok_and(|e| e.contains(Group::Expression, name));
                if !known {
                    return false;
                }
                self.fades.show(name, weight, seconds, hold);
            }
            None => self.fades.clear(seconds),
        }
        self.tick(0.0);
        true
    }

    /// Turns the eyes, and the head after them, toward the world point
    /// `point`, measured from where the head is at rest: the marked head, or
    /// else the top of what the model draws. `None` looks ahead again. A
    /// control with a live value of its own is left to it.
    pub fn look_at(&mut self, point: Option<Vec2>) {
        let head = point.and_then(|_| self.head());
        self.look_from(point, head);
    }

    pub(crate) fn look_from(&mut self, point: Option<Vec2>, head: Option<Head>) {
        let offset = point
            .zip(head)
            .map(|(point, head)| (point - head.center) / head.reach);
        self.gaze.look(offset);
        self.tick(0.0);
    }

    /// How far the head turns after the eyes in a look, against how far it
    /// turns by itself: 1 until set, and 0 leaves the looking to the eyes.
    pub fn set_head_turn(&mut self, amount: f32) {
        self.gaze.set_head_turn(amount);
        self.tick(0.0);
    }

    /// Whether the eyes blink by themselves, which keeps the puppet moving.
    /// An eye with a live value of its own is left to it.
    pub fn set_blinking(&mut self, blinking: bool) {
        if blinking == self.blink.is_some() {
            return;
        }
        // Any seed will do; the model's identity keeps two apart.
        self.blink = blinking.then(|| Blink::new(self.model.identity() as u32));
        self.tick(0.0);
    }

    pub const fn blinking(&self) -> bool {
        self.blink.is_some()
    }

    fn head(&mut self) -> Option<Head> {
        let generation = self.model.generation();
        if let Some((of, head)) = self.head
            && of == generation
        {
            return head;
        }
        let head = Body::at_rest(&self.model)
            .ok()
            .and_then(|body| Head::measure(body.head, body.full_body));
        self.head = Some((generation, head));
        head
    }

    pub fn inputs(&self) -> LiveInputValues {
        let inputs = &self.inputs;
        LiveInputValues {
            controls: inputs.controls.iter().map(|(n, v)| (n.into(), v)).collect(),
            expressions: inputs
                .expressions
                .iter()
                .map(|(n, v)| (n.into(), v))
                .collect(),
            visemes: inputs.visemes.iter().map(|(n, v)| (n.into(), v)).collect(),
        }
    }

    /// Plays the model's clip named `name` from its start. `false` when the
    /// model has no such clip.
    pub fn play(&mut self, name: &str) -> bool {
        if !self.player.play(name) {
            return false;
        }
        self.tick(0.0);
        true
    }

    pub fn stop(&mut self) {
        self.player.stop();
        self.tick(0.0);
    }

    pub fn playing(&self) -> Option<Playing> {
        let sample = self.player.sample()?;
        Some(Playing {
            name: sample.name.to_owned(),
            time: sample.time,
            frame: sample.frame,
        })
    }

    /// `None` when nothing posed it and no driver claims it, or it does not exist.
    pub fn param_value(&self, id: &ParamId) -> Option<f32> {
        self.puppet.param_value(id)
    }

    /// The person's own pause, apart from editing. A playing clip keeps
    /// playing.
    pub fn set_motion_paused(&mut self, paused: bool) {
        self.motion_paused = paused;
        self.apply_motion();
    }

    pub const fn motion_paused(&self) -> bool {
        self.motion_paused
    }

    pub const fn motion_running(&self) -> bool {
        !self.held && !self.motion_paused
    }

    pub fn set_live_inputs(&mut self, inputs: &LiveInputs) {
        self.inputs.clone_from(inputs);
    }

    fn apply_motion(&mut self) {
        self.puppet
            .set_motion_responses_enabled(self.motion_running());
        self.tick(0.0);
    }

    /// Folds the puppet's own pose again, no time passing and no input
    /// applied, so scratch set on a puppet nothing ticks shows, such as a
    /// paused clip's frame put on it.
    pub fn refold(&mut self) {
        self.puppet.tick(&self.model, 0.0);
    }

    /// Evaluate one step of `dt` seconds: the voice, the shown expression,
    /// the gaze and the blink over the live inputs, and the playing clip,
    /// then the puppet. Returns whether the puppet is still moving: a voice
    /// is heard, a clip plays, the eyes blink, or an ease or a motion
    /// response has not settled. Viewports use [`Self::frame`] so two canvases do not step the
    /// puppet twice.
    pub fn tick(&mut self, dt: f32) -> bool {
        let fading = self.fades.step(dt);
        let turning = self.gaze.step(dt);
        if let Some(blink) = &mut self.blink {
            blink.step(dt);
        }
        let drives = self.voice.is_some()
            || self.blink.is_some()
            || !self.fades.is_empty()
            || !self.gaze.is_ahead();
        let inputs = if drives {
            self.driven.clone_from(&self.inputs);
            self.fades.raise(&mut self.driven.expressions);
            if let Ok(humanoid) = self.model.extension::<Humanoid>() {
                self.gaze.pose(humanoid, &mut self.driven.controls);
            }
            if let Some(blink) = &self.blink {
                blink.pose(&mut self.driven.controls);
            }
            if let Some(voice) = &self.voice {
                voice.raise_visemes(&mut self.driven.visemes);
            }
            &self.driven
        } else {
            &self.inputs
        };
        self.player
            .advance_with(&mut self.puppet, dt, Rig::of(&self.model), inputs);
        let motion = self.puppet.tick_with_root(&self.model, self.root, dt);
        motion.motion_responses
            || self.player.is_playing()
            || self.voice.is_some()
            || self.blink.is_some()
            || fading
            || turning
    }

    /// Advance to the animation frame stamped `now_ms`; ticks at most once per
    /// timestamp, since `requestAnimationFrame` gives one batch the same
    /// timestamp. Later callers get the same answer to whether it is still
    /// moving. `dt` is clamped to 100 ms so a tab returning from hidden does
    /// not integrate the whole gap.
    pub fn frame(&mut self, now_ms: f64) -> bool {
        if self.last_frame_ms != Some(now_ms) {
            let dt = self.last_frame_ms.map_or(0.0, |last| {
                ((now_ms - last) / 1000.0).clamp(0.0, 0.1) as f32
            });
            self.last_frame_ms = Some(now_ms);
            self.moving = self.tick(dt);
        }
        self.moving
    }

    /// Posed world-space bounds of the drawn geometry after the last tick;
    /// `None` when nothing is drawn. Drawn means what the render list counts,
    /// ignoring upload state.
    pub fn bounds(&self) -> Option<Bounds2> {
        drawn_bounds(&self.model, &self.puppet)
    }

    /// The edges of every drawn part's mesh in the pose of the last tick, the
    /// parts back to front and each edge of a part once: `x0, y0, x1, y1` per
    /// edge, in world units. Drawn as [`Self::bounds`] counts it.
    pub fn mesh_edges(&mut self) -> Vec<f32> {
        self.readout.mesh_edges(&self.model, &self.puppet)
    }

    /// The model's motion responses as the last tick left them, in the order
    /// they are evaluated, which puts a parent before the responses that
    /// follow it.
    pub fn motion_responses(&mut self) -> Vec<MotionResponseSample> {
        self.readout.motion_responses(&self.model, &self.puppet)
    }
}

/// World-space bounds of what `puppet`, ticked against `model`, draws in its
/// last tick's pose; `None` when nothing is drawn. Drawn means what the render
/// list counts, ignoring upload state.
#[must_use]
pub fn drawn_bounds(model: &Model, puppet: &Puppet) -> Option<Bounds2> {
    let transforms = puppet.transforms();
    let mut min = Vec2::splat(f32::INFINITY);
    let mut max = Vec2::splat(f32::NEG_INFINITY);
    drawables(model, puppet, |_, idx, part| {
        let Some(part) = part else {
            return;
        };
        for p in posed(part, transforms.get(idx)) {
            min = min.min(p);
            max = max.max(p);
        }
    });

    // Only an empty sweep leaves the seeds untouched; a NaN vertex would
    // also poison the box, and a camera fitted to NaN shows nothing at all.
    (min.x <= max.x && min.y <= max.y && min.is_finite() && max.is_finite())
        .then_some(Bounds2 { min, max })
}

/// Registering the same types again is a no-op, and no other type takes
/// these keys.
fn register_extensions() {
    let _ = catchlight_core::extension::register_official::<Animations>()
        .and_then(|()| catchlight_core::extension::register_official::<Humanoid>())
        .and_then(|()| catchlight_core::extension::register_official::<Expressions>())
        .and_then(|()| {
            catchlight_core::extension::register_official::<catchlight_extension_scene::Scene>()
        });
}

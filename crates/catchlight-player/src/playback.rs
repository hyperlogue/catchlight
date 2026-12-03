//! One model posed by live inputs, a clip and a voice.

use std::collections::BTreeMap;

use catchlight_core::geometry::{Bounds2, EvaluatedGeometry};
use catchlight_core::{LoadError, Model, ModelFormat, NodeKind, ParamId, Puppet, Vec2, load_model};
use catchlight_extension_animations::{AnimationPlayer, Animations, LiveInputs, Rig};
use catchlight_extension_expressions::{Expressions, Group, LipSync, ShapeReader};
use catchlight_extension_humanoid::{Body, Humanoid};
use serde::{Deserialize, Serialize};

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

/// A model and its puppet. Live inputs and the playing clip are never
/// written to the model.
pub struct Playback {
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
    /// `inputs` with the voice's visemes raised over them, for one tick.
    voiced: LiveInputs,
    held: bool,
    motion_paused: bool,
    /// Counts what may have moved the puppet's geometry.
    pose: u64,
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

    pub(crate) fn of(model: Model) -> Self {
        let puppet = Puppet::new(&model);
        let mut playback = Self {
            model,
            puppet,
            last_frame_ms: None,
            moving: false,
            player: AnimationPlayer::default(),
            inputs: LiveInputs::default(),
            voice: None,
            voiced: LiveInputs::default(),
            held: false,
            motion_paused: false,
            pose: 0,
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
        self.pose = self.pose.wrapping_add(1);
        &mut self.puppet
    }

    /// Changes whenever the puppet's geometry may have: on a tick, a model
    /// update or a scratch edit. Equal answers mean the same pose.
    #[must_use]
    pub const fn pose(&self) -> u64 {
        self.pose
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
        self.pose = self.pose.wrapping_add(1);
        // Eagerly: `node_idx` answers off the bake, and a caller may pose a
        // node the update just added before any frame runs.
        self.puppet.sync(&self.model);
        let clips = self
            .model
            .extension::<Animations>()
            .map(|animations| animations.clips().collect::<Vec<_>>())
            .unwrap_or_default();
        self.player.replace_clips(clips);
    }

    pub fn clips(&self) -> Vec<String> {
        self.model
            .extension::<Animations>()
            .map(|a| a.names().map(str::to_owned).collect())
            .unwrap_or_default()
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
            .map(|e| e.names(group).map(str::to_owned).collect())
            .unwrap_or_default()
    }

    /// The controls mapped onto a param.
    pub fn controls(&self) -> Vec<String> {
        self.model
            .extension::<Humanoid>()
            .map(|h| h.mappings().map(|(name, _)| name.to_owned()).collect())
            .unwrap_or_default()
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
            .map(|h| h.zones().map(|(name, _)| name.to_owned()).collect())
            .unwrap_or_default()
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
        match weight {
            Some(weight) => self.inputs.visemes.set(name, weight),
            None => {
                self.inputs.visemes.remove(name);
            }
        }
        self.tick(0.0);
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

    fn apply_motion(&mut self) {
        self.puppet
            .set_motion_responses_enabled(self.motion_running());
        self.tick(0.0);
    }

    /// Evaluate one step of `dt` seconds: the voice, the live inputs and the
    /// playing clip, then the puppet. Returns whether the puppet is still
    /// moving: a voice is heard, a clip plays or a motion response has not
    /// settled. Viewports use [`Self::frame`] so two canvases do not step the
    /// puppet twice.
    pub fn tick(&mut self, dt: f32) -> bool {
        let inputs = match &self.voice {
            Some(voice) => {
                self.voiced.clone_from(&self.inputs);
                voice.raise_visemes(&mut self.voiced.visemes);
                &self.voiced
            }
            None => &self.inputs,
        };
        self.player
            .advance_with(&mut self.puppet, dt, Rig::of(&self.model), inputs);
        let motion = self.puppet.tick(&self.model, dt);
        self.pose = self.pose.wrapping_add(1);
        motion.motion_responses || self.player.is_playing() || self.voice.is_some()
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
        let tree = self.puppet.tree();
        let transforms = self.puppet.transforms();
        // `enabled` is ANDed down the tree; depth-first visits parents first.
        let mut enabled_cum = vec![true; self.puppet.len()];
        let mut min = Vec2::splat(f32::INFINITY);
        let mut max = Vec2::splat(f32::NEG_INFINITY);

        tree.traverse_depth_first(|idx| {
            let Some(node) = self.puppet.get(idx) else {
                return;
            };
            let slot = idx.0 as usize;
            let enabled = node.enabled
                && tree
                    .get_parent(idx)
                    .and_then(|p| enabled_cum.get(p.0 as usize).copied())
                    .unwrap_or(true);
            if let Some(cell) = enabled_cum.get_mut(slot) {
                *cell = enabled;
            }
            if !enabled {
                return;
            }
            let part = match &node.kind {
                NodeKind::Part(part) => part,
                // A hidden composite hides its subtree, as the collector
                // decides it.
                NodeKind::Composite(composite)
                    if composite.blend_mode.hides_at(composite.opacity) =>
                {
                    if let Some(cell) = enabled_cum.get_mut(slot) {
                        *cell = false;
                    }
                    return;
                }
                _ => return,
            };
            if part
                .albedo_texture
                .is_none_or(|t| t.0 as usize >= self.model.texture_ids().len())
            {
                return;
            }
            if part.blend_mode.hides_at(part.opacity) {
                return;
            }
            let deform = part
                .deform_stack
                .is_active()
                .then(|| part.deform_stack.combined());
            let world = transforms.get(idx);
            let origin = part.mesh.origin;
            for (i, vertex) in part.mesh.vertices.iter().enumerate() {
                let offset = deform.and_then(|d| d.get(i).copied()).unwrap_or(Vec2::ZERO);
                let p = world.transform_point3((*vertex - origin + offset).extend(0.0));
                min = min.min(p.truncate());
                max = max.max(p.truncate());
            }
        });

        // Only an empty sweep leaves the seeds untouched; a NaN vertex would
        // also poison the box, and a camera fitted to NaN shows nothing at all.
        (min.x <= max.x && min.y <= max.y && min.is_finite() && max.is_finite())
            .then_some(Bounds2 { min, max })
    }
}

/// Registering the same types again is a no-op, and no other type takes
/// these keys.
fn register_extensions() {
    let _ = catchlight_core::extension::register_official::<Animations>()
        .and_then(|()| catchlight_core::extension::register_official::<Humanoid>())
        .and_then(|()| catchlight_core::extension::register_official::<Expressions>());
}

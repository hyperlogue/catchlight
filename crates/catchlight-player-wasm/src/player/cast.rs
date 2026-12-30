use super::{Drawn, Player, SharedScene};
use crate::Playback;
use catchlight_core::{
    Model, NodeId, ParamId, SortedMap, Vec2, camera::Framing, extension::Payload,
};
use catchlight_extension_scene::{Binding, Camera, Cast, Error, Placement};
use catchlight_player::composition::{Composition, transition};
use catchlight_wgpu::{BlurMode, PrepareOptions, SceneRenderer};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{cell::RefCell, rc::Rc};
use wasm_bindgen::prelude::*;

pub(super) struct Active {
    pub(super) cast: Composition,
    pub(super) renderer: SceneRenderer,
    pub(super) last_ms: Option<f64>,
}

#[wasm_bindgen]
pub struct CastPlayer {
    scene: SharedScene,
    models: SortedMap<String, Model>,
}
impl std::fmt::Debug for CastPlayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CastPlayer")
            .field("models", &self.models.len())
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Command {
    Install {
        cast: Cast,
        #[serde(default)]
        preview: bool,
    },
    Place {
        id: String,
        model: String,
        placement: Placement,
    },
    Slot {
        id: String,
        reset: bool,
    },
    Remove {
        id: String,
    },
    Bind {
        id: String,
        binding: Binding,
        remove: bool,
    },
    Enable {
        id: String,
        node: NodeId,
        enabled: Option<bool>,
    },
    Info {},
    BlurMode {
        disk: bool,
    },
    GetCamera {},
    Occupancy {
        id: String,
    },
    Clips {
        id: String,
    },
    Playing {
        id: String,
    },
    Play {
        id: String,
        clip: String,
    },
    Stop {
        id: String,
    },
    Control {
        id: String,
        name: String,
        value: Option<f32>,
    },
    Param {
        id: String,
        param: ParamId,
        value: f32,
    },
    Expression {
        id: String,
        name: String,
        value: Option<f32>,
    },
    Viseme {
        id: String,
        name: String,
        value: Option<f32>,
    },
    Voice {
        id: String,
    },
    ClearVoice {
        id: String,
    },
    Camera {
        camera: Camera,
    },
    Move {
        center: Vec2,
        height: f32,
        dolly: Option<f32>,
        duration: f64,
        easing: String,
    },
    Frame {
        ids: Vec<String>,
        zone: Option<String>,
        duration: f64,
        easing: String,
    },
    Seek {
        seconds: f64,
    },
    Pause {
        paused: bool,
    },
    Coordinates {
        point: Vec2,
        plane: Option<String>,
        inverse: bool,
    },
    Look {
        id: String,
        point: Option<Vec2>,
    },
    Pick {
        point: Vec2,
    },
}
impl CastPlayer {
    fn execute(&self, cmd: Command, size: Vec2) -> Result<Value, Error> {
        if !size.is_finite() || size.min_element() <= 0. {
            return Err(Error("empty scene viewport".into()));
        }
        let aspect = size.x / size.y;
        let mut drawn = self
            .scene
            .try_borrow_mut()
            .map_err(|_| Error("scene is busy".into()))?;
        let render = drawn
            .render
            .as_mut()
            .ok_or_else(|| Error("attach the scene viewport first".into()))?;
        if let Command::Install { cast, preview } = cmd {
            let lookup = |key: &str| self.models.get(key).cloned();
            let next = if preview {
                Composition::preview(cast, lookup, aspect)?
            } else {
                Composition::new(cast, lookup, aspect)?
            };
            if let Some(a) = &mut render.composition {
                next.prepare(&mut a.renderer)?;
                a.cast.install(next);
                a.last_ms = None;
            } else {
                let mut renderer = SceneRenderer::new(&render.renderer, PrepareOptions::default());
                next.prepare(&mut renderer)?;
                render.composition = Some(Active {
                    cast: next,
                    renderer,
                    last_ms: None,
                });
            }
            return Ok(Value::Null);
        }
        let active = render
            .composition
            .as_mut()
            .ok_or_else(|| Error("set a scene first".into()))?;
        let live = &mut active.cast;
        let mut edited = None;
        let result = match cmd {
            Command::BlurMode { disk } => {
                active.renderer.blur_mode = if disk {
                    BlurMode::Disk
                } else {
                    BlurMode::Gaussian
                };
                Value::Null
            }
            Command::Install { .. } => return Err(Error("unexpected install".into())),
            Command::Place {
                id,
                model,
                placement,
            } => {
                edited = Some(live.placing(id, model, placement));
                Value::Null
            }
            Command::Slot { id, reset } => {
                edited = Some(live.slot_change(&id, reset)?);
                Value::Null
            }
            Command::Bind {
                id,
                binding,
                remove,
            } => {
                edited = Some(live.binding(&id, binding, remove)?);
                Value::Null
            }
            Command::Remove { id } => {
                let mut c = live.cast().clone();
                let i = c
                    .placements
                    .iter()
                    .position(|p| p.id == id)
                    .ok_or_else(|| Error(format!("missing actor {id}")))?;
                if let Some(slot) = c.placements.remove(i).placement.cast_slot {
                    c.cleared.push(slot);
                }
                edited = Some(c);
                Value::Null
            }
            Command::Enable { id, node, enabled } => {
                let mut c = live.cast().clone();
                let map = if id.is_empty() {
                    &mut c.enabled
                } else {
                    &mut c
                        .placements
                        .iter_mut()
                        .find(|p| p.id == id)
                        .ok_or_else(|| Error(format!("missing actor {id}")))?
                        .placement
                        .enabled
                };
                if let Some(v) = enabled {
                    map.insert(node, v);
                } else {
                    map.remove(&node);
                }
                edited = Some(c);
                Value::Null
            }
            Command::GetCamera {} => json!(live.view.camera()),
            Command::Info {} => {
                json!({"layout":live.plan().layout,"warnings":live.plan().warnings,"cast":live.cast(),"camera":live.view.camera(),"order":live.contributions()})
            }
            Command::Occupancy { id } => json!(live.occupancy(&id)?),
            Command::Clips { id } => json!(live.playback_mut(&id)?.clips()),
            Command::Playing { id } => json!(live.playback_mut(&id)?.playing()),
            Command::Play { id, clip } => json!(live.playback_mut(&id)?.play(&clip)),
            Command::Stop { id } => {
                live.playback_mut(&id)?.stop();
                Value::Null
            }
            Command::Param { id, param, value } => {
                json!(live.playback_mut(&id)?.set_param(&param, value))
            }
            Command::Control { id, name, value } => {
                live.playback_mut(&id)?.set_control(&name, value);
                Value::Null
            }
            Command::Expression { id, name, value } => {
                live.playback_mut(&id)?.set_expression_weight(&name, value);
                Value::Null
            }
            Command::Viseme { id, name, value } => {
                live.playback_mut(&id)?.set_viseme_weight(&name, value);
                Value::Null
            }
            Command::Voice { id } => json!(live.playback_mut(&id)?.voice()),
            Command::ClearVoice { id } => {
                live.playback_mut(&id)?.clear_voice();
                Value::Null
            }
            Command::Camera { camera } => {
                live.view.set_camera(camera)?;
                Value::Null
            }
            Command::Move {
                center,
                height,
                dolly,
                duration,
                easing,
            } => {
                live.view.move_to_with_dolly(
                    Framing { center, height },
                    dolly,
                    transition(duration, &easing)?,
                )?;
                Value::Null
            }
            Command::Frame {
                ids,
                zone,
                duration,
                easing,
            } => {
                if let Some(to) = live.framing(&ids, zone.as_deref(), aspect)? {
                    live.view.move_to(to, transition(duration, &easing)?)?;
                    Value::Bool(true)
                } else {
                    Value::Bool(false)
                }
            }
            Command::Pause { paused } => {
                live.view.paused = paused;
                active.last_ms = None;
                Value::Null
            }
            Command::Seek { seconds } => {
                live.view.seek(seconds)?;
                active.last_ms = None;
                Value::Null
            }
            Command::Coordinates {
                point,
                plane,
                inverse,
            } => json!(live.coordinates(plane.as_deref(), point, size, inverse)?),
            Command::Look { id, point } => {
                live.look_at(&id, point, size)?;
                Value::Null
            }
            Command::Pick { point } => json!(live.pick(point, size)?),
        };
        if let Some(cast) = edited {
            let next = live.candidate(cast, &self.models, aspect)?;
            next.prepare(&mut active.renderer)?;
            live.install(next);
        }
        Ok(result)
    }
}
impl Default for CastPlayer {
    fn default() -> Self {
        Self::new()
    }
}
#[wasm_bindgen]
impl CastPlayer {
    #[wasm_bindgen(constructor)]
    #[must_use]
    pub fn new() -> Self {
        Self {
            scene: Rc::new(RefCell::new(Drawn::new(Playback::new()))),
            models: SortedMap::new(),
        }
    }
    #[must_use]
    pub fn player(&self) -> Player {
        Player::of(self.scene.clone())
    }
    pub fn load(&mut self, key: String, bytes: &[u8]) -> Result<(), String> {
        if self.models.contains_key(&key) {
            return Err(format!("duplicate model {key}"));
        }
        let playback = Playback::from_clm(bytes).map_err(|e| e.to_string())?;
        self.models.insert(key, playback.model().clone());
        Ok(())
    }
    pub fn release(&mut self, key: &str) {
        self.models.remove(key);
    }
    pub fn command(&self, request: &str, width: f32, height: f32) -> Result<String, String> {
        let request = serde_json::from_str(request).map_err(|e| e.to_string())?;
        let cmd: Command = Payload::Json(request).read().map_err(|e| e.to_string())?;
        let answer = self
            .execute(cmd, Vec2::new(width, height))
            .map_err(|e| e.to_string())?;
        serde_json::to_string(&answer).map_err(|e| e.to_string())
    }
    #[must_use]
    #[wasm_bindgen(js_name = hasActor)]
    pub fn has_actor(&self, id: &str) -> bool {
        self.scene
            .borrow_mut()
            .render
            .as_mut()
            .and_then(|r| r.composition.as_mut())
            .is_some_and(|active| active.cast.playback_mut(id).is_ok())
    }

    #[must_use]
    #[wasm_bindgen(js_name = voiceLatency)]
    pub fn voice_latency(&self, sample_rate: f32) -> f32 {
        super::voice_latency(sample_rate)
    }

    #[wasm_bindgen(js_name = pushVoice)]
    pub fn push_voice(
        &self,
        id: &str,
        samples: &[f32],
        sample_rate: f32,
        reader: Option<String>,
    ) -> Result<(), String> {
        let Some(reader) = super::shape_reader(reader.as_deref()) else {
            return Ok(());
        };
        let mut scene = self.scene.borrow_mut();
        let active = scene
            .render
            .as_mut()
            .and_then(|r| r.composition.as_mut())
            .ok_or("no scene")?;
        active
            .cast
            .playback_mut(id)
            .map_err(|e| e.to_string())?
            .push_voice(samples, sample_rate, reader);
        Ok(())
    }
}

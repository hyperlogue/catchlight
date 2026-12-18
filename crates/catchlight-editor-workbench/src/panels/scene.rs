//! Preview owns its camera and puppets. Exiting restores the editing view.
use crate::host::by_person;
use crate::{Mode, Refusal, Workbench};
use catchlight_editor_protocol::{Command, ErrorCode, Reply, ResponseBody, SessionId};
pub use catchlight_editor_server::scene_panel::{Form, Panel};
use catchlight_extension_scene::{Cast, Error};
use catchlight_player::composition::Composition;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Preview {
    image: Arc<Mutex<Composition>>,
    pub clear: bool,
    pub(crate) now: Option<Duration>,
}
impl Preview {
    pub fn lock(&self) -> MutexGuard<'_, Composition> {
        self.image.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Controls {
    pub panel: Arc<Panel>,
    pub preview: bool,
}

#[derive(Default, Debug)]
pub(crate) struct CachedPanel {
    value: std::cell::OnceCell<Result<Arc<Panel>, String>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Play(Option<String>),
    ShowSelection,
    Stop,
    Background,
    Focus(f32),
    Blur(f32),
    Observe(f32),
    Dolly(f32),
    Frame(Vec<String>),
}

fn bad(e: Error) -> Refusal {
    Refusal::new(ErrorCode::BadTarget, e.to_string())
}

impl Workbench {
    #[must_use]
    pub fn scene_controls(&self, session: SessionId) -> Option<Result<Controls, String>> {
        let replica = self.replica(session)?;
        let data = replica.panels.scene.value.get_or_init(|| {
            let command = Command::ScenePanel {
                session,
                selection: replica.selection().cloned(),
            };
            match self.host().handle(by_person(0, command)) {
                Reply::Ok {
                    body: ResponseBody::Scene { data },
                    ..
                } => serde_json::from_value(data)
                    .map(Arc::new)
                    .map_err(|e| e.to_string()),
                Reply::Err { message, .. } => Err(message),
                _ => Err("Missing scene controls".into()),
            }
        });
        Some(data.clone().map(|panel| Controls {
            panel,
            preview: replica.scene().lock().preview.is_some(),
        }))
    }

    pub fn submit_scene(
        &mut self,
        session: SessionId,
        panel: &Panel,
        cast: Option<&str>,
        form: &Form,
    ) -> Result<(), Refusal> {
        let revision = cast
            .and_then(|c| panel.casts.get(c))
            .map_or(0, |c| c.revision);
        let change =
            serde_json::json!({"form":form,"cast":cast,"models":panel.models,"revision":revision});
        self.send_quiet(Command::SceneApply {
            session,
            if_rev: panel.rev,
            change,
        })?;
        if let Some(replica) = self.replica_mut(session) {
            replica.with_scene(|s| s.preview = None);
        }
        Ok(())
    }

    pub fn preview_scene(
        &mut self,
        session: SessionId,
        panel: &Panel,
        action: &Action,
    ) -> Result<(), Refusal> {
        let replica = self
            .replica(session)
            .ok_or_else(|| Refusal::no_replica(session))?;
        let [w, h] = replica.scene().lock().viewport();
        let aspect = w.max(1) as f32 / h.max(1) as f32;
        if let Action::Play(_) | Action::ShowSelection = action {
            if replica.mode() != Mode::Arrange {
                return Err(Refusal::new(
                    ErrorCode::BadTarget,
                    "Switch to Arrange to preview the scene.",
                ));
            }
            let mut cast = if let Action::Play(Some(id)) = action {
                panel
                    .casts
                    .get(id)
                    .and_then(|c| c.cast.clone())
                    .ok_or_else(|| Refusal::new(ErrorCode::BadTarget, "Choose a saved cast."))?
            } else {
                Cast {
                    scene: panel.scene.clone(),
                    ..Cast::default()
                }
            };
            if matches!(action, Action::ShowSelection) {
                let mut node = replica.selection();
                while let Some(id) = node {
                    cast.enabled.insert(id.clone(), true);
                    node = replica.model().node(id).and_then(|n| n.parent());
                }
            }
            if panel.rev != replica.rev() {
                return Err(Refusal::new(
                    ErrorCode::RevisionConflict,
                    "Refresh the scene.",
                ));
            }
            let mut assets =
                std::collections::BTreeMap::from([(panel.scene.clone(), replica.model().clone())]);
            for member in &cast.placements {
                let key = &member.model;
                if assets.contains_key(key) {
                    continue;
                }
                let if_rev = *panel.models.get(key).ok_or_else(|| {
                    Refusal::new(ErrorCode::BadTarget, format!("Missing model {key}"))
                })?;
                let command = Command::SceneAsset {
                    session,
                    model: key.clone(),
                    if_rev,
                };
                let (reply, bytes) = self.host().handle_with(
                    by_person(0, command),
                    catchlight_editor_server::Attachments::none(),
                );
                if let Reply::Err { code, message, .. } = reply {
                    return Err(Refusal::new(code, message));
                }
                let bytes = bytes.ok_or_else(|| {
                    Refusal::new(ErrorCode::BadTarget, format!("No data for {key}"))
                })?;
                let model = catchlight_core::Model::from_clm_bytes(&bytes.bytes)
                    .map_err(|e| Refusal::new(ErrorCode::BadTarget, e.to_string()))?;
                assets.insert(key.clone(), model);
            }
            let mut image =
                Composition::preview(cast, |k| assets.get(k).cloned(), aspect).map_err(bad)?;
            if !matches!(action, Action::Play(Some(_)))
                && let Some(f) = image.framing(&[], None, aspect).map_err(bad)?
            {
                image
                    .view
                    .move_to(f, catchlight_core::camera::CameraTransition::CUT)
                    .map_err(bad)?;
            }
            let replica = self
                .replica_mut(session)
                .ok_or_else(|| Refusal::no_replica(session))?;
            replica.cancel_gesture();
            replica.with_scene(|s| {
                s.preview = Some(Preview {
                    image: Arc::new(Mutex::new(image)),
                    clear: true,
                    now: None,
                });
            });
            return Ok(());
        }
        let replica = self
            .replica_mut(session)
            .ok_or_else(|| Refusal::no_replica(session))?;
        replica.with_scene(|scene| {
            if matches!(action, Action::Stop) {
                scene.preview = None;
                return Ok(());
            }
            let Some(preview) = &mut scene.preview else {
                return Ok(());
            };
            if matches!(action, Action::Background) {
                preview.clear = !preview.clear;
                return Ok(());
            }
            preview.now = None;
            let mut image = preview.lock();
            if let Action::Frame(ids) = action {
                if let Some(f) = image.framing(ids, None, aspect).map_err(bad)? {
                    image.view.move_to(f, Default::default()).map_err(bad)?;
                }
                return Ok(());
            }
            let mut c = image.view.camera();
            match action {
                Action::Focus(d) => c.focus_depth += d,
                Action::Blur(d) => c.defocus_strength = (c.defocus_strength + d).max(0.),
                Action::Observe(d) => c.observer.x += d,
                Action::Dolly(d) => c.dolly = (c.dolly + d).max(-0.95),
                _ => return Ok(()),
            }
            image.view.set_camera(c).map_err(bad)
        })
    }
}

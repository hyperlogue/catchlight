//! A session's tuning controls, read and changed through the Project's
//! tuning API on the session's model and the files kept with it, so an
//! agent reaches them while the Editor holds the Project.

use catchlight_editor_protocol::{Command, EditStamp, ResponseBody};
use catchlight_project::tuning::{self, TuningEdit};
use catchlight_project::{ProjectModel, ProjectStore};
use serde_json::Value;

use crate::session::{Captured, Session};
use crate::{Editor, EditorError, Payload};

/// The session's model and its files, as its Project holds them.
fn held(s: &Session) -> ProjectModel {
    ProjectModel {
        name: s.title.clone(),
        model: s.model.clone(),
        files: s.files.files().clone(),
    }
}

fn parse(update: Value) -> Result<TuningEdit, EditorError> {
    serde_json::from_value(update)
        .map_err(|e| EditorError::BadRequest(format!("the tuning update: {e}")))
}

/// What `catchlight-cli project tuning` prints of `held`, with the
/// session's revision and whether this is a preview.
fn report(
    s: &Session,
    held: &ProjectModel,
    store: &dyn ProjectStore,
    definition: Option<&str>,
    preview: bool,
) -> Result<Value, EditorError> {
    let inspection = tuning::inspect(held, store, definition).map_err(EditorError::Tuning)?;
    let mut report =
        serde_json::to_value(inspection).map_err(|e| EditorError::BadRequest(e.to_string()))?;
    if let Some((_, model)) = &s.placed {
        report["model"] = model.as_str().into();
    }
    report["preview"] = preview.into();
    report["revision"] = s.rev.into();
    Ok(report)
}

impl Editor {
    /// `stamp` is recorded with an update.
    pub(crate) fn tuning(
        &self,
        command: Command,
        stamp: &EditStamp,
        payload: &mut Option<Payload>,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        match command {
            Command::TuningGet {
                session,
                definition,
            } => self.with_session_captured(session, |s| {
                let store = s.files.store();
                Ok(ResponseBody::Tuning {
                    report: report(s, &held(s), &*store, definition.as_deref(), false)?,
                })
            }),
            Command::TuningUpdate {
                session,
                if_rev,
                update,
            } => {
                let edit = parse(update)?;
                let captured = self.edit_session_captured(session, stamp, |s| {
                    s.check_revision(Some(if_rev))?;
                    let mut held = held(s);
                    let store = s.files.store();
                    tuning::update(&mut held, &*store, edit).map_err(EditorError::Tuning)?;
                    s.model.replace_from(&held.model);
                    s.files.replace(held.files.clone());
                    report(s, &held, &*store, None, false)
                })?;
                let mut report = captured.value;
                if let Some(rev) = captured.rev {
                    report["revision"] = rev.into();
                }
                Ok(Captured {
                    value: ResponseBody::Tuning { report },
                    rev: captured.rev,
                })
            }
            Command::TuningPreview {
                session,
                if_rev,
                update,
                render,
            } => {
                let edit = parse(update)?;
                if render.as_ref().is_some_and(|r| r.version.is_some()) {
                    return Err(EditorError::BadRequest(
                        "a tuning preview draws the live model tuned, not a version".into(),
                    ));
                }
                if render.as_ref().is_some_and(|r| {
                    r.beside.is_some()
                        || r.tile.is_some()
                        || !r.poses.is_empty()
                        || r.columns.is_some()
                        || r.focus.is_some()
                        || r.scale.is_some()
                }) {
                    return Err(EditorError::BadRequest(
                        "a tuning preview draws one picture through a camera".into(),
                    ));
                }
                let captured = self.with_session_captured(session, |s| {
                    s.check_revision(Some(if_rev))?;
                    let mut held = held(s);
                    let store = s.files.store();
                    tuning::update(&mut held, &*store, edit).map_err(EditorError::Tuning)?;
                    Ok((report(s, &held, &*store, None, true)?, held.model))
                })?;
                let (report, model) = captured.value;
                if let Some(options) = render {
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        *payload = Some(Payload {
                            content_type: "image/png",
                            bytes: self.render_model(session, &model, &options)?,
                        });
                    }
                    #[cfg(target_arch = "wasm32")]
                    {
                        let _ = (model, options, payload);
                        return Err(EditorError::NativeOnly);
                    }
                }
                Ok(Captured {
                    value: ResponseBody::Tuning { report },
                    rev: captured.rev,
                })
            }
            other => Err(EditorError::BadRequest(format!(
                "{} is not a tuning command",
                other.tag()
            ))),
        }
    }
}

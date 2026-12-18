//! What changed between two of a session's models, told as
//! `catchlight-cli diff` tells it of two files, with their tuning.

use catchlight_core::Model;
use catchlight_core::formats::clm::ClmFile;
use catchlight_diff::{Change, Kind, What};
use catchlight_editor_protocol::{
    FieldChange, ModelAt, ModelChange, ModelChangeKind, ModelItemKind, ResponseBody, SessionId,
};
use catchlight_project::tuning::{self, TuningSummary};
use catchlight_project::{Files, ProjectModel, ProjectStore};

use crate::session::{Captured, Session};
use crate::{Editor, EditorError};

/// One side as the session holds it, taken under its lock and decoded and
/// compared outside it.
enum Taken {
    Model(Box<Model>, Files),
    /// A version's `.clm`, with the files its tuning was saved in.
    Saved(Vec<u8>, Files),
}

fn take(s: &Session, at: ModelAt) -> Result<Taken, EditorError> {
    match at {
        ModelAt::Live => Ok(Taken::Model(
            Box::new(s.model.clone()),
            s.files.files().clone(),
        )),
        ModelAt::Version { version } => {
            let (_, bytes) = s.versions.bytes(&s.files, version)?;
            Ok(Taken::Saved(bytes, s.files.with_version_tuning(version)?))
        }
        ModelAt::Revision { revision } => {
            let entry = s.history.resolve(revision)?;
            let model = Box::new(s.history.model_at(entry)?.clone());
            // As going back to the entry would: tuning stays as it is now
            // where the entry kept none of its own.
            let files = match s.files_at.get(&entry) {
                Some(files) if entry != s.history.current() => files,
                _ => s.files.files(),
            };
            Ok(Taken::Model(model, files.clone()))
        }
    }
}

fn read(
    taken: Taken,
    name: &str,
    store: &dyn ProjectStore,
) -> Result<(ClmFile, Option<TuningSummary>), EditorError> {
    let (model, files) = match taken {
        Taken::Model(model, files) => (*model, files),
        Taken::Saved(bytes, files) => (Model::from_clm_bytes(&bytes)?, files),
    };
    let file = model.to_clm_file()?;
    let held = ProjectModel {
        name: name.to_owned(),
        model,
        files,
    };
    let tuning = tuning::read(&held, store).map_err(EditorError::Tuning)?;
    Ok((file, tuning))
}

/// The rig a side was made by, from its character job's record: when it
/// was made, and from which layers and settings.
fn rig_of(s: &Session, at: ModelAt) -> Option<crate::character_job::RigMark> {
    let bytes = match at {
        ModelAt::Live => s.files.read(crate::character_job::RECORD).ok()??,
        ModelAt::Version { version } => s.versions.job(&s.files, version).ok()??,
        ModelAt::Revision { .. } => return None,
    };
    crate::character_job::rig_mark(&bytes)
}

impl Editor {
    pub(crate) fn model_diff(
        &self,
        session: SessionId,
        from: ModelAt,
        to: Option<ModelAt>,
    ) -> Result<Captured<ResponseBody>, EditorError> {
        let captured = self.with_session_captured(session, |s| {
            let to = to.unwrap_or(ModelAt::Live);
            let a = take(s, from)?;
            let b = take(s, to)?;
            let rigs = (rig_of(s, from), rig_of(s, to));
            Ok((a, b, s.title.clone(), s.files.store(), rigs))
        })?;
        let (a, b, name, store, rigs) = captured.value;
        let (a_file, a_tuning) = read(a, &name, &*store)?;
        let (b_file, b_tuning) = read(b, &name, &*store)?;
        let diff = catchlight_diff::files(&a_file, &b_file).and(catchlight_diff::tuning(
            a_tuning.as_ref(),
            b_tuning.as_ref(),
        ));
        let rebuilt = match rigs {
            (Some(was), Some(now)) if was.at != now.at => {
                let from = match (was.layers == now.layers, was.settings == now.settings) {
                    (true, true) => "",
                    (false, true) => " from other layers",
                    (true, false) => " with other rig settings",
                    (false, false) => " from other layers and rig settings",
                };
                Some(format!("rig rebuilt{from}"))
            }
            _ => None,
        };
        let (summary, plain) = match &rebuilt {
            Some(what) => (diff.rebuilt_summary(what), diff.rebuilt_for_person(what)),
            None => (diff.summary(), diff.for_person()),
        };
        Ok(Captured {
            value: ResponseBody::ModelDiff {
                changes: diff.changes.into_iter().map(wire).collect(),
                summary,
                plain,
            },
            rev: captured.rev,
        })
    }
}

fn wire(change: Change) -> ModelChange {
    ModelChange {
        kind: match change.kind {
            Kind::Node => ModelItemKind::Node,
            Kind::Mesh => ModelItemKind::Mesh,
            Kind::MotionResponse => ModelItemKind::MotionResponse,
            Kind::Param => ModelItemKind::Param,
            Kind::Texture => ModelItemKind::Texture,
            Kind::Binding => ModelItemKind::Binding,
            Kind::Weld => ModelItemKind::Weld,
            Kind::Animation => ModelItemKind::Animation,
            Kind::Expression => ModelItemKind::Expression,
            Kind::Viseme => ModelItemKind::Viseme,
            Kind::Extension => ModelItemKind::Extension,
            Kind::Tuning => ModelItemKind::Tuning,
            Kind::Model => ModelItemKind::Model,
        },
        item: change.item,
        change: match change.what {
            What::Added => ModelChangeKind::Added,
            What::Removed => ModelChangeKind::Removed,
            What::Changed => ModelChangeKind::Changed,
            What::Reordered => ModelChangeKind::Reordered,
        },
        fields: change
            .fields
            .into_iter()
            .map(|field| FieldChange {
                field: field.name,
                before: field.before,
                after: field.after,
            })
            .collect(),
    }
}

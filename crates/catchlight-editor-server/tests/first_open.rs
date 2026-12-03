//! The first model a process opens reads its official extensions as every
//! later one does. Alone in its binary, so nothing registered them before.

use catchlight_core::{InterpolateMode, Model, ModelParam, Name, ParamId};
use catchlight_editor_protocol::{Command, Reply, Request, ResponseBody, SessionSource};
use catchlight_editor_server::{Attachments, Editor};
use catchlight_extension_animations::{Animations, Clip, Keyframe, Lane, LaneTarget};

#[test]
fn a_param_deleted_in_the_first_model_opened_drops_its_lane() {
    let jaw = ParamId::new("jaw").unwrap();
    let mut model = Model::new();
    model
        .add_param_with_id(
            jaw.clone(),
            ModelParam::new(Name::truncated("jaw"), 0.0, 1.0, 0.0),
        )
        .unwrap();
    *model.extension_or_default::<Animations>().unwrap() = Animations::from_clips([Clip {
        timestep: 0.1,
        length: 12,
        lanes: vec![Lane::new(
            LaneTarget::Param(jaw.clone()),
            InterpolateMode::Linear,
            vec![Keyframe {
                frame: 0,
                value: 1.0,
            }],
        )],
        ..Clip::new("talk")
    }]);
    let bytes = model.to_clm_bytes().unwrap();

    let editor = Editor::new();
    let mut attachments = Attachments::none();
    attachments.insert("model", bytes);
    let session = match editor
        .handle_with(
            Request {
                id: 1,
                command: Command::SessionNew {
                    name: None,
                    source: Some(SessionSource::Clm {}),
                },
            },
            attachments,
        )
        .0
    {
        Reply::Ok {
            body: ResponseBody::Session { session, .. },
            ..
        } => session,
        other => panic!("session_create: {other:?}"),
    };
    let ok = |id, command| match editor.handle(Request { id, command }) {
        Reply::Ok { body, .. } => body,
        other => panic!("expected Ok, got {other:?}"),
    };
    // Nothing reads the clips before the delete: a typed read would decode
    // them whatever the registry held.
    ok(
        3,
        Command::ParamDelete {
            session,
            param: jaw,
        },
    );
    let ResponseBody::ExtensionWarnings { warnings } =
        ok(4, Command::ExtensionWarnings { session })
    else {
        panic!("extension_warnings");
    };
    assert!(
        warnings.is_empty(),
        "the extension dropped the lane, leaving no removed reference: {warnings:?}"
    );
    let ResponseBody::Clips { clips } = ok(5, Command::ClipList { session }) else {
        panic!("clip_list");
    };
    assert!(clips[0].lanes.is_empty());
}

#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

//! Exporting the preview: where it goes, the frame the app renders, the
//! file written, and the mesh-draft guard before it.

mod common;

use std::path::Path;

use catchlight_core::{NodeId, Vec2};
use catchlight_editor_protocol::{
    Camera, Command, MeshSetArgs, NodeKindArg, Request, ResponseBody, SessionId, TextureEncoding,
};
use catchlight_editor_server::Attachments;
use catchlight_editor_workbench::panels::Question;
use catchlight_editor_workbench::panels::export::{EXPORTED, preview_name};
use catchlight_editor_workbench::{
    Answer, Backdrop, Content, Guarded, Mode, PromptKind, Workbench,
};

use common::{Bench, body, gated, granted, root};

fn lan() -> (Bench, SessionId, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lan.clm");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/characters/lan.clm"),
        &file,
    )
    .unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    bench.workbench.open_file(&file).unwrap();
    bench.settle();
    let session = bench.workbench.active().unwrap();
    (bench, session, dir)
}

/// The only prompt, which must be the export's question.
fn location(wb: &Workbench) -> (catchlight_editor_workbench::PromptId, String) {
    let prompt = wb.prompts().next().unwrap();
    let PromptKind::Panel {
        question: Question::ExportLocation(asked),
        ..
    } = &prompt.kind
    else {
        panic!("not the export's question: {prompt:?}");
    };
    (prompt.id, asked.name.clone())
}

#[test]
fn the_preview_is_rendered_by_the_app_and_written_on_a_job() {
    let (mut bench, session, dir) = lan();
    let wb = &mut bench.workbench;
    let shown = wb.export_view(session);
    assert_eq!(shown.label, "Export preview…");
    assert_eq!(shown.name, "lan.png");
    assert!(shown.enabled);
    wb.replica_mut(session).unwrap().set_viewport([64, 48]);
    assert!(wb.export_frame(session).is_none(), "nothing asked yet");

    // Cancelled at the dialog: nothing is wanted.
    wb.export_preview(session).unwrap();
    let (id, name) = location(wb);
    assert_eq!(name, "lan.png");
    wb.answer(id, Answer::Cancel).unwrap();
    assert!(wb.export_frame(session).is_none());

    wb.export_preview(session).unwrap();
    let (id, _) = location(wb);
    let out = dir.path().join("out.png");
    wb.answer(id, Answer::Location(out.clone())).unwrap();
    let request = wb.export_frame(session).unwrap();
    assert_eq!(request.size, [64, 48]);
    assert_eq!(request.session, session);
    assert!(
        request.scene.lock().view().params().len() > 1,
        "lan's scene"
    );

    // The app renders it and hands the pixels back.
    let rgba = vec![200u8; 64 * 48 * 4];
    let job = wb.deliver_export_frame(session, [64, 48], rgba).unwrap();
    assert!(wb.jobs().iter().any(|j| j.id == job));
    assert!(!wb.export_view(session).enabled, "while it writes");
    assert!(wb.export_frame(session).is_none(), "taken");
    bench.settle();
    let wb = &bench.workbench;
    assert_eq!(wb.notices().last().unwrap().text, EXPORTED);
    let written = image::open(&out).unwrap();
    assert_eq!((written.width(), written.height()), (64, 48));
    assert!(wb.export_view(session).enabled);
}

#[test]
fn a_frame_of_the_wrong_size_is_refused_with_a_notice() {
    let (mut bench, session, dir) = lan();
    let wb = &mut bench.workbench;
    wb.export_preview(session).unwrap();
    let (id, _) = location(wb);
    let out = dir.path().join("out.png");
    wb.answer(id, Answer::Location(out.clone())).unwrap();
    wb.deliver_export_frame(session, [4, 4], vec![0; 10])
        .unwrap();
    assert!(
        wb.deliver_export_frame(session, [4, 4], vec![0; 64])
            .is_err(),
        "only the frame asked for"
    );
    bench.settle();
    let text = &bench.workbench.notices().last().unwrap().text;
    assert!(
        text.starts_with("The preview could not be exported"),
        "{text}"
    );
    assert!(!out.exists());
}

/// A 16-texel opaque TGA.
fn tga() -> Vec<u8> {
    let mut bytes = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 16, 0, 16, 0, 32, 0x28];
    for _ in 0..16 * 16 {
        bytes.extend_from_slice(&[40, 80, 160, 255]);
    }
    bytes
}

#[test]
fn an_unapplied_mesh_draft_asks_before_the_export() {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    let session = wb.new_session().unwrap();
    let top = root(wb, session);
    let ResponseBody::Node { node: part, .. } = wb
        .send(Command::NodeAdd {
            session,
            parent: top,
            kind: NodeKindArg::Part,
            name: Some("Square".into()),
            node: None,
        })
        .unwrap()
        .body
    else {
        panic!("no part");
    };
    wb.send(Command::MeshSet {
        session,
        if_rev: None,
        edit: MeshSetArgs {
            node: part.clone(),
            verts: vec![[-8.0, -8.0], [8.0, -8.0], [8.0, 8.0], [-8.0, 8.0]],
            uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
            indices: vec![[0, 1, 2], [0, 2, 3]],
            origin: [0.0, 0.0],
            deform_mapping: None,
        },
    })
    .unwrap();
    let mut attachments = Attachments::none();
    attachments.insert("texture", tga());
    let (reply, _) = bench.host.handle_with(
        Request {
            id: 7000,
            command: Command::TextureAdd {
                session,
                node: part.clone(),
                encoding: TextureEncoding::Tga,
                texture: None,
            },
        },
        attachments,
    );
    body(reply);
    let wb = &mut bench.workbench;
    wb.pump();
    wb.select(session, Some(part)).unwrap();
    wb.set_mode(session, Mode::Mesh).unwrap();
    let replica = wb.replica_mut(session).unwrap();
    replica.select_all_vertices();
    replica.nudge_vertices(Vec2::new(2.0, 0.0));

    wb.export_preview(session).unwrap();
    let prompt = wb.prompts().next().unwrap().clone();
    assert!(matches!(
        prompt.kind,
        PromptKind::MeshDraft {
            action: Guarded::Export,
            ..
        }
    ));
    wb.answer(prompt.id, Answer::Apply).unwrap();
    assert_eq!(wb.replica(session).unwrap().mode(), Mode::Arrange);
    // The UI runs the export it was handed back; nothing asks again.
    assert_eq!(wb.take_resumed(), Some(Guarded::Export));
    wb.export_preview(session).unwrap();
    let (_, name) = location(wb);
    let title = wb.replica(session).unwrap().title().to_owned();
    assert_eq!(name, preview_name(&title));
}

#[test]
fn a_version_on_show_is_what_is_exported() {
    let (mut bench, session, _dir) = lan();
    let wb = &mut bench.workbench;
    let live = Camera {
        center: [1.0, 2.0],
        height: 345.0,
    };
    wb.replica_mut(session).unwrap().set_camera(live);
    wb.save_version(session, "").unwrap();
    bench.settle();
    bench.workbench.open_version(session, 1).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    wb.export_preview(session).unwrap();
    let (id, _) = location(wb);
    wb.answer(id, Answer::Location("/nowhere/v.png".into()))
        .unwrap();
    let request = wb.export_frame(session).unwrap();
    let shown = wb.viewing(session).unwrap().replica().camera();
    assert_eq!(request.scene.lock().camera().height, shown.height);
    assert_ne!(shown.height, live.height);
    wb.cancel_export(session);
    assert!(wb.export_frame(session).is_none());
}

#[test]
fn preview_names_drop_the_model_extension() {
    assert_eq!(preview_name("lan.clm"), "lan.png");
    assert_eq!(preview_name("Hero.CLM"), "Hero.png");
    assert_eq!(preview_name("untitled"), "untitled.png");
    assert_eq!(preview_name(".clm"), "model.png");
}

/// Asks for a frame, as the save dialog's answer would.
fn want(wb: &mut Workbench, session: SessionId) {
    wb.export_preview(session).unwrap();
    let (id, _) = location(wb);
    wb.answer(id, Answer::Location("/nowhere/out.png".into()))
        .unwrap();
}

#[test]
fn the_exported_frame_is_the_posed_model_on_the_canvas_in_every_mode() {
    let (mut bench, session, _dir) = lan();
    let wb = &mut bench.workbench;
    let arrange = Camera {
        center: [3.0, 4.0],
        height: 900.0,
    };
    wb.replica_mut(session).unwrap().set_camera(arrange);

    want(wb, session);
    let request = wb.export_frame(session).unwrap();
    assert_eq!(request.look.backdrop, Backdrop::Canvas);
    assert_eq!(request.look.content, Content::Model);
    assert!(request.look.camera.is_none(), "the scene's own camera");

    // Exporting leaves a clean mesh draft first, but mesh mode can come back
    // before the app renders: it shows the part's artwork, and the export
    // still shows the model, through the camera arrange mode left.
    wb.select(session, Some(NodeId::new("face").unwrap()))
        .unwrap();
    wb.set_mode(session, Mode::Mesh).unwrap();
    assert_eq!(
        wb.replica(session).unwrap().scene().lock().content(),
        Content::Nothing
    );
    let request = wb.export_frame(session).unwrap();
    assert_eq!(request.look.backdrop, Backdrop::Canvas);
    assert_eq!(request.look.content, Content::Model);
    let camera = request.look.camera.unwrap();
    assert_eq!(
        (camera.center, camera.height),
        (arrange.center, arrange.height)
    );
    wb.cancel_export(session);
    wb.set_mode(session, Mode::Arrange).unwrap();

    // A version on show is drawn through its own camera.
    wb.save_version(session, "").unwrap();
    bench.settle();
    bench.workbench.open_version(session, 1).unwrap();
    bench.settle();
    let wb = &mut bench.workbench;
    want(wb, session);
    let request = wb.export_frame(session).unwrap();
    assert_eq!(request.look.backdrop, Backdrop::Canvas);
    assert_eq!(request.look.content, Content::Model);
    assert!(request.look.camera.is_none());
}

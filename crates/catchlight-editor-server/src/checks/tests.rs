//! Each check on a small model made to show what it looks for, and on one
//! that shows nothing.

use catchlight_core::formats::clm::{ClmIndices, ClmMesh, TextureAlpha, TextureEncoding};
use catchlight_core::{
    BindingKey, BindingTarget, Model, ModelNode, ModelNodeKind, ModelParam, ModelPart,
    ModelTexture, MotionResponse, Name, NodeId, ParamId, ResponseInput, ResponseSource,
    ScalarTarget, SeededHex,
};
use catchlight_editor_protocol::*;

use crate::{Attachments, Editor, Payload};

/// Texels each way of every texture: about one a world unit.
const TEXELS: u32 = 512;

/// A model of square-textured quads and the params that move them.
struct Doll {
    model: Model,
    hex: SeededHex,
    root: NodeId,
}

impl Doll {
    fn new() -> Self {
        let model = Model::new();
        let root = model.root().expect("a fresh model has one root").clone();
        Self {
            model,
            hex: SeededHex::new(7),
            root,
        }
    }

    /// An opaque black quad over `[x0, y0, x1, y1]`, clear over the texels
    /// `hole` covers.
    fn quad(
        &mut self,
        name: &str,
        [x0, y0, x1, y1]: [f32; 4],
        z: f32,
        hole: Option<[u32; 4]>,
    ) -> NodeId {
        let mut node = ModelNode::new(
            name,
            ModelNodeKind::Part(ModelPart::new(ClmMesh {
                verts: vec![x0, y0, x1, y0, x1, y1, x0, y1],
                uvs: vec![0.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0],
                indices: ClmIndices::U16(vec![0, 1, 2, 0, 2, 3]),
                origin: [0.0, 0.0],
            })),
        );
        node.properties.z_order = z;
        let id = self
            .model
            .add_node(&self.root, node, &mut self.hex)
            .expect("add a part");
        let image = image::RgbaImage::from_fn(TEXELS, TEXELS, |x, y| {
            let clear = hole.is_some_and(|[hx0, hy0, hx1, hy1]| {
                (hx0..hx1).contains(&x) && (hy0..hy1).contains(&y)
            });
            image::Rgba([20, 20, 20, if clear { 0 } else { 255 }])
        });
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::from(image)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .expect("encode a png");
        let texture = ModelTexture {
            encoding: TextureEncoding::Png,
            alpha: TextureAlpha::Straight,
            data: bytes.into_inner().into(),
        };
        self.model
            .add_texture(&id, texture, &mut self.hex)
            .expect("add a texture");
        id
    }

    fn param(&mut self, id: &str) -> ParamId {
        let param = ParamId::new(id).expect("an id");
        self.model
            .add_param_with_id(
                param.clone(),
                ModelParam::new(Name::truncated(id), -1.0, 1.0, 0.0),
            )
            .expect("add a param");
        param
    }

    /// `param` from -1 to 1 moves `node` by `-by` to `by` along `target`.
    fn slide(&mut self, param: &ParamId, node: &NodeId, target: ScalarTarget, by: f32) {
        let key = BindingKey::new(param.clone(), node.clone(), BindingTarget::Scalar(target));
        self.model
            .add_binding_with_positions(&key, vec![vec![0.0, 0.5, 1.0]])
            .expect("add a binding");
        for (cell, value) in [(0, -by), (1, 0.0), (2, by)] {
            self.model
                .set_binding_key(&key, [cell, 0], value)
                .expect("set a key");
        }
    }

    /// A barely damped response to `input` that drives `output`.
    fn sway(&mut self, input: &ParamId, output: &ParamId) {
        let response = MotionResponse {
            inputs: vec![ResponseInput {
                source: ResponseSource::PoseParam {
                    param: input.clone(),
                },
                gain: 1.0,
            }],
            period_s: 0.5,
            damping_ratio: 0.02,
            output_param: Some(output.clone()),
        };
        let node = ModelNode::new("sway", ModelNodeKind::MotionResponse(response));
        self.model
            .add_node(&self.root, node, &mut self.hex)
            .expect("add a response");
    }

    fn open(self, editor: &Editor) -> SessionId {
        let mut attachments = Attachments::none();
        attachments.insert(
            "model",
            self.model.to_clm_bytes().expect("encode the model"),
        );
        match ok(editor.handle_with(
            Request::new(
                0,
                Command::SessionNew {
                    name: Some("doll".into()),
                    source: Some(SessionSource::Clm {}),
                },
            ),
            attachments,
        )) {
            (ResponseBody::Session { session, .. }, _) => session,
            other => panic!("{other:?}"),
        }
    }
}

fn ok((reply, payload): (Reply, Option<Payload>)) -> (ResponseBody, Option<Payload>) {
    match reply {
        Reply::Ok { body, .. } => (body, payload),
        other => panic!("{other:?}"),
    }
}

fn send(editor: &Editor, command: Command) -> (ResponseBody, Option<Payload>) {
    ok(editor.handle_with(Request::new(1, command), Attachments::none()))
}

fn seams(editor: &Editor, session: SessionId) -> SeamsCheck {
    match send(
        editor,
        Command::CheckSeams {
            session,
            version: None,
            clip: None,
            animation: None,
            sheet: false,
        },
    ) {
        (ResponseBody::CheckSeams { check, .. }, _) => *check,
        other => panic!("{other:?}"),
    }
}

fn motion(editor: &Editor, session: SessionId, clip: u64) -> MotionCheck {
    match send(
        editor,
        Command::CheckMotion {
            session,
            version: None,
            clip: Some(clip),
            animation: None,
            sheet: false,
        },
    ) {
        (ResponseBody::CheckMotion { check, .. }, _) => *check,
        other => panic!("{other:?}"),
    }
}

/// A one-second review clip of `param` through `keys`, `(frame, value)`.
fn clip(
    editor: &Editor,
    session: SessionId,
    param: &ParamId,
    keys: &[(u32, f32)],
    how: LaneInterpolation,
) -> u64 {
    let lane = ClipLane {
        param: Some(param.clone()),
        control: None,
        expression: None,
        viseme: None,
        interpolation: how,
        keyframes: keys
            .iter()
            .map(|&(frame, value)| ClipKeyframe { frame, value })
            .collect(),
    };
    let put = Command::ReviewClipPut {
        session,
        clip: None,
        title: "moves".into(),
        timestep: 1.0 / 60.0,
        length: 60,
        lanes: vec![lane],
        camera: Vec::new(),
        author: ReviewAuthor::Agent {
            id: "claude:checks".into(),
            name: "claude".into(),
        },
        version: None,
        note: None,
        key: None,
        no_sound: false,
    };
    match send(editor, put) {
        (ResponseBody::ReviewClipPut { clip, .. }, _) => clip,
        other => panic!("{other:?}"),
    }
}

/// Two halves of a figure, `overlap` units over each other, the lower one
/// dropped `drop` units at `drop`'s end.
fn halves(overlap: f32, drop: f32) -> (Doll, ParamId, NodeId) {
    let mut doll = Doll::new();
    doll.quad("upper", [-200.0, 0.0, 200.0, 400.0], 0.0, None);
    let lower = doll.quad("lower", [-200.0, -400.0, 200.0, overlap], 1.0, None);
    let param = doll.param("drop");
    doll.slide(&param, &lower, ScalarTarget::Ty, -drop);
    (doll, param, lower)
}

#[test]
fn halves_that_stay_joined_pass_every_check() {
    let editor = Editor::new();
    let (doll, param, _) = halves(10.0, 4.0);
    let session = doll.open(&editor);
    let found = seams(&editor, session);
    assert_eq!(found.level, CheckLevel::Pass, "{:?}", found.problems);
    assert_eq!(
        found.runs[0].frames, 3,
        "rest and each end of the one param"
    );
    let smooth = clip(
        &editor,
        session,
        &param,
        &[(0, -1.0), (59, 1.0)],
        LaneInterpolation::Linear,
    );
    let moved = motion(&editor, session, smooth);
    assert_eq!(moved.level, CheckLevel::Pass, "{:?}", moved.problems);
}

#[test]
fn a_join_that_opens_is_a_tear_between_its_parts() {
    let editor = Editor::new();
    let (doll, _, lower) = halves(0.0, 2.0);
    let session = doll.open(&editor);
    let found = seams(&editor, session);
    assert_eq!((found.tears, found.gaps), (1, 0), "{:?}", found.problems);
    let tear = &found.problems[0];
    assert_eq!(tear.kind, CheckProblemKind::Tear);
    assert!(tear.parts.contains(&lower) && tear.parts.len() == 2);
    assert_eq!(
        tear.params.first().map(|p| p.value),
        Some(1.0),
        "where it drops"
    );
    assert!(tear.min[1] < 0.0 && tear.max[1] > -6.0 && tear.max[0] - tear.min[0] > 300.0);
}

#[test]
fn an_arm_moving_off_the_body_warns_where_any_other_part_fails() {
    catchlight_core::extension::register_official::<catchlight_extension_humanoid::Humanoid>().ok();
    let parted = |arm: bool| {
        let editor = Editor::new();
        let mut doll = Doll::new();
        doll.quad("body", [-200.0, -400.0, 0.0, 400.0], 0.0, None);
        // Held out from the body's side and turned about where it meets it:
        // its far end swings 10 units, and a crack opens along the side.
        let held = doll.quad("held", [0.0, 0.0, 400.0, 100.0], 1.0, None);
        let swing = doll.param("swing");
        doll.slide(&swing, &held, ScalarTarget::Rz, 0.025);
        if arm {
            catchlight_extension_humanoid::authoring::map(
                &mut doll.model,
                "shoulder_left_swing",
                &swing,
                None,
                None,
                catchlight_extension_humanoid::authoring::ControlNames::StandardOnly,
            )
            .expect("map the shoulder");
        }
        let session = doll.open(&editor);
        seams(&editor, session)
    };
    let other = parted(false);
    assert_eq!(other.level, CheckLevel::Fail, "{:?}", other.problems);
    let arm = parted(true);
    assert_eq!(arm.level, CheckLevel::Warn, "{:?}", arm.problems);
    assert_eq!(arm.problems[0].kind, CheckProblemKind::Tear);
}

#[test]
fn a_tear_beside_hair_is_not_told_and_one_between_locks_only_warns() {
    let tear = |both_sway: bool| {
        let editor = Editor::new();
        let mut doll = Doll::new();
        let upper = doll.quad("upper", [-200.0, 0.0, 200.0, 400.0], 0.0, None);
        let lower = doll.quad("lower", [-200.0, -400.0, 200.0, 0.0], 1.0, None);
        let drop = doll.param("drop");
        doll.slide(&drop, &lower, ScalarTarget::Ty, -2.0);
        let swing = doll.param("swing");
        doll.sway(&drop, &swing);
        doll.slide(&swing, &lower, ScalarTarget::Tx, 0.0);
        if both_sway {
            doll.slide(&swing, &upper, ScalarTarget::Tx, 0.0);
        }
        let session = doll.open(&editor);
        seams(&editor, session)
    };
    let beside = tear(false);
    assert_eq!(beside.level, CheckLevel::Pass, "{:?}", beside.problems);
    let between = tear(true);
    assert_eq!(
        (between.level, between.tears),
        (CheckLevel::Warn, 1),
        "{:?}",
        between.problems
    );
}

#[test]
fn paint_moved_off_a_hole_in_what_it_covered_is_a_gap() {
    let editor = Editor::new();
    let mut doll = Doll::new();
    // Texels 252..260 of 512 over 800 units: a hole about 12 across.
    let back = doll.quad(
        "back",
        [-400.0, -400.0, 400.0, 400.0],
        0.0,
        Some([252, 252, 260, 260]),
    );
    let patch = doll.quad("patch", [-20.0, -20.0, 20.0, 20.0], 1.0, None);
    let shift = doll.param("shift");
    doll.slide(&shift, &patch, ScalarTarget::Tx, 100.0);
    let session = doll.open(&editor);
    let found = seams(&editor, session);
    assert_eq!(
        found.gaps, 1,
        "the hole, uncovered at either end: {:?}",
        found.problems
    );
    assert!(
        found
            .problems
            .iter()
            .all(|p| p.kind == CheckProblemKind::Gap
                && p.parts == [back.clone()]
                && p.max[0] - p.min[0] < 40.0)
    );
}

#[test]
fn motion_finds_a_shake_a_jump_and_a_sway_that_never_settles() {
    let editor = Editor::new();
    let mut doll = Doll::new();
    let body = doll.quad("body", [-200.0, -400.0, 200.0, 400.0], 0.0, None);
    let tail = doll.quad("tail", [200.0, -50.0, 300.0, 50.0], 1.0, None);
    let lift = doll.param("lift");
    let swing = doll.param("swing");
    doll.slide(&lift, &body, ScalarTarget::Ty, 20.0);
    doll.slide(&swing, &tail, ScalarTarget::Ty, 100.0);
    doll.sway(&lift, &swing);
    let session = doll.open(&editor);
    let mut keys: Vec<(u32, f32)> = (10..20)
        .map(|f| (f, if f % 2 == 0 { 1.0 } else { -1.0 }))
        .collect();
    keys.extend([(20, 0.0), (40, 0.0), (41, 1.0)]);
    let shaken = clip(&editor, session, &lift, &keys, LaneInterpolation::Linear);
    let found = motion(&editor, session, shaken);
    let of = |kind, part: &NodeId| {
        found
            .problems
            .iter()
            .find(|p| p.kind == kind && p.parts.contains(part))
    };
    let shake = of(CheckProblemKind::Jitter, &body).expect("a shake");
    assert!(
        shake
            .line
            .contains(&format!("in review clip {shaken} \"moves\"")),
        "{}",
        shake.line
    );
    let [from, to] = shake.span.expect("over frames");
    assert!(from >= 9.0 / 60.0 && to <= 21.0 / 60.0, "{from} {to}");
    let jump = of(CheckProblemKind::Jump, &body).expect("a jump");
    assert!((jump.time.expect("a time") - 41.0 / 60.0).abs() < 1e-3);
    let of = |kind| found.problems.iter().find(|p| p.kind == kind);
    let sway = of(CheckProblemKind::Unsettled).expect("a sway");
    assert_eq!(
        (sway.level, sway.parts.as_slice()),
        (CheckLevel::Fail, [tail].as_slice())
    );
}

#[test]
fn a_part_thrown_over_with_a_ripple_does_not_shake() {
    let editor = Editor::new();
    let mut doll = Doll::new();
    let body = doll.quad("body", [-200.0, -400.0, 200.0, 400.0], 0.0, None);
    let lift = doll.param("lift");
    doll.slide(&lift, &body, ScalarTarget::Ty, 100.0);
    let session = doll.open(&editor);
    let jitters = |ripple: f32| {
        let keys: Vec<(u32, f32)> = (0..7)
            .map(|f| {
                let thrown = (f as f32 * 0.3).min(1.2) - 0.6;
                let off = if (1..4).contains(&f) && f % 2 == 1 {
                    ripple
                } else {
                    0.0
                };
                (10 + f, thrown + off)
            })
            .collect();
        let thrown = clip(&editor, session, &lift, &keys, LaneInterpolation::Linear);
        motion(&editor, session, thrown).jitters
    };
    assert_eq!([0.0, 0.01, 0.2].map(jitters), [0, 0, 1]);
}

#[test]
fn check_all_keeps_what_it_found_beside_the_version() {
    let editor = Editor::new();
    let (doll, _, _) = halves(0.0, 2.0);
    let session = doll.open(&editor);
    let save = Command::VersionSave {
        session,
        label: None,
        summary: None,
        author: ReviewAuthor::Agent {
            id: "claude:checks".into(),
            name: "claude".into(),
        },
        key: None,
    };
    send(&editor, save);
    let get = || match send(
        &editor,
        Command::CheckGet {
            session,
            version: 1,
        },
    ) {
        (ResponseBody::CheckRun { run, .. }, _) => run,
        other => panic!("{other:?}"),
    };
    assert_eq!(get(), None);
    let all = Command::CheckAll {
        session,
        version: Some(1),
        clips: Vec::new(),
        animations: Vec::new(),
        image: false,
        rect: None,
        sheet: false,
    };
    let run = match send(&editor, all) {
        (ResponseBody::CheckRun { run: Some(run), .. }, _) => run,
        other => panic!("{other:?}"),
    };
    assert_eq!((run.version, run.level), (Some(1), CheckLevel::Fail));
    assert_eq!(run.line, "seams 1 fail");
    assert!(run.rest.is_none() && run.rest_skipped.is_some() && run.motion.is_none());
    let skipped = run.motion_skipped.as_deref().unwrap_or_default();
    assert!(
        skipped.contains("no review clips are written for version 1"),
        "{skipped}"
    );
    assert_eq!(get(), Some(run));
}

#[test]
fn the_rest_pose_is_held_against_the_drawing_part_by_part() {
    let _gpu = crate::clip_render::test_gpu();
    let editor = Editor::new();
    let (doll, _, lower) = halves(10.0, 4.0);
    let session = doll.open(&editor);
    let camera = Camera {
        center: [0.0, 0.0],
        height: 1000.0,
    };
    let (_, drawn) = send(
        &editor,
        Command::Preview {
            session,
            options: PreviewOptions {
                size: Some([250, 250]),
                camera: Some(camera),
                ..PreviewOptions::default()
            },
        },
    );
    let drawn = drawn.expect("a png").bytes;
    let rest = |image: Vec<u8>, sheet: bool| {
        let mut attachments = Attachments::none();
        attachments.insert("image", image);
        let command = Command::CheckRest {
            session,
            version: None,
            image: true,
            rect: Some([-500.0, -500.0, 1000.0, 1000.0]),
            sheet,
        };
        match ok(editor.handle_with(Request::new(2, command), attachments)) {
            (ResponseBody::CheckRest { check }, payload) => (check, payload),
            other => panic!("{other:?}"),
        }
    };
    let (same, _) = rest(drawn.clone(), false);
    assert_eq!(same.level, CheckLevel::Pass);
    assert!(same.differs < 0.5 && same.problems.is_empty(), "{same:?}");

    // The drawing's lower half is grey where the model's is black.
    let mut greyed = image::load_from_memory(&drawn).expect("a png").into_rgba8();
    for y in 140..220 {
        for x in 80..170 {
            greyed.put_pixel(x, y, image::Rgba([160, 160, 160, 255]));
        }
    }
    let mut png = std::io::Cursor::new(Vec::new());
    greyed
        .write_to(&mut png, image::ImageFormat::Png)
        .expect("encode");
    let (differs, sheet) = rest(png.into_inner(), true);
    assert_eq!(differs.level, CheckLevel::Fail, "{differs:?}");
    assert_eq!(differs.problems[0].parts, [lower]);
    assert!(differs.problems[0].min[1] < -150.0 && differs.problems[0].max[1] < 0.0);
    let sheet = image::load_from_memory(&sheet.expect("a sheet").bytes).expect("a png");
    assert_eq!(sheet.height(), 250);
}

#[test]
fn a_redrawn_mouth_fails_its_own_region_while_the_whole_body_passes() {
    let _gpu = crate::clip_render::test_gpu();
    catchlight_core::extension::register_official::<catchlight_extension_humanoid::Humanoid>().ok();
    let editor = Editor::new();
    let mut doll = Doll::new();
    doll.quad("body", [-200.0, -400.0, 200.0, 400.0], 0.0, None);
    let mouth = doll.quad("mouth", [-30.0, 200.0, 30.0, 230.0], 1.0, None);
    let jaw = doll.param("jaw");
    doll.slide(&jaw, &mouth, ScalarTarget::Ty, -20.0);
    catchlight_extension_humanoid::authoring::map(
        &mut doll.model,
        "mouth_open",
        &jaw,
        None,
        None,
        catchlight_extension_humanoid::authoring::ControlNames::StandardOnly,
    )
    .expect("map the mouth");
    let session = doll.open(&editor);
    let camera = Camera {
        center: [0.0, 0.0],
        height: 1000.0,
    };
    let preview = Command::Preview {
        session,
        options: PreviewOptions {
            size: Some([500, 500]),
            camera: Some(camera),
            ..PreviewOptions::default()
        },
    };
    let (_, drawn) = send(&editor, preview);
    let mut redrawn = image::load_from_memory(&drawn.expect("a png").bytes)
        .expect("a png")
        .into_rgba8();
    // The mouth, at 0.5 px a unit: x -30..30, y 200..230 from the centre.
    for y in 135..150 {
        for x in 235..265 {
            redrawn.put_pixel(x, y, image::Rgba([230, 120, 120, 255]));
        }
    }
    let mut png = std::io::Cursor::new(Vec::new());
    redrawn
        .write_to(&mut png, image::ImageFormat::Png)
        .expect("encode");
    let mut attachments = Attachments::none();
    attachments.insert("image", png.into_inner());
    let command = Command::CheckRest {
        session,
        version: None,
        image: true,
        rect: Some([-500.0, -500.0, 1000.0, 1000.0]),
        sheet: false,
    };
    let check = match ok(editor.handle_with(Request::new(2, command), attachments)) {
        (ResponseBody::CheckRest { check }, _) => check,
        other => panic!("{other:?}"),
    };
    assert!(check.differs < 1.0, "a small share of the whole: {check:?}");
    let region = |name: &str| {
        check
            .regions
            .iter()
            .find(|r| r.name == name)
            .unwrap_or_else(|| panic!("no {name} in {:?}", check.regions))
    };
    assert_eq!(region("mouth").level, CheckLevel::Fail);
    assert_ne!(region("face").level, CheckLevel::Pass);
    assert_eq!(
        check.level,
        CheckLevel::Fail,
        "the face fails the rest pose"
    );
}

#[test]
fn a_version_without_clips_and_a_motion_check_without_one_play_the_last_rounds() {
    let editor = Editor::new();
    let (doll, param, _) = halves(10.0, 4.0);
    let session = doll.open(&editor);
    let save = || {
        send(
            &editor,
            Command::VersionSave {
                session,
                label: None,
                summary: None,
                author: ReviewAuthor::Agent {
                    id: "claude:checks".into(),
                    name: "claude".into(),
                },
                key: None,
            },
        )
    };
    save();
    let moved = clip(
        &editor,
        session,
        &param,
        &[(0, -1.0), (59, 1.0)],
        LaneInterpolation::Linear,
    );
    let ResponseBody::ReviewClip { clip: written } = send(
        &editor,
        Command::ReviewClipGet {
            session,
            clip: moved,
            revision: None,
        },
    )
    .0
    else {
        panic!("the clip reads back");
    };
    send(
        &editor,
        Command::ReviewClipPut {
            session,
            clip: Some(moved),
            title: written.title,
            timestep: written.timestep,
            length: written.length,
            lanes: written.lanes,
            camera: written.camera,
            author: written.author,
            version: Some(1),
            note: None,
            key: None,
            no_sound: false,
        },
    );
    save();

    let all = Command::CheckAll {
        session,
        version: Some(2),
        clips: Vec::new(),
        animations: Vec::new(),
        image: false,
        rect: None,
        sheet: false,
    };
    let run = match send(&editor, all) {
        (ResponseBody::CheckRun { run: Some(run), .. }, _) => run,
        other => panic!("{other:?}"),
    };
    assert_eq!(run.clips_from, Some(1), "version 2 has no clips of its own");
    assert_eq!(run.motion_skipped, None);
    let motion = run.motion.expect("motion over version 1's clip");
    assert_eq!(motion.runs.len(), 1);

    let check = match send(
        &editor,
        Command::CheckMotion {
            session,
            version: None,
            clip: None,
            animation: None,
            sheet: false,
        },
    ) {
        (ResponseBody::CheckMotion { check, .. }, _) => check,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        check
            .runs
            .iter()
            .map(|r| r.source.clone())
            .collect::<Vec<_>>(),
        [CheckSource::Clip {
            clip: moved,
            revision: 2
        }],
        "the newest round's clips"
    );
}

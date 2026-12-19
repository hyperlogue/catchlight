#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

//! Bytes arrive inside the command that uses them.

use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex};

use catchlight_editor_protocol::{
    BindingAddArgs, BindingParams, Camera, Command, ErrorCode, ExpressionArtKind, ImportTexture,
    NodeId, NodeKindArg, ParamId, PreviewOptions, Reply, Request, ResponseBody, RigOptions,
    SessionId, SessionSource, TexId, TextureEncoding,
};
use catchlight_editor_server::{Attachments, Editor, Payload, Storage};

#[derive(Debug, Default)]
struct MemStorage(Mutex<HashMap<String, Vec<u8>>>);

impl Storage for MemStorage {
    fn read(&self, key: &str) -> io::Result<Vec<u8>> {
        self.0
            .lock()
            .unwrap()
            .get(key)
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, key.to_string()))
    }

    fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()> {
        self.0
            .lock()
            .unwrap()
            .insert(key.to_string(), bytes.to_vec());
        Ok(())
    }
}

fn editor() -> Editor {
    Editor::with_storage(Arc::new(MemStorage::default()))
}

const fn req(id: u64, command: Command) -> Request {
    Request::new(id, command)
}

fn with(pairs: Vec<(&str, Vec<u8>)>) -> Attachments {
    let mut attachments = Attachments::none();
    for (name, bytes) in pairs {
        attachments.insert(name, bytes);
    }
    attachments
}

fn send(ed: &Editor, id: u64, command: Command, at: Attachments) -> (Reply, Option<Payload>) {
    ed.handle_with(req(id, command), at)
}

fn ok(reply: Reply) -> ResponseBody {
    match reply {
        Reply::Ok { body, .. } => body,
        other => panic!("expected Ok, got {other:?}"),
    }
}

fn session_of(reply: Reply) -> SessionId {
    match ok(reply) {
        ResponseBody::Session { session, .. } => session,
        other => panic!("expected session, got {other:?}"),
    }
}

fn install(ed: &Editor, session: SessionId, parent: NodeId, bytes: Vec<u8>) -> Reply {
    let file = catchlight_core::formats::clm::decode(&bytes).unwrap();
    let mut attachments = Attachments::none();
    attachments.insert("structure", serde_json::to_vec(&file.doc).unwrap());
    let textures = file
        .textures
        .iter()
        .map(|texture| {
            attachments.insert(format!("texture:{}", texture.id), texture.data.clone());
            ImportTexture {
                texture: texture.id.clone(),
                encoding: texture.encoding.into(),
                alpha: texture.alpha.into(),
            }
        })
        .collect();
    ed.handle_with(
        req(
            10,
            Command::ImportJson {
                session,
                parent,
                if_rev: ed.revision(session).unwrap(),
                textures,
            },
        ),
        attachments,
    )
    .0
}

fn rev_of(reply: &Reply) -> u64 {
    match reply {
        Reply::Ok { rev, .. } => rev.expect("a session command reports its revision"),
        other => panic!("expected Ok, got {other:?}"),
    }
}

fn code(reply: Reply) -> ErrorCode {
    match reply {
        Reply::Err { code, .. } => code,
        other => panic!("expected Err, got {other:?}"),
    }
}

fn new_session(ed: &Editor, id: u64) -> SessionId {
    match ok(ed.handle(req(
        id,
        Command::SessionNew {
            source: None,
            name: None,
        },
    ))) {
        ResponseBody::Session { session, .. } => session,
        other => panic!("expected Session, got {other:?}"),
    }
}

fn root_of(ed: &Editor, id: u64, session: SessionId) -> NodeId {
    match ok(ed.handle(req(id, Command::NodeTree { session }))) {
        ResponseBody::Tree { root } => root.id,
        other => panic!("expected Tree, got {other:?}"),
    }
}

fn node_count(ed: &Editor, id: u64, session: SessionId) -> u32 {
    match ok(ed.handle(req(id, Command::Status { session }))) {
        ResponseBody::Status { status } => status.node_count,
        other => panic!("expected Status, got {other:?}"),
    }
}

fn add_part(ed: &Editor, id: u64, session: SessionId, parent: &NodeId, node: &str) -> NodeId {
    match ok(ed.handle(req(
        id,
        Command::NodeAdd {
            session,
            parent: parent.clone(),
            kind: NodeKindArg::Part,
            name: None,
            node: Some(NodeId::new(node).unwrap()),
        },
    ))) {
        ResponseBody::Node { node, .. } => node,
        other => panic!("expected Node, got {other:?}"),
    }
}

fn png(rgba: [u8; 4]) -> Vec<u8> {
    png_of(1, rgba)
}

/// A solid `side`x`side` PNG. A quad automesh takes its size from the image,
/// so this is also how big the part is in world units.
fn png_of(side: u32, rgba: [u8; 4]) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(side, side, image::Rgba(rgba));
    let mut out = io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut out, image::ImageFormat::Png)
        .expect("encode png");
    out.into_inner()
}

fn a_model() -> Vec<u8> {
    let ed = editor();
    let s = new_session(&ed, 1);
    let root = root_of(&ed, 2, s);
    add_part(&ed, 3, s, &root, "torso");
    ed.with_model(s, |m| m.to_clm_bytes().unwrap()).unwrap()
}

/// A fragment: the `hat` subtree cut out of a model that also carries `head`.
fn a_fragment() -> Vec<u8> {
    let ed = editor();
    let s = new_session(&ed, 1);
    let root = root_of(&ed, 2, s);
    let head = add_part(&ed, 3, s, &root, "head");
    add_part(&ed, 4, s, &head, "hat");
    ed.with_model(s, |m| {
        m.extract(&[NodeId::new("hat").unwrap()])
            .to_clm_bytes()
            .unwrap()
    })
    .unwrap()
}

/// A fragment whose binding drives a param the base has to supply.
fn a_fragment_needing(param: &str) -> Vec<u8> {
    let ed = editor();
    let s = new_session(&ed, 1);
    let root = root_of(&ed, 2, s);
    let hat = add_part(&ed, 3, s, &root, "hat");
    ok(ed.handle(req(
        4,
        Command::ParamAdd {
            session: s,
            name: param.into(),
            min: 0.0,
            max: 1.0,
            default: 0.0,
            param: Some(ParamId::new(param).unwrap()),
        },
    )));
    ok(ed.handle(req(
        5,
        Command::BindingAdd {
            session: s,
            params: BindingParams::one(ParamId::new(param).unwrap()),
            edit: BindingAddArgs {
                key_positions: None,
                node: hat.clone(),
                target: catchlight_editor_protocol::BindingTarget::Tx,
            },
        },
    )));
    ed.with_model(s, |m| m.extract(&[hat]).to_clm_bytes().unwrap())
        .unwrap()
}

#[test]
fn a_texture_arrives_as_an_attachment_under_the_encoding_it_declares() {
    let ed = editor();
    let s = new_session(&ed, 1);
    let root = root_of(&ed, 2, s);
    let part = add_part(&ed, 3, s, &root, "face");

    let (reply, payload) = send(
        &ed,
        4,
        Command::TextureAdd {
            session: s,
            node: part,
            encoding: TextureEncoding::Png,
            texture: Some(TexId::new("face").unwrap()),
        },
        with(vec![("texture", png([9, 8, 7, 255]))]),
    );
    assert!(payload.is_none(), "texture_add answers with no bytes");
    match ok(reply) {
        ResponseBody::Texture { texture, .. } => assert_eq!(texture.as_str(), "face"),
        other => panic!("expected Texture, got {other:?}"),
    }
    // The encoding is the field's, not a guess: the model stores what was
    // declared, and no key was ever named.
    ed.with_model(s, |m| {
        let stored = m
            .texture(&TexId::new("face").unwrap())
            .expect("the texture is in the model");
        assert_eq!(
            stored.encoding,
            catchlight_core::formats::clm::TextureEncoding::Png
        );
    })
    .unwrap();
}

/// There is one place the bytes can come from, so a command without them is
/// refused rather than reaching for a store.
#[test]
fn a_texture_add_with_no_image_attached_is_refused() {
    let ed = editor();
    let s = new_session(&ed, 1);
    let root = root_of(&ed, 2, s);
    let part = add_part(&ed, 3, s, &root, "face");

    let (reply, _) = send(
        &ed,
        4,
        Command::TextureAdd {
            session: s,
            node: part,
            encoding: TextureEncoding::Png,
            texture: None,
        },
        Attachments::none(),
    );
    assert_eq!(code(reply), ErrorCode::BadRequest);
}

#[test]
fn an_attachment_the_command_did_not_declare_is_refused() {
    let ed = editor();
    let s = new_session(&ed, 1);

    let (reply, _) = send(
        &ed,
        2,
        Command::Status { session: s },
        with(vec![("model", a_model())]),
    );
    assert_eq!(code(reply), ErrorCode::BadRequest);

    let (reply, _) = send(
        &ed,
        3,
        Command::SessionNew {
            name: None,
            source: Some(SessionSource::Clm {}),
        },
        with(vec![("structure", a_model())]),
    );
    assert_eq!(code(reply), ErrorCode::BadRequest);
}

#[test]
fn a_fixed_attachment_that_did_not_arrive_is_refused() {
    let ed = editor();
    let (reply, _) = send(
        &ed,
        2,
        Command::SessionNew {
            name: None,
            source: Some(SessionSource::Clm {}),
        },
        Attachments::none(),
    );
    assert_eq!(code(reply), ErrorCode::BadRequest);
}

/// A source factory publishes a clean session with
/// nothing behind it. Anything else and a tab warns about unsaved changes the
/// moment a file is opened, and one undo empties the model.
fn assert_clean_and_unundoable(ed: &Editor, id: u64, session: SessionId) {
    match ok(ed.handle(req(id, Command::Status { session }))) {
        ResponseBody::Status { status } => {
            assert!(!status.dirty, "an import leaves the session clean");
        }
        other => panic!("expected Status, got {other:?}"),
    }
    assert_eq!(
        code(ed.handle(req(
            id + 1,
            Command::Undo {
                session,
                if_rev: ed.revision(session).unwrap()
            }
        ))),
        ErrorCode::NothingToUndo,
        "an import is not an edit to undo",
    );
}

#[test]
fn a_fragment_cannot_construct_a_complete_model() {
    let ed = editor();
    let s = new_session(&ed, 1);
    let (reply, _) = send(
        &ed,
        2,
        Command::SessionNew {
            name: None,
            source: Some(SessionSource::Clm {}),
        },
        with(vec![("model", a_fragment())]),
    );
    // Session creation reads the bytes as a complete model, and a
    // fragment's roots name a parent, so the reader refuses it.
    assert_eq!(code(reply), ErrorCode::Edit);
    assert_eq!(node_count(&ed, 3, s), 1);
}

#[test]
fn a_fragment_installs_under_the_parent_the_command_names() {
    let ed = editor();
    let s = new_session(&ed, 1);
    let root = root_of(&ed, 2, s);
    let head = add_part(&ed, 3, s, &root, "head");

    let reply = install(&ed, s, head, a_fragment());
    ok(reply);

    match ok(ed.handle(req(
        5,
        Command::NodeInfo {
            session: s,
            node: NodeId::new("hat").unwrap(),
        },
    ))) {
        ResponseBody::NodeInfo { node } => {
            assert_eq!(node.parent.as_ref().map(NodeId::as_str), Some("head"));
        }
        other => panic!("expected NodeInfo, got {other:?}"),
    }

    match ok(ed.handle(req(6, Command::Status { session: s }))) {
        ResponseBody::Status { status } => assert!(status.dirty),
        other => panic!("expected Status, got {other:?}"),
    }
    ok(ed.handle(req(
        7,
        Command::Undo {
            session: s,
            if_rev: ed.revision(s).unwrap(),
        },
    )));
    assert_eq!(node_count(&ed, 8, s), 2);
}

/// The wire's `parent` wins over the parent a fragment's roots name.
#[test]
fn a_fragment_is_re_parented_onto_the_node_the_command_names() {
    let ed = editor();
    let s = new_session(&ed, 1);
    let root = root_of(&ed, 2, s);
    let elsewhere = add_part(&ed, 3, s, &root, "belt");

    let reply = install(&ed, s, elsewhere, a_fragment());
    ok(reply);
    match ok(ed.handle(req(
        5,
        Command::NodeInfo {
            session: s,
            node: NodeId::new("hat").unwrap(),
        },
    ))) {
        ResponseBody::NodeInfo { node } => {
            assert_eq!(node.parent.as_ref().map(NodeId::as_str), Some("belt"));
        }
        other => panic!("expected NodeInfo, got {other:?}"),
    }
}

#[test]
fn an_id_the_session_already_carries_refuses_the_install() {
    let ed = editor();
    let s = new_session(&ed, 1);
    let root = root_of(&ed, 2, s);
    let head = add_part(&ed, 3, s, &root, "head");
    add_part(&ed, 4, s, &head, "hat");

    let reply = install(&ed, s, head, a_fragment());
    assert_eq!(code(reply), ErrorCode::DuplicateId);
    assert_eq!(node_count(&ed, 6, s), 3, "a refused install moves nothing");
}

#[test]
fn a_requirement_the_session_does_not_have_refuses_the_install() {
    let ed = editor();
    let s = new_session(&ed, 1);
    let root = root_of(&ed, 2, s);

    let reply = install(&ed, s, root, a_fragment_needing("tilt"));
    assert_eq!(code(reply), ErrorCode::NoParam);
    assert_eq!(node_count(&ed, 4, s), 1);
}

#[test]
fn a_parent_the_session_does_not_carry_refuses_the_install() {
    let ed = editor();
    let s = new_session(&ed, 1);
    let reply = install(&ed, s, NodeId::new("nowhere").unwrap(), a_fragment());
    assert_eq!(code(reply), ErrorCode::NoNode);
}

const MANIFEST: &str = r#"{"name":"akari",
    "textures":[{"id":"face","path":"images/face.png"}],
    "nodes":[{"id":"face","kind":"part","texture":"face","mesh":{"auto":"quad"}}]}"#;

#[test]
fn a_manifest_and_its_images_build_the_model_they_describe() {
    let ed = editor();
    let (reply, _) = send(
        &ed,
        2,
        Command::SessionNew {
            name: None,
            source: Some(SessionSource::Manifest {}),
        },
        with(vec![
            ("manifest", MANIFEST.as_bytes().to_vec()),
            ("texture:images/face.png", png([200, 30, 30, 255])),
        ]),
    );
    let s = session_of(reply);

    assert_eq!(node_count(&ed, 3, s), 2);
    match ok(ed.handle(req(4, Command::TextureList { session: s }))) {
        ResponseBody::Textures { textures } => assert_eq!(textures.len(), 1),
        other => panic!("expected Textures, got {other:?}"),
    }
    match ok(ed.handle(req(5, Command::Status { session: s }))) {
        ResponseBody::Status { status } => assert_eq!(status.title, "akari"),
        other => panic!("expected Status, got {other:?}"),
    }
    assert_clean_and_unundoable(&ed, 6, s);

    let again = editor();
    let (reply, _) = send(
        &again,
        2,
        Command::SessionNew {
            name: None,
            source: Some(SessionSource::Manifest {}),
        },
        with(vec![
            ("manifest", MANIFEST.as_bytes().to_vec()),
            ("texture:images/face.png", png([200, 30, 30, 255])),
        ]),
    );
    let t = session_of(reply);
    assert_eq!(
        ed.with_model(s, |m| m.to_clm_bytes().unwrap()).unwrap(),
        again.with_model(t, |m| m.to_clm_bytes().unwrap()).unwrap(),
    );
}

#[test]
fn a_manifest_reference_with_no_attachment_is_refused_naming_it() {
    let ed = editor();
    let (reply, _) = send(
        &ed,
        2,
        Command::SessionNew {
            name: None,
            source: Some(SessionSource::Manifest {}),
        },
        with(vec![("manifest", MANIFEST.as_bytes().to_vec())]),
    );
    match reply {
        Reply::Err { code, message, .. } => {
            assert_eq!(code, ErrorCode::BadRequest);
            assert!(
                message.contains("images/face.png"),
                "the refusal names the reference: {message:?}",
            );
        }
        other => panic!("expected Err, got {other:?}"),
    }
}

fn ellipse([cx, cy, rx, ry]: [f32; 4]) -> impl Fn(f32, f32) -> bool {
    move |x, y| ((x - cx) / rx).powi(2) + ((y - cy) / ry).powi(2) <= 1.0
}

fn see_through_export() -> Vec<(&'static str, Vec<u8>)> {
    let both = |[cx, cy, rx, ry]: [f32; 4]| {
        let (a, b) = (ellipse([cx, cy, rx, ry]), ellipse([300.0 - cx, cy, rx, ry]));
        move |x, y| a(x, y) || b(x, y)
    };
    let (white, iris) = (
        both([95.0, 108.0, 28.0, 12.0]),
        both([95.0, 108.0, 10.0, 11.0]),
    );
    let (outer, inner) = (
        both([95.0, 108.0, 29.0, 14.0]),
        both([95.0, 110.0, 27.0, 12.0]),
    );
    type Shape = Box<dyn Fn(f32, f32) -> bool>;
    let parts: [(&str, &str, [u8; 3], Shape); 5] = [
        (
            "face",
            "texture:face",
            [250, 226, 214],
            Box::new(ellipse([150.0, 130.0, 130.0, 115.0])),
        ),
        (
            "eyewhite",
            "texture:eyewhite",
            [246, 244, 242],
            Box::new(white),
        ),
        ("irides", "texture:irides", [40, 95, 195], Box::new(iris)),
        (
            "eyelash",
            "texture:eyelash",
            [70, 30, 30],
            Box::new(move |x, y| y < 108.0 && outer(x, y) && !inner(x, y)),
        ),
        (
            "mouth",
            "texture:mouth",
            [70, 30, 30],
            Box::new(ellipse([150.0, 175.0, 22.0, 2.0])),
        ),
    ];
    let mut listed = Vec::new();
    let mut attachments = Vec::new();
    for (index, (name, attachment, [r, g, b], covers)) in parts.into_iter().enumerate() {
        let image = image::RgbaImage::from_fn(300, 260, |x, y| {
            let alpha = if covers(x as f32, y as f32) { 255 } else { 0 };
            image::Rgba([r, g, b, alpha])
        });
        let mut png = io::Cursor::new(Vec::new());
        image.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let depth = 1.0 - index as f32 / 10.0;
        listed.push(format!(
            r#""{name}": {{"xyxy": [0, 0, 300, 260], "depth_median": {depth}}}"#
        ));
        attachments.push((attachment, png.into_inner()));
    }
    let parts = listed.join(", ");
    let info = format!(r#"{{"parts": {{{parts}}}, "frame_size": [260, 300]}}"#);
    attachments.push(("info", info.into_bytes()));
    attachments
}

fn rig(attachments: Vec<(&str, Vec<u8>)>) -> (Editor, Reply) {
    let ed = editor();
    let command = Command::SessionNew {
        name: Some("akari".to_string()),
        source: Some(SessionSource::SeeThrough { options: None }),
    };
    let (reply, _) = send(&ed, 1, command, with(attachments));
    (ed, reply)
}

#[test]
fn a_see_through_export_becomes_a_rigged_model() {
    let (ed, reply) = rig(see_through_export());
    let s = session_of(reply);

    ed.with_model(s, |model| {
        for name in ["head_yaw", "eye_left_open", "eye_right_open"] {
            assert!(
                model.param_ids().iter().any(|id| id.as_str() == name),
                "{name}"
            );
        }
    })
    .unwrap();
    assert_clean_and_unundoable(&ed, 2, s);
}

#[test]
fn a_see_through_export_is_refused_naming_what_is_wrong() {
    let mut unused = see_through_export();
    unused.push(("psd", Vec::new()));
    let mut missing = see_through_export();
    missing.remove(0);
    let mut art = see_through_export();
    art.push(("mouth_sheet", b"not a picture".to_vec()));
    for (attachments, wanted) in [
        (Vec::new(), "missing attachment psd"),
        (vec![("psd", b"not a psd".to_vec())], "PSD"),
        (unused, "does not use attachment psd"),
        (missing, "face"),
        (art, "mouth sheet"),
    ] {
        match rig(attachments).1 {
            Reply::Err { code, message, .. } => {
                assert_eq!(code, ErrorCode::BadRequest);
                assert!(message.contains(wanted), "{message:?}");
            }
            other => panic!("expected Err, got {other:?}"),
        }
    }
}

#[test]
fn the_steps_left_out_of_a_rig_change_its_model() {
    let parts = |options| {
        let ed = editor();
        let command = Command::SessionNew {
            name: None,
            source: Some(SessionSource::SeeThrough { options }),
        };
        let (reply, _) = send(&ed, 1, command, with(see_through_export()));
        ed.with_model(session_of(reply), |model| model.to_clm_bytes().unwrap())
            .unwrap()
    };
    let every = RigOptions {
        blush: true,
        hair_shadow: true,
        clothing_shadows: true,
        tune_hair: true,
    };
    assert_eq!(parts(Some(every)), parts(None));
    let plain = RigOptions {
        blush: false,
        ..every
    };
    assert_ne!(parts(Some(plain)), parts(None));
}

#[test]
fn each_drawing_asks_for_its_own_picture() {
    let requests =
        |attachments| catchlight_editor_server::expression_art_requests(with(attachments));
    let found = requests(see_through_export()).unwrap();
    let [(mouth_kind, mouth), (eyes_kind, eyes), (graph_kind, graph)] =
        <[_; 3]>::try_from(found).unwrap();
    assert_eq!(mouth_kind, ExpressionArtKind::MouthSheet);
    assert_eq!(eyes_kind, ExpressionArtKind::ClosedEyes);
    assert_eq!(graph_kind, ExpressionArtKind::HeadGraph);
    assert!(graph.unwrap().png().unwrap().starts_with(b"\x89PNG"));
    let (mouth, eyes) = (mouth.unwrap(), eyes.unwrap());
    assert_ne!(mouth.prompt, eyes.prompt);
    assert_eq!(eyes.picture.shape(), (eyes.size.1, eyes.size.0));
    assert!(mouth.png().unwrap().starts_with(b"\x89PNG"));
    let mut art = see_through_export();
    art.push(("psd", Vec::new()));
    let error = requests(art).unwrap_err();
    assert!(error.to_string().contains("does not use attachment psd"));
}

#[test]
fn an_image_model_is_kept_without_telling_its_key() {
    const KEY: &str = "test-Zq7Xw9Kv3Jm5";
    let refused = send(
        &editor(),
        1,
        Command::ImageModelGet { service: None },
        Attachments::none(),
    )
    .0;
    assert!(matches!(refused, Reply::Err { .. }));

    let dir = std::env::temp_dir().join(format!("catchlight-image-{}", std::process::id()));
    let ed = editor().with_image_model(Some(catchlight_editor_server::ImageModel::in_dir(&dir)));
    let set = Command::ImageModelSet {
        service: None,
        model: Some("a-model".to_owned()),
        remove_key: false,
    };
    let key = vec![("openai_key", KEY.as_bytes().to_vec())];
    let replies = [
        send(&ed, 1, set, with(key)).0,
        send(
            &ed,
            2,
            Command::ImageModelGet { service: None },
            Attachments::none(),
        )
        .0,
    ];
    for reply in replies {
        let told = serde_json::to_string(&reply).unwrap();
        assert!(told.contains("a-model") && !told.contains(KEY), "{told}");
        assert!(!told.contains("missing"), "{told}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn each_image_service_takes_only_its_own_key() {
    use catchlight_editor_protocol::{ApiKeySource, ImageService};
    const KEY: &str = "test-Gm4Rt8Ln2Wq6";
    let dir = std::env::temp_dir().join(format!("catchlight-services-{}", std::process::id()));
    let ed = editor().with_image_model(Some(catchlight_editor_server::ImageModel::in_dir(&dir)));
    let set = || Command::ImageModelSet {
        service: Some(ImageService::Gemini),
        model: Some("a-gemini-model".to_owned()),
        remove_key: false,
    };
    let openai_key = vec![("openai_key", KEY.as_bytes().to_vec())];
    match send(&ed, 1, set(), with(openai_key)).0 {
        Reply::Err { message, .. } => assert!(message.contains("openai_key"), "{message}"),
        other => panic!("expected Err, got {other:?}"),
    }
    let gemini_key = vec![("gemini_key", KEY.as_bytes().to_vec())];
    let told = ok(send(&ed, 2, set(), with(gemini_key)).0);
    let get = |service| Command::ImageModelGet { service };
    let gemini = ok(send(&ed, 3, get(Some(ImageService::Gemini)), Attachments::none()).0);
    let openai = ok(send(&ed, 4, get(None), Attachments::none()).0);
    for body in [&told, &gemini] {
        let ResponseBody::ImageModel { model, key } = body else {
            panic!("expected the image model, got {body:?}");
        };
        assert_eq!(model, "a-gemini-model");
        assert_ne!(*key, ApiKeySource::Missing);
    }
    let ResponseBody::ImageModel { model, .. } = openai else {
        panic!("expected the image model");
    };
    assert_ne!(model, "a-gemini-model");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_head_graph_that_cannot_be_read_still_rigs_and_warns() {
    let mut attachments = see_through_export();
    attachments.push(("head_graph", b"not a picture".to_vec()));
    let (ed, reply) = rig(attachments);
    let ResponseBody::Session { session, warnings } = ok(reply) else {
        panic!("expected a session");
    };
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("head graph"), "{warnings:?}");
    ed.with_model(session, |model| {
        assert!(model.param_ids().iter().any(|id| id.as_str() == "head_yaw"));
    })
    .unwrap();
}

#[test]
fn a_preview_answers_with_the_png_it_rendered() {
    let ed = editor();
    // 64 units across, so it is a shape a camera can be near or far from.
    let (reply, _) = send(
        &ed,
        2,
        Command::SessionNew {
            name: None,
            source: Some(SessionSource::Manifest {}),
        },
        with(vec![
            ("manifest", MANIFEST.as_bytes().to_vec()),
            ("texture:images/face.png", png_of(64, [200, 30, 30, 255])),
        ]),
    );
    let s = session_of(reply);

    let shot = |id: u64, camera| -> Vec<u8> {
        let (reply, payload) = send(
            &ed,
            id,
            Command::Preview {
                session: s,
                options: PreviewOptions {
                    pose: Vec::new(),
                    size: Some([64, 48]),
                    camera,
                    ..PreviewOptions::default()
                },
            },
            Attachments::none(),
        );
        match ok(reply) {
            ResponseBody::Preview { preview } => {
                assert_eq!([preview.width, preview.height], [64, 48]);
            }
            other => panic!("expected Preview, got {other:?}"),
        }
        let payload = payload.expect("the png is the payload");
        assert_eq!(payload.content_type, "image/png");
        payload.bytes
    };

    let framed = |height: f32| {
        Some(Camera {
            center: [0.0, 0.0],
            height,
        })
    };

    let default = shot(3, None);
    let decoded = image::load_from_memory(&default).expect("the payload is a png");
    assert_eq!((decoded.width(), decoded.height()), (64, 48));

    let near = shot(4, framed(100.0));
    let far = shot(5, framed(400.0));
    assert_ne!(near, far, "a different camera height renders differently");
}

#[test]
fn a_preview_is_still_a_read() {
    let ed = editor();
    let (reply, _) = send(
        &ed,
        2,
        Command::SessionNew {
            name: None,
            source: Some(SessionSource::Clm {}),
        },
        with(vec![("model", a_model())]),
    );
    let rev = rev_of(&reply);
    let s = session_of(reply);
    let (reply, _) = send(
        &ed,
        3,
        Command::Preview {
            session: s,
            options: PreviewOptions {
                pose: Vec::new(),
                size: Some([16, 16]),
                camera: None,
                ..PreviewOptions::default()
            },
        },
        Attachments::none(),
    );
    assert_eq!(rev_of(&reply), rev, "a preview moves no revision");
    ok(reply);
}

#[test]
fn a_layer_stack_takes_its_closed_mouth_from_the_neutral_art() {
    let ed = editor();
    let command = Command::SessionNew {
        name: None,
        source: Some(SessionSource::LayerStack { tune_hair: None }),
    };
    let mut source = with(see_through_export());
    let face = source.take("texture:face").unwrap();
    let mouth = source.take("texture:mouth").unwrap();
    let mut pieces = vec![
        serde_json::json!({"name":"neck","place":[120,200,60,40],"file":"face.png"}),
        serde_json::json!({"name":"torso","place":[60,230,180,30],"file":"face.png"}),
        serde_json::json!({"name":"face","place":[0,0,300,260],"file":"face.png"}),
        serde_json::json!({"name":"mouth","place":[0,0,300,260],"file":"neutral.png"}),
    ];
    for (side, x) in [("l", 177), ("r", 67)] {
        for (part, place) in [
            ("eyewhite", [x, 96, 56, 24]),
            ("irides", [x + 18, 97, 20, 22]),
            ("eyelash", [x, 92, 56, 6]),
        ] {
            let name = format!("{part}-{side}");
            pieces.push(serde_json::json!({"name":name,"place":place,"file":"face.png"}));
        }
    }
    let layers = serde_json::json!({"world":[300,260],"layers":pieces});
    let opened = image::RgbaImage::from_fn(51, 31, |x, y| {
        let a = (x as f32 - 25.0) / 22.0;
        let b = (y as f32 - 15.0) / 13.0;
        image::Rgba([70u8, 30, 30, if a * a + b * b <= 1.0 { 255 } else { 0 }])
    });
    let mut png = io::Cursor::new(Vec::new());
    opened.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let attachments = with(vec![
        ("layers", layers.to_string().into_bytes()),
        ("drawing", face.clone()),
        ("texture:face.png", face),
        ("texture:neutral.png", mouth),
        ("mouth:open", png.into_inner()),
    ]);
    let (reply, _) = send(&ed, 1, command, attachments);
    ed.with_model(session_of(reply), |model| {
        use catchlight_extension_expressions::{Expressions, Group};
        assert_eq!(
            model
                .extension::<Expressions>()
                .unwrap()
                .count(Group::Viseme),
            21
        );
    })
    .unwrap();
}

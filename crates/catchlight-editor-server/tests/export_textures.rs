//! Exports whose textures the host compresses.

#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

use std::collections::HashMap;
use std::io::{self, Cursor};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use catchlight_core::formats::clm::{self, ClmFile, ClmMesh, TextureAlpha, TextureEncoding};
use catchlight_core::{Model, ModelNode, ModelNodeKind, ModelPart, ModelTexture, SeededHex, TexId};
use catchlight_editor_protocol::{
    Command, DEFAULT_WEBP_QUALITY, ErrorCode, ExportTextures, NodeId, NodeKindArg, Reply, Request,
    ResponseBody, ReviewAuthor, SessionId, SessionSource,
};
use catchlight_editor_server::{Attachments, Editor, Storage};
use catchlight_extension_scene::Scene;
use image::RgbaImage;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use sha2::{Digest, Sha256};

const LOSSY: ExportTextures = ExportTextures::Webp {
    quality: DEFAULT_WEBP_QUALITY,
};

#[derive(Debug, Default)]
struct MemoryStore(Mutex<HashMap<String, Vec<u8>>>);

impl Storage for MemoryStore {
    fn read(&self, key: &str) -> io::Result<Vec<u8>> {
        let held = self.0.lock().unwrap().get(key).cloned();
        held.ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()> {
        self.0.lock().unwrap().insert(key.into(), bytes.to_vec());
        Ok(())
    }
}

const OUT: &str = "out.clm";

fn send(editor: &Editor, command: Command) -> (Reply, Option<Vec<u8>>) {
    let (reply, payload) = editor.handle_with(Request::new(1, command), Attachments::none());
    (reply, payload.map(|p| p.bytes))
}

fn ok(editor: &Editor, command: Command) -> ResponseBody {
    match send(editor, command).0 {
        Reply::Ok { body, .. } => body,
        other => panic!("{other:?}"),
    }
}

fn open(model: &Model) -> (Editor, SessionId) {
    open_in(Arc::default(), model)
}

fn open_in(store: Arc<MemoryStore>, model: &Model) -> (Editor, SessionId) {
    let editor = Editor::with_storage(store);
    let mut attachments = Attachments::none();
    attachments.insert("model", model.to_clm_bytes().unwrap());
    let command = Command::SessionNew {
        name: None,
        source: Some(SessionSource::Clm {}),
    };
    match editor.handle_with(Request::new(1, command), attachments).0 {
        Reply::Ok {
            body: ResponseBody::Session { session, .. },
            ..
        } => (editor, session),
        other => panic!("{other:?}"),
    }
}

/// The export's bytes, checked against what the reply says of them.
fn export(editor: &Editor, session: SessionId, textures: ExportTextures) -> Vec<u8> {
    let if_rev = editor.revision(session).unwrap();
    let (reply, bytes) = send(
        editor,
        Command::ModelExport {
            session,
            if_rev,
            textures,
        },
    );
    let bytes = bytes.unwrap();
    match reply {
        Reply::Ok {
            body:
                ResponseBody::ModelExport {
                    byte_length,
                    sha256,
                    ..
                },
            ..
        } => {
            assert_eq!(byte_length, bytes.len() as u64);
            let sent: String = Sha256::digest(&bytes)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            assert_eq!(sha256, sent);
        }
        other => panic!("{other:?}"),
    }
    bytes
}

fn export_clm(
    editor: &Editor,
    session: SessionId,
    textures: ExportTextures,
    version: Option<u64>,
) -> Reply {
    send(
        editor,
        Command::ExportClm {
            session,
            path: OUT.into(),
            textures,
            version,
        },
    )
    .0
}

fn png(picture: &image::DynamicImage) -> Vec<u8> {
    encoded(picture, image::ImageFormat::Png)
}

fn encoded(picture: &image::DynamicImage, format: image::ImageFormat) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    picture.write_to(&mut out, format).unwrap();
    out.into_inner()
}

/// A model of one part per texture.
fn model_of(textures: Vec<ModelTexture>) -> Model {
    let mut model = Model::new();
    let root = model.root().unwrap().clone();
    let mut hex = SeededHex::new(7);
    for (i, texture) in textures.into_iter().enumerate() {
        let kind = ModelNodeKind::Part(ModelPart::new(ClmMesh::default()));
        let part = model
            .add_node(&root, ModelNode::new(format!("part {i}"), kind), &mut hex)
            .unwrap();
        model.add_texture(&part, texture, &mut hex).unwrap();
    }
    model
}

/// A character and a guest between a sky and a table, one texture to a part
/// and named after it. The guest's hand lies on the table's layer, and the
/// `coat` hangs in the background as well as on the character.
fn staged() -> Model {
    let mut model = Model::new();
    let root = model.root().unwrap().clone();
    let drawn = png(&drawing(128).into());
    let id = |name: &str| NodeId::new(name).unwrap();
    for (name, parent) in [
        ("sky", &root),
        ("table", &root),
        ("body", &root),
        ("guest", &root),
        ("hand", &id("guest")),
        ("coat", &id("body")),
    ] {
        let kind = ModelNodeKind::Part(ModelPart::new(ClmMesh::default()));
        model
            .add_node_with_id(id(name), parent, ModelNode::new(name, kind))
            .unwrap();
        let png = texture(TextureEncoding::Png, drawn.clone());
        model
            .add_texture_with_id(TexId::new(name).unwrap(), &id(name), png)
            .unwrap();
    }
    let rack = ModelNodeKind::Part(ModelPart::new(ClmMesh::default()));
    model
        .add_node_with_id(id("rack"), &root, ModelNode::new("rack", rack))
        .unwrap();
    model
        .set_part_albedo(&id("rack"), Some(TexId::new("coat").unwrap()))
        .unwrap();
    let layout = serde_json::from_value(serde_json::json!({
        "reference_height": 1500,
        "planes": [
            {"id": "far", "depth": -1, "layers": [
                {"id": "background", "items": [{"id": "view", "nodes": ["sky", "rack"]}]},
            ]},
            {"id": "stage", "depth": 0, "layers": [
                {"id": "characters", "items": [
                    {"id": "rest", "remainder": true},
                    {"id": "seat", "cast_slot": {
                        "name": "Seat",
                        "position": [0, 0],
                        "default_occupant": {
                            "node": "guest",
                            "bindings": [{"node": "hand", "layer": "foreground"}],
                        },
                    }},
                ]},
                {"id": "foreground", "items": [{"id": "desk", "nodes": ["table"]}]},
            ]},
        ],
    }))
    .unwrap();
    let scene = Scene::new(&model, layout).unwrap();
    *model.extension_or_default::<Scene>().unwrap() = scene;
    model
}

fn texture(encoding: TextureEncoding, data: Vec<u8>) -> ModelTexture {
    ModelTexture {
        encoding,
        alpha: TextureAlpha::Straight,
        data: data.into(),
    }
}

/// Shaded skin in a dark hard outline, its edge antialiased and one side
/// fading out, over a transparent ground.
fn drawing(size: u32) -> RgbaImage {
    let half = size as f32 / 2.0;
    RgbaImage::from_fn(size, size, |x, y| {
        let (dx, dy) = (x as f32 + 0.5 - half, y as f32 + 0.5 - half);
        let inside = half * 0.9 - dx.hypot(dy);
        let edge = inside.clamp(0.0, 1.0);
        let fade = ((size - x) as f32 / size as f32 * 3.0).min(1.0);
        let alpha = (edge * fade * 255.0).round() as u8;
        if inside < 3.0 || (dx.abs() < 2.0 && dy > 0.0) {
            return image::Rgba([52, 24, 38, alpha]);
        }
        let light = 0.5 - (dx + dy) / (size as f32 * 2.5);
        let shade = |dark: f32, lit: f32| (dark + (lit - dark) * light).round() as u8;
        image::Rgba([
            shade(214.0, 255.0),
            shade(150.0, 232.0),
            shade(140.0, 218.0),
            alpha,
        ])
    })
}

/// Each texture as it was, beside the picture it now holds.
fn textures(file: &ClmFile) -> Vec<(&clm::ClmTexture, RgbaImage)> {
    file.textures
        .iter()
        .map(|texture| {
            let format = match texture.encoding {
                TextureEncoding::Png => image::ImageFormat::Png,
                TextureEncoding::Tga => image::ImageFormat::Tga,
                TextureEncoding::Webp => image::ImageFormat::WebP,
            };
            let picture = image::load_from_memory_with_format(&texture.data, format).unwrap();
            (texture, picture.into_rgba8())
        })
        .collect()
}

/// The mean difference per colour channel over opaque pixels, of 255, after
/// checking alpha is exact.
fn colour_error(before: &RgbaImage, after: &RgbaImage) -> f64 {
    assert_eq!(before.dimensions(), after.dimensions());
    let (mut sum, mut count) = (0, 0);
    for (a, b) in before.pixels().zip(after.pixels()) {
        assert_eq!(a.0[3], b.0[3], "alpha is exact");
        if a.0[3] == 255 {
            sum += (0..3)
                .map(|c| u64::from(a.0[c].abs_diff(b.0[c])))
                .sum::<u64>();
            count += 3;
        }
    }
    sum as f64 / f64::from(count)
}

fn same_visible_pixels(before: &RgbaImage, after: &RgbaImage) -> bool {
    before
        .pixels()
        .zip(after.pixels())
        .all(|(a, b)| a.0[3] == b.0[3] && (a.0[3] == 0 || a == b))
}

/// The textures of `model` stored lossily in `clm`, whose every texture is WebP.
fn stored_lossily(model: &Model, clm: &[u8]) -> Vec<String> {
    let (source, file) = (model.to_clm_file().unwrap(), clm::decode(clm).unwrap());
    textures(&source)
        .iter()
        .zip(textures(&file))
        .filter(|((before, was), (after, is))| {
            assert_eq!(before.id, after.id);
            assert_eq!(after.encoding, TextureEncoding::Webp, "{}", after.id);
            !same_visible_pixels(was, is)
        })
        .map(|((before, _), _)| before.id.to_string())
        .collect()
}

fn save_version(editor: &Editor, session: SessionId) {
    let author = ReviewAuthor::Human {
        id: None,
        name: None,
    };
    let command = Command::VersionSave {
        session,
        label: Some("round 1".into()),
        summary: None,
        author,
        key: None,
    };
    ok(editor, command);
}

/// The smallest texture of the committed character that is still a real
/// piece of drawing, as a PNG.
fn lan_texture() -> ModelTexture {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/characters/lan.clm");
    let model = Model::from_clm_bytes(&std::fs::read(path).unwrap()).unwrap();
    let drawn = model
        .texture_ids()
        .iter()
        .map(|id| model.texture(id).unwrap())
        .filter(|texture| texture.data.len() > 100_000)
        .min_by_key(|texture| texture.data.len())
        .unwrap();
    ModelTexture {
        encoding: TextureEncoding::Png,
        data: png(&image::load_from_memory(&drawn.data).unwrap()).into(),
        ..drawn.clone()
    }
}

#[test]
fn lossy_webp_is_much_smaller_with_exact_alpha_and_close_colour() {
    let drawn = image::DynamicImage::from(drawing(256));
    let premultiplied = ModelTexture {
        alpha: TextureAlpha::PremultipliedSrgb,
        ..texture(TextureEncoding::Png, png(&drawn))
    };
    let model = model_of(vec![
        premultiplied,
        texture(
            TextureEncoding::Tga,
            encoded(&drawn, image::ImageFormat::Tga),
        ),
        lan_texture(),
    ]);
    let (editor, session) = open(&model);

    let file = clm::decode(&export(&editor, session, LOSSY)).unwrap();
    let source = model.to_clm_file().unwrap();
    assert_eq!(file.doc, source.doc);
    for ((before, was), (after, is)) in textures(&source).iter().zip(textures(&file)) {
        assert_eq!((&before.id, before.alpha), (&after.id, after.alpha));
        assert_eq!(after.encoding, TextureEncoding::Webp);
        let error = colour_error(was, &is);
        assert!(error < 2.0, "{}: off by {error}", before.id);
        assert!(
            after.data.len() * 2 < before.data.len(),
            "{}: {} from {}",
            before.id,
            after.data.len(),
            before.data.len()
        );
    }

    let unchanged = editor
        .with_model(session, |held| held.authored_eq(&model).unwrap())
        .unwrap();
    assert!(unchanged, "the session's own model keeps its textures");
    assert_eq!(editor.revision(session), Some(0));
}

#[test]
fn lossless_webp_keeps_every_visible_pixel() {
    let drawn = image::DynamicImage::from(drawing(256));
    let model = model_of(vec![
        texture(TextureEncoding::Png, png(&drawn)),
        lan_texture(),
    ]);
    let (editor, session) = open(&model);
    let file = clm::decode(&export(&editor, session, ExportTextures::WebpLossless)).unwrap();
    let source = model.to_clm_file().unwrap();
    for ((before, was), (after, is)) in textures(&source).iter().zip(textures(&file)) {
        assert_eq!(after.encoding, TextureEncoding::Webp);
        assert!(after.data.len() < before.data.len());
        assert!(same_visible_pixels(was, &is));
    }
}

#[test]
fn auto_webp_is_lossy_only_for_a_scenes_background_and_foreground() {
    let store = Arc::new(MemoryStore::default());
    let mut model = staged();
    let (editor, session) = open_in(store.clone(), &model);
    let live = export(&editor, session, ExportTextures::WebpAuto);
    assert_eq!(stored_lossily(&model, &live), ["sky", "table"]);

    save_version(&editor, session);
    let reply = export_clm(&editor, session, ExportTextures::WebpAuto, Some(1));
    assert!(matches!(reply, Reply::Ok { .. }), "{reply:?}");
    assert!(store.read(OUT).unwrap() == live);

    model.remove_extension::<Scene>();
    let (editor, session) = open(&model);
    let bare = export(&editor, session, ExportTextures::WebpAuto);
    assert!(stored_lossily(&model, &bare).is_empty());
}

#[test]
fn a_webp_and_a_texture_that_would_grow_or_not_fit_are_left_as_they_are() {
    // Next to nothing to a PNG, and all edges to a lossy encoder.
    let checks = RgbaImage::from_fn(64, 64, |x, y| {
        let ink = if (x + y) % 2 == 0 { 0 } else { 255 };
        image::Rgba([ink, ink, ink, 255])
    });
    let mut packed = Vec::new();
    checks
        .write_with_encoder(PngEncoder::new_with_quality(
            &mut packed,
            CompressionType::Best,
            FilterType::NoFilter,
        ))
        .unwrap();
    let drawn = image::DynamicImage::from(drawing(64));
    let model = model_of(vec![
        texture(TextureEncoding::Png, packed),
        // Longer than a WebP can be.
        texture(TextureEncoding::Png, png(&RgbaImage::new(16384, 1).into())),
        texture(
            TextureEncoding::Webp,
            encoded(&drawn, image::ImageFormat::WebP),
        ),
    ]);
    let (editor, session) = open(&model);
    let original = export(&editor, session, ExportTextures::Original);
    assert!(original == model.to_clm_bytes().unwrap());
    assert!(export(&editor, session, LOSSY) == original);
}

#[test]
fn a_version_exports_as_saved_or_compressed() {
    let store = Arc::new(MemoryStore::default());
    let drawn = image::DynamicImage::from(drawing(64));
    let model = model_of(vec![texture(TextureEncoding::Png, png(&drawn))]);
    let (editor, session) = open_in(store.clone(), &model);
    save_version(&editor, session);
    ok(
        &editor,
        Command::NodeAdd {
            session,
            parent: NodeId::new("root").unwrap(),
            kind: NodeKindArg::Group,
            name: None,
            node: None,
        },
    );
    let (_, saved) = send(
        &editor,
        Command::VersionGet {
            session,
            version: 1,
        },
    );
    let saved = saved.unwrap();

    let written = |textures, version| {
        match export_clm(&editor, session, textures, version) {
            Reply::Ok { rev, .. } => assert_eq!(rev, Some(1)),
            other => panic!("{other:?}"),
        }
        store.read(OUT).unwrap()
    };
    assert_eq!(written(ExportTextures::Original, Some(1)), saved);
    let compressed = clm::decode(&written(LOSSY, Some(1))).unwrap();
    assert_eq!(compressed.doc, clm::decode(&saved).unwrap().doc);
    assert_eq!(compressed.textures[0].encoding, TextureEncoding::Webp);
    let live = clm::decode(&written(LOSSY, None)).unwrap();
    assert_eq!(live.doc.nodes.len(), compressed.doc.nodes.len() + 1);
    assert_eq!(live.textures, compressed.textures);

    assert!(matches!(
        export_clm(&editor, session, LOSSY, Some(9)),
        Reply::Err {
            code: ErrorCode::NoVersion,
            ..
        }
    ));
}

#[test]
fn a_bad_quality_and_an_unreadable_texture_are_refused() {
    let store = Arc::new(MemoryStore::default());
    let model = model_of(vec![texture(TextureEncoding::Png, b"not a png".to_vec())]);
    let id: TexId = model.texture_ids()[0].clone();
    let (editor, session) = open_in(store.clone(), &model);
    for quality in [0, 101] {
        let refused = export_clm(&editor, session, ExportTextures::Webp { quality }, None);
        assert!(
            matches!(
                refused,
                Reply::Err {
                    code: ErrorCode::BadRequest,
                    ..
                }
            ),
            "{refused:?}"
        );
    }
    match export_clm(&editor, session, LOSSY, None) {
        Reply::Err { message, .. } => assert!(message.contains(id.as_str()), "{message}"),
        other => panic!("{other:?}"),
    }
    assert!(store.read(OUT).is_err(), "nothing is written");
}

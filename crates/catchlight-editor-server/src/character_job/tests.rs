use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use crate::split::LAYERS as SPLIT_LAYERS;
use catchlight_auto_rig::grid::{Grid, Rgb8, Rgba8};
use catchlight_auto_rig::image_edit::{ImageEditor, LayerSplitter, Reply};
use catchlight_auto_rig::images;
use catchlight_auto_rig::{RigError, ServiceFailure};
use std::path::Path;

use crate::split::SeeThrough;
use catchlight_editor_protocol::{
    Command, ErrorCode, ExportTextures, ImageService, ModelAt, NodeKindArg, Reply as Answer,
    Request, ResponseBody,
};

use super::record::Record;
use super::*;

mod brief;
mod commands;

fn png(image: &image::RgbaImage) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn drawing(shade: u8) -> Vec<u8> {
    png(&image::RgbaImage::from_pixel(
        200,
        300,
        image::Rgba([shade, shade, shade, 255]),
    ))
}

type Shape = Box<dyn Fn(f32, f32) -> bool + Send + Sync>;

fn ellipse([cx, cy, rx, ry]: [f32; 4]) -> impl Fn(f32, f32) -> bool + Send + Sync + Copy {
    move |x: f32, y: f32| ((x - cx) / rx).powi(2) + ((y - cy) / ry).powi(2) <= 1.0
}

fn both(at: [f32; 4], width: f32) -> impl Fn(f32, f32) -> bool + Send + Sync + Copy {
    let (a, b) = (ellipse(at), ellipse([width - at[0], at[1], at[2], at[3]]));
    move |x, y| a(x, y) || b(x, y)
}

/// A face with its eyes and mouth, as See-through's layers on a 300 by 260
/// canvas, by tag.
fn face_parts(scale: f32) -> Vec<(&'static str, [u8; 3], Shape)> {
    let s = |at: [f32; 4]| at.map(|v| v * scale);
    let width = 300.0 * scale;
    let (outer, inner) = (
        both(s([95.0, 108.0, 29.0, 14.0]), width),
        both(s([95.0, 110.0, 27.0, 12.0]), width),
    );
    let lid = 108.0 * scale;
    vec![
        (
            "face",
            [250, 226, 214],
            Box::new(ellipse(s([150.0, 130.0, 130.0, 115.0]))),
        ),
        (
            "eyewhite",
            [246, 244, 242],
            Box::new(both(s([95.0, 108.0, 28.0, 12.0]), width)),
        ),
        (
            "irides",
            [40, 95, 195],
            Box::new(both(s([95.0, 108.0, 10.0, 11.0]), width)),
        ),
        (
            "eyelash",
            [70, 30, 30],
            Box::new(move |x, y| y < lid && outer(x, y) && !inner(x, y)),
        ),
        (
            "mouth",
            [70, 30, 30],
            Box::new(ellipse(s([150.0, 175.0, 22.0, 2.0]))),
        ),
    ]
}

/// The face as layers the person gives: a folder's `info` and textures.
fn given_face() -> GivenLayers {
    let mut files = Vec::new();
    let mut listed = Vec::new();
    for (index, (name, [r, g, b], covers)) in face_parts(1.0).into_iter().enumerate() {
        let image = image::RgbaImage::from_fn(300, 260, |x, y| {
            let alpha = if covers(x as f32, y as f32) { 255 } else { 0 };
            image::Rgba([r, g, b, alpha])
        });
        files.push((format!("texture:{name}"), png(&image)));
        let depth = 1.0 - index as f32 / 10.0;
        listed.push(format!(
            r#""{name}": {{"xyxy": [0, 0, 300, 260], "depth_median": {depth}}}"#
        ));
    }
    let info = format!(
        r#"{{"parts": {{{}}}, "frame_size": [260, 300]}}"#,
        listed.join(", ")
    );
    files.insert(0, ("info".to_owned(), info.into_bytes()));
    GivenLayers {
        file_name: "face".to_owned(),
        files,
    }
}

/// Splits as Gemini would, at small sizes: the body's layers as blocks,
/// the head's where the face request expects it, and no headwear.
#[derive(Debug, Default)]
struct Splitter {
    calls: AtomicUsize,
    face_refused: Option<ServiceFailure>,
    face_panics: bool,
    body_broken: Option<Broken>,
    face_broken: Option<Broken>,
    /// Draws the face's layers without the skin, which assembles no face.
    faceless: bool,
    prompts: Mutex<Vec<String>>,
}

/// What is wrong with a reply that came back paid for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Broken {
    /// Accepted, but with something other than images.
    NoImage,
    NineImages,
    MixedSizes,
    Undecodable,
}

fn broken(mut reply: Reply, broken: Option<Broken>) -> Reply {
    match broken {
        Some(Broken::NoImage) => {
            let body = br#"{"status": "failed", "steps": []}"#.to_vec();
            return Reply::unread(
                body,
                "the image edit returned no picture: failed",
                reply.reading,
            );
        }
        Some(Broken::NineImages) => reply.images.truncate(9),
        Some(Broken::MixedSizes) => {
            reply.images[3] = images::encode_png(&Rgba8::new(5, 7, [0; 4])).unwrap();
        }
        Some(Broken::Undecodable) => reply.images[2] = b"not an image".to_vec(),
        None => {}
    }
    reply
}

impl LayerSplitter for Splitter {
    fn ask_layers(
        &self,
        pictures: &[&Rgb8],
        prompt: &str,
        size: (usize, usize),
    ) -> catchlight_auto_rig::Result<Reply> {
        let reply = Reply::of_layers(&self.drawn(pictures, prompt, size)?)?;
        let fault = if pictures.len() == 1 {
            self.body_broken
        } else {
            self.face_broken
        };
        Ok(broken(reply, fault))
    }
}

impl Splitter {
    fn drawn(
        &self,
        pictures: &[&Rgb8],
        prompt: &str,
        _size: (usize, usize),
    ) -> catchlight_auto_rig::Result<Vec<Rgba8>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.prompts.lock().unwrap().push(prompt.to_owned());
        if pictures.len() == 1 {
            let (h, w) = (300, 200);
            return Ok((0..SPLIT_LAYERS)
                .map(|layer| {
                    Grid::from_fn(h, w, |y, x| {
                        let inside = (h / 8..h / 3).contains(&y) && (w / 3..2 * w / 3).contains(&x);
                        if inside && layer > 0 && layer < 9 {
                            [layer as u8 * 20, 90, 90, 255]
                        } else {
                            [0; 4]
                        }
                    })
                })
                .collect());
        }
        assert!(!self.face_panics, "the face request panics");
        if let Some(failure) = self.face_refused {
            return Err(RigError::Service {
                failure,
                said: "credits are depleted (status 402)".to_owned(),
            });
        }
        let side = 128;
        let scale = side as f32 / 300.0;
        let parts = face_parts(scale);
        let drawn = |name: &str| parts.iter().find(|(n, _, _)| *n == name);
        Ok((0..SPLIT_LAYERS)
            .map(|layer| {
                let name = match layer {
                    1 if self.faceless => "",
                    1 => "face",
                    3 => "eyewhite",
                    4 => "irides",
                    6 => "eyelash",
                    9 => "mouth",
                    _ => "",
                };
                Grid::from_fn(side, side, |y, x| match drawn(name) {
                    Some((_, [r, g, b], covers)) if covers(x as f32, y as f32) => [*r, *g, *b, 255],
                    _ => [0; 4],
                })
            })
            .collect())
    }
}

#[derive(Debug, Default)]
struct Painter {
    calls: AtomicUsize,
    /// Paints this red rather than the usual.
    red: Option<u8>,
    refused: Option<ServiceFailure>,
    broken: Option<Broken>,
    prompts: Mutex<Vec<String>>,
}

impl ImageEditor for Painter {
    fn ask(
        &self,
        reference: &Rgb8,
        prompt: &str,
        size: (usize, usize),
    ) -> catchlight_auto_rig::Result<Reply> {
        let mut reply = Reply::of_picture(&self.drawn(reference, prompt, size)?)?;
        match self.broken {
            Some(Broken::Undecodable) => reply.images[0] = b"not an image".to_vec(),
            Some(Broken::NoImage) => reply = broken(reply, Some(Broken::NoImage)),
            Some(_) => {
                let extra = images::encode_png(&Rgba8::new(5, 7, [0; 4])).unwrap();
                reply.images.extend(vec![extra; 8]);
            }
            None => {}
        }
        Ok(reply)
    }
}

impl Painter {
    fn drawn(
        &self,
        _reference: &Rgb8,
        prompt: &str,
        (w, h): (usize, usize),
    ) -> catchlight_auto_rig::Result<Rgb8> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.prompts.lock().unwrap().push(prompt.to_owned());
        if let Some(failure) = self.refused {
            return Err(RigError::Service {
                failure,
                said: "the key was refused (status 401)".to_owned(),
            });
        }
        let red = self.red.unwrap_or(200);
        Ok(Rgb8::new(h.min(64), w.min(64), [red, 180, 170]))
    }
}

/// Stand-ins for the paid services, counting what is asked of them.
#[derive(Debug, Default)]
struct Services {
    splitter: Arc<Splitter>,
    editor: Arc<Painter>,
    asked: Mutex<Vec<ImageService>>,
}

#[derive(Debug)]
struct Shared<T>(Arc<T>);

impl LayerSplitter for Shared<Splitter> {
    fn ask_layers(
        &self,
        pictures: &[&Rgb8],
        prompt: &str,
        size: (usize, usize),
    ) -> catchlight_auto_rig::Result<Reply> {
        self.0.ask_layers(pictures, prompt, size)
    }
}

impl ImageEditor for Shared<Painter> {
    fn ask(
        &self,
        reference: &Rgb8,
        prompt: &str,
        size: (usize, usize),
    ) -> catchlight_auto_rig::Result<Reply> {
        self.0.ask(reference, prompt, size)
    }
}

impl ImageServices for Services {
    fn splitter(&self) -> Result<Hired<dyn LayerSplitter + Send + Sync>, EditorError> {
        Ok(Hired {
            model: "splitting-model".to_owned(),
            client: Box::new(Shared(self.splitter.clone())),
        })
    }

    fn editor(
        &self,
        service: ImageService,
    ) -> Result<Hired<dyn ImageEditor + Send + Sync>, EditorError> {
        self.asked.lock().unwrap().push(service);
        Ok(Hired {
            model: "drawing-model".to_owned(),
            client: Box::new(Shared(self.editor.clone())),
        })
    }
}

impl Services {
    fn splits(&self) -> usize {
        self.splitter.calls.load(Ordering::SeqCst)
    }

    fn drawings(&self) -> usize {
        self.editor.calls.load(Ordering::SeqCst)
    }
}

/// One editor's character jobs, each in a session of its own kept in a
/// `.clp` of its own in a temporary folder, addressed by reference as the
/// tests were written.
struct Jobs {
    editor: Editor,
    made: AtomicUsize,
}

fn stem(file_name: &str) -> String {
    let name = file_name.rsplit(['/', '\\']).next().unwrap_or(file_name);
    Path::new(name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(name)
        .to_owned()
}

fn file_editor(dir: &Path) -> Editor {
    Editor::with_storage(Arc::new(crate::FileStorage::new(dir).unwrap()))
}

fn ok(editor: &Editor, command: Command) -> ResponseBody {
    match editor.handle(Request::new(1, command)) {
        Answer::Ok { body, .. } => body,
        other => panic!("{other:?}"),
    }
}

impl Jobs {
    fn new(dir: &Path) -> Self {
        Self {
            editor: file_editor(dir),
            made: AtomicUsize::new(0),
        }
    }

    /// An editor on the folder `dir` with the project at `key` open, and
    /// its first session.
    fn reopen(dir: &Path, key: &str) -> (Self, SessionId) {
        let jobs = Self::new(dir);
        let session = match ok(
            &jobs.editor,
            Command::SessionOpen {
                path: key.to_owned(),
                unlocked: false,
            },
        ) {
            ResponseBody::Session { session, .. } => session,
            other => panic!("{other:?}"),
        };
        (jobs, session)
    }

    fn jobs(&self) -> CharacterJobs<'_> {
        self.editor.character_jobs()
    }

    fn ok(&self, command: Command) -> ResponseBody {
        ok(&self.editor, command)
    }

    /// A session named `name`, kept nowhere.
    fn unsaved(&self, name: &str) -> SessionId {
        match self.ok(Command::SessionNew {
            name: Some(name.to_owned()),
            source: None,
        }) {
            ResponseBody::Session { session, .. } => session,
            other => panic!("{other:?}"),
        }
    }

    /// A session named `name`, kept in a project of its own.
    fn session(&self, name: &str) -> SessionId {
        let session = self.unsaved(name);
        let made = self.made.fetch_add(1, Ordering::SeqCst);
        self.ok(Command::Save {
            session,
            path: Some(format!("{name}-{made}.clp")),
        });
        session
    }

    /// The project the session is kept in.
    fn key(&self, id: &SessionId) -> String {
        self.editor
            .with_session(*id, |s| Ok(s.file.clone().unwrap()))
            .unwrap()
    }

    fn close(&self, id: &SessionId) {
        self.ok(Command::SessionClose {
            session: *id,
            force: false,
        });
    }

    fn files(&self, id: &SessionId) -> KeptFiles {
        self.editor
            .with_session(*id, |s| Ok(s.files.snapshot()))
            .unwrap()
    }

    /// The names of the model's files.
    fn names(&self, id: &SessionId) -> Vec<String> {
        let files = self.files(id);
        files.files().names().map(str::to_owned).collect()
    }

    fn file(&self, id: &SessionId, name: &str) -> Vec<u8> {
        self.files(id).read(name).unwrap().unwrap().to_vec()
    }

    fn write_file(&self, id: &SessionId, name: &str, bytes: &[u8]) {
        self.editor
            .with_session(*id, |s| {
                s.files.write(name, bytes.to_vec())?;
                s.hand_files_to_project();
                Ok(())
            })
            .unwrap();
    }

    fn create(&self, name: &str) -> Result<SessionId, EditorError> {
        let session = self.session(name);
        self.jobs().create(session)?;
        Ok(session)
    }

    fn create_from_drawing(&self, bytes: &[u8], file_name: &str) -> Result<SessionId, EditorError> {
        let session = self.session(&stem(file_name));
        self.jobs().create_from_drawing(session, bytes, file_name)?;
        Ok(session)
    }

    fn create_from_layers(&self, layers: &GivenLayers) -> Result<SessionId, EditorError> {
        let session = self.session(&stem(&layers.file_name));
        self.jobs().create_from_layers(session, layers)?;
        Ok(session)
    }

    fn open(&self, id: &SessionId) -> Result<CharacterJob, EditorError> {
        self.jobs().open(*id)
    }

    fn read_record(&self, id: &SessionId) -> Result<Record, EditorError> {
        Ok(self.open(id)?.record)
    }

    fn give(
        &self,
        id: &SessionId,
        key: &str,
        bytes: &[u8],
        file_name: &str,
    ) -> Result<u32, EditorError> {
        self.jobs().give(*id, key, bytes, file_name)
    }

    fn give_layers(&self, id: &SessionId, layers: &GivenLayers) -> Result<u32, EditorError> {
        self.jobs().give_layers(*id, layers)
    }

    fn make_current(&self, id: &SessionId, key: &str, version: u32) -> Result<(), EditorError> {
        self.jobs().make_current(*id, key, version)
    }

    fn make_set_current(&self, id: &SessionId, set: u32) -> Result<(), EditorError> {
        self.jobs().make_set_current(*id, set)
    }

    fn drawing(&self, id: &SessionId) -> Result<Option<Vec<u8>>, EditorError> {
        self.jobs().drawing(*id)
    }

    fn file_bytes(
        &self,
        id: &SessionId,
        key: &str,
        version: Option<u32>,
    ) -> Result<Vec<u8>, EditorError> {
        self.jobs().file_bytes(*id, key, version)
    }

    fn full_canvas_layer(&self, id: &SessionId, tag: &str) -> Result<Vec<u8>, EditorError> {
        self.jobs().full_canvas_layer(*id, tag)
    }

    fn layer_set_picture(
        &self,
        id: &SessionId,
        set: u32,
        side: usize,
    ) -> Result<Vec<u8>, EditorError> {
        self.jobs().layer_set_picture(*id, set, side)
    }

    fn thumbnail(
        &self,
        id: &SessionId,
        key: &str,
        version: Option<u32>,
        side: usize,
    ) -> Result<Vec<u8>, EditorError> {
        self.jobs().thumbnail(*id, key, version, side)
    }

    fn set_prompt(
        &self,
        id: &SessionId,
        unit: Unit,
        prompt: Option<&str>,
    ) -> Result<(), EditorError> {
        self.jobs().set_prompt(*id, unit, prompt)
    }

    fn set_rig_settings(&self, id: &SessionId, settings: RigSettings) -> Result<(), EditorError> {
        self.jobs().set_rig_settings(*id, settings)
    }

    fn rig(&self, id: &SessionId) -> Result<Rigged, EditorError> {
        self.jobs().rig(*id, HandEdits::Carry)
    }

    fn units(&self, job: &CharacterJob) -> Availability {
        self.jobs().units(job)
    }

    fn reply(&self, id: &SessionId, response: u32) -> Result<Reply, EditorError> {
        self.jobs().reply(*id, response)
    }

    fn run(
        &self,
        id: &SessionId,
        plan: &RunPlan,
        services: &dyn ImageServices,
        events: &(dyn Fn(UnitEvent) + Sync),
        cancel: &AtomicBool,
    ) -> Result<RunOutcome, EditorError> {
        self.jobs().run(*id, plan, services, events, cancel)
    }

    fn update(
        &self,
        id: &SessionId,
        change: impl FnOnce(&mut Record) -> Result<(), EditorError>,
    ) -> Result<(), EditorError> {
        self.jobs().update(*id, |record, _| change(record))
    }

    fn source(&self, id: &SessionId, record: &Record) -> Result<source::Source, EditorError> {
        source::source(&self.files(id), record)
    }

    fn content(&self, id: &SessionId, hash: &str) -> Result<Vec<u8>, EditorError> {
        self.jobs().content(*id, hash)
    }

    fn model(&self, id: &SessionId) -> Vec<u8> {
        self.editor
            .with_model(*id, |model| model.to_clm_bytes().unwrap())
            .unwrap()
    }

    /// Adds a group to the model by hand.
    fn hand_edit(&self, id: &SessionId, name: &str) {
        let root = match self.ok(Command::NodeTree { session: *id }) {
            ResponseBody::Tree { root } => root.id,
            other => panic!("{other:?}"),
        };
        self.ok(Command::NodeAdd {
            session: *id,
            parent: root,
            kind: NodeKindArg::Group,
            name: Some(name.to_owned()),
            node: None,
        });
    }

    fn versions(&self, id: &SessionId) -> Vec<VersionInfo> {
        match self.ok(Command::VersionList { session: *id }) {
            ResponseBody::Versions { versions, .. } => versions,
            other => panic!("{other:?}"),
        }
    }

    fn restore(&self, id: &SessionId, version: u64) {
        self.ok(Command::VersionRestore {
            session: *id,
            version,
            if_rev: None,
        });
    }
}

/// Lan's mouth sheet, as the rig reads a real one; an LFS fixture.
fn lans_mouth_sheet() -> Vec<u8> {
    let lan = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/characters/lan");
    std::fs::read(lan.join("mouth-sheet.png")).unwrap()
}

fn give_lans_mouths(jobs: &Jobs, id: &SessionId) {
    jobs.give(id, MOUTH_SHEET, &lans_mouth_sheet(), "mouth-sheet.png")
        .unwrap();
}

/// Lan's See-through export at a quarter of its size, written into `dir` as
/// `lan`, the layer folder `catchlight-editor rig` reads, with its files as
/// the CLI attaches them; an LFS fixture. Full size, a debug build takes
/// minutes to prepare and rig it.
fn lans_layer_folder(dir: &Path) -> Vec<(String, Vec<u8>)> {
    const SCALE: f64 = 0.25;
    let lan = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/characters/lan");
    let optimized = lan.join("optimized");
    let mut info: serde_json::Value =
        serde_json::from_slice(&std::fs::read(optimized.join("info.json")).unwrap()).unwrap();
    let small = |v: f64| (v * SCALE).round().max(1.0) as usize;
    let mut images = BTreeMap::new();
    for (name, part) in info["parts"].as_object_mut().unwrap() {
        let path = optimized.join(format!("{name}.png"));
        let layer = images::decode_rgba(&std::fs::read(path).unwrap()).unwrap();
        let (h, w) = (small(layer.h() as f64), small(layer.w() as f64));
        let [x0, y0] = [0, 1].map(|i| (part["xyxy"][i].as_f64().unwrap() * SCALE).round() as usize);
        part["xyxy"] = serde_json::json!([x0, y0, x0 + w, y0 + h]);
        let layer = images::resize(&layer, (h, w));
        images.insert(name.clone(), images::encode_png(&layer).unwrap());
    }
    let [h, w] = [0, 1].map(|i| small(info["frame_size"][i].as_f64().unwrap()));
    info["frame_size"] = serde_json::json!([h, w]);
    let drawing = images::decode_rgba(&std::fs::read(lan.join("src_img.png")).unwrap()).unwrap();
    let export = SeeThrough {
        export: split::Export::Optimized {
            info: serde_json::to_vec(&info).unwrap(),
            images,
        },
        drawing: Some(images::encode_png(&images::resize(&drawing, (h, w))).unwrap()),
        head: None,
    };
    let folder = dir.join("lan");
    export.write_stack(&folder).unwrap();
    let path = folder.join("layers.json");
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let layers = manifest["layers"].as_array_mut().unwrap();
    layers.retain(|layer| layer["tag"] != "hair-shadow");
    let hair = layers.iter_mut().find(|l| l["tag"] == "back hair").unwrap();
    let map = std::fs::read(folder.join(hair["file"].as_str().unwrap())).unwrap();
    let mut map = images::decode_rgba(&map).unwrap();
    for [r, g, b, _] in map.data_mut() {
        [*r, *g, *b] = [0; 3];
    }
    std::fs::write(folder.join("rear.png"), images::encode_png(&map).unwrap()).unwrap();
    hair["hair_depth"] = "rear.png".into();
    let sway = Rgba8::from_fn(map.h(), map.w(), |y, x| {
        let grey = (y * 255 / map.h()) as u8;
        [grey, grey, grey, map[(y, x)][3]]
    });
    std::fs::write(folder.join("sway.png"), images::encode_png(&sway).unwrap()).unwrap();
    hair["hair_sway"] = "sway.png".into();
    let torso = layers.iter_mut().find(|l| l["name"] == "torso").unwrap();
    let picture = std::fs::read(folder.join(torso["file"].as_str().unwrap())).unwrap();
    let (h, w) = images::decode_rgba(&picture).unwrap().shape();
    for (key, colour) in [
        ("body_parts", [0, 0, 255, 255]),
        ("cloth_sway", [0, 0, 0, 255]),
    ] {
        let map = images::encode_png(&Rgba8::new(h, w, colour)).unwrap();
        std::fs::write(folder.join(format!("{key}.png")), map).unwrap();
        torso[key] = format!("{key}.png").into();
    }
    let [w, h] = [0, 1].map(|i| manifest["world"][i].as_u64().unwrap() as usize);
    let strands = images::encode_png(&Rgba8::new(h / 4, w / 4, [255, 0, 0, 255])).unwrap();
    std::fs::write(folder.join("strands.png"), strands).unwrap();
    manifest["hair_strands"] = "strands.png".into();
    std::fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    let mut files: Vec<_> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    files.sort();
    files
        .iter()
        .map(|path| {
            let name = path.file_name().unwrap().to_str().unwrap();
            (format!("folder:lan/{name}"), std::fs::read(path).unwrap())
        })
        .collect()
}

/// The given face, with a drawing among its files, so its layers are made
/// from that drawing.
fn given_face_with_drawing() -> GivenLayers {
    let mut layers = given_face();
    layers.files.push((DRAWING.to_owned(), drawing(240)));
    layers
}

/// The given face over a neck and a torso, as a layer folder whose
/// `layers.json` also says `more`.
fn given_face_folder(more: serde_json::Value) -> GivenLayers {
    let mut images: BTreeMap<String, Vec<u8>> = given_face()
        .files
        .into_iter()
        .map(|(name, bytes)| (name.replace("texture:", ""), bytes))
        .collect();
    let info = images.remove("info").unwrap();
    let export = SeeThrough {
        export: split::Export::Optimized { info, images },
        drawing: None,
        head: None,
    };
    let folder = tempfile::tempdir().unwrap();
    export.write_stack(folder.path()).unwrap();
    let mut files: BTreeMap<String, Vec<u8>> = std::fs::read_dir(folder.path())
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_str().unwrap();
            (format!("texture:{name}"), std::fs::read(&path).unwrap())
        })
        .collect();
    let manifest = files.remove("texture:layers.json").unwrap();
    let mut manifest: serde_json::Value = serde_json::from_slice(&manifest).unwrap();
    let layers = manifest["layers"].as_array_mut().unwrap();
    let skin = layers[0]["file"].clone();
    for (name, place) in [("torso", [60, 230, 180, 30]), ("neck", [120, 200, 60, 40])] {
        layers.insert(
            0,
            serde_json::json!({ "name": name, "file": skin, "place": place }),
        );
    }
    let more = more.as_object().unwrap().clone();
    manifest.as_object_mut().unwrap().extend(more);
    files.insert("layers".to_owned(), serde_json::to_vec(&manifest).unwrap());
    GivenLayers {
        file_name: "face".to_owned(),
        files: files.into_iter().collect(),
    }
}

fn head() -> Vec<u8> {
    png(&image::RgbaImage::from_pixel(
        8,
        8,
        image::Rgba([1, 2, 3, 255]),
    ))
}

/// Every content file with its bytes.
fn contents(jobs: &Jobs, id: &SessionId) -> Vec<(String, Vec<u8>)> {
    let job = jobs.open(id).unwrap();
    let mut hashes = job.contents();
    hashes.sort();
    hashes.dedup();
    hashes
        .into_iter()
        .map(|hash| {
            let bytes = jobs.content(id, &hash).unwrap();
            (hash, bytes)
        })
        .collect()
}

#[test]
fn a_job_with_its_layers_and_model_outlasts_its_project_file() {
    let (dir, jobs) = store();
    let id = jobs
        .create_from_drawing(&drawing(240), "art/girl.png")
        .unwrap();
    jobs.give(&id, HEAD, &head(), "head.png").unwrap();
    let error = jobs
        .give(&id, MOUTH_SHEET, b"not a picture", "x.png")
        .unwrap_err();
    assert!(error.to_string().contains("mouth sheet"), "{error}");
    let (outcome, _) = run(&jobs, &id, &[Unit::Face], &Services::default());
    assert!(outcome.units.iter().all(|(_, end)| *end == UnitEnd::Done));
    jobs.give_layers(&id, &given_face()).unwrap();
    give_lans_mouths(&jobs, &id);
    jobs.rig(&id).unwrap();

    let record = jobs.file(&id, RECORD);
    let held = contents(&jobs, &id);
    let model = jobs.model(&id);
    assert!(!jobs.jobs().hand_edited(id).unwrap());
    let key = jobs.key(&id);
    jobs.close(&id);
    drop(jobs);

    let (again, id) = Jobs::reopen(dir.path(), &key);
    assert_eq!(again.file(&id, RECORD), record);
    assert_eq!(contents(&again, &id), held);
    assert_eq!(again.model(&id), model);
    let job = again.open(&id).unwrap();
    assert_eq!(job.name(), "girl");
    assert_eq!(state(&job, DRAWING), FileState::Given);
    assert_eq!(state(&job, HEAD), FileState::Given);
    assert_eq!(job.layer_sets().len(), 2);
    assert_eq!(job.responses().len(), 2);
    assert!(job.rigged().is_some() && !job.model_outdated());
    let drawn = job.file_of(DRAWING).unwrap();
    assert_eq!(
        drawn.versions[0].origin,
        VersionOrigin::Given {
            file_name: "art/girl.png".to_owned()
        }
    );
    assert_eq!(again.drawing(&id).unwrap(), Some(drawing(240)));
    assert_eq!(again.file_bytes(&id, HEAD, None).unwrap(), head());
    assert!(
        !again.jobs().hand_edited(id).unwrap(),
        "a model as the rig left it has no hand edits"
    );
}

#[test]
fn a_paid_image_is_kept_after_layers_are_split_from_it_and_a_later_run() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_drawing(&drawing(240), "girl.png").unwrap();
    let services = Services::default();
    run(&jobs, &id, &[Unit::Face], &services);
    let body = jobs.open(&id).unwrap().responses()[0].clone();
    assert_eq!(body.unit, Unit::Body);
    let first = jobs.reply(&id, body.id).unwrap();
    assert_eq!(first.images.len(), SPLIT_LAYERS);
    let record = jobs.read_record(&id).unwrap();
    let response = record.response(body.id).unwrap();
    assert_eq!(response.catchlight, env!("CARGO_PKG_VERSION"));
    for (bytes, hash) in first.images.iter().zip(&response.content) {
        assert_eq!(&crate::lifecycle::sha256(bytes), hash);
    }

    run(&jobs, &id, &[Unit::MouthSheet], &services);
    let sheet = jobs.open(&id).unwrap().file_of(MOUTH_SHEET).unwrap();
    let painted = jobs
        .read_record(&id)
        .unwrap()
        .responses
        .last()
        .unwrap()
        .clone();
    let original = jobs.reply(&id, painted.id).unwrap().images;
    // The later run is asked for the whole split again, and another picture.
    let other = Services {
        editor: Arc::new(Painter {
            red: Some(90),
            ..Painter::default()
        }),
        ..Services::default()
    };
    run(&jobs, &id, &[Unit::Body, Unit::MouthSheet], &other);
    let job = jobs.open(&id).unwrap();
    assert_eq!(job.layer_sets().len(), 2);
    assert_ne!(job.file_of(MOUTH_SHEET).unwrap().current, sheet.current);
    assert_eq!(jobs.reply(&id, body.id).unwrap().images, first.images);
    assert_eq!(jobs.reply(&id, painted.id).unwrap().images, original);
    assert!(
        jobs.file_bytes(&id, MOUTH_SHEET, sheet.current).is_ok(),
        "the first picture is still a version"
    );
}

/// The keys of the files whose current version is outdated, and the model
/// when it is.
fn outdated(job: &CharacterJob) -> Vec<String> {
    let mut keys: Vec<String> = job
        .files()
        .into_iter()
        .filter(JobFile::outdated)
        .map(|file| file.key)
        .collect();
    if job.model_outdated() {
        keys.push("model".to_owned());
    }
    keys
}

#[test]
fn a_rig_setting_outdates_only_the_model_and_a_drawing_only_what_was_made_from_it() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_layers(&given_face_with_drawing()).unwrap();
    jobs.give(&id, HEAD, &head(), "head.png").unwrap();
    give_lans_mouths(&jobs, &id);
    jobs.rig(&id).unwrap();
    assert!(outdated(&jobs.open(&id).unwrap()).is_empty());

    let services = Services::default();
    let settings = RigSettings {
        tuning: vec![("gaze_x".to_owned(), 0.3)],
        ..RigSettings::default()
    };
    jobs.set_rig_settings(&id, settings).unwrap();
    assert_eq!(outdated(&jobs.open(&id).unwrap()), ["model"]);
    let sets = jobs.open(&id).unwrap().layer_sets().len();
    jobs.rig(&id).unwrap();
    let job = jobs.open(&id).unwrap();
    assert!(outdated(&job).is_empty());
    assert_eq!(job.layer_sets().len(), sets, "nothing was split again");
    assert_eq!((services.splits(), services.drawings()), (0, 0));

    run(&jobs, &id, &[Unit::MouthSheet], &services);
    assert_eq!((services.splits(), services.drawings()), (0, 1));
    assert_eq!(outdated(&jobs.open(&id).unwrap()), ["model"]);
    jobs.rig(&id).ok();
    jobs.give(&id, DRAWING, &drawing(200), "again.png").unwrap();
    let job = jobs.open(&id).unwrap();
    let mut expected: Vec<String> = job
        .files()
        .into_iter()
        .map(|file| file.key)
        .filter(|key| key.starts_with(LAYERS))
        .collect();
    expected.extend([MOUTH_SHEET.to_owned(), "model".to_owned()]);
    assert_eq!(outdated(&job), expected);
    for kept in [HEAD, DRAWING] {
        assert!(!job.file_of(kept).unwrap().outdated(), "{kept}");
    }
    assert_eq!((services.splits(), services.drawings()), (0, 1));
}

#[test]
fn a_paid_response_is_in_the_closed_project_when_the_editor_stops_right_after_it() {
    let (dir, jobs) = store();
    let id = jobs.create_from_drawing(&drawing(240), "girl.png").unwrap();
    let key = jobs.key(&id);
    let panicking = Services {
        splitter: Arc::new(Splitter {
            face_panics: true,
            ..Splitter::default()
        }),
        ..Services::default()
    };
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run(&jobs, &id, &[Unit::Body], &panicking)
    }));
    assert!(ran.is_err());
    drop(jobs);

    let (again, id) = Jobs::reopen(dir.path(), &key);
    let job = again.open(&id).unwrap();
    assert!(
        job.has_usable_body(),
        "the body was kept before the face was asked for"
    );
    let body = &job.record.responses[0];
    assert_eq!(body.content.len(), SPLIT_LAYERS);
    for hash in &body.content {
        let bytes = again.content(&id, hash).unwrap();
        assert_eq!(&crate::lifecycle::sha256(&bytes), hash);
    }
}

#[test]
fn a_paid_run_on_a_model_kept_nowhere_is_refused_and_asks_for_nothing() {
    let (_dir, jobs) = store();
    let id = jobs.unsaved("girl");
    jobs.jobs()
        .create_from_drawing(id, &drawing(240), "girl.png")
        .unwrap();
    jobs.give(&id, HEAD, &head(), "head.png").unwrap();
    let services = Services::default();
    let refused = jobs.run(
        &id,
        &plan(&jobs, &id, &[Unit::Face]),
        &services,
        &|_| {},
        &AtomicBool::new(false),
    );
    let error = refused.unwrap_err().to_string();
    assert!(error.contains("Save the project first"), "{error}");
    assert_eq!((services.splits(), services.drawings()), (0, 0));
}

#[test]
fn a_rig_over_hand_edits_saves_a_version_that_brings_back_model_and_job() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_layers(&given_face()).unwrap();
    give_lans_mouths(&jobs, &id);
    assert!(!jobs.jobs().hand_edited(id).unwrap(), "an empty model");
    let first = jobs.rig(&id).unwrap();
    assert!(first.saved.is_none());
    assert!(jobs.versions(&id).is_empty());

    let tuning = || {
        let files = jobs.files(&id).held().unwrap();
        files
            .extension(
                &catchlight_project::tuning::key().unwrap(),
                &catchlight_project::MemoryStore::new(),
            )
            .unwrap()
            .unwrap()
    };
    // This face has no generated controls. Add an artist's own slider so a
    // re-rig and restore must swap the catalog as well as the model.
    use catchlight_project::tuning::{Control, Property, Sample, Target, TuningDefinition};
    let model = jobs.editor.with_model(id, Clone::clone).unwrap();
    let property = Property::Translation(model.root().unwrap().clone());
    let start = property.capture(&model).unwrap();
    let def = TuningDefinition {
        id: "pose".into(),
        name: "Pose".into(),
        description: String::new(),
        control: Control::Slider {
            keys: vec![0., 1.],
            default: 0.,
        },
        targets: vec![Target {
            property,
            samples: vec![start, Sample::Numbers(vec![15., 0.])],
        }],
    };
    let mut custom = catchlight_project::ProjectModel {
        name: "face".into(),
        model,
        files: Default::default(),
    };
    catchlight_project::tuning::install(&mut custom, vec![def], ().into()).unwrap();
    jobs.editor
        .with_session(id, |session| {
            session.files.install_tuning(&custom.files)?;
            session.hand_files_to_project();
            Ok(())
        })
        .unwrap();
    let initial = tuning();
    jobs.hand_edit(&id, "by hand");
    assert!(jobs.jobs().hand_edited(id).unwrap());
    let edited = jobs.model(&id);
    let before = jobs.file(&id, RECORD);
    let settings = RigSettings {
        tuning: vec![("gaze_x".to_owned(), 0.3)],
        ..RigSettings::default()
    };
    jobs.set_rig_settings(&id, settings.clone()).unwrap();
    let kept_settings = jobs.file(&id, RECORD);
    let again = jobs.rig(&id).unwrap();
    let saved = again.saved.unwrap();
    assert_eq!(saved.label.as_deref(), Some(BEFORE_RERIG));
    assert_eq!(jobs.versions(&id).len(), 1);
    assert!(!jobs.jobs().hand_edited(id).unwrap());
    assert_ne!(jobs.model(&id), edited);

    assert_ne!(tuning(), initial);
    jobs.restore(&id, saved.version);
    assert_eq!(tuning(), initial);
    assert_eq!(jobs.model(&id), edited);
    let restored: serde_json::Value = serde_json::from_slice(&jobs.file(&id, RECORD)).unwrap();
    let mut was: serde_json::Value = serde_json::from_slice(&kept_settings).unwrap();
    assert!(restored["revision"].as_u64() > was["revision"].as_u64());
    was["revision"] = restored["revision"].clone();
    assert_eq!(restored, was, "the job as it was before the rig");
    assert_ne!(before, kept_settings);
    assert_eq!(jobs.open(&id).unwrap().rig_settings(), &settings);
    assert!(jobs.jobs().hand_edited(id).unwrap());
}

#[test]
fn a_saved_version_keeps_the_jobs_settings() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_layers(&given_face()).unwrap();
    let first = RigSettings {
        tuning: vec![("gaze_x".to_owned(), 0.3)],
        ..RigSettings::default()
    };
    jobs.set_rig_settings(&id, first.clone()).unwrap();
    let version = match jobs.ok(Command::VersionSave {
        session: id,
        label: Some("first".to_owned()),
        summary: None,
        author: ReviewAuthor::Human {
            id: None,
            name: None,
        },
        key: None,
    }) {
        ResponseBody::Version { version } => version.version,
        other => panic!("{other:?}"),
    };
    jobs.set_rig_settings(&id, RigSettings::default()).unwrap();
    jobs.give(&id, HEAD, &head(), "head.png").unwrap();
    jobs.restore(&id, version);
    let job = jobs.open(&id).unwrap();
    assert_eq!(job.rig_settings(), &first);
    assert!(job.file_of(HEAD).unwrap().current.is_none());
    assert!(
        jobs.names(&id)
            .iter()
            .any(|name| name.starts_with("versions/jobs/")),
        "{:?}",
        jobs.names(&id)
    );
}

#[test]
fn an_exported_model_holds_nothing_of_its_job_and_the_project_stays_whole() {
    let (dir, jobs) = store();
    let id = jobs.create_from_layers(&given_face()).unwrap();
    give_lans_mouths(&jobs, &id);
    jobs.rig(&id).unwrap();
    jobs.ok(Command::ExportClm {
        session: id,
        path: "girl.clm".to_owned(),
        textures: ExportTextures::Original,
        version: None,
    });
    let exported = std::fs::read(dir.path().join("girl.clm")).unwrap();
    assert_eq!(exported, jobs.model(&id));
    let key = jobs.key(&id);
    jobs.close(&id);
    drop(jobs);

    let path = dir.path().join(&key);
    let store = catchlight_project_file::ClpFile::open(&path).unwrap();
    catchlight_project::collect_garbage(&store).unwrap();
    let checked = catchlight_project::check(&store).unwrap();
    assert!(checked.problems.is_empty(), "{:?}", checked.problems);
    assert!(checked.unnamed.is_empty(), "{:?}", checked.unnamed);
}

#[test]
fn two_models_of_one_project_keep_their_jobs_apart() {
    use catchlight_project::{Contents, Project};

    let (dir, jobs) = store();
    let mut contents = Contents::default();
    contents.add("ana", Model::new());
    contents.add("bea", Model::new());
    let path = dir.path().join("two.clp");
    let store = catchlight_project_file::ClpFile::create(&path).unwrap();
    Project::create(&store, &contents).unwrap();
    drop(store);
    drop(jobs);
    let (jobs, first) = Jobs::reopen(dir.path(), "two.clp");
    let second = SessionId(first.0 + 1);
    jobs.jobs()
        .create_from_drawing(first, &drawing(240), "ana.png")
        .unwrap();
    jobs.jobs()
        .create_from_drawing(second, &drawing(100), "bea.png")
        .unwrap();
    jobs.give(&second, HEAD, &head(), "head.png").unwrap();
    jobs.close(&first);
    jobs.close(&second);
    drop(jobs);

    let (again, first) = Jobs::reopen(dir.path(), "two.clp");
    let second = SessionId(first.0 + 1);
    assert_eq!(again.drawing(&first).unwrap(), Some(drawing(240)));
    assert_eq!(again.drawing(&second).unwrap(), Some(drawing(100)));
    assert!(
        again
            .open(&first)
            .unwrap()
            .file_of(HEAD)
            .unwrap()
            .current
            .is_none()
    );
    let a: Vec<String> = again.names(&first);
    let b: Vec<String> = again.names(&second);
    assert!(a.iter().all(|name| !b.contains(name) || name == RECORD));
    assert!(again.jobs().create(first).is_err(), "one job per model");
}

fn own_format() -> String {
    format!("\"format\": {}", record::FORMAT)
}

#[test]
fn a_record_of_another_format_is_refused_and_a_refused_file_makes_no_job() {
    let (_dir, jobs) = store();
    let id = jobs.create("newer").unwrap();
    let text = String::from_utf8(jobs.file(&id, RECORD)).unwrap();
    jobs.write_file(
        &id,
        RECORD,
        text.replace(&own_format(), "\"format\": 99").as_bytes(),
    );
    let error = jobs.open(&id).unwrap_err().to_string();
    assert!(error.contains("newer Catchlight"), "{error}");
    assert!(jobs.give(&id, HEAD, &head(), "head.png").is_err());

    let id = jobs.session("broken");
    assert!(
        jobs.jobs()
            .create_from_drawing(id, b"not a picture", "b.png")
            .is_err()
    );
    let broken = GivenLayers {
        file_name: "broken".to_owned(),
        files: vec![("info".to_owned(), b"{}".to_vec())],
    };
    assert!(jobs.jobs().create_from_layers(id, &broken).is_err());
    assert!(!jobs.jobs().has(id).unwrap());
    assert!(jobs.names(&id).is_empty());
}

#[test]
fn a_record_of_format_3_is_read_and_written_back_as_this_editors() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_layers(&given_face()).unwrap();
    let text = String::from_utf8(jobs.file(&id, RECORD)).unwrap();
    assert!(text.contains(&own_format()), "{text}");
    jobs.write_file(
        &id,
        RECORD,
        text.replace(&own_format(), "\"format\": 3").as_bytes(),
    );
    let job = jobs.open(&id).unwrap();
    assert_eq!(job.record.format, record::FORMAT);
    assert!(job.record.current_set().unwrap().stack.is_none());
    assert_eq!(job.layer_sets().len(), 1);
    jobs.give(&id, HEAD, &head(), "head.png").unwrap();
    let text = String::from_utf8(jobs.file(&id, RECORD)).unwrap();
    assert!(text.contains(&own_format()), "{text}");

    jobs.write_file(
        &id,
        RECORD,
        text.replace(&own_format(), "\"format\": 2").as_bytes(),
    );
    let error = jobs.open(&id).unwrap_err().to_string();
    assert!(error.contains("older Catchlight"), "{error}");
}

/// Closes and opens the job's project again, with its record in between as
/// `change` makes it.
fn saved_before(
    dir: &Path,
    jobs: Jobs,
    id: &SessionId,
    change: impl FnOnce(&mut serde_json::Value),
) -> (Jobs, SessionId) {
    let mut record: serde_json::Value = serde_json::from_slice(&jobs.file(id, RECORD)).unwrap();
    record["format"] = 5.into();
    change(&mut record);
    jobs.write_file(id, RECORD, &serde_json::to_vec(&record).unwrap());
    let key = jobs.key(id);
    jobs.close(id);
    drop(jobs);
    Jobs::reopen(dir, &key)
}

#[test]
fn a_job_saved_with_units_that_are_gone_opens_without_them() {
    let (dir, jobs) = store();
    let id = jobs
        .create_from_layers(&given_face_folder(serde_json::json!({})))
        .unwrap();
    run(&jobs, &id, &[Unit::MouthSheet], &Services::default());
    give_lans_mouths(&jobs, &id);
    jobs.rig(&id).unwrap();
    let before = jobs.open(&id).unwrap();

    let (jobs, id) = saved_before(dir.path(), jobs, &id, |record| {
        let person = serde_json::json!({ "role": "human" });
        for (unit, version) in [("head_graph", 90), ("closed_eyes", 92)] {
            let response = version + 1;
            let mut drawn = record["mouth_sheet"]["versions"][0].clone();
            drawn["id"] = version.into();
            drawn["origin"]["generated"]["responses"] = serde_json::json!([response]);
            record[unit] = serde_json::json!({ "versions": [drawn], "current": version });
            let mut paid = record["responses"][0].clone();
            paid["id"] = response.into();
            paid["unit"] = unit.into();
            record["responses"].as_array_mut().unwrap().push(paid);
            record["rigged"]["files"][unit] = version.into();
            record["prompts"][unit] = "Draw her again.".into();
            record["services"][unit] = "openai".into();
            for setting in ["prompt", "service"] {
                record["set_by"][format!("{setting}:{unit}")] = person.clone();
            }
        }
        record["units"] = serde_json::json!(["body", "face", "head_graph", "closed_eyes"]);
        record["set_by"]["units"] = person;
        record["sets"][0]["stack"]["supplies"] = serde_json::json!(["closed_eyes"]);
    });
    let job = jobs.open(&id).unwrap();
    assert_eq!(job.files(), before.files());
    assert_eq!(job.responses(), before.responses());
    assert!(!job.model_outdated());
    assert_eq!(job.set_by().keys().collect::<Vec<_>>(), ["units"]);
    assert!(job.included(Unit::Face) && !job.included(Unit::MouthSheet));
    let set = job.record.current_set().unwrap();
    assert!(set.stack.as_ref().unwrap().supplies.is_empty());
    let mut record: serde_json::Value = serde_json::from_slice(&jobs.file(&id, RECORD)).unwrap();
    record["units"] = serde_json::json!(["body", "face", "mouth_sheet", "closed_eyes"]);
    let record = parse_record(&serde_json::to_vec(&record).unwrap());
    assert!(
        record.is_ok_and(|record| record.units.is_none()),
        "they are all there are"
    );

    let settings = RigSettings {
        tuning: vec![("gaze_x".to_owned(), 0.3)],
        ..RigSettings::default()
    };
    jobs.set_rig_settings(&id, settings).unwrap();
    jobs.rig(&id).unwrap();
    let text = String::from_utf8(jobs.file(&id, RECORD)).unwrap();
    assert!(
        !text.contains("head_graph") && !text.contains("closed_eyes"),
        "{text}"
    );
}

#[test]
fn a_layer_folder_that_names_pictures_of_shut_eyes_is_taken_without_them() {
    let (_dir, jobs) = store();
    let blinks = serde_json::json!({ "blinks": ["shut-l.png", "shut-r.png"] });
    let mut layers = given_face_folder(blinks);
    // The other file is missing.
    let shut = ("texture:shut-l.png".to_owned(), drawing(90));
    layers.files.push(shut);
    let id = jobs.create_from_layers(&layers).unwrap();
    let record = jobs.read_record(&id).unwrap();
    let stack = record.current_set().unwrap().stack.as_ref().unwrap();
    assert!(stack.files.is_empty() && stack.supplies.is_empty());
    jobs.rig(&id).unwrap();
}

#[test]
fn a_job_saved_with_a_tuning_key_that_is_gone_opens_without_it() {
    let (dir, jobs) = store();
    let id = jobs.create_from_layers(&given_face()).unwrap();
    jobs.rig(&id).unwrap();
    let (jobs, id) = saved_before(dir.path(), jobs, &id, |record| {
        let tuning = serde_json::json!([["headwear_follow", 0.8], ["gaze_x", 0.3]]);
        record["rig"]["tuning"] = tuning.clone();
        record["rigged"]["settings"]["tuning"] = tuning;
        let person = serde_json::json!({ "role": "human" });
        record["set_by"] =
            serde_json::json!({ "tuning:headwear_follow": person, "tuning:gaze_x": person });
    });
    let job = jobs.open(&id).unwrap();
    assert_eq!(job.rig_settings().tuning, [("gaze_x".to_owned(), 0.3)]);
    assert_eq!(job.set_by().keys().collect::<Vec<_>>(), ["tuning:gaze_x"]);
    assert!(!job.model_outdated());
    jobs.rig(&id).unwrap();
}

fn store() -> (tempfile::TempDir, Jobs) {
    let dir = tempfile::tempdir().unwrap();
    let jobs = Jobs::new(dir.path());
    (dir, jobs)
}

fn run(
    jobs: &Jobs,
    id: &SessionId,
    units: &[Unit],
    services: &Services,
) -> (RunOutcome, Vec<UnitEvent>) {
    let heard = Mutex::new(Vec::new());
    let outcome = jobs
        .run(
            id,
            &plan(jobs, id, units),
            services,
            &|event| heard.lock().unwrap().push(event),
            &AtomicBool::new(false),
        )
        .unwrap();
    (outcome, heard.into_inner().unwrap())
}

fn plan(jobs: &Jobs, id: &SessionId, units: &[Unit]) -> RunPlan {
    let asked: Vec<_> = units.iter().map(|&u| (u, ImageService::OpenAi)).collect();
    jobs.open(id).unwrap().plan(&asked).unwrap()
}

fn state(job: &CharacterJob, key: &str) -> FileState {
    job.file_of(key).unwrap().state
}

#[test]
fn a_failed_face_keeps_the_paid_body_and_the_next_run_asks_only_for_the_face() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_drawing(&drawing(240), "girl.png").unwrap();
    let broke = Services {
        splitter: Arc::new(Splitter {
            face_refused: Some(ServiceFailure::Credit),
            ..Splitter::default()
        }),
        ..Services::default()
    };
    let (outcome, heard) = run(&jobs, &id, &[Unit::Face], &broke);
    assert_eq!(outcome.end(Unit::Body), Some(&UnitEnd::Done));
    let Some(UnitEnd::Failed(failure)) = outcome.end(Unit::Face) else {
        panic!("{outcome:?}");
    };
    assert_eq!(failure.code, ErrorCode::ImageCredit);
    assert_eq!(failure.message, "credits are depleted (status 402)");
    assert_eq!(
        heard[..3],
        [
            UnitEvent::Started(Unit::Body),
            UnitEvent::Finished(Unit::Body),
            UnitEvent::Started(Unit::Face)
        ]
    );
    let job = jobs.open(&id).unwrap();
    assert!(job.has_usable_body());
    assert_eq!(job.closure(&[Unit::Face]), [Unit::Face]);
    assert_eq!(job.closure(&[Unit::Body]), [Unit::Body, Unit::Face]);

    let services = Services::default();
    let (outcome, _) = run(&jobs, &id, &[Unit::Face], &services);
    assert_eq!(outcome.units, [(Unit::Face, UnitEnd::Done)]);
    assert_eq!(services.splits(), 1, "only the face is asked for");
    let job = jobs.open(&id).unwrap();
    assert_eq!(state(&job, LAYER_INFO), FileState::Generated);
    let sets = job.layer_sets();
    assert_eq!(sets.len(), 1);
    let VersionOrigin::Generated {
        service,
        model,
        responses,
    } = &sets[0].origin
    else {
        panic!("{sets:?}");
    };
    assert_eq!(
        (*service, model.as_str()),
        (ImageService::Gemini, "splitting-model")
    );
    assert_eq!(responses.len(), 2);
}

#[test]
fn a_cancelled_run_stops_before_its_next_request() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_drawing(&drawing(240), "girl.png").unwrap();
    let services = Services::default();
    let cancel = AtomicBool::new(false);
    let outcome = jobs
        .run(
            &id,
            &plan(&jobs, &id, &[Unit::MouthSheet]),
            &services,
            &|event| {
                if event == UnitEvent::Finished(Unit::Body) {
                    cancel.store(true, Ordering::Relaxed);
                }
            },
            &cancel,
        )
        .unwrap();
    assert_eq!(
        outcome.units,
        [
            (Unit::Body, UnitEnd::Done),
            (Unit::Face, UnitEnd::Stopped),
            (Unit::MouthSheet, UnitEnd::Stopped)
        ]
    );
    assert_eq!((services.splits(), services.drawings()), (1, 0));
    assert!(jobs.open(&id).unwrap().has_usable_body());
}

#[test]
fn units_say_why_they_cannot_run_and_bring_what_they_need() {
    let (_dir, jobs) = store();
    let id = jobs.create("empty").unwrap();
    let job = jobs.open(&id).unwrap();
    for (unit, available) in job.units() {
        let why = available.unwrap_err();
        assert!(why.contains("no drawing"), "{unit:?}: {why}");
    }
    assert_eq!(state(&job, LAYER_INFO), FileState::AwaitingFile);
    assert_eq!(state(&job, DRAWING), FileState::AwaitingFile);
    let services = Services::default();
    let refused = job.plan(&[(Unit::MouthSheet, ImageService::OpenAi)]);
    assert!(refused.unwrap_err().contains("no drawing"));

    jobs.give(&id, DRAWING, &drawing(240), "girl.png").unwrap();
    let job = jobs.open(&id).unwrap();
    assert!(job.units().iter().all(|(_, available)| available.is_ok()));
    assert_eq!(
        job.closure(&[Unit::MouthSheet]),
        [Unit::Body, Unit::Face, Unit::MouthSheet]
    );
    assert_eq!(job.closure(&[Unit::Face]), [Unit::Body, Unit::Face]);
    assert_eq!(Unit::making("layers/front hair"), [Unit::Body, Unit::Face]);
    assert_eq!(Unit::making(MOUTH_SHEET), [Unit::MouthSheet]);
    assert!(Unit::making(HEAD).is_empty());
    assert!(
        job.files_of(Unit::Face)
            .contains(&"layers/headwear".to_owned())
    );
    assert_eq!(job.files_of(Unit::MouthSheet), [MOUTH_SHEET]);
    assert_eq!(state(&job, HEAD), FileState::AwaitingFile);
    assert!(job.file_of(HEAD).unwrap().optional);

    let (outcome, _) = run(&jobs, &id, &[Unit::Body], &services);
    assert!(outcome.units.iter().all(|(_, end)| *end == UnitEnd::Done));
    let job = jobs.open(&id).unwrap();
    assert_eq!(job.closure(&[Unit::MouthSheet]), [Unit::MouthSheet]);
    let headwear = job.file_of("layers/headwear").unwrap();
    assert!(headwear.optional && headwear.versions.is_empty());
    assert_eq!(headwear.state, FileState::ReadyToGenerate);
}

#[test]
fn a_split_and_its_picture_run_together_and_the_picture_goes_with_its_layers() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_drawing(&drawing(240), "girl.png").unwrap();
    let services = Services::default();
    let (outcome, heard) = run(&jobs, &id, &[Unit::MouthSheet], &services);
    assert_eq!(
        outcome.units,
        [
            (Unit::Body, UnitEnd::Done),
            (Unit::Face, UnitEnd::Done),
            (Unit::MouthSheet, UnitEnd::Done)
        ],
        "{heard:?}"
    );
    assert_eq!((services.splits(), services.drawings()), (2, 1));
    assert_eq!(*services.asked.lock().unwrap(), [ImageService::OpenAi]);
    let job = jobs.open(&id).unwrap();
    let sheet = job.file_of(MOUTH_SHEET).unwrap();
    assert_eq!(sheet.state, FileState::Generated);
    assert!(!sheet.outdated());

    let mouth = job.file_of("layers/mouth").unwrap();
    let canvas = jobs.full_canvas_layer(&id, "mouth").unwrap();
    let moved = {
        let mut moved = images::decode_rgba(&canvas).unwrap();
        let (h, w) = moved.shape();
        moved = Grid::from_fn(
            h,
            w,
            |y, x| if x + 3 < w { moved[(y, x + 3)] } else { [0; 4] },
        );
        images::encode_png(&moved).unwrap()
    };
    jobs.give(&id, "layers/mouth", &moved, "mouth.png").unwrap();
    let job = jobs.open(&id).unwrap();
    assert!(job.file_of(MOUTH_SHEET).unwrap().outdated());
    assert_eq!(state(&job, "layers/mouth"), FileState::Given);
    jobs.make_current(&id, "layers/mouth", mouth.current.unwrap())
        .unwrap();
    let job = jobs.open(&id).unwrap();
    assert!(!job.file_of(MOUTH_SHEET).unwrap().outdated());
    assert_eq!(state(&job, "layers/mouth"), FileState::Generated);
}

#[test]
fn a_layer_takes_the_canvas_size_or_its_own_box_and_can_be_reverted() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_layers(&given_face()).unwrap();
    let job = jobs.open(&id).unwrap();
    assert_eq!(job.name(), "face");
    let first = job.file_of("layers/mouth").unwrap().current.unwrap();

    // The whole canvas: cut to what it draws, in its new box.
    let canvas = png(&image::RgbaImage::from_fn(300, 260, |x, y| {
        let alpha = if (140..160).contains(&x) && (170..180).contains(&y) {
            255
        } else {
            0
        };
        image::Rgba([90, 20, 20, alpha])
    }));
    jobs.give(&id, "layers/mouth", &canvas, "mouth.png")
        .unwrap();
    let record = jobs.read_record(&id).unwrap();
    let version = record.track("layers/mouth").unwrap().current().unwrap();
    assert_eq!(version.xyxy, Some([140, 170, 160, 180]));
    let kept = jobs.file_bytes(&id, "layers/mouth", None).unwrap();
    assert_eq!(images::shape(&kept).unwrap(), (10, 20));
    let back = jobs.full_canvas_layer(&id, "mouth").unwrap();
    let back = images::decode_rgba(&back).unwrap();
    assert_eq!(back.shape(), (260, 300));
    assert_eq!((back[(175, 150)][3], back[(100, 100)][3]), (255, 0));

    // As large as its box: kept in place.
    let boxed = png(&image::RgbaImage::from_pixel(
        20,
        10,
        image::Rgba([9, 9, 9, 255]),
    ));
    jobs.give(&id, "layers/mouth", &boxed, "boxed.png").unwrap();
    let record = jobs.read_record(&id).unwrap();
    let version = record.track("layers/mouth").unwrap().current().unwrap();
    assert_eq!(version.xyxy, Some([140, 170, 160, 180]));

    let wrong = png(&image::RgbaImage::from_pixel(
        7,
        7,
        image::Rgba([9, 9, 9, 255]),
    ));
    let error = jobs.give(&id, "layers/mouth", &wrong, "w.png").unwrap_err();
    let error = error.to_string();
    assert!(
        error.contains("300×260") && error.contains("20×10") && error.contains("7×7"),
        "{error}"
    );

    jobs.make_current(&id, "layers/mouth", first).unwrap();
    let job = jobs.open(&id).unwrap();
    let mouth = job.file_of("layers/mouth").unwrap();
    assert_eq!((mouth.current, mouth.versions.len()), (Some(first), 3));
    let source::Source::SeeThrough(source) = jobs.source(&id, &job.record).unwrap() else {
        panic!("not See-through's layers");
    };
    source.layers().unwrap();

    let error = jobs.give(&id, LAYER_INFO, b"{}", "info.json").unwrap_err();
    assert!(error.to_string().contains("info"), "{error}");
    let error = jobs
        .give(
            &id,
            LAYER_INFO,
            br#"{"parts": {}, "frame_size": [10, 10]}"#,
            "info.json",
        )
        .unwrap_err();
    assert!(error.to_string().contains("10×10"), "{error}");
}

#[test]
fn layer_sets_are_versioned_and_follow_the_drawing_they_were_split_from() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_drawing(&drawing(240), "girl.png").unwrap();
    let services = Services::default();
    run(&jobs, &id, &[Unit::Face], &services);
    let first_drawing = jobs
        .open(&id)
        .unwrap()
        .file_of(DRAWING)
        .unwrap()
        .current
        .unwrap();

    jobs.give(&id, DRAWING, &drawing(200), "again.png").unwrap();
    let job = jobs.open(&id).unwrap();
    assert!(job.layer_sets()[0].outdated);
    assert!(job.file_of(LAYER_INFO).unwrap().outdated());
    assert!(job.file_of("layers/face").unwrap().outdated());
    assert!(!job.has_usable_body(), "a new drawing needs a new body");
    assert_eq!(job.closure(&[Unit::Face]), [Unit::Body, Unit::Face]);

    run(&jobs, &id, &[Unit::Face], &services);
    let job = jobs.open(&id).unwrap();
    let sets = job.layer_sets();
    assert_eq!(sets.len(), 2);
    assert!(!sets[1].outdated && sets[1].current && !sets[0].current);

    jobs.make_set_current(&id, sets[0].id).unwrap();
    jobs.make_current(&id, DRAWING, first_drawing).unwrap();
    let job = jobs.open(&id).unwrap();
    let sets = job.layer_sets();
    assert!(sets[0].current && !sets[0].outdated && sets[1].outdated);
    assert!(
        job.has_usable_body(),
        "the first drawing's body is paid for"
    );
    assert_eq!(services.splits(), 4);

    // Giving the bytes a version holds makes it current again.
    let again = jobs.give(&id, DRAWING, &drawing(200), "copy.png").unwrap();
    let job = jobs.open(&id).unwrap();
    let drawn = job.file_of(DRAWING).unwrap();
    assert_eq!((drawn.versions.len(), drawn.current), (2, Some(again)));
}

#[test]
fn a_picture_refused_by_its_service_keeps_the_services_code() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_layers(&given_face()).unwrap();
    let services = Services {
        editor: Arc::new(Painter {
            refused: Some(ServiceFailure::Key),
            ..Painter::default()
        }),
        ..Services::default()
    };
    let (outcome, heard) = run(&jobs, &id, &[Unit::MouthSheet], &services);
    let Some(UnitEnd::Failed(failure)) = outcome.end(Unit::MouthSheet) else {
        panic!("{outcome:?}");
    };
    assert_eq!(failure.code, ErrorCode::ImageKey);
    assert_eq!(heard.len(), 2);
    assert_eq!(services.splits(), 0, "the given layers are drawn from");
}

#[test]
fn a_job_is_rigged_from_its_current_files_with_its_settings() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_layers(&given_face()).unwrap();
    let job = jobs.open(&id).unwrap();
    job.can_rig().unwrap();
    for (unit, available) in jobs.units(&job) {
        assert_eq!(available.is_ok(), unit.picture().is_some(), "{unit:?}");
    }
    give_lans_mouths(&jobs, &id);
    let job = jobs.open(&id).unwrap();
    job.can_rig().unwrap();

    let refused = RigSettings {
        tuning: vec![("gaze_x".to_owned(), 3.0)],
        ..RigSettings::default()
    };
    assert!(jobs.set_rig_settings(&id, refused).is_err());
    let settings = RigSettings {
        tuning: vec![("gaze_x".to_owned(), 0.3)],
        ..RigSettings::default()
    };
    jobs.set_rig_settings(&id, settings.clone()).unwrap();

    let rigged = jobs.rig(&id).unwrap();
    assert_eq!(rigged.name, "face");
    let job = jobs.open(&id).unwrap();
    assert_eq!(job.rig_settings(), &settings);
    assert!(job.rigged().is_some() && !job.model_outdated());
    assert!(rigged.saved.is_none(), "an empty model is filled");
    let nodes = jobs.editor.with_model(id, Model::node_count).unwrap();
    assert!(nodes > 1, "the rig is the session's model");
}

#[test]
fn tuning_keys_say_their_defaults_and_ranges() {
    let keys = tuning_keys();
    let gaze = keys.iter().find(|key| key.key == "gaze_x").unwrap();
    assert_eq!((gaze.default, gaze.range), (0.24, (0.0, 1.0)));
    assert!(gaze.doc.starts_with("How far an iris"), "{}", gaze.doc);
    assert_eq!(keys.len(), Tuning::KEYS.len());
    assert!(tuning_overrides(&[("nope".to_owned(), 1.0)]).is_err());
}

#[test]
fn a_kept_face_response_is_assembled_without_asking_again() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_drawing(&drawing(240), "girl.png").unwrap();
    let services = Services::default();
    run(&jobs, &id, &[Unit::Face], &services);
    assert!(!jobs.open(&id).unwrap().face_awaits_assembling());
    // As if the editor stopped between keeping the face and assembling it.
    jobs.update(&id, |record| {
        record.sets.clear();
        record.current_set = None;
        Ok(())
    })
    .unwrap();
    let job = jobs.open(&id).unwrap();
    assert!(job.face_awaits_assembling() && job.has_usable_body());
    assert_eq!(job.closure(&[Unit::Face]), [Unit::Face]);
    assert_eq!(state(&job, LAYER_INFO), FileState::ReadyToGenerate);

    let kept = Services::default();
    let (outcome, heard) = run(&jobs, &id, &[Unit::MouthSheet], &kept);
    assert_eq!(outcome.end(Unit::Face), Some(&UnitEnd::Done));
    assert_eq!(
        heard[..2],
        [
            UnitEvent::Started(Unit::Face),
            UnitEvent::Finished(Unit::Face)
        ]
    );
    assert_eq!(kept.splits(), 0, "the kept face is assembled for free");
    let job = jobs.open(&id).unwrap();
    assert!(!job.face_awaits_assembling());
    assert_eq!(job.layer_sets().len(), 1);

    let again = Services::default();
    let (outcome, _) = run(&jobs, &id, &[Unit::Face], &again);
    assert_eq!(outcome.units, [(Unit::Face, UnitEnd::Done)]);
    assert_eq!(again.splits(), 1, "asking for the face again pays for it");
    assert_eq!(jobs.open(&id).unwrap().layer_sets().len(), 2);
}

fn failure(outcome: &RunOutcome, unit: Unit) -> UnitFailure {
    match outcome.end(unit) {
        Some(UnitEnd::Failed(failure)) => failure.clone(),
        end => panic!("{unit:?} ended {end:?}"),
    }
}

/// The kept reply `failure` names: on disk as it came, and marked.
fn kept_unusable(jobs: &Jobs, id: &SessionId, failure: &UnitFailure, images: usize) {
    assert!(
        failure.message.contains("The reply is kept"),
        "{}",
        failure.message
    );
    let kept = failure.kept.unwrap();
    let job = jobs.open(id).unwrap();
    let response = job.responses().into_iter().find(|r| r.id == kept).unwrap();
    assert!(response.unusable.is_some());
    assert_eq!(response.images, images);
    let reply = jobs.reply(id, kept).unwrap();
    assert_eq!(reply.images.len(), images);
    if images == 0 {
        let unread = reply.unread.unwrap();
        assert!(unread.body.starts_with(b"{"), "the body is kept as it came");
        assert!(response.unusable.unwrap().contains("no picture"));
    }
}

#[test]
fn a_body_reply_that_cannot_be_read_is_kept_and_not_asked_for_again_unbidden() {
    for (fault, images) in [
        (Broken::NoImage, 0),
        (Broken::NineImages, 9),
        (Broken::MixedSizes, 10),
        (Broken::Undecodable, 10),
    ] {
        let (_dir, jobs) = store();
        let id = jobs.create_from_drawing(&drawing(240), "girl.png").unwrap();
        let services = Services {
            splitter: Arc::new(Splitter {
                body_broken: Some(fault),
                ..Splitter::default()
            }),
            ..Services::default()
        };
        let (outcome, _) = run(&jobs, &id, &[Unit::Face], &services);
        kept_unusable(&jobs, &id, &failure(&outcome, Unit::Body), images);
        assert_eq!(outcome.end(Unit::Face), Some(&UnitEnd::Skipped));
        assert_eq!(services.splits(), 1, "{fault:?}");
        let job = jobs.open(&id).unwrap();
        assert!(!job.has_usable_body() && job.layer_sets().is_empty());
        let again = job.plan(&[(Unit::Face, ImageService::Gemini)]).unwrap();
        assert_eq!(again.paid(), 2, "a new body is asked for only when asked");
    }
}

#[test]
fn a_face_reply_that_cannot_be_read_is_kept_and_not_asked_for_again_unbidden() {
    for (fault, images) in [
        (Broken::NoImage, 0),
        (Broken::NineImages, 9),
        (Broken::MixedSizes, 10),
        (Broken::Undecodable, 10),
    ] {
        let (_dir, jobs) = store();
        let id = jobs.create_from_drawing(&drawing(240), "girl.png").unwrap();
        let services = Services {
            splitter: Arc::new(Splitter {
                face_broken: Some(fault),
                ..Splitter::default()
            }),
            ..Services::default()
        };
        let (outcome, _) = run(&jobs, &id, &[Unit::Face], &services);
        assert_eq!(outcome.end(Unit::Body), Some(&UnitEnd::Done));
        kept_unusable(&jobs, &id, &failure(&outcome, Unit::Face), images);
        assert_eq!(services.splits(), 2);
        let job = jobs.open(&id).unwrap();
        assert!(job.has_usable_body() && !job.face_awaits_assembling());
        assert!(job.layer_sets().is_empty());
        let again = job.plan(&[(Unit::Face, ImageService::Gemini)]).unwrap();
        let paid = PlannedUnit {
            unit: Unit::Face,
            cost: Cost::Paid,
            service: ImageService::Gemini,
        };
        assert_eq!(again.units, [paid]);
    }
}

#[test]
fn a_picture_reply_that_cannot_be_read_is_kept_and_nothing_else_changes() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_layers(&given_face()).unwrap();
    let services = Services {
        editor: Arc::new(Painter {
            broken: Some(Broken::Undecodable),
            ..Painter::default()
        }),
        ..Services::default()
    };
    let before = jobs.open(&id).unwrap().files();
    let (outcome, _) = run(&jobs, &id, &[Unit::MouthSheet], &services);
    kept_unusable(&jobs, &id, &failure(&outcome, Unit::MouthSheet), 1);
    let refused = Services {
        editor: Arc::new(Painter {
            broken: Some(Broken::NoImage),
            ..Painter::default()
        }),
        ..Services::default()
    };
    let (outcome, _) = run(&jobs, &id, &[Unit::MouthSheet], &refused);
    kept_unusable(&jobs, &id, &failure(&outcome, Unit::MouthSheet), 0);
    let job = jobs.open(&id).unwrap();
    assert_eq!(job.files(), before);
    assert_eq!(
        job.plan(&[(Unit::MouthSheet, ImageService::OpenAi)])
            .unwrap()
            .paid(),
        1
    );

    // A reply with more images than asked for is kept whole; its first is
    // the picture.
    let extra = Services {
        editor: Arc::new(Painter {
            broken: Some(Broken::NineImages),
            ..Painter::default()
        }),
        ..Services::default()
    };
    let (outcome, _) = run(&jobs, &id, &[Unit::MouthSheet], &extra);
    assert_eq!(outcome.end(Unit::MouthSheet), Some(&UnitEnd::Done));
    let responses = jobs.open(&id).unwrap().responses();
    assert_eq!(responses.last().unwrap().images, 9);
}

#[test]
fn a_kept_face_that_will_not_assemble_is_marked_and_nothing_is_paid() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_drawing(&drawing(240), "girl.png").unwrap();
    let faceless = Services {
        splitter: Arc::new(Splitter {
            faceless: true,
            ..Splitter::default()
        }),
        ..Services::default()
    };
    let (outcome, _) = run(&jobs, &id, &[Unit::Face], &faceless);
    let failed = failure(&outcome, Unit::Face);
    assert!(failed.message.contains("no face"), "{}", failed.message);
    // As if that reply had been kept before the editor stopped.
    let face = failed.kept.unwrap();
    jobs.update(&id, |record| {
        record.response_mut(face).unwrap().unusable = None;
        Ok(())
    })
    .unwrap();
    let job = jobs.open(&id).unwrap();
    assert!(job.face_awaits_assembling());
    let plan = job.plan(&[(Unit::Face, ImageService::Gemini)]).unwrap();
    assert_eq!((plan.units[0].cost, plan.paid()), (Cost::Free, 0));

    let services = Services::default();
    let (outcome, _) = run(&jobs, &id, &[Unit::Face], &services);
    assert_eq!(failure(&outcome, Unit::Face).kept, Some(face));
    assert_eq!(services.splits(), 0, "assembling a kept face never pays");
    let job = jobs.open(&id).unwrap();
    assert!(!job.face_awaits_assembling());
    assert_eq!(
        job.plan(&[(Unit::Face, ImageService::Gemini)])
            .unwrap()
            .paid(),
        1
    );
}

#[test]
fn a_run_refuses_a_plan_its_job_no_longer_gives() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_drawing(&drawing(240), "girl.png").unwrap();
    let services = Services::default();
    run(&jobs, &id, &[Unit::Body], &services);
    let shown = plan(&jobs, &id, &[Unit::Face]);
    assert_eq!(shown.paid(), 1);

    // Another change that leaves the plan as it was does not refuse it.
    jobs.set_prompt(&id, Unit::MouthSheet, Some("Six mouths."))
        .unwrap();
    assert!(jobs.open(&id).unwrap().revision() > shown.revision);
    let (outcome, _) = run(&jobs, &id, &[Unit::Face], &Services::default());
    assert_eq!(outcome.end(Unit::Face), Some(&UnitEnd::Done));

    let shown = plan(&jobs, &id, &[Unit::Face]);
    jobs.give(&id, DRAWING, &drawing(200), "again.png").unwrap();
    let services = Services::default();
    let refused = jobs.run(&id, &shown, &services, &|_| {}, &AtomicBool::new(false));
    assert!(
        matches!(refused, Err(EditorError::JobChanged(_))),
        "{refused:?}"
    );
    assert_eq!(services.splits(), 0);
}

#[test]
fn layers_info_must_agree_with_its_layers() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_layers(&given_face()).unwrap();
    let info = |parts: &[(&str, [i64; 4])]| {
        let parts: Vec<String> = parts
            .iter()
            .enumerate()
            .map(|(i, (name, xyxy))| {
                format!(
                    r#""{name}": {{"xyxy": {xyxy:?}, "depth_median": {}}}"#,
                    1.0 - i as f64 / 10.0
                )
            })
            .collect();
        format!(
            r#"{{"frame_size": [260, 300], "parts": {{{}}}}}"#,
            parts.join(", ")
        )
        .into_bytes()
    };
    let whole = [0, 0, 300, 260];
    let all = |mouth: [i64; 4]| {
        info(&[
            ("face", whole),
            ("eyewhite", whole),
            ("irides", whole),
            ("eyelash", whole),
            ("mouth", mouth),
        ])
    };
    let refused = |bytes: Vec<u8>| {
        jobs.give(&id, LAYER_INFO, &bytes, "info.json")
            .unwrap_err()
            .to_string()
    };

    let error = refused(all([0, 0, 200, 100]));
    assert!(
        error.contains("\"mouth\" is 200×100") && error.contains("300×260"),
        "{error}"
    );
    let error = refused(info(&[
        ("face", whole),
        ("eyewhite", whole),
        ("irides", whole),
        ("eyelash", whole),
    ]));
    assert!(error.contains("\"mouth\" has no part"), "{error}");
    let mut extra = String::from_utf8(all(whole)).unwrap();
    extra = extra.replace(
        r#""parts": {"#,
        r#""parts": {"nose": {"xyxy": [0, 0, 1, 1], "depth_median": 0.1}, "#,
    );
    let error = refused(extra.into_bytes());
    assert!(error.contains("\"nose\" has no layer"), "{error}");
    let first_info = jobs
        .open(&id)
        .unwrap()
        .file_of(LAYER_INFO)
        .unwrap()
        .current
        .unwrap();
    jobs.give(&id, LAYER_INFO, &all(whole), "same.json")
        .unwrap();

    // A mouth in a box of its own, then an info that moves the mouth: the
    // older mouth would no longer fill its box.
    let first_mouth = jobs
        .open(&id)
        .unwrap()
        .file_of("layers/mouth")
        .unwrap()
        .current
        .unwrap();
    let canvas = png(&image::RgbaImage::from_fn(300, 260, |x, y| {
        let alpha = if (140..160).contains(&x) && (170..180).contains(&y) {
            255
        } else {
            0
        };
        image::Rgba([90, 20, 20, alpha])
    }));
    jobs.give(&id, "layers/mouth", &canvas, "mouth.png")
        .unwrap();
    jobs.give(&id, LAYER_INFO, &all([140, 170, 160, 180]), "moved.json")
        .unwrap();
    let error = jobs
        .make_current(&id, "layers/mouth", first_mouth)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("\"mouth\" is 20×10") && error.contains("300×260"),
        "{error}"
    );
    jobs.make_current(&id, LAYER_INFO, first_info).unwrap();
    jobs.make_current(&id, "layers/mouth", first_mouth).unwrap();
}

#[test]
fn pictures_for_the_panel_are_small_and_kept() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_layers(&given_face()).unwrap();
    let job = jobs.open(&id).unwrap();
    assert!(
        job.file_of(DRAWING).unwrap().optional,
        "given layers need no drawing"
    );
    let set = job.layer_sets()[0].id;
    let composed = jobs.layer_set_picture(&id, set, 64).unwrap();
    let image = images::decode_rgba(&composed).unwrap();
    assert_eq!(image.shape(), (55, 64));
    assert_eq!(image[(27, 32)][3], 255, "the face covers the middle");
    assert_eq!(jobs.layer_set_picture(&id, set, 64).unwrap(), composed);

    jobs.give(&id, DRAWING, &drawing(240), "girl.png").unwrap();
    let thumbnail = jobs.thumbnail(&id, DRAWING, None, 30).unwrap();
    assert_eq!(images::decode_rgba(&thumbnail).unwrap().shape(), (30, 20));
    assert_eq!(jobs.thumbnail(&id, DRAWING, None, 30).unwrap(), thumbnail);
    let names = jobs.names(&id);
    assert!(
        names
            .iter()
            .all(|name| name == RECORD || name.starts_with(CONTENT)),
        "pictures for showing are not kept with the model: {names:?}"
    );

    let split = jobs.create_from_drawing(&drawing(240), "b.png").unwrap();
    assert!(
        !jobs
            .open(&split)
            .unwrap()
            .file_of(DRAWING)
            .unwrap()
            .optional
    );
}

#[test]
fn the_stores_caches_keep_only_the_latest_few() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_layers(&given_face()).unwrap();
    let set = jobs.open(&id).unwrap().layer_sets()[0].id;
    for side in 1..=2 * RECENT {
        let png = jobs.layer_set_picture(&id, set, side * 8).unwrap();
        let (h, w) = images::decode_rgba(&png).unwrap().shape();
        assert_eq!(h.max(w), side * 8);
    }
    assert_eq!(lock(&jobs.editor.job_caches.composed).entries.len(), RECENT);

    let mut recent = Recent::new(2);
    recent.put(1, 'a');
    recent.put(2, 'b');
    assert_eq!(recent.get(&1), Some('a'));
    recent.put(3, 'c');
    assert_eq!((recent.get(&2), recent.get(&1)), (None, Some('a')));
}

#[test]
fn layers_of_one_depth_are_ordered_by_name() {
    let (_dir, jobs) = store();
    let mut layers = given_face();
    // The irides come first in the file and share the eye whites' depth.
    let info = r#"{"frame_size": [260, 300], "parts": {
        "irides": {"xyxy": [0, 0, 300, 260], "depth_median": 0.9},
        "face": {"xyxy": [0, 0, 300, 260], "depth_median": 1.0},
        "eyewhite": {"xyxy": [0, 0, 300, 260], "depth_median": 0.9},
        "eyelash": {"xyxy": [0, 0, 300, 260], "depth_median": 0.7},
        "mouth": {"xyxy": [0, 0, 300, 260], "depth_median": 0.6}}}"#;
    layers.files[0].1 = info.as_bytes().to_vec();
    let id = jobs.create_from_layers(&layers).unwrap();
    let keys: Vec<String> = jobs
        .open(&id)
        .unwrap()
        .files()
        .into_iter()
        .map(|file| file.key)
        .filter(|key| key.starts_with(LAYERS))
        .collect();
    assert_eq!(
        keys,
        [
            "layers/info",
            "layers/face",
            "layers/eyewhite",
            "layers/irides",
            "layers/eyelash",
            "layers/mouth"
        ]
    );
}

#[test]
fn a_prompt_of_the_jobs_own_outlasts_its_project_and_clears_back_to_the_default() {
    let (dir, jobs) = store();
    let id = jobs.create_from_drawing(&drawing(240), "girl.png").unwrap();
    let job = jobs.open(&id).unwrap();
    assert_eq!(job.prompt(Unit::Body), Unit::Body.default_prompt());
    assert!(!job.prompt_edited(Unit::Body));

    let revision = job.revision();
    jobs.set_prompt(&id, Unit::Body, Some("Split her in ten."))
        .unwrap();
    let key = jobs.key(&id);
    drop(jobs);
    let (again, id) = Jobs::reopen(dir.path(), &key);
    let job = again.open(&id).unwrap();
    assert!(job.revision() > revision);
    assert_eq!(job.prompt(Unit::Body), "Split her in ten.");
    assert!(job.prompt_edited(Unit::Body));
    assert!(!job.prompt_edited(Unit::Face));

    let default = Unit::Body.default_prompt();
    for clear in [None, Some(""), Some("  \n "), Some(default)] {
        again.set_prompt(&id, Unit::Body, Some("again")).unwrap();
        again.set_prompt(&id, Unit::Body, clear).unwrap();
        let job = again.open(&id).unwrap();
        assert!(!job.prompt_edited(Unit::Body), "{clear:?}");
        assert_eq!(job.prompt(Unit::Body), default);
    }
    let text = String::from_utf8(again.file(&id, RECORD)).unwrap();
    assert!(!text.contains("prompts"), "{text}");
}

#[test]
fn a_run_sends_the_jobs_own_prompts_and_each_reply_keeps_its_prompt() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_drawing(&drawing(240), "girl.png").unwrap();
    jobs.set_prompt(&id, Unit::Face, Some("Only the face, please."))
        .unwrap();
    let services = Services::default();
    for prompt in [Some("Six mouths."), None] {
        jobs.set_prompt(&id, Unit::MouthSheet, prompt).unwrap();
        let (outcome, _) = run(&jobs, &id, &[Unit::MouthSheet], &services);
        assert!(
            outcome.units.iter().all(|(_, end)| *end == UnitEnd::Done),
            "{outcome:?}"
        );
    }
    assert_eq!(
        *services.splitter.prompts.lock().unwrap(),
        [Unit::Body.default_prompt(), "Only the face, please."]
    );
    assert_eq!(
        *services.editor.prompts.lock().unwrap(),
        ["Six mouths.", Unit::MouthSheet.default_prompt()]
    );

    let kept: Vec<_> = jobs
        .open(&id)
        .unwrap()
        .responses()
        .into_iter()
        .map(|r| (r.unit, r.prompt))
        .collect();
    assert_eq!(
        kept,
        [
            (Unit::Body, None),
            (Unit::Face, Some("Only the face, please.".to_owned())),
            (Unit::MouthSheet, Some("Six mouths.".to_owned())),
            (Unit::MouthSheet, None),
        ]
    );
}

#[test]
fn a_record_written_before_prompts_loads_with_the_defaults() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_drawing(&drawing(240), "girl.png").unwrap();
    jobs.set_prompt(&id, Unit::MouthSheet, Some("Six mouths."))
        .unwrap();
    let mut record: serde_json::Value = serde_json::from_slice(&jobs.file(&id, RECORD)).unwrap();
    assert!(record.as_object_mut().unwrap().remove("prompts").is_some());
    jobs.write_file(&id, RECORD, &serde_json::to_vec(&record).unwrap());
    let job = jobs.open(&id).unwrap();
    assert!(!job.prompt_edited(Unit::MouthSheet));
    assert_eq!(
        job.prompt(Unit::MouthSheet),
        Unit::MouthSheet.default_prompt()
    );
}

#[test]
fn rig_settings_written_with_the_tune_hair_switch_load_with_the_others_kept() {
    let settings: RigSettings = serde_json::from_value(serde_json::json!({
        "options": {
            "blush": true,
            "hair_shadow": true,
            "clothing_shadows": false,
            "tune_hair": false,
        },
        "tuning": [["gaze_x", 0.3]],
    }))
    .unwrap();
    let mut kept = RigSettings {
        tuning: vec![("gaze_x".to_owned(), 0.3)],
        ..RigSettings::default()
    };
    kept.options.clothing_shadows = false;
    assert_eq!(settings, kept);
}

#[test]
fn a_rerig_keeps_only_what_nothing_else_keeps_as_whoever_asked_for_it() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_layers(&given_face()).unwrap();
    give_lans_mouths(&jobs, &id);
    let stamp = EditStamp {
        author: Some(ReviewAuthor::Agent {
            id: "claude:s1".into(),
            name: "claude".into(),
        }),
        note: None,
    };
    let rig = || {
        jobs.jobs()
            .stamped(&stamp)
            .rig(id, HandEdits::Carry)
            .unwrap()
    };
    assert!(rig().saved.is_none(), "an empty model");
    assert!(rig().saved.is_none(), "the last rig's model, unchanged");
    assert!(jobs.versions(&id).is_empty());

    jobs.hand_edit(&id, "by hand");
    let saved = rig().saved.expect("hand edits are kept");
    assert_eq!(Some(saved.author), stamp.author.clone(), "the requester's");
    jobs.restore(&id, saved.version);
    assert!(jobs.jobs().hand_edited(id).unwrap());
    assert!(rig().saved.is_none(), "a version holds it already");
    assert_eq!(jobs.versions(&id).len(), 1);
}

#[test]
fn a_job_rigs_from_its_layers_alone() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_layers(&given_face()).unwrap();
    let job = jobs.open(&id).unwrap();
    assert!(job.record.mouth_sheet.current.is_none());
    let rigged = jobs.rig(&id).unwrap();
    assert!(rigged.saved.is_none());
    let model = jobs.editor.with_model(id, Clone::clone).unwrap();
    assert!(
        !model.authored_eq(&Model::new()).unwrap(),
        "a model was made"
    );
    assert!(jobs.open(&id).unwrap().record.rigged.is_some());
}

#[test]
fn a_rerig_keeps_a_texture_given_by_hand_where_the_rig_draws_the_part_as_before() {
    use catchlight_core::formats::clm::{TextureAlpha, TextureEncoding};
    let (_dir, jobs) = store();
    let id = jobs.create_from_layers(&given_face()).unwrap();
    jobs.rig(&id).unwrap();
    let model = jobs.editor.with_model(id, Clone::clone).unwrap();
    let part = model
        .node_ids()
        .find(|n| model.node(n).and_then(albedo).is_some())
        .unwrap()
        .clone();
    let fixed = png(&image::RgbaImage::from_pixel(
        4,
        4,
        image::Rgba([9, 99, 9, 255]),
    ));
    jobs.editor
        .with_session(id, |s| {
            let texture = catchlight_core::ModelTexture {
                encoding: TextureEncoding::Png,
                alpha: TextureAlpha::Straight,
                data: fixed.clone().into(),
            };
            s.model
                .add_texture(&part, texture, &mut catchlight_core::SeededHex::new(7))
                .unwrap();
            Ok(())
        })
        .unwrap();
    let held = || {
        let model = jobs.editor.with_model(id, Clone::clone).unwrap();
        let texture = albedo(model.node(&part).unwrap()).unwrap().clone();
        model.texture(&texture).unwrap().data.to_vec()
    };
    for _ in 0..2 {
        let again = jobs.rig(&id).unwrap();
        assert!(
            again
                .kept
                .iter()
                .any(|e| e.kind == HandEditKind::Texture && e.target == part.as_str()),
            "{:?}",
            again.kept
        );
        assert_eq!(held(), fixed);
    }
}

/// The face of [`given_face`] with its mouth another colour, as a layer
/// fixed by hand.
fn given_face_with_a_new_mouth() -> GivenLayers {
    let mut layers = given_face();
    let (_, [r, g, b], covers) = face_parts(1.0)
        .into_iter()
        .find(|(name, ..)| *name == "mouth")
        .unwrap();
    let image = image::RgbaImage::from_fn(300, 260, |x, y| {
        let alpha = if covers(x as f32, y as f32) { 255 } else { 0 };
        image::Rgba([r / 2, g, b, alpha])
    });
    for (name, bytes) in &mut layers.files {
        if name == "texture:mouth" {
            *bytes = png(&image);
        }
    }
    layers.file_name = "face-fixed".to_owned();
    layers
}

#[test]
fn a_rerig_carries_what_was_set_by_hand_by_name_and_lists_the_rest() {
    use catchlight_extension_expressions::{Expressions, Group, Setting};
    use catchlight_extension_humanoid::Humanoid;
    use catchlight_extension_humanoid::authoring::{self, ControlNames, MarkKeys};

    let (_dir, jobs) = store();
    let id = jobs.create_from_layers(&given_face()).unwrap();
    jobs.rig(&id).unwrap();
    let model = jobs.editor.with_model(id, Clone::clone).unwrap();
    let (control, mapping) = {
        let humanoid = model.extension::<Humanoid>().unwrap();
        let (name, mapping) = humanoid.mappings().next().unwrap();
        (name.to_owned(), mapping)
    };
    let part = model
        .node_ids()
        .find(|n| {
            matches!(&model.node(n).unwrap().kind,
                catchlight_core::ModelNodeKind::Part(p) if p.mesh().vertex_count() > 8)
        })
        .unwrap()
        .clone();
    let [low, mid, high] = mapping.stops;
    let stops = [mid + (low - mid) * 0.5, mid, mid + (high - mid) * 0.5];
    let vertex = 5;
    jobs.editor
        .with_session(id, |s| {
            let names = ControlNames::AllowNonstandard;
            authoring::map(
                &mut s.model,
                &control,
                &mapping.param,
                Some(stops),
                None,
                names,
            )
            .unwrap();
            authoring::mark_zone(
                &mut s.model,
                "head",
                std::slice::from_ref(&part),
                MarkKeys::StandardOrCustom,
            )
            .unwrap();
            authoring::mark_landmark_at(
                &mut s.model,
                "chest",
                &part,
                vertex,
                MarkKeys::StandardOrCustom,
            )
            .unwrap();
            let smirk = vec![Setting::control("mouth_open", 0.4)];
            catchlight_extension_expressions::authoring::set(
                &mut s.model,
                Group::Expression,
                "smirk",
                smirk,
                names,
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
    jobs.hand_edit(&id, "by hand");
    let rest = |model: &Model| {
        let (part, slot) = model
            .extension::<Humanoid>()
            .unwrap()
            .landmark("chest")
            .unwrap();
        let vertex = model.slot(&part, &slot).unwrap().vertex().unwrap();
        let mut puppet = catchlight_core::Puppet::new(model);
        puppet.tick(model, 0.0);
        let geometry = catchlight_core::geometry::EvaluatedGeometry::new(model, &puppet).unwrap();
        let mesh = geometry.mesh(&part).unwrap();
        (part, mesh.vertex(vertex as usize).unwrap().world.truncate())
    };
    let pinned = rest(&jobs.editor.with_model(id, Clone::clone).unwrap());

    jobs.give_layers(&id, &given_face_with_a_new_mouth())
        .unwrap();
    let again = jobs.rig(&id).unwrap();
    for (kind, target) in [
        (HandEditKind::Control, control.as_str()),
        (HandEditKind::Zone, "head"),
        (HandEditKind::Landmark, "chest"),
        (HandEditKind::Expression, "smirk"),
    ] {
        assert!(
            has(&again.kept, kind, target),
            "{kind:?} {target} in {:?}",
            again.kept
        );
    }
    assert!(
        has(&again.kept, HandEditKind::NodeAdded, ""),
        "{:?}",
        again.kept
    );
    assert!(again.not_kept.is_empty(), "{:?}", again.not_kept);
    let saved = again.saved.expect("the hand-edited model is kept");
    assert!(saved.automatic);

    let model = jobs.editor.with_model(id, Clone::clone).unwrap();
    let humanoid = model.extension::<Humanoid>().unwrap();
    assert_eq!(humanoid.mapping(&control).unwrap().stops, stops);
    assert_eq!(humanoid.zone("head").unwrap(), vec![part.clone()]);
    let (on, at) = rest(&model);
    assert_eq!(on, part);
    assert!(at.distance(pinned.1) < 1.0, "{at} from {}", pinned.1);
    let expressions = model.extension::<Expressions>().unwrap();
    assert!(expressions.get(Group::Expression, "smirk").is_some());

    let third = jobs.rig(&id).unwrap();
    assert!(third.saved.is_none(), "nothing changed since the last rig");
    assert!(
        has(&third.kept, HandEditKind::Expression, "smirk"),
        "{:?}",
        third.kept
    );
    let model = jobs.editor.with_model(id, Clone::clone).unwrap();
    assert!(
        model
            .extension::<Expressions>()
            .unwrap()
            .get(Group::Expression, "smirk")
            .is_some()
    );

    let clean = jobs.jobs().rig(id, HandEdits::Replace).unwrap();
    assert!(clean.kept.is_empty() && clean.not_kept.is_empty());
    let model = jobs.editor.with_model(id, Clone::clone).unwrap();
    assert!(
        model
            .extension::<Expressions>()
            .ok()
            .and_then(|e| e.get(Group::Expression, "smirk"))
            .is_none()
    );
}

#[test]
fn a_copy_the_rig_cut_from_a_texture_is_rebuilt_from_the_one_given_by_hand() {
    use catchlight_core::formats::clm::{TextureAlpha, TextureEncoding};
    let texture = |image: &image::RgbaImage| catchlight_core::ModelTexture {
        encoding: TextureEncoding::Png,
        alpha: TextureAlpha::Straight,
        data: png(image).into(),
    };
    let drawn = image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 10, 10, 255]));
    let mut cut = drawn.clone();
    for x in 0..4 {
        cut.put_pixel(x, 0, image::Rgba([0, 0, 0, 0]));
    }
    let given = image::RgbaImage::from_pixel(4, 4, image::Rgba([10, 10, 200, 255]));
    let rebuilt = derived_from(&texture(&drawn), &texture(&cut), &texture(&given))
        .expect("a cut copy")
        .expect("the same size");
    let rebuilt = image::load_from_memory(&rebuilt.data).unwrap().into_rgba8();
    assert_eq!(rebuilt.get_pixel(1, 0)[3], 0, "the copy's own alpha");
    assert_eq!(*rebuilt.get_pixel(1, 2), image::Rgba([10, 10, 200, 255]));

    let mut repainted = cut.clone();
    repainted.put_pixel(2, 2, image::Rgba([0, 255, 0, 255]));
    assert!(derived_from(&texture(&drawn), &texture(&repainted), &texture(&given)).is_none());
    let small = image::RgbaImage::from_pixel(2, 2, image::Rgba([10, 10, 200, 255]));
    assert!(matches!(
        derived_from(&texture(&drawn), &texture(&cut), &texture(&small)),
        Some(Err(()))
    ));
}

#[test]
fn a_diff_across_a_rerig_sums_it_up_and_any_saved_version_can_be_diffed() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_layers(&given_face()).unwrap();
    jobs.rig(&id).unwrap();
    let save = |label: &str| match jobs.ok(Command::VersionSave {
        session: id,
        label: Some(label.to_owned()),
        summary: None,
        author: ReviewAuthor::Human {
            id: None,
            name: None,
        },
        key: None,
    }) {
        ResponseBody::Version { version } => version.version,
        other => panic!("{other:?}"),
    };
    let first = save("Round 1");
    jobs.give_layers(&id, &given_face_with_a_new_mouth())
        .unwrap();
    jobs.rig(&id).unwrap();
    let second = save("Round 2");
    let diff = |from: u64, to: Option<u64>| match jobs.ok(Command::ModelDiff {
        session: id,
        from: ModelAt::Version { version: from },
        to: to.map(|version| ModelAt::Version { version }),
    }) {
        ResponseBody::ModelDiff { summary, .. } => summary,
        other => panic!("{other:?}"),
    };
    let summary = diff(first, Some(second));
    assert!(
        summary[0].starts_with("rig rebuilt from other layers: "),
        "{summary:?}"
    );
    assert!(summary.len() < 5, "{summary:?}");

    for n in 0..30 {
        jobs.hand_edit(&id, &format!("edit {n}"));
    }
    let summary = diff(first, None);
    assert!(!summary.is_empty(), "the oldest version still diffs");
}

#[test]
fn a_repaint_takes_the_drawings_colour_where_a_layer_shows_and_a_preview_changes_nothing() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_layers(&given_face()).unwrap();
    let drawn = image::Rgba([10, 200, 30, 255]);
    jobs.give(
        &id,
        DRAWING,
        &png(&image::RgbaImage::from_pixel(300, 260, drawn)),
        "drawing.png",
    )
    .unwrap();
    let repaint = |keys: &[&str], within: Option<[u32; 4]>, preview: bool| {
        let command = Command::CharacterJobRepaint {
            session: id,
            keys: keys.iter().map(|k| (*k).to_owned()).collect(),
            within,
            erode: Some(0),
            preview,
        };
        match jobs
            .editor
            .handle_with(Request::new(1, command), crate::Attachments::none())
        {
            (
                Answer::Ok {
                    body: ResponseBody::CharacterJobRepainted { layers },
                    ..
                },
                payload,
            ) => Ok((layers, payload)),
            (Answer::Err { message, .. }, _) => Err(message),
            other => panic!("{other:?}"),
        }
    };
    let before = jobs.full_canvas_layer(&id, "mouth").unwrap();
    let revision = jobs.open(&id).unwrap().revision();

    let (layers, picture) = repaint(&["layers/mouth"], None, true).unwrap();
    assert_eq!(layers.len(), 1);
    assert!(layers[0].shown > 0 && layers[0].changed == layers[0].shown);
    assert_eq!(layers[0].version, None);
    let picture = image::load_from_memory(&picture.expect("a picture").bytes).unwrap();
    assert!(picture.width() > 0);
    assert_eq!(jobs.open(&id).unwrap().revision(), revision);
    assert_eq!(jobs.full_canvas_layer(&id, "mouth").unwrap(), before);

    let (layers, picture) = repaint(&["layers/mouth"], None, false).unwrap();
    assert!(picture.is_none());
    let version = layers[0].version.expect("given");
    let job = jobs.open(&id).unwrap();
    assert_eq!(job.file_of("layers/mouth").unwrap().current, Some(version));
    let after = images::decode_rgba(&jobs.full_canvas_layer(&id, "mouth").unwrap()).unwrap();
    let old = images::decode_rgba(&before).unwrap();
    let mut painted = 0;
    for y in 0..260 {
        for x in 0..300 {
            let (a, b) = (after[(y, x)], old[(y, x)]);
            assert_eq!(a[3], b[3], "alpha stays at ({x}, {y})");
            if a[3] > 0 && a[..3] != b[..3] {
                assert_eq!(a[..3], drawn.0[..3]);
                painted += 1;
            }
        }
    }
    assert_eq!(painted, layers[0].changed);

    let again = repaint(&["layers/mouth"], None, false).unwrap().0;
    assert_eq!((again[0].changed, again[0].version), (0, None));
    let boxed = repaint(&["layers/face"], Some([0, 0, 10, 10]), true)
        .unwrap()
        .0;
    assert!(boxed[0].shown <= 100);

    for (keys, within, why) in [
        (&["layers/nose"][..], None, "no layer"),
        (&["drawing"], None, "is no layer"),
        (&["layers/info"], None, "is no layer"),
        (&["layers/mouth", "layers/mouth"], None, "twice"),
        (&["layers/mouth"], Some([5, 5, 5, 9]), "a box"),
        (&[], None, "name the layers"),
    ] {
        let message = repaint(keys, within, false).unwrap_err();
        assert!(message.contains(why), "{keys:?}: {message}");
    }
}
/// Whether `edits` hold one of `kind` on `target`, any target when empty.
fn has(edits: &[HandEdit], kind: HandEditKind, target: &str) -> bool {
    edits
        .iter()
        .any(|e| e.kind == kind && (target.is_empty() || e.target == target))
}

/// Edits by hand on the face's rig, away from its mouth: the eye white's
/// draw order and tint, a mask on the face, a copy of the face under its
/// own Id with a binding of its own, and a hidden iris. The model is
/// edited directly, as any command would leave it.
fn edit_the_face_by_hand(
    jobs: &Jobs,
    id: &SessionId,
) -> (
    catchlight_core::NodeId,
    catchlight_core::NodeId,
    catchlight_core::NodeId,
) {
    use catchlight_core::NodeId;
    use catchlight_editor_protocol::{
        BindingCellValue, BindingCellWrite, BindingCellsSetArgs, BindingParams, BindingTarget,
        EditOp, MaskAddArgs, MaskMode, NodePatch,
    };
    let model = jobs.editor.with_model(*id, Clone::clone).unwrap();
    let named = |name: &str| {
        model
            .node_ids()
            .find(|n| {
                model.node(n).is_some_and(|node| {
                    matches!(node.kind, catchlight_core::ModelNodeKind::Part(_))
                        && node
                            .properties
                            .name
                            .to_string()
                            .to_lowercase()
                            .contains(name)
                })
            })
            .unwrap_or_else(|| panic!("no part named {name}"))
            .clone()
    };
    let (white, face, iris) = (named("eyewhite"), named("face"), named("iri"));
    let param = model.param_ids()[0].clone();
    let copy = NodeId::new("face-by-hand").unwrap();
    jobs.editor
        .with_session(*id, |s| {
            s.model
                .duplicate_subtree_as(
                    &face,
                    Some(copy.clone()),
                    &mut catchlight_core::SeededHex::new(3),
                )
                .unwrap();
            crate::edit::execute(
                &mut s.model,
                vec![
                    EditOp::NodeSet {
                        node: white.clone(),
                        patch: NodePatch {
                            z_order: Some(7.5),
                            tint: Some([0.9, 0.8, 0.7]),
                            ..NodePatch::default()
                        },
                    },
                    EditOp::NodeSet {
                        node: iris.clone(),
                        patch: NodePatch {
                            enabled: Some(false),
                            ..NodePatch::default()
                        },
                    },
                    EditOp::MaskAdd {
                        edit: MaskAddArgs {
                            node: face.clone(),
                            source: white.clone(),
                            mode: MaskMode::Dodge,
                        },
                    },
                    EditOp::BindingCellsSet {
                        params: BindingParams::one(param.clone()),
                        edit: BindingCellsSetArgs {
                            node: copy.clone(),
                            target: BindingTarget::Opacity,
                            cells: vec![BindingCellWrite {
                                cell: [0, 0],
                                value: BindingCellValue::Scalar(0.25),
                            }],
                        },
                    },
                ],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
    (white, face, copy)
}

#[test]
fn rigging_again_with_nothing_changed_leaves_the_model_as_it_was() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_layers(&given_face()).unwrap();
    jobs.rig(&id).unwrap();
    edit_the_face_by_hand(&jobs, &id);
    let bytes = || {
        jobs.editor
            .with_model(id, |m| m.to_clm_bytes().unwrap())
            .unwrap()
    };
    let before = bytes();
    let again = jobs.rig(&id).unwrap();
    assert!(again.not_kept.is_empty(), "{:?}", again.not_kept);
    assert_eq!(bytes(), before, "byte for byte");
    for kind in [
        HandEditKind::DrawOrder,
        HandEditKind::Tint,
        HandEditKind::Visibility,
        HandEditKind::Masks,
        HandEditKind::NodeAdded,
    ] {
        assert!(has(&again.kept, kind, ""), "{kind:?} in {:?}", again.kept);
    }
}

#[test]
fn a_rerig_over_a_new_layer_keeps_each_hand_edit_by_id_and_replacing_drops_them() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_layers(&given_face()).unwrap();
    jobs.rig(&id).unwrap();
    let (white, face, copy) = edit_the_face_by_hand(&jobs, &id);
    let live = jobs.editor.with_model(id, Clone::clone).unwrap();

    jobs.give_layers(&id, &given_face_with_a_new_mouth())
        .unwrap();
    let again = jobs.rig(&id).unwrap();
    assert!(again.not_kept.is_empty(), "{:?}", again.not_kept);
    for (kind, target) in [
        (HandEditKind::DrawOrder, white.as_str()),
        (HandEditKind::Tint, white.as_str()),
        (HandEditKind::Masks, face.as_str()),
        (HandEditKind::NodeAdded, copy.as_str()),
    ] {
        assert!(
            has(&again.kept, kind, target),
            "{kind:?} {target} in {:?}",
            again.kept
        );
    }
    let model = jobs.editor.with_model(id, Clone::clone).unwrap();
    let node = |m: &Model, n: &catchlight_core::NodeId| m.node(n).cloned().unwrap();
    assert_eq!(node(&model, &white).properties.z_order, 7.5);
    let catchlight_core::ModelNodeKind::Part(part) = &node(&model, &face).kind else {
        panic!("the face is a part");
    };
    assert_eq!(part.masks().len(), 1);
    let bound = |m: &Model| m.bindings_of_node(&copy).count();
    assert_eq!(bound(&model), bound(&live), "the copy with its bindings");
    assert!(bound(&model) > 0);

    let clean = jobs.jobs().rig(id, HandEdits::Replace).unwrap();
    assert!(clean.kept.is_empty() && clean.not_kept.is_empty());
    let model = jobs.editor.with_model(id, Clone::clone).unwrap();
    assert!(
        model.node(&copy).is_none(),
        "--replace-hand-edits starts clean"
    );
    assert_ne!(node(&model, &white).properties.z_order, 7.5);
}

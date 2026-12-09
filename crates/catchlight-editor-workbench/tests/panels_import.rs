#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

//! Import through a stand-in for the paid image models: choosing the
//! layers or a drawing, the options, splitting and drawing, an import that
//! succeeds, fails and is cancelled, the keys kept out of every message, and
//! where drops go.
//!
//! No test here reaches a real image model or fetches the face landmark
//! weights: every bench splits and draws through [`StandIn`], whose head
//! graph never decodes.

mod common;

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

use catchlight_auto_rig::grid::{Grid, Rgb8, Rgba8};
use catchlight_auto_rig::image_edit::LayerSplitter;
use catchlight_auto_rig::split::LAYERS;
use catchlight_editor_protocol::{ExpressionArtKind, ImageService, SessionId};
use catchlight_editor_server::{
    Attachments, Editor, ImageModel, NamedBytes, NoKeptStore, SplitBody, split_drawing_with,
};
use catchlight_editor_workbench::panels::import::{
    ART, ArtAction, ArtDrawer, ArtSource, Dropped, ImportView, KeyView, MISSING_PICTURE, Phase,
    Picture, RigStep, SplitStep, file_key,
};
use catchlight_editor_workbench::{Answer, Guarded, NoticeLevel, Workbench};

use common::{Bench, model_file};

/// What the stand-in draws and splits a drawing into, and whether it holds
/// each call until let go.
#[derive(Debug, Default)]
struct StandIn {
    fail: bool,
    held: Mutex<bool>,
    let_go: Condvar,
    calls: Mutex<Vec<ExpressionArtKind>>,
    services: Mutex<Vec<ImageService>>,
    /// What a split hands back.
    split: Mutex<NamedBytes>,
    splits: Mutex<usize>,
    steps: Mutex<Vec<SplitStep>>,
    /// The next face request is refused, as a service out of credit does.
    refuse_face: Mutex<bool>,
    /// "body" or "face", for each request made of the layer model.
    requests: Mutex<Vec<&'static str>>,
}

/// Small blocks for layers, the head's where the face request expects it,
/// so the split's own steps run without a real model.
impl LayerSplitter for StandIn {
    fn layers(
        &self,
        pictures: &[&Rgb8],
        _prompt: &str,
        _size: (usize, usize),
    ) -> catchlight_auto_rig::Result<Vec<Rgba8>> {
        let body = pictures.len() == 1;
        self.requests
            .lock()
            .unwrap()
            .push(if body { "body" } else { "face" });
        if !body && std::mem::take(&mut *self.refuse_face.lock().unwrap()) {
            return Err(catchlight_auto_rig::RigError::Source(
                "the image edit failed: Your prepayment credits are depleted. (status 402)"
                    .to_owned(),
            ));
        }
        let (h, w) = if body { (60, 40) } else { (32, 32) };
        Ok((0..LAYERS)
            .map(|layer| {
                Grid::from_fn(h, w, |y, x| {
                    let inside = (h / 4..h / 2).contains(&y) && (w / 4..3 * w / 4).contains(&x);
                    if inside && layer > 0 {
                        [layer as u8 * 20, 90, 90, 255]
                    } else {
                        [0; 4]
                    }
                })
            })
            .collect())
    }
}

impl StandIn {
    fn hold(&self) {
        *self.held.lock().unwrap() = true;
    }

    fn release(&self) {
        *self.held.lock().unwrap() = false;
        self.let_go.notify_all();
    }

    /// Until `count` pictures were asked for.
    fn asked(&self, count: usize) {
        for _ in 0..1000 {
            if self.calls.lock().unwrap().len() >= count {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("never asked for {count} pictures");
    }

    fn wait(&self) {
        drop(
            self.let_go
                .wait_while(self.held.lock().unwrap(), |held| *held)
                .unwrap(),
        );
    }
}

impl ArtDrawer for StandIn {
    fn draw(
        &self,
        _host: &Editor,
        art: ExpressionArtKind,
        service: ImageService,
        artwork: Attachments,
    ) -> Result<Vec<u8>, String> {
        assert!(artwork.names().contains(&"info"), "drawn from the layers");
        self.calls.lock().unwrap().push(art);
        self.services.lock().unwrap().push(service);
        self.wait();
        if self.fail {
            Err("the image model refused".to_owned())
        } else if art == ExpressionArtKind::HeadGraph {
            // One that decoded would fetch the landmark weights to read it.
            Ok(b"not a picture".to_vec())
        } else {
            // Not art a rig accepts: an import with it fails at the rig.
            Ok(png(300, 260, [250, 226, 214]))
        }
    }

    fn split(
        &self,
        _host: &Editor,
        drawing: &[u8],
        kept: &mut Option<SplitBody>,
        step: &mut dyn FnMut(SplitStep) -> bool,
    ) -> Result<Option<NamedBytes>, String> {
        *self.splits.lock().unwrap() += 1;
        self.wait();
        let mut told = |at| {
            let going = step(at);
            if going {
                self.steps.lock().unwrap().push(at);
            }
            going
        };
        let split = split_drawing_with(self, drawing, kept, &mut told);
        // The blocks rig to nothing; the export stands in for their layers.
        let split = split.map_err(|error| error.to_string())?;
        Ok(split.map(|_| self.split.lock().unwrap().clone()))
    }
}

/// The attachments of the export in `folder`, as a split hands them back.
fn split_of(folder: &Path) -> NamedBytes {
    let mut found = vec![(
        "info".to_owned(),
        std::fs::read(folder.join("info.json")).unwrap(),
    )];
    for name in ["face", "eyewhite", "irides", "eyelash", "mouth"] {
        let bytes = std::fs::read(folder.join(format!("{name}.png"))).unwrap();
        found.push((format!("texture:{name}"), bytes));
    }
    found
}

fn png(width: u32, height: u32, [r, g, b]: [u8; 3]) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(width, height, image::Rgba([r, g, b, 255]));
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn ellipse([cx, cy, rx, ry]: [f32; 4]) -> impl Fn(f32, f32) -> bool {
    move |x, y| ((x - cx) / rx).powi(2) + ((y - cy) / ry).powi(2) <= 1.0
}

/// How much smaller than the host's rig test the face is drawn: rigging
/// time grows with the layers' pixels, and the import's path is the same.
const SHRINK: u32 = 2;

/// A See-through export of a simple face, as the host's own rig test makes
/// it, written as a folder of layers with its `info.json`.
fn export(dir: &Path) -> PathBuf {
    let folder = dir.join("akari");
    std::fs::create_dir_all(&folder).unwrap();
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
    let parts: [(&str, [u8; 3], Shape); 5] = [
        (
            "face",
            [250, 226, 214],
            Box::new(ellipse([150.0, 130.0, 130.0, 115.0])),
        ),
        ("eyewhite", [246, 244, 242], Box::new(white)),
        ("irides", [40, 95, 195], Box::new(iris)),
        (
            "eyelash",
            [70, 30, 30],
            Box::new(move |x, y| y < 108.0 && outer(x, y) && !inner(x, y)),
        ),
        (
            "mouth",
            [70, 30, 30],
            Box::new(ellipse([150.0, 175.0, 22.0, 2.0])),
        ),
    ];
    let (width, height) = (300 / SHRINK, 260 / SHRINK);
    let mut listed = Vec::new();
    for (index, (name, [r, g, b], covers)) in parts.into_iter().enumerate() {
        let image = image::RgbaImage::from_fn(width, height, |x, y| {
            let at = |v: u32| (v * SHRINK) as f32;
            let alpha = if covers(at(x), at(y)) { 255 } else { 0 };
            image::Rgba([r, g, b, alpha])
        });
        image.save(folder.join(format!("{name}.png"))).unwrap();
        let depth = 1.0 - index as f32 / 10.0;
        listed.push(format!(
            r#""{name}": {{"xyxy": [0, 0, {width}, {height}], "depth_median": {depth}}}"#
        ));
    }
    let info = format!(
        r#"{{"parts": {{{}}}, "frame_size": [{height}, {width}]}}"#,
        listed.join(", ")
    );
    std::fs::write(folder.join("info.json"), info).unwrap();
    folder
}

struct Import {
    bench: Bench,
    drawer: Arc<StandIn>,
    dir: tempfile::TempDir,
}

impl Import {
    fn new(fail: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(catchlight_editor_server::GrantedStorage::new(dir.path()).unwrap());
        let host = Editor::with_storage(storage.clone())
            .with_kept_store(Arc::new(NoKeptStore))
            .with_image_model(Some(ImageModel::in_dir(dir.path().join("settings"))));
        let mut bench = Bench::over(Arc::new(host), storage);
        let drawer = Arc::new(StandIn {
            fail,
            ..StandIn::default()
        });
        bench.workbench.set_art_drawer(drawer.clone());
        Self { bench, drawer, dir }
    }

    const fn wb(&mut self) -> &mut Workbench {
        &mut self.bench.workbench
    }

    fn view(&self) -> ImportView {
        self.bench.workbench.import_view().unwrap()
    }

    /// The panel open on a drawing, read, which splits into the export.
    fn drawn(fail: bool) -> Self {
        let mut import = Self::new(fail);
        let folder = export(import.dir.path());
        *import.drawer.split.lock().unwrap() = split_of(&folder);
        let drawing = import.dir.path().join("portrait.png");
        std::fs::write(&drawing, png(30, 40, [200, 180, 170])).unwrap();
        import.wb().open_import().unwrap();
        import.wb().choose_layers(vec![drawing]).unwrap();
        import.bench.settle();
        import
    }

    fn turn_off(&mut self, kinds: &[ExpressionArtKind]) {
        for kind in kinds {
            self.wb().set_art_source(*kind, ArtSource::None);
        }
    }

    /// The panel open on the export, read.
    fn chosen(fail: bool) -> Self {
        let mut import = Self::new(fail);
        let folder = export(import.dir.path());
        import.wb().open_import().unwrap();
        import.wb().choose_layers(vec![folder]).unwrap();
        import.bench.settle();
        import
    }

    fn notices(&self) -> Vec<(NoticeLevel, String)> {
        self.bench
            .workbench
            .notices()
            .iter()
            .map(|n| (n.level, n.text.clone()))
            .collect()
    }
}

/// Whether the environment supplies a key, which wins over a saved one.
fn key_in_environment() -> bool {
    std::env::var("OPENAI_API_KEY").is_ok_and(|key| !key.trim().is_empty())
}

fn gemini_key_in_environment() -> bool {
    std::env::var("GEMINI_API_KEY").is_ok_and(|key| !key.trim().is_empty())
}

#[test]
fn the_panel_shows_the_layers_the_steps_and_what_will_be_drawn() {
    let mut import = Import::new(false);
    assert!(import.bench.workbench.import_view().is_none(), "closed");
    import.wb().open_import().unwrap();
    import.bench.settle();
    let shown = import.view();
    assert_eq!(shown.title, "Import a character");
    assert_eq!(shown.layers.choose_psd, "Choose drawing or PSD…");
    assert_eq!(
        (shown.layers.psd_dialog, shown.layers.pictures[0].dialog),
        ("Choose a drawing or PSD", "Choose image")
    );
    assert!(shown.layers.chosen.is_none());
    assert!(!shown.layers.pictures[0].enabled, "no layers yet");
    assert!(!shown.submit_enabled);
    assert_eq!(shown.steps.len(), 4);
    assert!(shown.steps.iter().all(|s| s.on && s.enabled));
    assert_eq!(shown.steps[3].label, "Tune hair motion");
    let model = shown.image_model.clone().unwrap();
    assert_eq!(model.label, "OpenAI image model");
    if !key_in_environment() {
        assert!(matches!(
            model.key,
            KeyView::Missing {
                placeholder: "sk-…",
                ..
            }
        ));
        assert_eq!(
            shown.hint.as_deref(),
            Some("Save an OpenAI API key to draw, or turn drawing off.")
        );
    }
    assert_eq!(shown.art[0].label, "Mouth shapes");
    assert_eq!(shown.art[0].source, ArtSource::Draw);
    assert_eq!(shown.art[0].sources[1].1, "Draw with GPT");
    assert_eq!(shown.art[2].label, "Head graph");
    assert!(shown.art[2].detail.contains("39 MB"));
    assert_eq!(shown.art[2].source, ArtSource::Draw);
    assert_eq!(
        shown.art[0].action,
        Some(ArtAction::Draw {
            label: "Draw now",
            enabled: false
        })
    );

    let folder = export(import.dir.path());
    import.wb().choose_layers(vec![folder]).unwrap();
    assert_eq!(import.view().submit, "Reading…");
    assert_eq!(import.view().hint.as_deref(), Some("Reading files."));
    import.bench.settle();
    let shown = import.view();
    assert_eq!(shown.layers.chosen.as_deref(), Some("akari (5 layers)"));
    assert_eq!(shown.layers.choose_psd, "Choose another drawing or PSD…");
    assert!(shown.layers.pictures[0].enabled);
    assert_eq!(shown.layers.pictures[0].action, "Choose…");

    // Turning every picture off leaves nothing to draw.
    import.turn_off(&[ExpressionArtKind::MouthSheet, ExpressionArtKind::HeadGraph]);
    import
        .wb()
        .set_art_source(ExpressionArtKind::ClosedEyes, ArtSource::File);
    let shown = import.view();
    assert!(shown.image_model.is_none());
    assert!(shown.art[0].action.is_none());
    assert!(matches!(
        &shown.art[1].action,
        Some(ArtAction::Pick {
            label: "Choose image…",
            ..
        })
    ));
    assert!(shown.hint.is_none());
    assert!(shown.submit_enabled);
    import.wb().set_rig_step(RigStep::TuneHair, false);
    assert!(!import.view().steps[3].on);

    // A picture beside the layers is taken.
    let drawing = import.dir.path().join("src.png");
    std::fs::write(&drawing, png(300, 260, [1, 2, 3])).unwrap();
    import
        .wb()
        .choose_picture(Picture::Drawing, Some(drawing))
        .unwrap();
    import.bench.settle();
    assert_eq!(import.view().layers.pictures[0].action, "Remove");
    import.wb().choose_picture(Picture::Drawing, None).unwrap();
    assert!(!import.view().layers.pictures[0].attached);
}

#[test]
fn an_import_rigs_the_layers_into_a_new_tab() {
    let mut import = Import::chosen(false);
    import.turn_off(&ART);
    import.wb().set_rig_step(RigStep::TuneHair, false);
    assert!(import.bench.workbench.tabs().is_empty());
    import.wb().start_import().unwrap();
    let shown = import.view();
    assert_eq!(shown.cancel, Some("Cancel import"));
    assert!(shown.job.is_some() && shown.busy && !shown.submit_enabled);
    import.bench.settle();

    let wb = &import.bench.workbench;
    assert!(wb.import_view().is_none(), "the panel closes");
    let tab = &wb.tabs()[0];
    assert_eq!(tab.title, "akari.clm");
    assert_eq!(wb.active(), Some(tab.session));
    let model = wb.replica(tab.session).unwrap().model();
    assert!(model.param_ids().iter().any(|id| id.as_str() == "head_yaw"));
    assert!(
        import.drawer.calls.lock().unwrap().is_empty(),
        "nothing drawn"
    );
}

#[test]
fn a_drawing_that_fails_imports_nothing_and_keeps_the_layers() {
    let mut import = Import::chosen(true);
    import.turn_off(&[ExpressionArtKind::MouthSheet, ExpressionArtKind::HeadGraph]);
    import
        .wb()
        .save_image_key("sk-test-WORKBENCH-SECRET".to_owned());
    import.bench.settle();
    import.wb().start_import().unwrap();
    import.bench.settle();

    let shown = import.view();
    assert_eq!(shown.error.as_deref(), Some(MISSING_PICTURE));
    assert_eq!(
        shown.art[1].error.as_deref(),
        Some("the image model refused")
    );
    assert!(shown.layers.chosen.is_some() && shown.submit_enabled);
    assert!(import.bench.workbench.tabs().is_empty());
    assert_eq!(
        import.notices(),
        [(
            NoticeLevel::Error,
            format!("Import failed: {MISSING_PICTURE}")
        )]
    );
    assert_eq!(
        *import.drawer.calls.lock().unwrap(),
        [ExpressionArtKind::ClosedEyes]
    );
}

#[test]
fn a_cancelled_import_keeps_what_was_drawn_and_makes_no_model() {
    let mut import = Import::chosen(false);
    import.turn_off(&[ExpressionArtKind::MouthSheet, ExpressionArtKind::HeadGraph]);
    import
        .wb()
        .save_image_key("sk-test-WORKBENCH-SECRET".to_owned());
    import.bench.settle();
    import.drawer.hold();
    import.wb().start_import().unwrap();
    import.drawer.asked(1);
    let shown = import.view();
    assert_eq!(shown.submit, "Drawing…");
    assert_eq!(
        shown.hint.as_deref(),
        Some("Drawing. Each picture can take a few minutes; you can close this panel.")
    );
    assert!(import.wb().cancel_import());
    import.drawer.release();
    import.bench.settle();

    let shown = import.view();
    assert!(shown.cancel.is_none() && shown.error.is_none());
    assert!(shown.art[1].picture.is_some(), "paid for, so kept");
    assert_eq!(
        shown.art[1].action,
        Some(ArtAction::Draw {
            label: "Draw again",
            enabled: true
        })
    );
    assert!(import.bench.workbench.tabs().is_empty());
    assert_eq!(
        import.notices(),
        [(NoticeLevel::Info, "Import cancelled.".to_owned())]
    );
    assert!(!import.wb().cancel_import(), "nothing runs");

    // Importing again draws nothing more.
    import.wb().set_rig_step(RigStep::TuneHair, false);
    import.wb().start_import().unwrap();
    import.bench.settle();
    assert_eq!(import.drawer.calls.lock().unwrap().len(), 1);
}

#[test]
fn drawing_one_picture_and_new_artwork_forgets_it() {
    let mut import = Import::chosen(false);
    import
        .wb()
        .save_image_key("sk-test-WORKBENCH-SECRET".to_owned());
    import.bench.settle();
    import.wb().draw_art(ExpressionArtKind::MouthSheet).unwrap();
    assert!(import.wb().draw_art(ExpressionArtKind::MouthSheet).is_err());
    assert_eq!(
        import.view().art[0].action,
        Some(ArtAction::Draw {
            label: "Drawing…",
            enabled: false
        })
    );
    import.bench.settle();
    let shown = import.view();
    assert!(shown.art[0].picture.is_some());
    assert_eq!(
        shown.hint.as_deref(),
        Some("Draws 2 pictures first. OpenAI charges for each.")
    );

    let folder = import.dir.path().join("akari");
    import.wb().choose_layers(vec![folder]).unwrap();
    import.bench.settle();
    assert!(
        import.view().art[0].picture.is_none(),
        "drawn from other artwork"
    );
}

#[test]
fn a_picture_shown_is_saved_where_asked() {
    let mut import = Import::chosen(false);
    assert!(
        import
            .wb()
            .save_art(ExpressionArtKind::ClosedEyes, PathBuf::from("unused.png"))
            .is_err(),
        "nothing drawn yet"
    );
    let mine = import.dir.path().join("mine.png");
    let bytes = png(8, 8, [4, 5, 6]);
    std::fs::write(&mine, &bytes).unwrap();
    import
        .wb()
        .set_art_source(ExpressionArtKind::ClosedEyes, ArtSource::File);
    import.wb().choose_art(ExpressionArtKind::ClosedEyes, mine);
    import.bench.settle();
    let kept = import.dir.path().join("kept.png");
    import
        .wb()
        .save_art(ExpressionArtKind::ClosedEyes, kept.clone())
        .unwrap();
    import.bench.settle();
    assert_eq!(std::fs::read(kept).unwrap(), bytes);
}

#[test]
fn the_key_is_saved_and_never_shown() {
    const SECRET: &str = "WORKBENCH-SECRET";
    let mut import = Import::new(false);
    import.wb().open_import().unwrap();
    import.bench.settle();

    // Refused: a key with a space in it. The message does not quote it.
    import.wb().save_image_key(format!("sk test {SECRET}"));
    import.bench.settle();
    let error = import.view().error.unwrap();
    assert!(error.contains("not an OpenAI API key"), "{error}");
    assert!(!error.contains(SECRET));

    import.wb().save_image_key(format!("sk-test-{SECRET}"));
    import.wb().set_image_model("another-model");
    import.bench.settle();
    let shown = import.view();
    assert!(shown.error.is_none());
    let model = shown.image_model.clone().unwrap();
    assert_eq!(model.model, "another-model");
    if !key_in_environment() {
        assert!(matches!(model.key, KeyView::Saved { .. }));
    }
    for notice in import.bench.workbench.notices() {
        assert!(!notice.text.contains(SECRET), "{notice:?}");
    }
    assert!(!format!("{:?}", import.bench.workbench.importer()).contains(SECRET));
    assert!(!format!("{shown:?}").contains(SECRET));

    import.wb().remove_image_key();
    import.bench.settle();
    if !key_in_environment() {
        let model = import.view().image_model.unwrap();
        assert!(matches!(model.key, KeyView::Missing { .. }));
    }
}

#[test]
fn drops_go_where_the_web_sends_them() {
    let mut import = Import::new(false);
    let dir = import.dir.path().to_path_buf();
    let art = dir.join("arm.png");
    std::fs::write(&art, png(4, 4, [9, 9, 9])).unwrap();

    // Artwork with no model open is refused, unless it is one drawing.
    let leg = dir.join("leg.png");
    std::fs::write(&leg, png(4, 4, [9, 9, 9])).unwrap();
    assert!(import.wb().drop_files(vec![art.clone(), leg]).is_err());
    assert_eq!(
        import.notices().last().unwrap().1,
        "Create a model first, then drop your artwork here."
    );
    let dropped = import.wb().drop_files(vec![art.clone()]).unwrap();
    assert_eq!(dropped, Dropped::Drawing);
    import.bench.settle();
    assert_eq!(
        import.view().layers.chosen.as_deref(),
        Some("arm (drawing)")
    );
    import.wb().close_import();

    // A model file opens, even beside artwork.
    let model = dir.join("Hero.CLM");
    model_file(&model);
    let dropped = import.wb().drop_files(vec![art.clone(), model]).unwrap();
    assert!(matches!(dropped, Dropped::Model(Some(_))));
    import.bench.settle();
    assert_eq!(import.bench.workbench.tabs().len(), 1);

    // Artwork goes back to the caller for the active model.
    let dropped = import.wb().drop_files(vec![art.clone()]).unwrap();
    assert_eq!(dropped, Dropped::Artwork(vec![art]));

    // A folder of layers opens the import panel on it.
    let folder = export(&dir);
    let dropped = import.wb().drop_files(vec![folder]).unwrap();
    assert_eq!(dropped, Dropped::Layers);
    import.bench.settle();
    assert_eq!(
        import.view().layers.chosen.as_deref(),
        Some("akari (5 layers)")
    );

    // So does a PSD, which only rigging reads; this one is no PSD at all.
    let psd = dir.join("bad.psd");
    std::fs::write(&psd, b"not a psd").unwrap();
    assert_eq!(import.wb().drop_files(vec![psd]).unwrap(), Dropped::Layers);
    import.bench.settle();
    assert_eq!(import.view().layers.chosen.as_deref(), Some("bad"));
    import.turn_off(&ART);
    import.wb().start_import().unwrap();
    import.bench.settle();
    let error = import.view().error.unwrap();
    assert!(error.contains("PSD"), "{error}");
}

#[test]
fn the_guard_holds_an_import_back_until_answered() {
    let mut import = Import::chosen(false);
    import.turn_off(&ART);
    import.wb().set_rig_step(RigStep::TuneHair, false);
    import.wb().start_import().unwrap();
    import.bench.settle();
    let first = import.bench.workbench.active().unwrap();
    dirty_mesh(&mut import.bench, first);

    // Starting asks; the answer lets it through to the UI, which resumes.
    import.wb().open_import().unwrap();
    let prompt = import.bench.workbench.prompts().next().unwrap().clone();
    assert!(matches!(
        prompt.kind,
        catchlight_editor_workbench::PromptKind::MeshDraft {
            action: Guarded::Import,
            ..
        }
    ));
    assert!(import.bench.workbench.import_view().is_none());
    import.wb().answer(prompt.id, Answer::Discard).unwrap();
    assert_eq!(import.wb().take_resumed(), Some(Guarded::Import));
    import.wb().import_resumed().unwrap();
    import.bench.settle();
    assert!(import.bench.workbench.import_view().is_some());

    // Keep editing: nothing starts.
    redirty(&mut import.bench, first);
    import.wb().start_import().unwrap();
    let id = import.bench.workbench.prompts().next().unwrap().id;
    import.wb().answer(id, Answer::KeepEditing).unwrap();
    assert_eq!(import.wb().take_resumed(), None);
    assert!(import.bench.workbench.jobs().is_empty(), "nothing started");

    // Discard, then a change in a new draft while the import runs: the
    // result waits in its own tab.
    import.wb().start_import().unwrap();
    let id = import.bench.workbench.prompts().next().unwrap().id;
    import.wb().answer(id, Answer::Discard).unwrap();
    assert_eq!(import.wb().take_resumed(), Some(Guarded::Import));
    import.wb().import_resumed().unwrap();
    assert_eq!(import.bench.workbench.jobs().len(), 1);
    redirty(&mut import.bench, first);
    import.bench.settle();
    let wb = &import.bench.workbench;
    assert_eq!(wb.tabs().len(), 2);
    assert_eq!(wb.active(), Some(first));
    assert_eq!(
        wb.notices().last().unwrap().text,
        "The import is ready in its own tab."
    );
}

#[test]
fn a_drawing_is_split_drawn_and_rigged_in_one_job() {
    let mut import = Import::drawn(false);
    let shown = import.view();
    assert_eq!(shown.layers.chosen.as_deref(), Some("portrait (drawing)"));
    assert!(shown.layers.drawing.is_some() && shown.layers.pictures.is_empty());
    let model = shown.image_model.unwrap();
    assert_eq!(model.service, ImageService::Gemini);
    assert!(!model.service_enabled && model.service_hint.is_some());
    assert_eq!(model.label, "Gemini image model");
    assert_eq!(shown.art[0].sources[1].1, "Draw with Gemini");
    assert!(import.wb().set_image_service(ImageService::OpenAi).is_err());
    if !gemini_key_in_environment() {
        assert!(matches!(
            model.key,
            KeyView::Missing {
                label: "Gemini API key",
                ..
            }
        ));
        assert_eq!(
            shown.hint.as_deref(),
            Some("Save a Gemini API key to split the drawing.")
        );
        let refused = import.wb().start_import().unwrap_err();
        assert!(refused.message.contains("Gemini"), "{}", refused.message);
    }
    import
        .wb()
        .save_image_key("gemini-test-WORKBENCH-SECRET".to_owned());
    import.bench.settle();
    import.turn_off(&[ExpressionArtKind::MouthSheet, ExpressionArtKind::ClosedEyes]);
    import.wb().set_rig_step(RigStep::TuneHair, false);
    assert_eq!(
        import.view().hint.as_deref(),
        Some("Splits the drawing in two requests, then draws 1 picture. Gemini charges for each.")
    );

    import.drawer.hold();
    import.wb().start_import().unwrap();
    let shown = import.view();
    assert_eq!(shown.submit, "Splitting…");
    assert_eq!(
        shown.art[2].action,
        Some(ArtAction::Draw {
            label: "After the split",
            enabled: false
        })
    );
    import.drawer.release();
    import.bench.settle();

    assert_eq!(
        *import.drawer.steps.lock().unwrap(),
        [SplitStep::Body, SplitStep::Face, SplitStep::Assembling]
    );
    assert_eq!(
        *import.drawer.calls.lock().unwrap(),
        [ExpressionArtKind::HeadGraph]
    );
    assert_eq!(
        *import.drawer.services.lock().unwrap(),
        [ImageService::Gemini]
    );
    let wb = &import.bench.workbench;
    let tab = &wb.tabs()[0];
    assert_eq!(tab.title, "portrait.clm");
    let warned: Vec<_> = wb
        .notices()
        .iter()
        .filter(|n| n.level == NoticeLevel::Warning)
        .map(|n| n.text.clone())
        .collect();
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert!(warned[0].contains("head graph"), "{warned:?}");
}

#[test]
fn a_split_is_kept_when_a_later_step_fails() {
    let mut import = Import::drawn(true);
    import
        .wb()
        .save_image_key("gemini-test-WORKBENCH-SECRET".to_owned());
    import.bench.settle();
    import.turn_off(&[ExpressionArtKind::MouthSheet, ExpressionArtKind::HeadGraph]);
    import.wb().start_import().unwrap();
    import.bench.settle();
    let shown = import.view();
    assert_eq!(shown.error.as_deref(), Some(MISSING_PICTURE));
    assert_eq!(
        shown.layers.chosen.as_deref(),
        Some("portrait (drawing, split into 5 layers)")
    );
    assert_eq!(
        shown.art[1].action,
        Some(ArtAction::Draw {
            label: "Draw now",
            enabled: true
        }),
        "the split's layers draw now"
    );

    import.turn_off(&[ExpressionArtKind::ClosedEyes]);
    import.wb().set_rig_step(RigStep::TuneHair, false);
    import.wb().start_import().unwrap();
    import.bench.settle();
    assert_eq!(*import.drawer.splits.lock().unwrap(), 1, "split once");
    assert_eq!(import.bench.workbench.tabs().len(), 1);

    // Other artwork lets the split go.
    let folder = import.dir.path().join("akari");
    import.wb().open_import().unwrap();
    import.wb().choose_layers(vec![folder]).unwrap();
    import.bench.settle();
    let shown = import.view();
    assert_eq!(shown.layers.chosen.as_deref(), Some("akari (5 layers)"));
    assert!(shown.layers.drawing.is_none() && !shown.layers.pictures.is_empty());
    assert!(import.wb().set_image_service(ImageService::OpenAi).is_ok());
}

#[test]
fn a_face_refused_keeps_the_body_for_the_retry() {
    let mut import = Import::drawn(false);
    import
        .wb()
        .save_image_key("gemini-test-WORKBENCH-SECRET".to_owned());
    import.bench.settle();
    import.turn_off(&ART);
    import.wb().set_rig_step(RigStep::TuneHair, false);
    *import.drawer.refuse_face.lock().unwrap() = true;
    import.wb().start_import().unwrap();
    import.bench.settle();
    let shown = import.view();
    let error = shown.error.unwrap();
    assert!(error.contains("prepayment credits are depleted"), "{error}");
    assert_eq!(shown.layers.chosen.as_deref(), Some("portrait (drawing)"));
    assert!(
        shown
            .hint
            .as_deref()
            .unwrap()
            .contains("body's layers are kept"),
        "{:?}",
        shown.hint
    );
    assert_eq!(*import.drawer.requests.lock().unwrap(), ["body", "face"]);

    import.drawer.requests.lock().unwrap().clear();
    import.drawer.steps.lock().unwrap().clear();
    import.drawer.hold();
    import.wb().start_import().unwrap();
    assert_eq!(
        import.view().hint.as_deref(),
        Some("Splitting the drawing: Gemini draws the face's layers.")
    );
    import.drawer.release();
    import.bench.settle();
    assert_eq!(*import.drawer.requests.lock().unwrap(), ["face"]);
    assert_eq!(
        *import.drawer.steps.lock().unwrap(),
        [SplitStep::Face, SplitStep::Assembling]
    );
    assert_eq!(import.bench.workbench.tabs().len(), 1);
}

#[test]
fn another_drawing_forgets_the_kept_body() {
    let mut import = Import::drawn(false);
    import
        .wb()
        .save_image_key("gemini-test-WORKBENCH-SECRET".to_owned());
    import.bench.settle();
    import.turn_off(&ART);
    import.wb().set_rig_step(RigStep::TuneHair, false);
    *import.drawer.refuse_face.lock().unwrap() = true;
    import.wb().start_import().unwrap();
    import.bench.settle();

    let other = import.dir.path().join("other.png");
    std::fs::write(&other, png(30, 40, [10, 20, 30])).unwrap();
    import.wb().choose_layers(vec![other]).unwrap();
    import.bench.settle();
    import.drawer.requests.lock().unwrap().clear();
    import.wb().start_import().unwrap();
    import.bench.settle();
    assert_eq!(*import.drawer.requests.lock().unwrap(), ["body", "face"]);
    assert_eq!(import.bench.workbench.tabs()[0].title, "other.clm");
}

/// Tells the body and face steps, says so, then waits to be let go.
#[derive(Debug)]
struct Pausing {
    at_face: Mutex<std::sync::mpsc::Sender<()>>,
    let_go: Mutex<std::sync::mpsc::Receiver<()>>,
}

impl ArtDrawer for Pausing {
    fn draw(
        &self,
        _host: &Editor,
        _art: ExpressionArtKind,
        _service: ImageService,
        _artwork: Attachments,
    ) -> Result<Vec<u8>, String> {
        Err("nothing is drawn here".to_owned())
    }

    fn split(
        &self,
        _host: &Editor,
        _drawing: &[u8],
        _kept: &mut Option<SplitBody>,
        step: &mut dyn FnMut(SplitStep) -> bool,
    ) -> Result<Option<NamedBytes>, String> {
        assert!(step(SplitStep::Body) && step(SplitStep::Face));
        self.at_face.lock().unwrap().send(()).unwrap();
        self.let_go.lock().unwrap().recv().unwrap();
        Err("stopped by the test".to_owned())
    }
}

#[test]
fn a_split_moving_on_redraws_the_panel() {
    let mut import = Import::drawn(false);
    import
        .wb()
        .save_image_key("gemini-test-WORKBENCH-SECRET".to_owned());
    import.bench.settle();
    let (at_face, reached) = std::sync::mpsc::channel();
    let (release, let_go) = std::sync::mpsc::channel();
    import.wb().set_art_drawer(Arc::new(Pausing {
        at_face: Mutex::new(at_face),
        let_go: Mutex::new(let_go),
    }));
    import.wb().start_import().unwrap();
    let before = import.bench.workbench.changes();
    reached.recv().unwrap();
    assert!(import.wb().pump(), "the phase change woke the views");
    let wb = &import.bench.workbench;
    assert_eq!(
        wb.importer().phase(),
        Some(Phase::Splitting(SplitStep::Face))
    );
    assert!(wb.changes() > before);
    assert_eq!(
        import.view().hint.as_deref(),
        Some("Splitting the drawing: Gemini draws the face's layers.")
    );
    release.send(()).unwrap();
    import.bench.settle();
    assert_eq!(import.view().error.as_deref(), Some("stopped by the test"));
}

#[test]
fn a_split_cancelled_before_it_asks_makes_nothing() {
    let mut import = Import::drawn(false);
    import
        .wb()
        .save_image_key("gemini-test-WORKBENCH-SECRET".to_owned());
    import.bench.settle();
    import.drawer.hold();
    import.wb().start_import().unwrap();
    assert!(import.wb().cancel_import());
    import.drawer.release();
    import.bench.settle();
    assert!(import.drawer.steps.lock().unwrap().is_empty());
    assert!(import.drawer.calls.lock().unwrap().is_empty());
    let shown = import.view();
    assert_eq!(shown.layers.chosen.as_deref(), Some("portrait (drawing)"));
    assert!(import.bench.workbench.tabs().is_empty());
    assert_eq!(
        import.notices(),
        [(NoticeLevel::Info, "Import cancelled.".to_owned())]
    );
}

#[test]
fn each_service_keeps_its_own_key() {
    let mut import = Import::new(false);
    import.wb().open_import().unwrap();
    import.bench.settle();
    import.wb().set_image_service(ImageService::Gemini).unwrap();
    import
        .wb()
        .save_image_key("gemini-test-WORKBENCH-SECRET".to_owned());
    import.wb().set_image_model("a-gemini-model");
    import.bench.settle();
    let model = import.view().image_model.unwrap();
    assert_eq!(model.model, "a-gemini-model");
    assert!(matches!(
        model.key,
        KeyView::Saved { .. } | KeyView::Environment { .. }
    ));
    import.wb().set_image_service(ImageService::OpenAi).unwrap();
    let model = import.view().image_model.unwrap();
    assert_ne!(model.model, "a-gemini-model");
    if !key_in_environment() {
        assert!(matches!(model.key, KeyView::Missing { .. }));
    }
}

fn tga() -> Vec<u8> {
    let mut bytes = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 16, 0, 16, 0, 32, 0x28];
    for _ in 0..16 * 16 {
        bytes.extend_from_slice(&[40, 80, 160, 255]);
    }
    bytes
}

/// A textured square part, selected, in mesh mode with one change.
fn dirty_mesh(bench: &mut Bench, session: SessionId) {
    use catchlight_editor_protocol::{
        Command, MeshSetArgs, NodeKindArg, Request, ResponseBody, TextureEncoding,
    };
    let top = common::root(&bench.workbench, session);
    let wb = &mut bench.workbench;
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
    common::body(reply);
    bench.workbench.pump();
    bench.workbench.select(session, Some(part)).unwrap();
    redirty(bench, session);
}

fn redirty(bench: &mut Bench, session: SessionId) {
    let wb = &mut bench.workbench;
    wb.set_mode(session, catchlight_editor_workbench::Mode::Mesh)
        .unwrap();
    let replica = wb.replica_mut(session).unwrap();
    assert!(replica.select_all_vertices());
    assert!(replica.nudge_vertices(catchlight_core::Vec2::new(2.0, 0.0)));
}

#[test]
fn file_keys_keep_only_a_safe_last_segment() {
    assert_eq!(file_key("akari.clm"), "akari.clm");
    assert_eq!(file_key("../x/my model.clm"), "my_model.clm");
    assert_eq!(file_key("..."), "untitled.clm");
    assert_eq!(file_key("-.a"), "a");
}

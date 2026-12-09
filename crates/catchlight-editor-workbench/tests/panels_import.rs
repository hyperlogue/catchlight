#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

//! Creating a character through a stand-in for the paid image models: the
//! dialog's stages, the plan and its cost, splitting and drawing with times,
//! a run that succeeds, fails and is stopped, what is kept, the keys kept
//! out of every message, and where drops go.
//!
//! No test here reaches a real image model or fetches the face landmark
//! weights: every bench splits and draws through [`StandIn`], whose head
//! graph never decodes.

mod common;

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

use catchlight_auto_rig::ServiceFailure;
use catchlight_auto_rig::grid::{Grid, Rgb8, Rgba8};
use catchlight_auto_rig::image_edit::LayerSplitter;
use catchlight_auto_rig::split::LAYERS;
use catchlight_editor_protocol::{ErrorCode, ExpressionArtKind, ImageService, SessionId};
use catchlight_editor_server::{
    Attachments, Editor, ImageModel, NamedBytes, NoKeptStore, SplitBody, split_drawing_with,
};
use catchlight_editor_workbench::panels::import::{
    ART, ArtDrawer, CreateView, DialogBody, Dropped, ImportDialog, KeyState, Picture, PlanMark,
    ReadyView, ReviewView, RigStep, Route, RowState, SourceView, SplitStep, Stage, StepMark, Task,
    TaskState, file_key,
};
use catchlight_editor_workbench::{Answer, Guarded, NoticeLevel, Refusal, Workbench};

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
    /// The next face request is refused this way.
    refuse_face: Mutex<Option<ServiceFailure>>,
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
        if !body && let Some(failure) = self.refuse_face.lock().unwrap().take() {
            return Err(catchlight_auto_rig::RigError::Service {
                failure,
                said: "Your prepayment credits are depleted. (status 402)".to_owned(),
            });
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
    ) -> Result<Vec<u8>, Refusal> {
        assert!(artwork.names().contains(&"info"), "drawn from the layers");
        self.calls.lock().unwrap().push(art);
        self.services.lock().unwrap().push(service);
        self.wait();
        if self.fail {
            Err(Refusal::new(
                ErrorCode::ImageBusy,
                "The model is overloaded. Please try again later. (status 503)",
            ))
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
    ) -> Result<Option<NamedBytes>, Refusal> {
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
        let split = split.map_err(|error| Refusal::new(error.code(), error.to_string()))?;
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

    fn dialog(&self) -> ImportDialog {
        self.bench.workbench.import_dialog().unwrap()
    }

    fn source(&self) -> SourceView {
        match self.dialog().body {
            DialogBody::Source(source) => source,
            other => panic!("not choosing: {other:?}"),
        }
    }

    fn review(&self) -> ReviewView {
        match self.dialog().body {
            DialogBody::Review(review) => *review,
            other => panic!("not reviewing: {other:?}"),
        }
    }

    fn create(&self) -> CreateView {
        match self.dialog().body {
            DialogBody::Create(create) => create,
            other => panic!("not creating: {other:?}"),
        }
    }

    fn ready(&self) -> ReadyView {
        match self.dialog().body {
            DialogBody::Ready(ready) => ready,
            other => panic!("not ready: {other:?}"),
        }
    }

    const fn stage(&self) -> Stage {
        self.bench.workbench.importer().stage()
    }

    fn task(&self, task: Task) -> TaskState {
        self.bench
            .workbench
            .importer()
            .tasks()
            .into_iter()
            .find_map(|(t, state)| (t == task).then_some(state))
            .unwrap_or_else(|| panic!("no task {task:?}"))
    }

    /// The dialog open on a drawing, read, which splits into the export.
    fn drawn(fail: bool) -> Self {
        let mut import = Self::new(fail);
        let folder = export(import.dir.path());
        *import.drawer.split.lock().unwrap() = split_of(&folder);
        let drawing = import.dir.path().join("portrait.png");
        std::fs::write(&drawing, png(30, 40, [200, 180, 170])).unwrap();
        import.wb().open_import_at(Route::Drawing).unwrap();
        import.wb().choose_layers(vec![drawing]).unwrap();
        import.bench.settle();
        import
    }

    /// As [`Self::drawn`], with a Gemini key saved and quick rigging.
    fn drawn_with_key(fail: bool) -> Self {
        let mut import = Self::drawn(fail);
        import
            .wb()
            .save_image_key("gemini-test-WORKBENCH-SECRET".to_owned());
        import.bench.settle();
        import.wb().set_rig_step(RigStep::TuneHair, false);
        import
    }

    fn turn_off(&mut self, kinds: &[ExpressionArtKind]) {
        for kind in kinds {
            self.wb().set_art_on(*kind, false);
        }
    }

    /// The dialog open on the export, read.
    fn chosen(fail: bool) -> Self {
        let mut import = Self::new(fail);
        let folder = export(import.dir.path());
        import.wb().open_import_at(Route::Layers).unwrap();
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

fn marks(dialog: &ImportDialog) -> Vec<(&'static str, StepMark)> {
    dialog.steps.iter().map(|s| (s.label, s.mark)).collect()
}

#[test]
fn the_dialog_moves_from_the_layers_to_their_review() {
    let mut import = Import::new(false);
    assert!(import.bench.workbench.import_dialog().is_none(), "closed");
    import.wb().open_import_at(Route::Drawing).unwrap();
    import.bench.settle();
    let shown = import.dialog();
    assert_eq!(shown.title, "Create a character from a drawing");
    assert_eq!(shown.stage, Stage::Source(Route::Drawing));
    assert_eq!(
        marks(&shown),
        [
            ("Drawing", StepMark::Current),
            ("Review", StepMark::Ahead),
            ("Create", StepMark::Ahead)
        ]
    );
    let source = import.source();
    assert_eq!(source.pick[0].label, "Choose a file…");
    assert_eq!(source.tips.len(), 3);
    assert_eq!(source.switch.route, Route::Layers);

    import.wb().set_import_route(Route::Layers).unwrap();
    let shown = import.dialog();
    assert_eq!(shown.title, "Create a character from layers");
    let source = import.source();
    assert_eq!(
        source.pick.iter().map(|p| p.label).collect::<Vec<_>>(),
        ["Choose PSD…", "Choose folder…"]
    );

    let folder = export(import.dir.path());
    import.wb().choose_layers(vec![folder]).unwrap();
    assert_eq!(import.source().reading, Some("Reading…"));
    import.bench.settle();
    let shown = import.dialog();
    assert_eq!(shown.stage, Stage::Review(Route::Layers));
    assert_eq!(marks(&shown)[0], ("Layers", StepMark::Done));
    let review = import.review();
    assert_eq!(review.name, "akari");
    assert_eq!(review.source_note.as_deref(), Some("akari · 5 layers"));
    let plan: Vec<_> = review.plan.iter().map(|row| row.label).collect();
    assert_eq!(
        plan,
        [
            "Use your layers",
            "Mouth shapes",
            "Closed eyes",
            "Head turns",
            "Build the rig"
        ]
    );
    assert_eq!(review.plan[1].cost.as_deref(), Some("1 request"));
    assert_eq!(
        review.cost.summary,
        "3 requests to OpenAI · about 2 minutes"
    );
    let service = review.service.unwrap();
    assert_eq!(service.chosen, ImageService::OpenAi);
    if !key_in_environment() {
        let KeyState::Connect(card) = &review.key else {
            panic!("{:?}", review.key);
        };
        assert_eq!(card.title, "Connect OpenAI to continue");
        assert_eq!(card.link.1, "https://platform.openai.com/api-keys");
        assert!(!review.create_enabled, "the key comes first");
    }
    assert_eq!(review.more.rig.len(), 4);
    assert!(review.more.rig.iter().all(|s| s.on && s.enabled));
    assert_eq!(review.more.model_label, "OpenAI image model");
    assert_eq!(review.more.pictures.len(), 2);

    // Unticking every picture leaves nothing to pay for and no key to ask.
    import.turn_off(&ART);
    let review = import.review();
    assert_eq!(review.cost.summary, "No paid requests · about a minute");
    assert_eq!(review.key, KeyState::Unneeded);
    assert_eq!(review.plan[2].cost.as_deref(), Some("off"));
    assert_eq!(
        review.plan[2].mark,
        PlanMark::Tick {
            kind: ExpressionArtKind::ClosedEyes,
            on: false
        }
    );
    assert!(review.create_enabled);
    import.wb().set_rig_step(RigStep::TuneHair, false);
    assert!(!import.review().more.rig[3].on);

    // A picture that goes with the layers is taken, and let go.
    let drawing = import.dir.path().join("src.png");
    std::fs::write(&drawing, png(300, 260, [1, 2, 3])).unwrap();
    import
        .wb()
        .choose_picture(Picture::Drawing, Some(drawing))
        .unwrap();
    import.bench.settle();
    let review = import.review();
    assert_eq!(review.more.pictures[0].action, "Remove");
    assert!(review.picture.is_some(), "the original drawing shows");
    import.wb().choose_picture(Picture::Drawing, None).unwrap();
    assert!(!import.review().more.pictures[0].attached);
}

#[test]
fn a_run_rigs_the_layers_and_says_what_was_made() {
    let mut import = Import::chosen(false);
    import.turn_off(&ART);
    import.wb().set_rig_step(RigStep::TuneHair, false);
    import.wb().set_import_name("Akari Two");
    assert!(import.bench.workbench.tabs().is_empty());
    import.wb().start_import().unwrap();
    let create = import.create();
    assert_eq!(create.heading, "Creating Akari Two");
    assert!(create.progress.is_some() && create.stop.is_some() && create.hide.is_some());
    let rows: Vec<_> = create.rows.iter().map(|r| r.label.as_str()).collect();
    assert_eq!(rows, ["Build the rig"]);
    import.bench.settle();

    let ready = import.ready();
    assert_eq!(import.dialog().title, "Akari Two is ready");
    assert_eq!(ready.made, ["5 layers"]);
    assert_eq!(
        ready.save_note,
        "The character is open in a new tab but not saved yet."
    );
    let wb = &import.bench.workbench;
    let tab = &wb.tabs()[0];
    assert_eq!(tab.title, "Akari_Two.clm");
    assert_eq!(wb.active(), Some(tab.session));
    assert_eq!(ready.session, tab.session);
    let model = wb.replica(tab.session).unwrap().model();
    assert!(model.param_ids().iter().any(|id| id.as_str() == "head_yaw"));
    assert!(import.drawer.calls.lock().unwrap().is_empty());

    // Showing the character closes the dialog; it opens again fresh.
    import.wb().close_import();
    assert!(import.bench.workbench.import_dialog().is_none());
    import.wb().open_import_at(Route::Layers).unwrap();
    assert_eq!(import.stage(), Stage::Source(Route::Layers));
}

#[test]
fn a_hidden_run_shows_a_chip_and_ends_in_a_notice() {
    let mut import = Import::chosen(false);
    import.turn_off(&[ExpressionArtKind::MouthSheet, ExpressionArtKind::ClosedEyes]);
    import
        .wb()
        .save_image_key("sk-test-WORKBENCH-SECRET".to_owned());
    import.bench.settle();
    import.wb().set_rig_step(RigStep::TuneHair, false);
    import.drawer.hold();
    import.wb().start_import().unwrap();
    import.drawer.asked(1);
    import.bench.workbench.pump();
    assert!(import.bench.workbench.import_chip().is_none(), "shown");
    import.wb().close_import();
    let chip = import.bench.workbench.import_chip().unwrap();
    assert_eq!(chip.text, "Creating akari · Pictures · 2 min left");
    import.drawer.release();
    import.bench.settle();
    assert!(import.bench.workbench.import_chip().is_none());
    let warned = import.notices()[0].clone();
    assert_eq!(
        warned.0,
        NoticeLevel::Warning,
        "hidden, the head's warning is told"
    );
    assert!(warned.1.contains("head graph"), "{warned:?}");
    assert_eq!(
        import.notices().last().unwrap(),
        &(
            NoticeLevel::Info,
            "akari is ready. Save it to keep it.".to_owned()
        )
    );
    assert_eq!(import.bench.workbench.tabs().len(), 1);
}

#[test]
fn a_picture_that_fails_can_be_tried_again_or_left_out() {
    let mut import = Import::chosen(true);
    import.turn_off(&[ExpressionArtKind::MouthSheet, ExpressionArtKind::HeadGraph]);
    import
        .wb()
        .save_image_key("sk-test-WORKBENCH-SECRET".to_owned());
    import.bench.settle();
    import.wb().set_rig_step(RigStep::TuneHair, false);
    import.wb().start_import().unwrap();
    import.bench.settle();

    assert_eq!(import.stage(), Stage::Create(Route::Layers));
    let create = import.create();
    assert_eq!(create.heading, "Creating akari stopped");
    assert_eq!(create.status, "One picture did not finish.");
    let failed = create
        .rows
        .iter()
        .find(|row| row.state == RowState::Failed)
        .unwrap();
    assert_eq!(failed.label, "Closed eyes");
    let problem = failed.problem.clone().unwrap();
    assert_eq!(problem.title, "OpenAI is busy right now.");
    assert_eq!(
        problem.said,
        "OpenAI said: “The model is overloaded. Please try again later.” (503)"
    );
    assert_eq!(
        create.kept.unwrap().1,
        "The layers are kept. Try the closed eyes again, or create the character without \
         them: it will not blink until you add them."
    );
    assert_eq!(
        create.without.as_deref(),
        Some("Create without closed eyes")
    );
    assert_eq!(create.retry, Some("Try again"));
    assert!(import.bench.workbench.tabs().is_empty());
    assert!(import.notices().is_empty(), "the dialog said it");

    import.wb().create_without_failed().unwrap();
    import.bench.settle();
    let ready = import.ready();
    assert_eq!(ready.made, ["5 layers"]);
    assert_eq!(import.bench.workbench.tabs().len(), 1);
}

#[test]
fn stopping_keeps_what_was_drawn() {
    let mut import = Import::chosen(false);
    import.turn_off(&[ExpressionArtKind::MouthSheet, ExpressionArtKind::HeadGraph]);
    import
        .wb()
        .save_image_key("sk-test-WORKBENCH-SECRET".to_owned());
    import.bench.settle();
    import.drawer.hold();
    import.wb().start_import().unwrap();
    import.drawer.asked(1);
    import.bench.workbench.pump();
    let create = import.create();
    let rows: Vec<_> = create
        .rows
        .iter()
        .map(|r| (r.label.as_str(), r.state))
        .collect();
    assert_eq!(
        rows,
        [
            ("Closed eyes", RowState::Running),
            ("Build the rig", RowState::Waiting)
        ]
    );
    assert_eq!(
        create.rows[0].detail.as_deref(),
        Some("OpenAI is drawing it.")
    );
    assert!(import.wb().cancel_import());
    assert_eq!(import.create().status, "Stopping after this step…");
    import.drawer.release();
    import.bench.settle();

    assert_eq!(import.stage(), Stage::Review(Route::Layers));
    let review = import.review();
    assert_eq!(review.plan[2].detail, "Drawn already, and kept.");
    assert!(review.plan[2].thumbnail.is_some());
    assert_eq!(review.cost.summary, "No paid requests · about a minute");
    let own = &review.more.own[1];
    assert_eq!(own.draw_again, Some("Draw again"));
    assert_eq!(own.save, Some(("Save image", "closed-eyes.png")));
    assert!(import.bench.workbench.tabs().is_empty());
    assert!(import.notices().is_empty());
    assert!(!import.wb().cancel_import(), "nothing runs");

    // Drawing again is paid for once more; new artwork forgets the drawing.
    import
        .wb()
        .draw_again(ExpressionArtKind::ClosedEyes)
        .unwrap();
    assert_eq!(
        import.review().cost.summary,
        "1 request to OpenAI · about 2 minutes"
    );
    let mine = import.dir.path().join("mine.png");
    std::fs::write(&mine, png(8, 8, [4, 5, 6])).unwrap();
    import.wb().choose_art(ExpressionArtKind::ClosedEyes, mine);
    import.bench.settle();
    let review = import.review();
    assert_eq!(review.plan[2].detail, "Your own picture.");
    assert_eq!(review.more.own[1].forget, Some("Draw instead"));
    import.wb().forget_own_art(ExpressionArtKind::ClosedEyes);
    assert_eq!(import.review().plan[2].cost.as_deref(), Some("1 request"));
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
    let mut import = Import::chosen(false);

    // Refused: a key with a space in it. The message does not quote it.
    import.wb().save_image_key(format!("sk test {SECRET}"));
    import.bench.settle();
    let error = import.dialog().error.unwrap();
    assert!(error.contains("not an OpenAI API key"), "{error}");
    assert!(!error.contains(SECRET));

    import.wb().save_image_key(format!("sk-test-{SECRET}"));
    import.wb().set_image_model("another-model");
    import.bench.settle();
    let shown = import.dialog();
    assert!(shown.error.is_none());
    let review = import.review();
    assert_eq!(review.more.model.as_deref(), Some("another-model"));
    if !key_in_environment() {
        assert_eq!(
            review.key,
            KeyState::Saved {
                text: "OpenAI key saved".to_owned(),
                remove: "Remove"
            }
        );
        assert!(review.create_enabled);
    }
    for notice in import.bench.workbench.notices() {
        assert!(!notice.text.contains(SECRET), "{notice:?}");
    }
    assert!(!format!("{:?}", import.bench.workbench.importer()).contains(SECRET));
    assert!(!format!("{shown:?}").contains(SECRET));

    import.wb().remove_image_key();
    import.bench.settle();
    if !key_in_environment() {
        assert!(matches!(import.review().key, KeyState::Connect(_)));
    }
}

#[test]
fn drops_go_where_the_web_sends_them() {
    let mut import = Import::new(false);
    let dir = import.dir.path().to_path_buf();
    let art = dir.join("arm.png");
    std::fs::write(&art, png(4, 4, [9, 9, 9])).unwrap();

    // Artwork with no model open is refused, unless it is one drawing,
    // which goes straight to its review.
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
    assert_eq!(import.stage(), Stage::Review(Route::Drawing));
    assert_eq!(import.review().name, "arm");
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

    // A folder of layers opens the dialog on their review.
    let folder = export(&dir);
    let dropped = import.wb().drop_files(vec![folder]).unwrap();
    assert_eq!(dropped, Dropped::Layers);
    import.bench.settle();
    assert_eq!(import.stage(), Stage::Review(Route::Layers));
    assert_eq!(import.review().name, "akari");

    // So does a PSD, which only rigging reads; this one is no PSD at all.
    let psd = dir.join("bad.psd");
    std::fs::write(&psd, b"not a psd").unwrap();
    assert_eq!(import.wb().drop_files(vec![psd]).unwrap(), Dropped::Layers);
    import.bench.settle();
    assert_eq!(import.review().name, "bad");
    import.turn_off(&ART);
    import.wb().start_import().unwrap();
    import.bench.settle();
    let TaskState::Failed(problem) = import.task(Task::Rig) else {
        panic!("the rig did not fail");
    };
    assert_eq!(problem.title, "Building the rig did not finish.");
    assert!(problem.said.contains("PSD"), "{}", problem.said);
    assert_eq!(
        import.create().kept.unwrap().1,
        "The layers are kept, so trying again only builds the rig."
    );
    import.wb().import_back();
    assert_eq!(import.stage(), Stage::Review(Route::Layers));
}

#[test]
fn the_guard_holds_an_import_back_until_answered() {
    let mut import = Import::chosen(false);
    import.turn_off(&ART);
    import.wb().set_rig_step(RigStep::TuneHair, false);
    import.wb().start_import().unwrap();
    import.bench.settle();
    import.wb().close_import();
    let first = import.bench.workbench.active().unwrap();
    dirty_mesh(&mut import.bench, first);

    // Opening asks; the answer lets it through to the UI, which resumes.
    import.wb().open_import_at(Route::Layers).unwrap();
    let prompt = import.bench.workbench.prompts().next().unwrap().clone();
    assert!(matches!(
        prompt.kind,
        catchlight_editor_workbench::PromptKind::MeshDraft {
            action: Guarded::Import,
            ..
        }
    ));
    assert!(import.bench.workbench.import_dialog().is_none());
    import.wb().answer(prompt.id, Answer::Discard).unwrap();
    assert_eq!(import.wb().take_resumed(), Some(Guarded::Import));
    import.wb().import_resumed().unwrap();
    import.bench.settle();
    assert_eq!(import.stage(), Stage::Source(Route::Layers));
    let folder = import.dir.path().join("akari");
    import.wb().choose_layers(vec![folder]).unwrap();
    import.bench.settle();

    // Keep editing: nothing starts.
    redirty(&mut import.bench, first);
    import.wb().start_import().unwrap();
    let id = import.bench.workbench.prompts().next().unwrap().id;
    import.wb().answer(id, Answer::KeepEditing).unwrap();
    assert_eq!(import.wb().take_resumed(), None);
    assert!(import.bench.workbench.jobs().is_empty(), "nothing started");

    // Discard, then a change in a new draft while the run goes: the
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
fn a_drawing_is_split_drawn_and_rigged_in_one_run() {
    let mut import = Import::drawn(false);
    assert_eq!(import.stage(), Stage::Review(Route::Drawing));
    let review = import.review();
    assert_eq!(review.name, "portrait");
    assert!(review.picture.is_some() && review.service.is_none());
    assert_eq!(review.plan[0].label, "Split the drawing into layers");
    assert_eq!(review.plan[0].cost.as_deref(), Some("2 requests"));
    assert_eq!(
        review.cost.summary,
        "5 requests to Gemini · about 5 minutes · roughly US$1.20"
    );
    assert_eq!(review.more.model_label, "Gemini image model");
    assert!(review.more.pictures.is_empty());
    assert!(import.wb().set_image_service(ImageService::OpenAi).is_err());
    if !gemini_key_in_environment() {
        let KeyState::Connect(card) = &review.key else {
            panic!("{:?}", review.key);
        };
        assert_eq!(card.title, "Connect Gemini to continue");
        assert_eq!(card.link.1, "https://aistudio.google.com/apikey");
        assert!(!review.create_enabled);
        let refused = import.wb().start_import().unwrap_err();
        assert_eq!(refused.code, ErrorCode::ImageKey);
    }
    import
        .wb()
        .save_image_key("gemini-test-WORKBENCH-SECRET".to_owned());
    import.bench.settle();
    import.turn_off(&[ExpressionArtKind::MouthSheet, ExpressionArtKind::ClosedEyes]);
    import.wb().set_rig_step(RigStep::TuneHair, false);
    assert_eq!(
        import.review().cost.summary,
        "3 requests to Gemini · about 5 minutes · roughly US$1.04"
    );

    import.drawer.hold();
    import.wb().start_import().unwrap();
    let create = import.create();
    let rows: Vec<_> = create
        .rows
        .iter()
        .map(|r| (r.label.as_str(), r.count.as_deref()))
        .collect();
    assert_eq!(
        rows,
        [
            ("Body layers", None),
            ("Face layers", None),
            ("Head turns", Some("1 picture")),
            ("Build the rig", None)
        ]
    );
    assert_eq!(create.status, "About 5 minutes left");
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
    let ready = import.ready();
    assert_eq!(ready.made, ["5 layers"]);
    assert_eq!(
        ready.warning,
        Some("The head turns could not be read, so the head uses standard motion.")
    );
    assert!(ready.picture.is_some());
    assert_eq!(
        ready.save_note,
        "The character is open in a new tab but not saved yet. The split and the pictures \
         were paid for."
    );
    let wb = &import.bench.workbench;
    assert_eq!(wb.tabs()[0].title, "portrait.clm");
    let warned = wb
        .notices()
        .iter()
        .filter(|n| n.level == NoticeLevel::Warning)
        .count();
    assert_eq!(warned, 0, "the ready dialog says it");
}

#[test]
fn a_split_is_kept_when_a_later_step_fails() {
    let mut import = Import::drawn_with_key(true);
    import.turn_off(&[ExpressionArtKind::MouthSheet, ExpressionArtKind::HeadGraph]);
    import.wb().start_import().unwrap();
    import.bench.settle();
    let create = import.create();
    let rows: Vec<_> = create
        .rows
        .iter()
        .map(|r| (r.label.as_str(), r.state))
        .collect();
    assert_eq!(
        rows,
        [
            ("Body layers", RowState::Done),
            ("Face layers", RowState::Done),
            ("Closed eyes", RowState::Failed),
            ("Build the rig", RowState::Waiting)
        ]
    );
    import.wb().import_back();
    let review = import.review();
    assert_eq!(review.plan[0].cost.as_deref(), Some("done"));
    assert_eq!(
        review.cost.summary,
        "1 request to Gemini · about 2 minutes · roughly US$0.08"
    );

    import.turn_off(&[ExpressionArtKind::ClosedEyes]);
    import.wb().start_import().unwrap();
    import.bench.settle();
    assert_eq!(*import.drawer.splits.lock().unwrap(), 1, "split once");
    assert_eq!(import.bench.workbench.tabs().len(), 1);
    import.wb().close_import();

    // Layers chosen after it let the split go.
    let folder = import.dir.path().join("akari");
    import.wb().open_import_at(Route::Layers).unwrap();
    import.wb().choose_layers(vec![folder]).unwrap();
    import.bench.settle();
    let review = import.review();
    assert_eq!(review.name, "akari");
    assert!(review.service.is_some());
    assert!(import.wb().set_image_service(ImageService::OpenAi).is_ok());
}

#[test]
fn a_face_out_of_credit_keeps_the_body_for_the_retry() {
    let mut import = Import::drawn_with_key(false);
    import.turn_off(&ART);
    *import.drawer.refuse_face.lock().unwrap() = Some(ServiceFailure::Credit);
    import.wb().start_import().unwrap();
    import.bench.settle();
    let create = import.create();
    assert_eq!(create.status, "One step did not finish.");
    let TaskState::Failed(problem) = import.task(Task::Face) else {
        panic!("the face did not fail");
    };
    assert_eq!(problem.title, "Your Gemini account is out of credit.");
    assert_eq!(problem.link.unwrap().1, "https://aistudio.google.com/");
    assert_eq!(
        problem.said,
        "Gemini said: “Your prepayment credits are depleted.” (402)"
    );
    assert_eq!(
        create.kept.unwrap().1,
        "The body layers are kept, so trying again starts at the face layers."
    );
    assert!(create.without.is_none());
    assert_eq!(*import.drawer.requests.lock().unwrap(), ["body", "face"]);

    // Hidden, the stop shows in the top bar.
    import.wb().close_import();
    let chip = import.bench.workbench.import_chip().unwrap();
    assert_eq!(chip.text, "Creating portrait stopped");
    import.wb().open_import().unwrap();
    import.wb().import_back();
    let review = import.review();
    assert_eq!(review.plan[0].cost.as_deref(), Some("1 request"));
    assert_eq!(
        review.cost.summary,
        "1 request to Gemini · about 2 minutes · roughly US$0.48"
    );

    import.drawer.requests.lock().unwrap().clear();
    import.drawer.steps.lock().unwrap().clear();
    import.drawer.hold();
    import.wb().start_import().unwrap();
    assert!(matches!(import.task(Task::Body), TaskState::Done { .. }));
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
fn a_refused_key_is_asked_for_again() {
    let mut import = Import::drawn_with_key(false);
    import.turn_off(&ART);
    *import.drawer.refuse_face.lock().unwrap() = Some(ServiceFailure::Key);
    import.wb().start_import().unwrap();
    import.bench.settle();
    let TaskState::Failed(problem) = import.task(Task::Face) else {
        panic!("the face did not fail");
    };
    assert_eq!(problem.title, "Gemini did not accept the key.");
    import.wb().import_back();
    if !gemini_key_in_environment() {
        let KeyState::Connect(card) = import.review().key else {
            panic!("no key asked for");
        };
        assert!(card.refused.is_some());
        assert!(!import.review().create_enabled);
        import
            .wb()
            .save_image_key("gemini-test-ANOTHER-SECRET".to_owned());
        import.bench.settle();
        assert!(matches!(import.review().key, KeyState::Saved { .. }));
    }
}

#[test]
fn another_drawing_forgets_the_kept_body() {
    let mut import = Import::drawn_with_key(false);
    import.turn_off(&ART);
    *import.drawer.refuse_face.lock().unwrap() = Some(ServiceFailure::Credit);
    import.wb().start_import().unwrap();
    import.bench.settle();

    let other = import.dir.path().join("other.png");
    std::fs::write(&other, png(30, 40, [10, 20, 30])).unwrap();
    import.wb().choose_layers(vec![other]).unwrap();
    import.bench.settle();
    assert_eq!(import.stage(), Stage::Review(Route::Drawing));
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
    ) -> Result<Vec<u8>, Refusal> {
        Err(Refusal::new(ErrorCode::BadRequest, "nothing is drawn here"))
    }

    fn split(
        &self,
        _host: &Editor,
        _drawing: &[u8],
        _kept: &mut Option<SplitBody>,
        step: &mut dyn FnMut(SplitStep) -> bool,
    ) -> Result<Option<NamedBytes>, Refusal> {
        assert!(step(SplitStep::Body) && step(SplitStep::Face));
        self.at_face.lock().unwrap().send(()).unwrap();
        self.let_go.lock().unwrap().recv().unwrap();
        Err(Refusal::new(ErrorCode::BadRequest, "stopped by the test"))
    }
}

#[test]
fn a_split_moving_on_and_the_time_passing_redraw_the_dialog() {
    let mut import = Import::drawn_with_key(false);
    let (at_face, reached) = std::sync::mpsc::channel();
    let (release, let_go) = std::sync::mpsc::channel();
    import.wb().set_art_drawer(Arc::new(Pausing {
        at_face: Mutex::new(at_face),
        let_go: Mutex::new(let_go),
    }));
    import.wb().start_import().unwrap();
    let before = import.bench.workbench.changes();
    reached.recv().unwrap();
    assert!(import.wb().pump(), "the step change woke the views");
    assert!(import.bench.workbench.changes() > before);
    assert!(matches!(import.task(Task::Face), TaskState::Running { .. }));
    assert!(matches!(import.task(Task::Body), TaskState::Done { .. }));
    let face = |import: &Import| import.create().rows[1].clone();
    assert_eq!(face(&import).time.as_deref(), Some("0:00"));
    assert_eq!(import.create().status, "About 3 minutes left");

    // The clock moving on is a change once a second.
    let wake = import.bench.workbench.next_wake().unwrap();
    import
        .bench
        .clock
        .advance(std::time::Duration::from_secs(30));
    assert!(wake <= import.bench.workbench.next_wake().unwrap());
    assert!(import.wb().pump(), "a second passed");
    assert!(!import.wb().pump(), "no second passed");
    assert_eq!(face(&import).time.as_deref(), Some("0:30"));
    assert_eq!(import.create().status, "About 3 minutes left");
    import
        .bench
        .clock
        .advance(std::time::Duration::from_secs(150));
    assert_eq!(
        import.create().status,
        "About 2 minutes left",
        "the face is late"
    );

    release.send(()).unwrap();
    import.bench.settle();
    assert!(import.bench.workbench.next_wake().is_none());
    let TaskState::Failed(problem) = import.task(Task::Face) else {
        panic!("the face did not fail");
    };
    assert_eq!(problem.title, "Face layers did not finish.");
    assert_eq!(problem.said, "stopped by the test");
}

#[test]
fn a_split_stopped_before_it_asks_makes_nothing() {
    let mut import = Import::drawn_with_key(false);
    import.drawer.hold();
    import.wb().start_import().unwrap();
    assert!(import.wb().cancel_import());
    import.drawer.release();
    import.bench.settle();
    assert!(import.drawer.steps.lock().unwrap().is_empty());
    assert!(import.drawer.calls.lock().unwrap().is_empty());
    assert_eq!(import.stage(), Stage::Review(Route::Drawing));
    assert!(import.bench.workbench.tabs().is_empty());
    assert!(import.notices().is_empty());
}

#[test]
fn each_service_keeps_its_own_key() {
    let mut import = Import::chosen(false);
    import.wb().set_image_service(ImageService::Gemini).unwrap();
    import
        .wb()
        .save_image_key("gemini-test-WORKBENCH-SECRET".to_owned());
    import.wb().set_image_model("a-gemini-model");
    import.bench.settle();
    let review = import.review();
    assert_eq!(review.more.model.as_deref(), Some("a-gemini-model"));
    assert!(matches!(
        review.key,
        KeyState::Saved { .. } | KeyState::Environment { .. }
    ));
    assert!(
        review.cost.summary.ends_with("roughly US$0.24"),
        "{}",
        review.cost.summary
    );
    import.wb().set_image_service(ImageService::OpenAi).unwrap();
    let review = import.review();
    assert_ne!(review.more.model.as_deref(), Some("a-gemini-model"));
    if !key_in_environment() {
        assert!(matches!(review.key, KeyState::Connect(_)));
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

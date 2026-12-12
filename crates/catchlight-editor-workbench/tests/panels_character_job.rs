#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

//! The character jobs panel through stand-ins for the paid image models: a
//! job per drawing, the files tree, the generation list and what a run
//! pays for, a failed or stopped run keeping what was paid, layers given
//! from a folder, versions and layer sets, rigging into a new tab, and a
//! computer with nowhere to keep characters.
//!
//! No test reaches a real image model, the face landmark weights or the
//! person's own characters: every bench keeps its jobs in a temporary
//! folder and generates through [`Services`].

mod common;

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use catchlight_auto_rig::grid::{Grid, Rgb8, Rgba8};
use catchlight_auto_rig::image_edit::{ImageEditor, LayerSplitter, Reply};
use catchlight_auto_rig::split::LAYERS as SPLIT_LAYERS;
use catchlight_auto_rig::{RigError, ServiceFailure};
use catchlight_editor_protocol::{ErrorCode, ImageService};
use catchlight_editor_server::character_job::{
    CharacterJobs, FileState, Hired, ImageServices, MOUTH_SHEET,
};
use catchlight_editor_server::{Editor, EditorError, ImageModel, NoKeptStore, Unit};
use catchlight_editor_workbench::panels::character_job::{
    CharacterJobId, Content, Dropped, FileRow, FooterAction, GenerateView, JobCard, JobPanelView,
    JobStep, KeyState, LayersView, PastJobsView, PreviewBody, RowState, RunView, ServicePick,
    Target,
};
use catchlight_editor_workbench::{NoticeLevel, Workbench};

use common::Bench;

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
/// canvas scaled by `scale`, by tag.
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

/// See-through's export of the face as a folder of layers with its
/// `info.json`, `mouth` drawn in `mouth`'s colour.
fn export(dir: &Path, name: &str, mouth: [u8; 3]) -> PathBuf {
    let folder = dir.join(name);
    std::fs::create_dir_all(&folder).unwrap();
    let mut listed = Vec::new();
    for (index, (part, colour, covers)) in face_parts(1.0).into_iter().enumerate() {
        let [r, g, b] = if part == "mouth" { mouth } else { colour };
        let image = image::RgbaImage::from_fn(300, 260, |x, y| {
            let alpha = if covers(x as f32, y as f32) { 255 } else { 0 };
            image::Rgba([r, g, b, alpha])
        });
        image.save(folder.join(format!("{part}.png"))).unwrap();
        let depth = 1.0 - index as f32 / 10.0;
        listed.push(format!(
            r#""{part}": {{"xyxy": [0, 0, 300, 260], "depth_median": {depth}}}"#
        ));
    }
    let info = format!(
        r#"{{"parts": {{{}}}, "frame_size": [260, 300]}}"#,
        listed.join(", ")
    );
    std::fs::write(folder.join("info.json"), info).unwrap();
    folder
}

/// Splits as Gemini would, at small sizes: the body's layers as blocks and
/// the face's where the face request expects them. Holds each request while
/// held.
#[derive(Debug, Default)]
struct Splitter {
    calls: AtomicUsize,
    /// The next face request is refused this way.
    refuse_face: Mutex<Option<ServiceFailure>>,
    /// The next face reply is one layer short, so it cannot be used.
    short_face: AtomicBool,
    held: Mutex<bool>,
    let_go: Condvar,
    prompts: Mutex<Vec<String>>,
}

impl Splitter {
    fn wait(&self) {
        drop(
            self.let_go
                .wait_while(self.held.lock().unwrap(), |held| *held)
                .unwrap(),
        );
    }
}

impl LayerSplitter for Splitter {
    fn ask_layers(
        &self,
        pictures: &[&Rgb8],
        prompt: &str,
        size: (usize, usize),
    ) -> catchlight_auto_rig::Result<Reply> {
        let mut layers = self.split(pictures, prompt, size)?;
        if pictures.len() > 1 && self.short_face.swap(false, Ordering::SeqCst) {
            layers.pop();
        }
        Reply::of_layers(&layers)
    }
}

impl Splitter {
    fn split(
        &self,
        pictures: &[&Rgb8],
        prompt: &str,
        _size: (usize, usize),
    ) -> catchlight_auto_rig::Result<Vec<Rgba8>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.prompts.lock().unwrap().push(prompt.to_owned());
        self.wait();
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
        if let Some(failure) = self.refuse_face.lock().unwrap().take() {
            return Err(RigError::Service {
                failure,
                said: "Your prepayment credits are depleted. (status 402)".to_owned(),
            });
        }
        let side = 128;
        let parts = face_parts(side as f32 / 300.0);
        let drawn = |name: &str| parts.iter().find(|(n, _, _)| *n == name);
        Ok((0..SPLIT_LAYERS)
            .map(|layer| {
                let name = match layer {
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
struct Drawer {
    calls: AtomicUsize,
    /// Panics when asked, as a broken service might.
    panics: AtomicBool,
}

impl ImageEditor for Drawer {
    fn ask(
        &self,
        _reference: &Rgb8,
        _prompt: &str,
        (w, h): (usize, usize),
    ) -> catchlight_auto_rig::Result<Reply> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        assert!(
            !self.panics.load(Ordering::SeqCst),
            "the drawing service broke"
        );
        Reply::of_picture(&Rgb8::new(h.min(64), w.min(64), [200, 180, 170]))
    }
}

/// Stand-ins for the paid services, counting what is asked of them.
#[derive(Debug, Default)]
struct Services {
    splitter: Arc<Splitter>,
    drawer: Arc<Drawer>,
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

impl ImageEditor for Shared<Drawer> {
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
            client: Box::new(Shared(self.drawer.clone())),
        })
    }
}

impl Services {
    fn splits(&self) -> usize {
        self.splitter.calls.load(Ordering::SeqCst)
    }

    fn drawings(&self) -> usize {
        self.drawer.calls.load(Ordering::SeqCst)
    }

    fn hold(&self) {
        *self.splitter.held.lock().unwrap() = true;
    }

    fn release(&self) {
        *self.splitter.held.lock().unwrap() = false;
        self.splitter.let_go.notify_all();
    }

    /// Until `count` split requests were made.
    fn asked_to_split(&self, count: usize) {
        for _ in 0..3000 {
            if self.splits() >= count {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("never asked to split {count} times");
    }
}

struct Panel {
    bench: Bench,
    services: Arc<Services>,
    dir: tempfile::TempDir,
}

impl Panel {
    /// A bench keeping its jobs and its keys in a temporary folder, the
    /// panel open.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(catchlight_editor_server::GrantedStorage::new(dir.path()).unwrap());
        let host = Editor::with_storage(storage.clone())
            .with_kept_store(Arc::new(NoKeptStore))
            .with_image_model(Some(ImageModel::in_dir(dir.path().join("settings"))));
        let mut bench = Bench::over(Arc::new(host), storage);
        let services = Arc::new(Services::default());
        let wb = &mut bench.workbench;
        wb.set_character_jobs(Some(CharacterJobs::new(dir.path().join("jobs"))));
        wb.set_image_services(services.clone());
        wb.open_character_jobs();
        bench.settle();
        Self {
            bench,
            services,
            dir,
        }
    }

    /// As [`Self::new`], with both services' keys saved.
    fn keyed() -> Self {
        let mut panel = Self::new();
        let wb = panel.wb();
        wb.save_job_image_key(ImageService::Gemini, "gemini-test-PANEL-SECRET".to_owned());
        wb.save_job_image_key(ImageService::OpenAi, "sk-test-PANEL-SECRET".to_owned());
        panel.bench.settle();
        panel
    }

    const fn wb(&mut self) -> &mut Workbench {
        &mut self.bench.workbench
    }

    fn view(&self) -> JobPanelView {
        self.bench.workbench.job_panel_view().unwrap()
    }

    fn store(&self) -> CharacterJobs {
        CharacterJobs::new(self.dir.path().join("jobs"))
    }

    /// A drawing file of `shade`, written once.
    fn drawing_file(&self, name: &str, shade: u8) -> PathBuf {
        let path = self.dir.path().join(name);
        std::fs::write(&path, drawing(shade)).unwrap();
        path
    }

    /// Pumps until no job but the run goes.
    fn settle_beside_run(&mut self) {
        let deadline = std::time::Instant::now() + common::HUNG;
        loop {
            self.bench.workbench.pump();
            let others = self
                .bench
                .workbench
                .jobs()
                .iter()
                .any(|job| !job.label.starts_with("Generating"));
            if !others {
                return;
            }
            assert!(std::time::Instant::now() < deadline, "jobs hung");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn open_with(&mut self, paths: Vec<PathBuf>) {
        self.wb().open_character_jobs_with(paths).unwrap();
        self.bench.settle();
    }

    fn selected(&self) -> CharacterJobId {
        self.bench.workbench.job_panel().selected().unwrap().clone()
    }

    fn generate_view(&self) -> GenerateView {
        match self.view().assets.body {
            PreviewBody::Generate(view) => *view,
            other => panic!("not generating: {other:?}"),
        }
    }

    fn layers_view(&self) -> LayersView {
        match self.view().assets.body {
            PreviewBody::Layers(view) => *view,
            other => panic!("not the layers: {other:?}"),
        }
    }

    /// The past jobs, browsed and left again when they were not showing.
    fn cards(&mut self) -> Vec<JobCard> {
        if let Some(past) = self.bench.workbench.past_jobs_view() {
            return past.cards;
        }
        self.wb().browse_past_jobs();
        self.settle_beside_run();
        let cards = self.past().cards;
        self.wb().open_character_jobs();
        self.settle_beside_run();
        cards
    }

    fn past(&self) -> PastJobsView {
        self.bench.workbench.past_jobs_view().unwrap()
    }

    fn run(&self) -> RunView {
        self.view().assets.run.unwrap()
    }

    /// Ticks `units` and unticks every other.
    fn only(&mut self, units: &[Unit]) {
        for unit in Unit::ALL {
            self.wb().tick_job_unit(unit, units.contains(&unit));
        }
    }

    fn row(&self, key: &str) -> FileRow {
        self.view()
            .files
            .into_iter()
            .find(|row| row.target.key() == key)
            .unwrap_or_else(|| panic!("no row {key}"))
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

fn key_in_environment(service: ImageService) -> bool {
    std::env::var(service.key_variable()).is_ok_and(|key| !key.trim().is_empty())
}

fn unit_row(
    view: &GenerateView,
    unit: Unit,
) -> &catchlight_editor_workbench::panels::character_job::UnitRow {
    view.rows.iter().find(|row| row.unit == unit).unwrap()
}

#[test]
fn a_drawing_starts_a_job_and_the_same_drawing_opens_it_again() {
    let mut panel = Panel::new();
    let view = panel.view();
    assert_eq!(view.title, "Create a character");
    panel.wb().browse_past_jobs();
    panel.bench.settle();
    let past = panel.past();
    assert!(past.cards.is_empty() && past.empty.is_some());
    panel.wb().close_past_jobs();

    let girl = panel.drawing_file("girl.png", 240);
    panel.open_with(vec![girl.clone()]);
    let first = panel.selected();
    let cards = panel.cards();
    assert_eq!(cards.len(), 1);
    let card = &cards[0];
    assert_eq!((card.name.as_str(), card.note), ("girl", "Ready to split"));
    assert!(card.open);
    let view = panel.view();
    assert_eq!(view.subtitle.as_deref(), Some("girl"));
    assert_eq!(
        panel.bench.workbench.job_panel().target(),
        Some(&Target::Layers)
    );
    let drawn = panel.row("drawing");
    assert_eq!(
        (drawn.state, drawn.badge),
        (FileState::Given, Some("Your file"))
    );
    let folder = panel.row("layers/");
    assert_eq!(folder.folder, Some(true));
    assert_eq!(folder.state, FileState::ReadyToGenerate);
    assert!(folder.selected);
    let head = panel.row("head");
    assert_eq!(head.badge, None, "an empty optional file says only that");
    assert!(head.marks.iter().any(|m| m.text == "optional"));
    let steps = &view.steps;
    assert!(steps[0].current && !steps[1].enabled);
    assert_eq!(
        steps[1].reason.as_deref(),
        Some("Rigging needs layers, mouth shapes and closed eyes.")
    );

    // The same drawing again, under another name: the same job.
    let copy = panel.dir.path().join("copy.png");
    std::fs::copy(&girl, &copy).unwrap();
    panel.wb().new_character_job();
    panel.open_with(vec![copy]);
    assert_eq!(panel.selected(), first);
    assert_eq!(panel.cards().len(), 1);

    let other = panel.drawing_file("boy.png", 200);
    panel.open_with(vec![other]);
    assert_ne!(panel.selected(), first);
    let names: Vec<String> = panel.cards().into_iter().map(|c| c.name).collect();
    assert_eq!(names, ["boy", "girl"], "newest first");

    // The drawing previews as its bytes.
    panel.wb().select_character_job(&first);
    panel.bench.settle();
    panel
        .wb()
        .select_job_file(Target::File("drawing".to_owned()));
    panel.bench.settle();
    let PreviewBody::File(file) = panel.view().assets.body else {
        panic!("not the drawing");
    };
    let Some(Content::Image { picture, save_as }) = file.content else {
        panic!("no picture");
    };
    let drawn = image::load_from_memory(&drawing(240)).unwrap().into_rgba8();
    assert_eq!(
        (picture.width, picture.height, &*picture.rgba),
        (drawn.width(), drawn.height(), drawn.as_raw().as_slice())
    );
    assert_eq!(save_as, ["png"]);
    assert!(file.origin.starts_with("From girl.png"), "{}", file.origin);
    assert_eq!(file.history.len(), 1);
    assert!(file.generate_again.is_none(), "a drawing is only given");
}

#[test]
fn the_generation_list_ticks_what_a_unit_needs_and_asks_for_keys() {
    let mut panel = Panel::new();
    let girl = panel.drawing_file("girl.png", 240);
    panel.open_with(vec![girl]);

    // A new drawing pre-ticks everything it is missing: one click makes
    // the whole character.
    let view = panel.generate_view();
    assert!(view.rows.iter().all(|row| row.ticked && row.enabled));
    assert!(
        view.total.starts_with("5 requests to Gemini"),
        "{}",
        view.total
    );

    // The face alone brings the body.
    panel.only(&[Unit::Face]);
    let view = panel.generate_view();
    let body = unit_row(&view, Unit::Body);
    assert!(body.ticked && !body.enabled);
    assert_eq!(body.locked.as_deref(), Some("Needed by the face layers"));
    assert!(unit_row(&view, Unit::Face).ticked && unit_row(&view, Unit::Face).locked.is_none());
    assert!(!unit_row(&view, Unit::MouthSheet).ticked);
    assert!(
        view.total
            .starts_with("2 requests to Gemini · about 4 minutes"),
        "{}",
        view.total
    );
    assert!(view.total.ends_with("roughly US$0.96"), "{}", view.total);
    if !key_in_environment(ImageService::Gemini) {
        assert_eq!(view.keys.len(), 1);
        assert!(matches!(view.keys[0].state, KeyState::Connect(_)));
        assert!(!view.generate.enabled);
        assert_eq!(
            view.generate.reason.as_deref(),
            Some("Connect Gemini first.")
        );
    }

    // A picture without layers brings the split; the body brings the face.
    panel
        .wb()
        .select_job_file(Target::File(MOUTH_SHEET.to_owned()));
    panel.bench.settle();
    assert!(panel.generate_view().rows.iter().all(|row| row.ticked));
    panel.only(&[Unit::MouthSheet]);
    let view = panel.generate_view();
    assert!(unit_row(&view, Unit::MouthSheet).ticked);
    assert_eq!(
        unit_row(&view, Unit::Face).locked.as_deref(),
        Some("Needed by the mouth shapes")
    );
    assert_eq!(
        view.total,
        "3 requests to Gemini · about 5 minutes · roughly US$1.04"
    );
    panel
        .wb()
        .set_job_unit_service(Unit::MouthSheet, ImageService::OpenAi)
        .unwrap();
    let view = panel.generate_view();
    assert!(
        view.total
            .starts_with("3 requests: 2 to Gemini and 1 to OpenAI"),
        "{}",
        view.total
    );
    panel.wb().tick_job_unit(Unit::Body, true);
    let view = panel.generate_view();
    assert_eq!(
        unit_row(&view, Unit::Face).locked.as_deref(),
        Some("Redone with the body")
    );
    panel.wb().tick_job_unit(Unit::Body, false);
    panel.wb().tick_job_unit(Unit::Face, false);
    assert!(
        unit_row(&panel.generate_view(), Unit::Face).ticked,
        "still brought"
    );

    panel.wb().tick_all_job_units();
    let view = panel.generate_view();
    assert!(view.rows.iter().all(|row| row.ticked));
    assert!(view.total.starts_with("5 requests"), "{}", view.total);
    panel
        .wb()
        .set_job_unit_service(Unit::HeadGraph, ImageService::Gemini)
        .unwrap();
    assert!(
        panel
            .wb()
            .set_job_unit_service(Unit::Face, ImageService::OpenAi)
            .is_err()
    );

    panel
        .wb()
        .save_job_image_key(ImageService::Gemini, "gemini-test-PANEL-SECRET".to_owned());
    panel
        .wb()
        .save_job_image_key(ImageService::OpenAi, "sk-test-PANEL-SECRET".to_owned());
    panel.bench.settle();
    let view = panel.generate_view();
    assert!(view.generate.enabled, "{:?}", view.generate);
    assert!(!format!("{view:?}").contains("PANEL-SECRET"));
    assert_eq!(panel.services.splits() + panel.services.drawings(), 0);
}

#[test]
fn a_failed_face_keeps_the_paid_body_and_trying_again_pays_only_the_face() {
    let mut panel = Panel::keyed();
    *panel.services.splitter.refuse_face.lock().unwrap() = Some(ServiceFailure::Credit);
    let girl = panel.drawing_file("girl.png", 240);
    panel.open_with(vec![girl]);
    panel.only(&[Unit::Face]);
    panel.wb().generate().unwrap();
    panel.bench.settle();

    let run = panel.run();
    let states: Vec<_> = run.rows.iter().map(|r| (r.unit, r.state)).collect();
    assert_eq!(
        states,
        [(Unit::Body, RowState::Done), (Unit::Face, RowState::Failed)]
    );
    let problem = run.rows[1].problem.clone().unwrap();
    assert_eq!(problem.title, "Your Gemini account is out of credit.");
    assert_eq!(problem.code, ErrorCode::ImageCredit);
    assert!(problem.link.is_some());
    assert_eq!(
        run.kept.unwrap().1,
        "The body layers are kept, so trying again starts at the face layers."
    );
    assert!(
        panel
            .row("layers/")
            .marks
            .iter()
            .any(|m| m.text == "failed")
    );
    assert_eq!(panel.services.splits(), 2);

    // The body is kept, so the face alone is asked for.
    let view = panel.generate_view();
    assert!(!unit_row(&view, Unit::Body).ticked);
    assert!(
        view.total.starts_with("1 request to Gemini"),
        "{}",
        view.total
    );
    panel.wb().generate().unwrap();
    panel.bench.settle();
    assert_eq!(panel.services.splits(), 3, "only the face is asked for");
    let states: Vec<_> = panel.run().rows.iter().map(|r| (r.unit, r.state)).collect();
    assert_eq!(states, [(Unit::Face, RowState::Done)]);
    let layers = panel.layers_view();
    assert_eq!(layers.sets.len(), 1);
    assert!(
        layers
            .origin
            .starts_with("Generated by Gemini (splitting-model)")
    );
    assert_eq!(panel.row("layers/").state, FileState::Generated);
    assert_eq!(panel.cards()[0].note, "Layers ready");
    panel.wb().dismiss_job_run();
    assert!(panel.view().assets.run.is_none());

    // Pictures are drawn from the layers, with the service chosen.
    panel
        .wb()
        .select_job_file(Target::File("closed_eyes".to_owned()));
    panel.bench.settle();
    let view = panel.generate_view();
    let ticked: Vec<Unit> = view
        .rows
        .iter()
        .filter(|r| r.ticked)
        .map(|r| r.unit)
        .collect();
    assert_eq!(
        ticked,
        [Unit::MouthSheet, Unit::ClosedEyes, Unit::HeadGraph],
        "every missing picture"
    );
    panel.only(&[Unit::ClosedEyes]);
    panel.wb().generate().unwrap();
    panel.bench.settle();
    assert_eq!((panel.services.splits(), panel.services.drawings()), (3, 1));
    assert_eq!(
        *panel.services.asked.lock().unwrap(),
        [ImageService::Gemini],
        "with both keys, Gemini draws too"
    );
    let PreviewBody::File(file) = panel.view().assets.body else {
        panic!("not the picture");
    };
    assert!(
        file.origin
            .starts_with("Generated by Gemini (drawing-model)"),
        "{}",
        file.origin
    );
    assert!(file.generate_again.is_some());
    panel.wb().generate_again();
    assert!(panel.generate_view().back.is_some());
    panel.wb().back_from_generate();
    assert!(matches!(panel.view().assets.body, PreviewBody::File(_)));
}

#[test]
fn one_run_goes_at_a_time_and_a_stop_keeps_what_was_paid() {
    let mut panel = Panel::keyed();
    let girl = panel.drawing_file("girl.png", 240);
    panel.open_with(vec![girl]);
    let first = panel.selected();
    let boy = panel.drawing_file("boy.png", 200);
    panel.open_with(vec![boy]);
    let second = panel.selected();

    panel.wb().select_character_job(&first);
    panel.bench.settle();
    panel.services.hold();
    panel.only(&[Unit::Face]);
    panel.wb().generate().unwrap();
    panel.services.asked_to_split(1);
    panel.settle_beside_run();
    let view = panel.view();
    assert_eq!(view.close, "Hide");
    let run = panel.run();
    assert_eq!(run.rows[0].state, RowState::Running);
    assert!(
        run.rows[0]
            .detail
            .as_deref()
            .unwrap()
            .starts_with("Gemini is drawing")
    );
    assert!(
        panel
            .row("layers/")
            .marks
            .iter()
            .any(|m| m.text == "generating")
    );
    assert_eq!(
        panel.row("layers/").badge,
        None,
        "generating, not also what it was"
    );
    assert!(panel.cards().iter().any(|c| c.running.is_some()));

    // The other job is browsable, and its Generate waits.
    panel.wb().select_character_job(&second);
    panel.settle_beside_run();
    let view = panel.generate_view();
    assert!(!view.generate.enabled);
    assert_eq!(
        view.generate.reason.as_deref(),
        Some("girl is generating; one character generates at a time.")
    );
    assert!(panel.wb().generate().is_err());

    // Hidden, a chip stands for the run.
    panel.wb().close_character_jobs();
    let chip = panel.bench.workbench.job_chip().unwrap();
    assert!(
        chip.text.starts_with("Generating girl · Body layers"),
        "{}",
        chip.text
    );
    // The run goes on under the past jobs, and the chip opens its job.
    panel.wb().open_past_jobs();
    panel.settle_beside_run();
    assert!(panel.bench.workbench.job_chip().is_some());
    assert!(
        panel
            .past()
            .cards
            .iter()
            .any(|c| c.running == Some("Generating…"))
    );
    panel.wb().open_character_jobs();
    assert_eq!(panel.selected(), first, "the chip opens the running job");
    panel.wb().close_character_jobs();
    assert!(panel.wb().stop_generating());
    panel.services.release();
    panel.bench.settle();
    assert!(panel.bench.workbench.job_chip().is_none());
    assert_eq!(
        panel.notices().last().unwrap(),
        &(NoticeLevel::Info, "Generating for girl is done.".to_owned())
    );
    assert_eq!(panel.services.splits(), 1, "stopped before the face");

    panel.wb().open_character_jobs();
    panel.wb().select_character_job(&first);
    panel.bench.settle();
    let run = panel.run();
    let states: Vec<_> = run.rows.iter().map(|r| r.state).collect();
    assert_eq!(states, [RowState::Done, RowState::Stopped]);
    assert_eq!(run.kept.unwrap().1, "Finished steps are kept.");
    assert!(panel.store().open(&first).unwrap().has_usable_body());
}

#[test]
fn layers_from_a_folder_start_a_job_whose_files_and_sets_switch() {
    let mut panel = Panel::new();
    let folder = export(panel.dir.path(), "akari", [70, 30, 30]);
    let sheet = panel.dir.path().join("akari").join("mouth-sheet.png");
    std::fs::write(&sheet, drawing(90)).unwrap();
    panel.open_with(vec![folder]);
    let id = panel.selected();
    let cards = panel.cards();
    assert_eq!(cards[0].name, "akari");
    assert_eq!(cards[0].note, "Layers ready");
    let layers = cards[0].layers.clone().unwrap();
    assert!(layers.ends_with(" layers · mouth"), "{layers}");
    assert_eq!(
        panel.row("mouth_sheet").state,
        FileState::Given,
        "found beside"
    );
    assert_eq!(
        panel.row("layers/").folder,
        Some(false),
        "a long list waits"
    );
    panel.wb().toggle_job_folder();
    let view = panel.view();
    assert_eq!(panel.row("layers/info").depth, 1);
    let layers: Vec<String> = view
        .files
        .iter()
        .filter(|row| row.depth == 1)
        .map(|row| row.label.clone())
        .collect();
    assert_eq!(
        layers,
        ["Info", "face", "eyewhite", "irides", "eyelash", "mouth"]
    );
    assert_eq!(
        panel.bench.workbench.job_panel().target(),
        Some(&Target::File("closed_eyes".to_owned()))
    );
    panel.wb().toggle_job_folder();
    assert_eq!(
        panel.view().files.iter().filter(|r| r.depth == 1).count(),
        0
    );
    panel.wb().toggle_job_folder();

    // A layer of the wrong size is refused in the store's own words.
    let wrong = panel.dir.path().join("wrong.png");
    std::fs::write(
        &wrong,
        png(&image::RgbaImage::from_pixel(
            7,
            7,
            image::Rgba([9, 9, 9, 255]),
        )),
    )
    .unwrap();
    let mouth = Target::File("layers/mouth".to_owned());
    panel.wb().select_job_file(mouth.clone());
    panel
        .wb()
        .give_job_files(mouth.clone(), vec![wrong])
        .unwrap();
    panel.bench.settle();
    let error = panel.view().error.unwrap();
    assert!(
        error.contains("300×260") && error.contains("7×7"),
        "{error}"
    );

    // A canvas-sized one is a new version; the first comes back.
    let moved = panel.dir.path().join("mouth.png");
    std::fs::write(
        &moved,
        png(&image::RgbaImage::from_fn(300, 260, |x, y| {
            let on = (140..160).contains(&x) && (170..180).contains(&y);
            image::Rgba([90, 20, 20, if on { 255 } else { 0 }])
        })),
    )
    .unwrap();
    panel.wb().give_job_files(mouth, vec![moved]).unwrap();
    panel.bench.settle();
    assert!(panel.view().error.is_none());
    let PreviewBody::File(file) = panel.view().assets.body else {
        panic!("not the layer");
    };
    assert_eq!(file.history.len(), 2);
    assert!(file.history[0].current && file.history[0].label.starts_with("From mouth.png"));
    assert_eq!(file.save.file_name, "mouth.png");
    let first = file.history[1].version;
    let Some(Content::Image { picture: newer, .. }) = file.content.clone() else {
        panic!("no bytes");
    };
    panel.wb().view_job_version(Some(first));
    panel.bench.settle();
    let PreviewBody::File(file) = panel.view().assets.body else {
        panic!("not the layer");
    };
    assert!(file.history[1].shown && !file.history[1].current);
    let Some(Content::Image { picture: older, .. }) = file.content else {
        panic!("no bytes");
    };
    assert_ne!(older.rgba, newer.rgba, "the older version shows");
    let shown = file.use_shown.unwrap();
    assert_eq!((shown.id, shown.label), (first, "Use this version"));
    panel.wb().use_job_version("layers/mouth", first).unwrap();
    panel.bench.settle();
    let PreviewBody::File(file) = panel.view().assets.body else {
        panic!("not the layer");
    };
    assert!(file.history[1].current);

    // A save of a layer is as large as its canvas.
    let saved = panel.dir.path().join("saved.png");
    panel
        .wb()
        .save_job_file_copy("layers/mouth", saved.clone())
        .unwrap();
    panel.bench.settle();
    assert_eq!(image::open(&saved).unwrap().width(), 300);

    // Other layers make another set; the first is used again.
    let other = export(panel.dir.path(), "akari-red", [200, 30, 30]);
    panel.wb().select_job_file(Target::Layers);
    panel
        .wb()
        .give_job_files(Target::Layers, vec![other])
        .unwrap();
    panel.bench.settle();
    assert_eq!(panel.selected(), id, "the same job");
    let layers = panel.layers_view();
    assert_eq!(layers.sets.len(), 2);
    assert!(layers.sets[0].current && layers.sets[0].label.starts_with("From akari-red"));
    assert!(
        layers.summary.starts_with("5 layers · 300×260"),
        "{}",
        layers.summary
    );
    let older = layers.sets[1].set;
    panel.wb().use_job_layer_set(older).unwrap();
    panel.bench.settle();
    assert!(panel.layers_view().sets[1].current);
}

#[test]
fn rigging_needs_the_required_files_checks_tuning_and_opens_a_tab() {
    let mut panel = Panel::new();
    let folder = export(panel.dir.path(), "akari", [70, 30, 30]);
    panel.open_with(vec![folder]);
    let id = panel.selected();
    let rig = panel.view().rig;
    assert!(!rig.enabled && !rig.create.enabled);
    assert_eq!(
        rig.reason.as_deref(),
        Some("Rigging needs mouth shapes and closed eyes.")
    );
    assert_eq!(rig.steps.len(), 4);
    assert!(rig.steps.iter().all(|step| step.on));

    // Lan's pictures, as the rig reads real ones; an LFS fixture.
    let lan = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/characters/lan");
    for (key, file) in [
        ("mouth_sheet", "mouth-sheet.png"),
        ("closed_eyes", "closed-eyes.png"),
    ] {
        panel
            .wb()
            .give_job_files(Target::File(key.to_owned()), vec![lan.join(file)])
            .unwrap();
        panel.bench.settle();
    }
    assert!(panel.view().steps[1].enabled);
    panel.wb().next_job_step().unwrap();
    assert_eq!(panel.view().step, JobStep::Rig);

    panel.wb().show_job_tuning(true);
    panel.wb().set_job_tuning_filter("iris");
    let tuning = panel.view().rig.tuning;
    assert!(tuning.rows.iter().any(|row| row.key == "gaze_x"));
    let gaze = tuning.rows.iter().find(|row| row.key == "gaze_x").unwrap();
    assert_eq!(
        (
            gaze.default.as_str(),
            gaze.range.as_deref().unwrap_or_default()
        ),
        ("0.6", "0 to 1")
    );
    assert_eq!(gaze.limits, "default 0.6 · 0 to 1");
    let open = tuning.rows.iter().find(|row| row.range.is_none()).unwrap();
    assert_eq!(
        open.limits,
        format!("default {}", open.default),
        "no range, no words for it"
    );
    panel.wb().set_job_tuning("gaze_x", "lots");
    let rig = panel.view().rig;
    assert!(!rig.create.enabled);
    assert!(rig.tuning.rows.iter().any(|row| row.invalid.is_some()));
    panel.wb().set_job_tuning("gaze_x", "3");
    let reason = panel.view().rig.create.reason.unwrap();
    assert!(reason.contains("outside"), "{reason}");
    panel.wb().set_job_tuning("gaze_x", "0.3");
    panel.wb().set_job_rig_step(
        catchlight_editor_workbench::panels::character_job::RigStep::TuneHair,
        false,
    );
    panel.bench.settle();
    let rig = panel.view().rig;
    assert_eq!(rig.tuning.changed.as_deref(), Some("1 changed"));
    assert!(rig.create.enabled, "{:?}", rig.create);
    let kept = panel.store().open(&id).unwrap();
    assert_eq!(kept.rig_settings().tuning, [("gaze_x".to_owned(), 0.3)]);
    assert!(!kept.rig_settings().options.tune_hair);

    panel.wb().set_rig_name("Akari Two");
    panel.wb().create_character().unwrap();
    assert_eq!(panel.view().rig.status.as_deref(), Some("Rigging…"));
    panel.bench.settle();
    let wb = &panel.bench.workbench;
    assert!(wb.job_panel_view().is_none(), "the panel closes");
    assert_eq!(wb.tabs().len(), 1);
    assert_eq!(wb.active(), Some(wb.tabs()[0].session));
    let ready = panel.notices().last().unwrap().1.clone();
    assert!(
        ready.starts_with("Akari Two is open in a new tab"),
        "{ready}"
    );
    assert!(ready.contains("Params"), "{ready}");
    let kept = panel.store().open(&id).unwrap();
    assert_eq!(kept.name(), "Akari Two");
    assert!(kept.rigged().is_some());

    // Reopened, the job says it was just rigged.
    panel.wb().open_character_jobs();
    panel.bench.settle();
    assert_eq!(panel.selected(), id);
    let card = panel.cards().into_iter().find(|card| card.open).unwrap();
    assert!(card.detail.starts_with("Rigged · "), "{}", card.detail);
    let view = panel.view();
    assert_eq!(view.step, JobStep::Rig);
    assert!(
        view.footer
            .status
            .as_deref()
            .is_some_and(|status| status.starts_with("Rigged ")),
        "{:?}",
        view.footer.status
    );

    assert_eq!(view.rig.create.label, "Create character again");

    // Again: another tab.
    panel.wb().create_character().unwrap();
    panel.bench.settle();
    assert_eq!(panel.bench.workbench.tabs().len(), 2);
    assert_eq!(panel.services.splits() + panel.services.drawings(), 0);
}

#[test]
fn deleting_a_job_asks_first() {
    let mut panel = Panel::new();
    let girl = panel.drawing_file("girl.png", 240);
    panel.open_with(vec![girl]);
    let id = panel.selected();
    panel.wb().delete_character_job(&id).unwrap();
    let confirm = panel.view().confirm.unwrap();
    assert_eq!(confirm.title, "Delete girl?");
    assert!(confirm.warning.is_none(), "nothing was paid for");
    panel.wb().cancel_character_job_delete();
    assert!(panel.view().confirm.is_none());
    assert!(panel.store().open(&id).is_ok());

    panel.wb().delete_character_job(&id).unwrap();
    panel.wb().confirm_character_job_delete().unwrap();
    panel.bench.settle();
    assert!(matches!(panel.view().assets.body, PreviewBody::Empty(_)));
    assert!(panel.cards().is_empty());
    assert!(panel.store().list().is_empty());
}

#[test]
fn a_new_character_is_kept_once_it_holds_a_file() {
    let mut panel = Panel::new();
    panel.wb().new_character_job();
    let view = panel.view();
    assert_eq!(view.subtitle.as_deref(), Some("New character"));
    assert!(!view.footer.primary().is_some_and(|b| b.button.enabled));
    let PreviewBody::Drop(drop) = view.assets.body else {
        panic!("not a drop target");
    };
    assert_eq!(drop.title, "Drop your character drawing here");
    assert_eq!(drop.choose[0].label, "Choose a file…");
    assert!(panel.store().list().is_empty(), "nothing kept yet");

    let girl = panel.drawing_file("girl.png", 240);
    panel
        .wb()
        .give_job_files(Target::File("drawing".to_owned()), vec![girl])
        .unwrap();
    panel.bench.settle();
    assert_eq!(panel.store().list().len(), 1);
    assert_eq!(panel.cards()[0].name, "girl");

    let id = panel.selected();
    panel.wb().rename_character_job(&id, "Mira").unwrap();
    panel.bench.settle();
    assert_eq!(panel.cards()[0].name, "Mira");
    assert_eq!(panel.view().subtitle.as_deref(), Some("Mira"));
}

#[test]
fn with_nowhere_to_keep_characters_nothing_is_offered() {
    let mut panel = Panel::new();
    panel.wb().set_character_jobs(None);
    panel.wb().open_character_jobs();
    let view = panel.view();
    assert!(view.no_store.unwrap().contains("CATCHLIGHT_STATE_DIR"));
    assert!(view.footer.buttons.iter().all(|b| !b.button.enabled));
    panel.wb().browse_past_jobs();
    let past = panel.past();
    assert!(!past.new.enabled && past.no_store.is_some());
    panel.wb().open_character_jobs();
    let view = panel.view();
    assert!(matches!(view.assets.body, PreviewBody::Empty(_)));
    let girl = panel.drawing_file("girl.png", 240);
    assert!(panel.wb().open_character_jobs_with(vec![girl]).is_err());
    panel.bench.settle();
    assert!(panel.store().list().is_empty());
}

#[test]
fn drops_open_the_panel_on_their_job() {
    let mut panel = Panel::new();
    panel.wb().close_character_jobs();
    let girl = panel.drawing_file("girl.png", 240);
    let dropped = panel.wb().drop_files(vec![girl]).unwrap();
    assert_eq!(dropped, Dropped::Drawing);
    panel.bench.settle();
    assert_eq!(panel.cards()[0].name, "girl");

    // While the panel shows, a drop goes to its selected file.
    let mouth = panel.drawing_file("mouth.png", 64);
    panel
        .wb()
        .select_job_file(Target::File(MOUTH_SHEET.to_owned()));
    let dropped = panel.wb().drop_files(vec![mouth]).unwrap();
    assert_eq!(dropped, Dropped::Panel);
    panel.bench.settle();
    assert_eq!(panel.row(MOUTH_SHEET).badge, Some("Your file"));

    panel.wb().close_character_jobs();
    let folder = export(panel.dir.path(), "akari", [70, 30, 30]);
    let dropped = panel.wb().drop_files(vec![folder]).unwrap();
    assert_eq!(dropped, Dropped::Layers);
    panel.bench.settle();
    assert_eq!(panel.cards()[0].name, "akari");

    // Two pictures with no model open are refused; a model opens, even
    // beside artwork, and artwork then goes back to the caller.
    panel.wb().close_character_jobs();
    let arm = panel.drawing_file("arm.png", 9);
    let leg = panel.drawing_file("leg.png", 9);
    assert!(panel.wb().drop_files(vec![arm.clone(), leg]).is_err());
    assert_eq!(
        panel.notices().last().unwrap().1,
        "Create a model first, then drop your artwork here."
    );
    let model = panel.dir.path().join("Hero.CLM");
    common::model_file(&model);
    let dropped = panel.wb().drop_files(vec![arm.clone(), model]).unwrap();
    assert!(matches!(dropped, Dropped::Model(Some(_))));
    panel.bench.settle();
    assert_eq!(panel.bench.workbench.tabs().len(), 1);
    let dropped = panel.wb().drop_files(vec![arm.clone()]).unwrap();
    assert_eq!(dropped, Dropped::Artwork(vec![arm]));
}

#[test]
fn files_dropped_with_no_dialog_open_go_where_they_belong() {
    let mut panel = Panel::new();
    let closed = |panel: &mut Panel| {
        panel.wb().close_character_jobs();
        let jobs = panel.bench.workbench.job_panel();
        assert!(!jobs.is_open() && !jobs.is_past_open());
    };
    closed(&mut panel);

    let girl = panel.drawing_file("girl.png", 240);
    assert_eq!(panel.wb().drop_files(vec![girl]), Ok(Dropped::Drawing));
    panel.bench.settle();
    assert!(panel.bench.workbench.job_panel().is_open());
    let first = panel.selected();
    assert_eq!(panel.view().subtitle.as_deref(), Some("girl"));

    // The same drawing under another name opens its job again.
    closed(&mut panel);
    let again = panel.drawing_file("girl again.png", 240);
    assert_eq!(panel.wb().drop_files(vec![again]), Ok(Dropped::Drawing));
    panel.bench.settle();
    assert!(panel.bench.workbench.job_panel().is_open());
    assert_eq!(panel.selected(), first);
    assert_eq!(panel.store().list().len(), 1);

    closed(&mut panel);
    let folder = export(panel.dir.path(), "akari", [70, 30, 30]);
    assert_eq!(panel.wb().drop_files(vec![folder]), Ok(Dropped::Layers));
    panel.bench.settle();
    assert!(panel.bench.workbench.job_panel().is_open());
    assert_eq!(panel.view().subtitle.as_deref(), Some("akari"));

    // A PSD goes to the wizard to be read, which says when it cannot be.
    closed(&mut panel);
    let psd = panel.dir.path().join("Hero.PSD");
    std::fs::write(&psd, b"not a psd").unwrap();
    assert_eq!(panel.wb().drop_files(vec![psd]), Ok(Dropped::Layers));
    panel.bench.settle();
    assert!(panel.bench.workbench.job_panel().is_open());
    assert!(panel.view().error.is_some());

    closed(&mut panel);
    let notes = panel.dir.path().join("notes.txt");
    std::fs::write(&notes, "hello").unwrap();
    let before = panel.notices().len();
    assert!(panel.wb().drop_files(vec![notes.clone()]).is_err());
    assert!(!panel.bench.workbench.job_panel().is_open());
    assert_eq!(
        panel.notices()[before..],
        [(
            NoticeLevel::Error,
            "Catchlight opens a .clp project, a .clm model, a character job's .zip file, a \
             drawing (PNG, JPG or WebP), a See-through PSD or a folder of layers."
                .to_owned()
        )]
    );

    let model = panel.dir.path().join("hero.clm");
    common::model_file(&model);
    assert!(matches!(
        panel.wb().drop_files(vec![model]),
        Ok(Dropped::Model(_))
    ));
    panel.bench.settle();
    assert_eq!(panel.bench.workbench.tabs().len(), 1);
    assert!(!panel.bench.workbench.job_panel().is_open());

    // With a model open, anything else is the artwork import's to take.
    assert_eq!(
        panel.wb().drop_files(vec![notes.clone()]),
        Ok(Dropped::Artwork(vec![notes]))
    );
}

#[test]
fn the_file_menu_opens_a_new_character_on_its_drawing_or_layers() {
    use catchlight_editor_workbench::chrome::WindowAction;
    let mut panel = Panel::new();
    panel.wb().close_character_jobs();
    panel
        .wb()
        .window_action(WindowAction::ImportLayers)
        .unwrap();
    let PreviewBody::Drop(drop) = panel.view().assets.body else {
        panic!("not a drop target");
    };
    assert_eq!(drop.target, Target::Layers);
    assert_eq!(drop.choose.len(), 2);
    panel
        .wb()
        .window_action(WindowAction::NewFromDrawing)
        .unwrap();
    let PreviewBody::Drop(drop) = panel.view().assets.body else {
        panic!("not a drop target");
    };
    assert_eq!(drop.target, Target::File("drawing".to_owned()));
}

#[test]
fn pictures_are_drawn_by_gemini_unless_only_openai_has_a_key() {
    let mut panel = Panel::new();
    let folder = export(panel.dir.path(), "akari", [70, 30, 30]);
    panel.open_with(vec![folder]);
    let service = |panel: &Panel| match &unit_row(&panel.generate_view(), Unit::ClosedEyes).service
    {
        ServicePick::Choice { chosen, .. } => *chosen,
        other => panic!("{other:?}"),
    };
    if !key_in_environment(ImageService::Gemini) && !key_in_environment(ImageService::OpenAi) {
        assert_eq!(service(&panel), ImageService::Gemini);
        panel
            .wb()
            .save_job_image_key(ImageService::OpenAi, "sk-test-PANEL-SECRET".to_owned());
        panel.bench.settle();
        assert_eq!(service(&panel), ImageService::OpenAi);
        panel
            .wb()
            .save_job_image_key(ImageService::Gemini, "gemini-test-PANEL-SECRET".to_owned());
        panel.bench.settle();
        assert_eq!(service(&panel), ImageService::Gemini);
    }
    panel
        .wb()
        .set_job_unit_service(Unit::ClosedEyes, ImageService::OpenAi)
        .unwrap();
    assert_eq!(
        service(&panel),
        ImageService::OpenAi,
        "the person's choice stays"
    );
}

#[test]
fn a_service_that_panics_ends_the_run_with_the_failure_shown() {
    let mut panel = Panel::keyed();
    let folder = export(panel.dir.path(), "akari", [70, 30, 30]);
    panel.open_with(vec![folder]);
    panel
        .wb()
        .select_job_file(Target::File("closed_eyes".to_owned()));
    panel.bench.settle();
    panel.only(&[Unit::ClosedEyes]);
    panel.services.drawer.panics.store(true, Ordering::SeqCst);
    panel.wb().generate().unwrap();
    panel.bench.settle();

    let view = panel.view();
    let error = view.error.clone().unwrap_or_default();
    assert!(error.contains("stopped unexpectedly"), "{error}");
    assert!(!panel.bench.workbench.job_panel().is_running());
    assert_eq!(view.footer.close, Some("Close"));
    panel.services.drawer.panics.store(false, Ordering::SeqCst);
    assert!(
        panel.generate_view().generate.enabled,
        "Generate works again"
    );
}

#[test]
fn generate_waits_while_the_job_is_read_or_checked() {
    let mut panel = Panel::keyed();
    let girl = panel.drawing_file("girl.png", 240);
    panel.open_with(vec![girl]);
    assert!(panel.generate_view().generate.enabled);
    panel.wb().reload_jobs();
    let generate = panel.generate_view().generate;
    assert!(!generate.enabled);
    assert_eq!(
        generate.reason.as_deref(),
        Some("Checking what can be generated…")
    );
    assert!(panel.wb().generate().is_err(), "nothing unseen runs");
    panel.bench.settle();
    assert!(panel.generate_view().generate.enabled);
}

#[test]
fn a_kept_reply_that_could_not_be_used_shows_on_its_row() {
    let mut panel = Panel::keyed();
    panel
        .services
        .splitter
        .short_face
        .store(true, Ordering::SeqCst);
    let girl = panel.drawing_file("girl.png", 240);
    panel.open_with(vec![girl]);
    panel.only(&[Unit::Face]);
    panel.wb().generate().unwrap();
    panel.bench.settle();

    let run = panel.run();
    let face = run.rows.iter().find(|row| row.unit == Unit::Face).unwrap();
    assert_eq!(face.state, RowState::Failed);
    let said = &face.problem.as_ref().unwrap().said;
    assert!(
        said.starts_with("The reply is kept, but it could not be used:"),
        "{said}"
    );
    let view = panel.generate_view();
    let kept = unit_row(&view, Unit::Face).kept.clone().unwrap();
    assert!(
        kept.starts_with("The reply is kept, but it could not be used:"),
        "{kept}"
    );
    assert!(unit_row(&panel.generate_view(), Unit::Body).kept.is_none());
    let delete = panel.selected();
    panel.wb().delete_character_job(&delete).unwrap();
    assert!(
        panel.view().confirm.unwrap().warning.is_some(),
        "it was paid for"
    );
}

#[test]
fn the_total_is_the_store_plan_and_a_changed_plan_is_not_run() {
    let mut panel = Panel::keyed();
    let girl = panel.drawing_file("girl.png", 240);
    panel.open_with(vec![girl]);
    let id = panel.selected();
    panel.wb().delete_character_job(&id).unwrap();
    assert!(
        panel.view().confirm.unwrap().warning.is_none(),
        "nothing paid"
    );
    panel.wb().cancel_character_job_delete();
    panel.only(&[Unit::Face]);
    panel.wb().generate().unwrap();
    panel.bench.settle();
    assert_eq!(panel.services.splits(), 2);

    // As if the editor stopped between keeping the face and putting the
    // layers together.
    let record = panel
        .dir
        .path()
        .join("jobs")
        .join(id.to_string())
        .join("job.json");
    let mut json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
    json["sets"] = serde_json::json!([]);
    json["current_set"] = serde_json::Value::Null;
    std::fs::write(&record, serde_json::to_vec(&json).unwrap()).unwrap();
    panel.wb().reload_jobs();
    panel.bench.settle();
    panel.wb().dismiss_job_run();
    panel.wb().select_job_file(Target::Layers);
    panel.bench.settle();
    panel.only(&[Unit::Face]);

    let view = panel.generate_view();
    assert_eq!(
        unit_row(&view, Unit::Face).requests.as_deref(),
        Some("free")
    );
    assert!(view.total.starts_with("No paid requests"), "{}", view.total);
    assert!(view.keys.is_empty(), "a free run needs no key");

    // Behind the panel's back the kept face turns out unusable: the shown
    // run would now pay, so it is refused before asking for anything.
    let responses = json["responses"].as_array_mut().unwrap();
    responses.last_mut().unwrap()["unusable"] = serde_json::json!("it has no face");
    std::fs::write(&record, serde_json::to_vec(&json).unwrap()).unwrap();
    panel.wb().generate().unwrap();
    panel.bench.settle();
    assert_eq!(panel.services.splits(), 2, "nothing is asked for");
    let view = panel.view();
    assert!(
        view.error
            .as_deref()
            .is_some_and(|error| error.starts_with("This character changed")),
        "{:?}",
        view.error
    );
    assert!(view.assets.run.is_none());
    let view = panel.generate_view();
    assert!(
        view.total.starts_with("1 request to Gemini"),
        "{}",
        view.total
    );
    assert!(unit_row(&view, Unit::Face).kept.is_some());
}

#[test]
fn a_job_that_cannot_be_read_is_listed_to_delete() {
    let mut panel = Panel::new();
    let girl = panel.drawing_file("girl.png", 240);
    panel.open_with(vec![girl]);
    let id = panel.selected();
    let broken = panel.dir.path().join("jobs").join(id.to_string());
    std::fs::write(broken.join("job.json"), b"{ not json").unwrap();
    panel.wb().reload_jobs();
    panel.bench.settle();
    panel.wb().browse_past_jobs();
    panel.bench.settle();
    let card = |panel: &Panel| {
        panel
            .past()
            .cards
            .into_iter()
            .find(|card| card.note == "Cannot be read")
            .unwrap()
    };
    let shown = card(&panel);
    assert!(shown.dim && shown.rename.is_none() && shown.delete.enabled);
    assert_eq!(shown.detail, "Its record is damaged.");
    assert_eq!(shown.job, id);
    let unreadable = shown.unreadable.unwrap();
    assert!(!unreadable.expanded);
    panel.wb().toggle_past_job_details(&id);
    let unreadable = card(&panel).unreadable.unwrap();
    assert!(unreadable.expanded && unreadable.toggle == "Hide details");
    assert!(unreadable.folder.contains(&id.to_string()));
    assert!(
        unreadable.detail.contains("line 1"),
        "{}",
        unreadable.detail
    );
    panel.wb().open_character_jobs();

    // A job that breaks while it shows says why and offers nothing but
    // deleting it.
    let view = panel.view();
    let PreviewBody::Unreadable(shown) = &view.assets.body else {
        panic!("not the reason: {:?}", view.assets.body);
    };
    assert_eq!(shown.reason, "Its record is damaged.");
    assert!(shown.folder.contains(&id.to_string()));
    assert!(
        shown.detail.contains("line 1"),
        "the parser's words: {}",
        shown.detail
    );
    assert_eq!(shown.job, id);
    assert!(shown.delete.enabled, "deleting it is offered beside why");
    assert!(view.files.is_empty());
    assert!(!view.steps[1].enabled);
    assert!(view.footer.primary().is_none());
    panel.wb().delete_character_job(&id).unwrap();
    let confirm = panel.view().confirm.unwrap();
    assert_eq!(confirm.title, "Delete this character's folder?");
    assert!(confirm.warning.is_some(), "it may hold paid replies");
    panel.wb().confirm_character_job_delete().unwrap();
    panel.bench.settle();
    assert!(!broken.exists());
}

#[test]
fn a_changed_layer_reads_the_layers_put_together_again() {
    let mut panel = Panel::new();
    let folder = export(panel.dir.path(), "akari", [70, 30, 30]);
    panel.open_with(vec![folder]);
    panel.wb().select_job_file(Target::Layers);
    panel.bench.settle();
    let before = panel.layers_view().composite.unwrap();
    let sets = panel.layers_view().sets;
    assert!(sets[0].thumbnail.is_some(), "each set shows small");
    assert!(sets[0].label.starts_with("From akari"), "{}", sets[0].label);
    assert!(!sets[0].when.is_empty());

    let mouth = panel.dir.path().join("new-mouth.png");
    image::RgbaImage::from_pixel(300, 260, image::Rgba([10, 200, 10, 255]))
        .save(&mouth)
        .unwrap();
    panel
        .wb()
        .give_job_files(Target::File("layers/mouth".to_owned()), vec![mouth])
        .unwrap();
    panel.bench.settle();
    panel.wb().select_job_file(Target::Layers);
    panel.bench.settle();
    let after = panel.layers_view().composite.unwrap();
    assert_ne!(before.id, after.id, "read again");
    assert_ne!(before.rgba, after.rgba, "with the new mouth");
}

#[test]
fn a_drop_held_for_one_job_never_lands_in_another() {
    let mut panel = Panel::new();
    let girl = panel.drawing_file("girl.png", 240);
    panel.open_with(vec![girl]);
    let first = panel.selected();
    let boy = panel.drawing_file("boy.png", 200);
    panel.open_with(vec![boy]);
    let second = panel.selected();

    // Dropped while the first job is still being read, then left.
    panel.wb().select_character_job(&first);
    let other = panel.drawing_file("other.png", 120);
    panel.wb().drop_on_job_panel(vec![other]);
    panel.wb().select_character_job(&second);
    panel.bench.settle();
    for id in [&first, &second] {
        let job = panel.store().open(id).unwrap();
        assert_eq!(job.file_of("drawing").unwrap().versions.len(), 1);
    }
}

#[test]
fn next_waits_for_the_files_rigging_needs_and_the_rig_step_falls_back() {
    let mut panel = Panel::new();
    let folder = export(panel.dir.path(), "akari", [70, 30, 30]);
    panel.open_with(vec![folder]);
    let id = panel.selected();
    let why = "Rigging needs mouth shapes and closed eyes.";
    let view = panel.view();
    let next = view.footer.buttons.last().unwrap();
    assert_eq!(next.action, FooterAction::Next);
    assert!(!next.button.enabled && !next.primary);
    assert_eq!(next.button.reason.as_deref(), Some(why));
    assert!(!view.steps[0].done && !view.steps[1].enabled);
    let refused = panel.wb().go_to_job_step(JobStep::Rig).unwrap_err();
    assert!(refused.to_string().contains(why), "{refused}");
    assert!(panel.wb().next_job_step().is_err());
    assert_eq!(panel.view().step, JobStep::Assets);

    for (key, shade) in [(MOUTH_SHEET, 90), ("closed_eyes", 80)] {
        let file = panel.drawing_file(&format!("{key}.png"), shade);
        panel
            .wb()
            .give_job_files(Target::File(key.to_owned()), vec![file])
            .unwrap();
        panel.bench.settle();
    }
    let view = panel.view();
    let primary = view.footer.primary().unwrap();
    assert_eq!(primary.action, FooterAction::Next);
    assert!(primary.button.enabled);
    assert_eq!(
        view.footer.buttons.iter().filter(|b| b.primary).count(),
        1,
        "never two primaries"
    );
    assert!(view.steps[0].done && view.steps[1].enabled);

    panel.wb().next_job_step().unwrap();
    let view = panel.view();
    assert_eq!(view.step, JobStep::Rig);
    assert!(view.steps[1].current);
    assert_eq!(view.footer.close, None);
    let actions: Vec<FooterAction> = view.footer.buttons.iter().map(|b| b.action).collect();
    assert_eq!(actions, [FooterAction::Back, FooterAction::Create]);
    assert_eq!(view.footer.primary().unwrap().action, FooterAction::Create);

    // A "Made from" row goes back to that file.
    let mouth = view.rig.inputs[1].target.clone();
    assert_eq!(mouth, Target::File(MOUTH_SHEET.to_owned()));
    panel.wb().select_job_file(mouth.clone());
    panel.bench.settle();
    assert_eq!(panel.view().step, JobStep::Assets);
    assert_eq!(panel.bench.workbench.job_panel().target(), Some(&mouth));
    panel.wb().back_job_step();
    panel.wb().next_job_step().unwrap();

    // The mouth shapes taken away elsewhere: back to the files.
    let record = panel
        .dir
        .path()
        .join("jobs")
        .join(id.to_string())
        .join("job.json");
    let mut json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
    json["mouth_sheet"]["current"] = serde_json::Value::Null;
    std::fs::write(&record, serde_json::to_vec(&json).unwrap()).unwrap();
    panel.wb().reload_jobs();
    panel.bench.settle();
    let view = panel.view();
    assert_eq!(view.step, JobStep::Assets);
    assert!(!view.steps[1].enabled);
}

#[test]
fn past_jobs_have_a_dialog_of_their_own_and_only_one_dialog_shows() {
    let mut panel = Panel::new();
    let girl = panel.drawing_file("girl.png", 240);
    panel.open_with(vec![girl]);
    let girl = panel.selected();
    let boy = panel.drawing_file("boy.png", 200);
    panel.open_with(vec![boy]);
    let boy = panel.selected();
    let both = |panel: &Panel| {
        (
            panel.bench.workbench.job_panel_view().is_some(),
            panel.bench.workbench.past_jobs_view().is_some(),
        )
    };

    // From the steps to the past jobs: one dialog in place of the other.
    assert_eq!(panel.view().browse.label, "Browse past jobs");
    panel.wb().browse_past_jobs();
    panel.bench.settle();
    assert_eq!(both(&panel), (false, true));
    let past = panel.past();
    assert_eq!(past.title, "Past jobs");
    assert!(past.new.enabled);
    assert_eq!(past.cards.len(), 2);
    let open: Vec<bool> = past.cards.iter().map(|c| c.open).collect();
    assert_eq!(open, [true, false], "the job shown last is marked");
    assert_eq!(past.cards[0].open_mark, Some("Last opened"));

    panel.wb().rename_character_job(&girl, "Mira").unwrap();
    panel.bench.settle();
    assert!(panel.past().cards.iter().any(|c| c.name == "Mira"));

    // A job exports to a zip file named after it.
    let card = panel
        .past()
        .cards
        .into_iter()
        .find(|c| c.job == girl)
        .unwrap();
    let export = card.export.unwrap();
    assert_eq!(export.file_name, "Mira.zip");
    let zipped = panel.dir.path().join(&export.file_name);
    panel
        .wb()
        .export_character_job(&girl, zipped.clone())
        .unwrap();
    panel.bench.settle();
    assert!(std::fs::read(&zipped).unwrap().starts_with(b"PK"));

    // Closing it goes back to the editor, not to the steps.
    panel.wb().delete_character_job(&girl).unwrap();
    assert!(panel.past().confirm.is_some());
    panel.wb().close_past_jobs();
    assert_eq!(both(&panel), (false, false));

    // A card opens the steps on its job's files, in place of the past jobs.
    panel.wb().open_past_jobs();
    panel.bench.settle();
    assert!(panel.past().confirm.is_none());
    panel.wb().open_past_job(&girl);
    panel.bench.settle();
    assert_eq!(both(&panel), (true, false));
    let view = panel.view();
    assert_eq!(view.step, JobStep::Assets);
    assert_eq!(panel.selected(), girl);
    assert_eq!(view.subtitle.as_deref(), Some("Mira"));

    // Reopening the steps closes the past jobs.
    panel.wb().open_past_jobs();
    assert_eq!(both(&panel), (false, true));
    panel.wb().open_character_jobs();
    assert_eq!(both(&panel), (true, false));

    // Deleting from the past jobs; New character opens the steps on a
    // new one.
    panel.wb().open_past_jobs();
    panel.wb().delete_character_job(&girl).unwrap();
    assert!(panel.past().confirm.unwrap().title.contains("Mira"));
    panel.wb().confirm_character_job_delete().unwrap();
    panel.bench.settle();
    let cards = panel.past().cards;
    assert_eq!(cards.len(), 1);
    assert!(
        cards[0].thumbnail.is_some(),
        "pictures are read with no job open too"
    );
    panel.wb().new_character_from_past();
    assert_eq!(both(&panel), (true, false));
    assert_eq!(panel.view().subtitle.as_deref(), Some("New character"));

    // A drawing dropped while the past jobs show opens its job's steps.
    panel.wb().open_past_jobs();
    let again = panel.drawing_file("again.png", 200);
    assert_eq!(panel.wb().drop_files(vec![again]).unwrap(), Dropped::Panel);
    panel.bench.settle();
    assert_eq!(both(&panel), (true, false));
    assert_eq!(panel.selected(), boy);
}

#[test]
fn an_exported_job_imports_as_a_copy_from_the_dialog_or_a_drop() {
    let mut panel = Panel::new();
    let girl = panel.drawing_file("girl.png", 240);
    panel.open_with(vec![girl]);
    let girl = panel.selected();
    panel.wb().rename_character_job(&girl, "Mira").unwrap();
    panel.bench.settle();
    let zipped = panel.dir.path().join("Mira.zip");
    panel
        .wb()
        .export_character_job(&girl, zipped.clone())
        .unwrap();
    panel.bench.settle();

    // Imported from the past jobs, the copy opens on the steps.
    panel.wb().open_past_jobs();
    panel.bench.settle();
    let past = panel.past();
    assert_eq!(past.import.label, "Import…");
    assert!(past.import.enabled);
    panel.wb().import_character_job(zipped.clone()).unwrap();
    panel.bench.settle();
    let jobs = panel.bench.workbench.job_panel();
    assert!(jobs.is_open() && !jobs.is_past_open());
    let copy = panel.selected();
    assert_ne!(copy, girl);
    assert_eq!(panel.view().subtitle.as_deref(), Some("Mira"));
    assert_eq!(panel.store().list().len(), 2);

    // A zip file dropped on the panel imports, and so does one dropped
    // with no dialog open.
    assert_eq!(
        panel.wb().drop_files(vec![zipped.clone()]).unwrap(),
        Dropped::Panel
    );
    panel.bench.settle();
    let third = panel.selected();
    assert!(third != girl && third != copy);
    panel.wb().close_character_jobs();
    assert_eq!(panel.wb().drop_files(vec![zipped]), Ok(Dropped::Character));
    panel.bench.settle();
    assert!(panel.bench.workbench.job_panel().is_open());
    assert_ne!(panel.selected(), third);
    assert_eq!(panel.store().list().len(), 4);

    // A zip file that holds no character job says why.
    let notes = panel.dir.path().join("notes.zip");
    std::fs::write(&notes, "hello").unwrap();
    let before = panel.notices().len();
    panel.wb().drop_files(vec![notes]).unwrap();
    panel.bench.settle();
    let notices = &panel.notices()[before..];
    assert!(
        notices
            .iter()
            .any(|(level, text)| *level == NoticeLevel::Error
                && text.starts_with("The character could not be imported: ")),
        "{notices:?}"
    );
    assert_eq!(panel.store().list().len(), 4);
}

#[test]
fn a_record_read_again_unchanged_is_not_checked_again() {
    let mut panel = Panel::new();
    let folder = export(panel.dir.path(), "akari", [70, 30, 30]);
    panel.open_with(vec![folder]);
    let checking = |panel: &Panel| {
        panel
            .bench
            .workbench
            .jobs()
            .iter()
            .filter(|job| job.label.starts_with("Checking what can be generated"))
            .count()
    };
    assert_eq!(checking(&panel), 0, "none lingers");
    for _ in 0..3 {
        panel.wb().reload_jobs();
    }
    let deadline = std::time::Instant::now() + common::HUNG;
    while panel
        .bench
        .workbench
        .jobs()
        .iter()
        .any(|job| job.label.starts_with("Reading characters"))
    {
        panel.wb().pump();
        assert!(checking(&panel) == 0, "the same record is checked once");
        assert!(std::time::Instant::now() < deadline, "jobs hung");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(checking(&panel), 0);
    assert!(
        panel
            .generate_view()
            .rows
            .iter()
            .all(|row| row.checking.is_none())
    );
}

#[test]
fn a_units_prompt_is_edited_kept_with_the_job_and_reset() {
    let mut panel = Panel::keyed();
    let girl = panel.drawing_file("girl.png", 240);
    panel.open_with(vec![girl]);
    let id = panel.selected();
    let prompt = |panel: &Panel, unit| unit_row(&panel.generate_view(), unit).prompt.clone();
    let shut = prompt(&panel, Unit::Body);
    assert_eq!((shut.label, shut.edited), ("Prompt", false));
    assert!(shut.enabled && shut.editor.is_none());

    panel.wb().toggle_job_prompt(Unit::Body).unwrap();
    let editor = prompt(&panel, Unit::Body).editor.unwrap();
    assert_eq!(editor.text, Unit::Body.default_prompt());
    assert!(!editor.save.enabled && !editor.reset.enabled, "{editor:?}");
    assert!(prompt(&panel, Unit::Face).editor.is_none());

    panel.wb().set_job_prompt("Split her into ten layers.");
    let editor = prompt(&panel, Unit::Body).editor.unwrap();
    assert!(editor.save.enabled && editor.reset.enabled);
    let kept = panel.store().open(&id).unwrap();
    assert!(
        !kept.prompt_edited(Unit::Body),
        "nothing is kept while typing"
    );
    panel.wb().save_job_prompt().unwrap();
    panel.bench.settle();
    let saved = prompt(&panel, Unit::Body);
    assert_eq!((saved.label, saved.edited), ("Edited prompt", true));
    assert!(saved.editor.is_none());
    let kept = panel.store().open(&id).unwrap();
    assert_eq!(kept.prompt(Unit::Body), "Split her into ten layers.");

    // Opened again, it holds the job's own prompt, and a run sends it.
    panel.wb().toggle_job_prompt(Unit::Body).unwrap();
    let editor = prompt(&panel, Unit::Body).editor.unwrap();
    assert_eq!(editor.text, "Split her into ten layers.");
    assert!(!editor.save.enabled && editor.reset.enabled);
    panel.wb().toggle_job_prompt(Unit::Body).unwrap();
    assert!(prompt(&panel, Unit::Body).editor.is_none());

    panel.services.hold();
    panel.only(&[Unit::Body]);
    panel.wb().generate().unwrap();
    panel.services.asked_to_split(1);
    panel.settle_beside_run();
    let refused = panel.wb().toggle_job_prompt(Unit::Body).unwrap_err();
    assert!(refused.message.contains("generating"), "{refused:?}");
    panel.services.release();
    panel.bench.settle();
    assert_eq!(
        panel.services.splitter.prompts.lock().unwrap()[0],
        "Split her into ten layers."
    );

    panel.wb().generate_again();
    panel.wb().toggle_job_prompt(Unit::Body).unwrap();
    panel.wb().reset_job_prompt().unwrap();
    panel.bench.settle();
    let reset = prompt(&panel, Unit::Body);
    assert_eq!((reset.label, reset.edited), ("Prompt", false));
    let kept = panel.store().open(&id).unwrap();
    assert_eq!(kept.prompt(Unit::Body), Unit::Body.default_prompt());
}

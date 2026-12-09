use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use catchlight_auto_rig::grid::{Grid, Rgb8, Rgba8};
use catchlight_auto_rig::image_edit::{ImageEditor, LayerSplitter, Reply};
use catchlight_auto_rig::split::LAYERS as SPLIT_LAYERS;
use catchlight_auto_rig::{RigError, ServiceFailure};
use catchlight_editor_protocol::{ErrorCode, ImageService};

use super::*;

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
        title: "face".to_owned(),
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
}

impl LayerSplitter for Splitter {
    fn ask_layers(
        &self,
        pictures: &[&Rgb8],
        prompt: &str,
        size: (usize, usize),
    ) -> catchlight_auto_rig::Result<Reply> {
        Reply::of_layers(&self.drawn(pictures, prompt, size)?)
    }
}

impl Splitter {
    fn drawn(
        &self,
        pictures: &[&Rgb8],
        _prompt: &str,
        _size: (usize, usize),
    ) -> catchlight_auto_rig::Result<Vec<Rgba8>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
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
struct Editor {
    calls: AtomicUsize,
    refused: Option<ServiceFailure>,
}

impl ImageEditor for Editor {
    fn ask(
        &self,
        reference: &Rgb8,
        prompt: &str,
        size: (usize, usize),
    ) -> catchlight_auto_rig::Result<Reply> {
        Reply::of_picture(&self.drawn(reference, prompt, size)?)
    }
}

impl Editor {
    fn drawn(
        &self,
        _reference: &Rgb8,
        _prompt: &str,
        (w, h): (usize, usize),
    ) -> catchlight_auto_rig::Result<Rgb8> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(failure) = self.refused {
            return Err(RigError::Service {
                failure,
                said: "the key was refused (status 401)".to_owned(),
            });
        }
        Ok(Rgb8::new(h.min(64), w.min(64), [200, 180, 170]))
    }
}

/// Stand-ins for the paid services, counting what is asked of them.
#[derive(Debug, Default)]
struct Services {
    splitter: Arc<Splitter>,
    editor: Arc<Editor>,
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

impl ImageEditor for Shared<Editor> {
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

fn store() -> (tempfile::TempDir, CharacterJobs) {
    let dir = tempfile::tempdir().unwrap();
    let jobs = CharacterJobs::new(dir.path().join("jobs"));
    (dir, jobs)
}

fn run(
    jobs: &CharacterJobs,
    id: &JobId,
    units: &[Unit],
    services: &Services,
) -> (RunOutcome, Vec<UnitEvent>) {
    let heard = Mutex::new(Vec::new());
    let asked: Vec<_> = units.iter().map(|&u| (u, ImageService::OpenAi)).collect();
    let outcome = jobs
        .run(
            id,
            &asked,
            services,
            &|event| heard.lock().unwrap().push(event),
            &AtomicBool::new(false),
        )
        .unwrap();
    (outcome, heard.into_inner().unwrap())
}

fn state(job: &CharacterJob, key: &str) -> FileState {
    job.file_of(key).unwrap().state
}

fn no_weights() -> Result<FaceLandmarker, RigError> {
    Err(RigError::Source("no weights in a test".to_owned()))
}

#[test]
fn a_job_and_its_files_outlast_the_store() {
    let (dir, jobs) = store();
    let id = jobs
        .create_from_drawing(&drawing(240), "art/girl.png")
        .unwrap();
    let head = png(&image::RgbaImage::from_pixel(
        8,
        8,
        image::Rgba([1, 2, 3, 255]),
    ));
    jobs.give(&id, HEAD, &head, "head.png").unwrap();
    let error = jobs
        .give(&id, MOUTH_SHEET, b"not a picture", "x.png")
        .unwrap_err();
    assert!(error.to_string().contains("mouth sheet"), "{error}");

    let again = CharacterJobs::new(dir.path().join("jobs"));
    let job = again.open(&id).unwrap();
    assert_eq!(job.name(), "girl");
    assert_eq!(state(&job, DRAWING), FileState::Given);
    assert_eq!(state(&job, HEAD), FileState::Given);
    assert_eq!(state(&job, LAYER_INFO), FileState::ReadyToGenerate);
    assert_eq!(state(&job, MOUTH_SHEET), FileState::ReadyToGenerate);
    let drawn = job.file_of(DRAWING).unwrap();
    assert_eq!(
        drawn.versions[0].origin,
        VersionOrigin::Given {
            file_name: "art/girl.png".to_owned()
        }
    );
    assert_eq!(again.drawing(&id).unwrap(), Some(drawing(240)));
    assert_eq!(again.file_bytes(&id, HEAD, None).unwrap(), head);

    again.rename(&id, "Mira").unwrap();
    let listed = jobs.list();
    assert_eq!(listed.len(), 1);
    let summary = &listed[0];
    assert_eq!(summary.name, "Mira");
    assert!(summary.has_drawing && !summary.has_layers && summary.rigged.is_none());
    assert!(summary.pictures.is_empty());

    jobs.delete(&id).unwrap();
    assert!(jobs.list().is_empty());
    assert!(jobs.open(&id).is_err());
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
fn a_paid_response_is_on_disk_before_the_next_request() {
    let (dir, jobs) = store();
    let id = jobs.create_from_drawing(&drawing(240), "girl.png").unwrap();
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
    let job = CharacterJobs::new(dir.path().join("jobs"))
        .open(&id)
        .unwrap();
    assert!(
        job.has_usable_body(),
        "the body was kept before the face was asked for"
    );
    let body = &job.record.responses[0];
    assert_eq!(body.content.len(), SPLIT_LAYERS);
    for hash in &body.content {
        let bytes = jobs.content(&id, hash).unwrap();
        assert_eq!(&crate::lifecycle::sha256(&bytes), hash);
    }
}

#[test]
fn a_cancelled_run_stops_before_its_next_request() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_drawing(&drawing(240), "girl.png").unwrap();
    let services = Services::default();
    let cancel = AtomicBool::new(false);
    let asked = [(Unit::MouthSheet, ImageService::OpenAi)];
    let outcome = jobs
        .run(
            &id,
            &asked,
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
    let refused = jobs.run(
        &id,
        &[(Unit::MouthSheet, ImageService::OpenAi)],
        &services,
        &|_| {},
        &AtomicBool::new(false),
    );
    assert!(refused.unwrap_err().to_string().contains("no drawing"));
    assert_eq!(services.splits() + services.drawings(), 0);

    jobs.give(&id, DRAWING, &drawing(240), "girl.png").unwrap();
    let job = jobs.open(&id).unwrap();
    assert!(job.units().iter().all(|(_, available)| available.is_ok()));
    assert_eq!(
        job.closure(&[Unit::HeadGraph]),
        [Unit::Body, Unit::Face, Unit::HeadGraph]
    );
    assert_eq!(job.closure(&[Unit::Face]), [Unit::Body, Unit::Face]);
    assert_eq!(Unit::making("layers/front hair"), [Unit::Body, Unit::Face]);
    assert_eq!(Unit::making(CLOSED_EYES), [Unit::ClosedEyes]);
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
fn a_split_and_its_pictures_run_together_and_the_pictures_go_with_their_layers() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_drawing(&drawing(240), "girl.png").unwrap();
    let services = Services::default();
    let (outcome, heard) = run(&jobs, &id, &[Unit::MouthSheet, Unit::ClosedEyes], &services);
    assert_eq!(
        outcome.units,
        [
            (Unit::Body, UnitEnd::Done),
            (Unit::Face, UnitEnd::Done),
            (Unit::MouthSheet, UnitEnd::Done),
            (Unit::ClosedEyes, UnitEnd::Done)
        ],
        "{heard:?}"
    );
    assert_eq!((services.splits(), services.drawings()), (2, 2));
    assert_eq!(*services.asked.lock().unwrap(), [ImageService::OpenAi; 2]);
    let job = jobs.open(&id).unwrap();
    let sheet = job.file_of(MOUTH_SHEET).unwrap();
    assert_eq!(sheet.state, FileState::Generated);
    assert!(!sheet.outdated());
    let summary = &jobs.list()[0];
    assert!(summary.has_layers);
    assert_eq!(
        summary.pictures,
        [ExpressionArtKind::MouthSheet, ExpressionArtKind::ClosedEyes]
    );

    let mouth = job.file_of("layers/mouth").unwrap();
    let canvas = jobs.full_canvas_layer(&id, "mouth").unwrap();
    let moved = {
        let mut moved = pil::decode_rgba(&canvas).unwrap();
        let (h, w) = moved.shape();
        moved = Grid::from_fn(
            h,
            w,
            |y, x| if x + 3 < w { moved[(y, x + 3)] } else { [0; 4] },
        );
        pil::encode_png(&moved).unwrap()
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
    assert_eq!(pil::shape(&kept).unwrap(), (10, 20));
    let back = jobs.full_canvas_layer(&id, "mouth").unwrap();
    let back = pil::decode_rgba(&back).unwrap();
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
    let source = jobs.source(&id, &job.record).unwrap();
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
fn the_same_drawing_finds_its_job() {
    let (_dir, jobs) = store();
    let first = jobs.create_from_drawing(&drawing(240), "a.png").unwrap();
    let second = jobs.create_from_drawing(&drawing(200), "b.png").unwrap();
    assert_eq!(jobs.find_by_drawing(&drawing(240)), Some(first));
    assert_eq!(jobs.find_by_drawing(&drawing(200)), Some(second.clone()));
    assert_eq!(jobs.find_by_drawing(&drawing(100)), None);
    jobs.give(&second, DRAWING, &drawing(100), "c.png").unwrap();
    assert_eq!(jobs.find_by_drawing(&drawing(200)), None);
    assert_eq!(jobs.find_by_drawing(&drawing(100)), Some(second));
}

#[test]
fn a_job_whose_record_cannot_be_read_is_left_out_of_the_list() {
    let (_dir, jobs) = store();
    let kept = jobs.create_from_drawing(&drawing(240), "a.png").unwrap();
    let torn = jobs.create("torn").unwrap();
    std::fs::write(jobs.dir(&torn).join(RECORD), b"{\"format\": 1, \"na").unwrap();
    let newer = jobs.create("newer").unwrap();
    let path = jobs.dir(&newer).join(RECORD);
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.replace("\"format\": 1", "\"format\": 99")).unwrap();
    std::fs::create_dir_all(jobs.root().join("not-a-job!")).unwrap();
    let listed: Vec<JobId> = jobs.list().into_iter().map(|job| job.id).collect();
    assert_eq!(listed, [kept]);
    let error = jobs.open(&newer).unwrap_err().to_string();
    assert!(error.contains("newer editor"), "{error}");
}

#[test]
fn a_picture_refused_by_its_service_keeps_the_services_code() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_layers(&given_face()).unwrap();
    let services = Services {
        editor: Arc::new(Editor {
            refused: Some(ServiceFailure::Key),
            ..Editor::default()
        }),
        ..Services::default()
    };
    let (outcome, heard) = run(&jobs, &id, &[Unit::ClosedEyes], &services);
    let Some(UnitEnd::Failed(failure)) = outcome.end(Unit::ClosedEyes) else {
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
    assert_eq!(
        job.can_rig().unwrap_err(),
        "Rigging needs mouth shapes and closed eyes."
    );
    for (unit, available) in jobs.units(&job) {
        assert_eq!(available.is_ok(), unit.picture().is_some(), "{unit:?}");
    }
    // Lan's pictures, as the rig reads real ones; an LFS fixture.
    let lan = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/characters/lan");
    for (key, file) in [
        (MOUTH_SHEET, "mouth-sheet.png"),
        (CLOSED_EYES, "closed-eyes.png"),
    ] {
        let bytes = std::fs::read(lan.join(file)).unwrap();
        jobs.give(&id, key, &bytes, file).unwrap();
    }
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
    let graph = png(&image::RgbaImage::from_pixel(64, 64, image::Rgba([255; 4])));
    jobs.give(&id, HEAD_GRAPH, &graph, "graph.png").unwrap();

    let rigged = jobs.rig_with(&id, no_weights).unwrap();
    assert_eq!(rigged.name, "face");
    assert!(
        rigged.warnings[0].contains("no weights"),
        "{:?}",
        rigged.warnings
    );
    let job = jobs.open(&id).unwrap();
    assert_eq!(job.rig_settings(), &settings);
    assert!(job.rigged().is_some() && jobs.list()[0].rigged.is_some());

    let editor = crate::Editor::new();
    let (session, _) = editor.open_model(rigged.model, &rigged.name).unwrap();
    assert!(editor.revision(session).is_some());
}

#[test]
fn tuning_keys_say_their_defaults_and_ranges() {
    let keys = tuning_keys();
    let gaze = keys.iter().find(|key| key.key == "gaze_x").unwrap();
    assert_eq!((gaze.default, gaze.range), (0.6, (0.0, 1.0)));
    assert!(gaze.doc.starts_with("Iris travel sideways"), "{}", gaze.doc);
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

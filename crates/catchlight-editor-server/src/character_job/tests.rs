use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use catchlight_auto_rig::grid::{Grid, Rgb8, Rgba8};
use catchlight_auto_rig::image_edit::{ImageEditor, LayerSplitter, Reply};
use catchlight_auto_rig::ops::pil;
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
            reply.images[3] = pil::encode_png(&Rgba8::new(5, 7, [0; 4])).unwrap();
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
struct Editor {
    calls: AtomicUsize,
    refused: Option<ServiceFailure>,
    broken: Option<Broken>,
    prompts: Mutex<Vec<String>>,
}

impl ImageEditor for Editor {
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
                let extra = pil::encode_png(&Rgba8::new(5, 7, [0; 4])).unwrap();
                reply.images.extend(vec![extra; 8]);
            }
            None => {}
        }
        Ok(reply)
    }
}

impl Editor {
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

fn summaries(jobs: &CharacterJobs) -> Vec<JobSummary> {
    jobs.list()
        .into_iter()
        .filter_map(|entry| match entry {
            JobEntry::Job(job) => Some(job),
            JobEntry::Unreadable(_) => None,
        })
        .collect()
}

fn plan(jobs: &CharacterJobs, id: &JobId, units: &[Unit]) -> RunPlan {
    let asked: Vec<_> = units.iter().map(|&u| (u, ImageService::OpenAi)).collect();
    jobs.open(id).unwrap().plan(&asked).unwrap()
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
    let listed = summaries(&jobs);
    assert_eq!(listed.len(), 1);
    let summary = &listed[0];
    assert_eq!(summary.name, "Mira");
    assert!(summary.has_drawing && !summary.has_layers && summary.rigged.is_none());
    assert_eq!(summary.layers, None);
    assert!(summary.pictures.is_empty());

    jobs.delete(&id).unwrap();
    assert!(summaries(&jobs).is_empty());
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
    let summary = &summaries(&jobs)[0];
    assert!(summary.has_layers);
    let set = &job.layer_sets()[0];
    let held = job
        .files()
        .iter()
        .filter(|f| f.key.starts_with("layers/") && f.key != LAYER_INFO && f.current.is_some())
        .count();
    assert_eq!(summary.layers, Some((held, set.size)));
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
fn a_job_whose_record_cannot_be_read_is_listed_and_can_only_be_deleted() {
    let (_dir, jobs) = store();
    let kept = jobs.create_from_drawing(&drawing(240), "a.png").unwrap();
    let torn = jobs.create("torn").unwrap();
    std::fs::write(jobs.dir(&torn).join(RECORD), b"{\"format\": 2, \"na").unwrap();
    let newer = jobs.create("newer").unwrap();
    let path = jobs.dir(&newer).join(RECORD);
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.replace("\"format\": 2", "\"format\": 99")).unwrap();
    let older = jobs.create("older").unwrap();
    let path = jobs.dir(&older).join(RECORD);
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.replace("\"format\": 2", "\"format\": 1")).unwrap();
    std::fs::create_dir_all(jobs.root().join("not-a-job!")).unwrap();
    let lost = jobs.create("lost").unwrap();
    std::fs::remove_file(jobs.dir(&lost).join(RECORD)).unwrap();
    std::fs::write(jobs.dir(&lost).join("left.png"), b"x").unwrap();
    let empty = jobs.create("empty").unwrap();
    std::fs::remove_dir_all(jobs.dir(&empty)).unwrap();
    std::fs::create_dir(jobs.dir(&empty)).unwrap();

    let listed = jobs.list();
    assert_eq!(listed.len(), 5, "an empty folder holds nothing to list");
    assert!(matches!(&listed[0], JobEntry::Job(job) if job.id == kept));
    let reason = |id: &JobId| {
        listed
            .iter()
            .find_map(|entry| match entry {
                JobEntry::Unreadable(job) if job.id == *id => Some(job.clone()),
                _ => None,
            })
            .unwrap()
    };
    assert_eq!(reason(&torn).reason, "Its record is damaged.");
    assert!(
        reason(&torn).detail.contains("EOF"),
        "{}",
        reason(&torn).detail
    );
    assert_eq!(reason(&newer).reason, "It was made by a newer Catchlight.");
    assert!(reason(&newer).detail.contains("format 99"));
    assert_eq!(reason(&older).reason, "It was made by an older Catchlight.");
    assert_eq!(reason(&lost).reason, "Its record is missing.");
    assert_eq!(reason(&torn).dir, jobs.dir(&torn));

    let error = jobs.open(&newer).unwrap_err().to_string();
    assert!(error.contains("newer Catchlight"), "{error}");
    let head = png(&image::RgbaImage::from_pixel(
        4,
        4,
        image::Rgba([1, 0, 0, 255]),
    ));
    assert!(jobs.give(&torn, HEAD, &head, "head.png").is_err());
    jobs.delete(&torn).unwrap();
    assert!(!jobs.dir(&torn).exists());
    assert_eq!(jobs.list().len(), 4);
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
    assert!(job.rigged().is_some() && summaries(&jobs)[0].rigged.is_some());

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

fn failure(outcome: &RunOutcome, unit: Unit) -> UnitFailure {
    match outcome.end(unit) {
        Some(UnitEnd::Failed(failure)) => failure.clone(),
        end => panic!("{unit:?} ended {end:?}"),
    }
}

/// The kept reply `failure` names: on disk as it came, and marked.
fn kept_unusable(jobs: &CharacterJobs, id: &JobId, failure: &UnitFailure, images: usize) {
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
        editor: Arc::new(Editor {
            broken: Some(Broken::Undecodable),
            ..Editor::default()
        }),
        ..Services::default()
    };
    let before = jobs.open(&id).unwrap().files();
    let (outcome, _) = run(&jobs, &id, &[Unit::MouthSheet], &services);
    kept_unusable(&jobs, &id, &failure(&outcome, Unit::MouthSheet), 1);
    let refused = Services {
        editor: Arc::new(Editor {
            broken: Some(Broken::NoImage),
            ..Editor::default()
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
        editor: Arc::new(Editor {
            broken: Some(Broken::NineImages),
            ..Editor::default()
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
    jobs.rename(&id, "Mira").unwrap();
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
fn two_stores_on_one_directory_lose_no_change() {
    let (dir, jobs) = store();
    let id = jobs.create("shared").unwrap();
    let other = CharacterJobs::new(dir.path().join("jobs"));
    let each = 12;
    std::thread::scope(|scope| {
        for (store, shade) in [(&jobs, 0u8), (&other, 100u8)] {
            let id = &id;
            scope.spawn(move || {
                for i in 0..each {
                    let head = png(&image::RgbaImage::from_pixel(
                        4,
                        4,
                        image::Rgba([shade + i, 0, 0, 255]),
                    ));
                    store.give(id, HEAD, &head, "head.png").unwrap();
                }
            });
        }
    });
    let job = jobs.open(&id).unwrap();
    let head = job.file_of(HEAD).unwrap();
    let mut ids: Vec<u32> = head.versions.iter().map(|v| v.id).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 2 * usize::from(each));
    assert_eq!(job.revision(), 2 * u64::from(each));
}

#[test]
fn a_deleted_job_takes_no_late_writes() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_drawing(&drawing(240), "a.png").unwrap();
    jobs.delete(&id).unwrap();
    let head = png(&image::RgbaImage::from_pixel(
        4,
        4,
        image::Rgba([1, 0, 0, 255]),
    ));
    assert!(jobs.give(&id, HEAD, &head, "head.png").is_err());
    assert!(jobs.thumbnail(&id, DRAWING, None, 8).is_err());
    assert!(!jobs.dir(&id).exists());
    jobs.delete(&id).unwrap();

    assert!(jobs.create_from_drawing(b"not a picture", "b.png").is_err());
    let broken = GivenLayers {
        title: "broken".to_owned(),
        file_name: "broken".to_owned(),
        files: vec![("info".to_owned(), b"{}".to_vec())],
    };
    assert!(jobs.create_from_layers(&broken).is_err());
    assert!(std::fs::read_dir(jobs.root()).unwrap().next().is_none());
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
    let image = pil::decode_rgba(&composed).unwrap();
    assert_eq!(image.shape(), (55, 64));
    assert_eq!(image[(27, 32)][3], 255, "the face covers the middle");
    assert_eq!(jobs.layer_set_picture(&id, set, 64).unwrap(), composed);

    jobs.give(&id, DRAWING, &drawing(240), "girl.png").unwrap();
    let thumbnail = jobs.thumbnail(&id, DRAWING, None, 30).unwrap();
    assert_eq!(pil::decode_rgba(&thumbnail).unwrap().shape(), (30, 20));
    let derived = jobs.dir(&id).join(DERIVED);
    assert_eq!(std::fs::read_dir(&derived).unwrap().count(), 1);
    std::fs::remove_dir_all(&derived).unwrap();
    assert_eq!(jobs.thumbnail(&id, DRAWING, None, 30).unwrap(), thumbnail);
    let summary = &summaries(&jobs)[0];
    assert!(!summary.paid);
    assert_eq!(
        summary.drawing_version,
        jobs.open(&id).unwrap().file_of(DRAWING).unwrap().current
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
        let (h, w) = pil::decode_rgba(&png).unwrap().shape();
        assert_eq!(h.max(w), side * 8);
    }
    assert_eq!(lock(&jobs.composed).entries.len(), RECENT);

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
fn a_prompt_of_the_jobs_own_outlasts_the_store_and_clears_back_to_the_default() {
    let (dir, jobs) = store();
    let id = jobs.create_from_drawing(&drawing(240), "girl.png").unwrap();
    let job = jobs.open(&id).unwrap();
    assert_eq!(job.prompt(Unit::Body), Unit::Body.default_prompt());
    assert!(!job.prompt_edited(Unit::Body));

    let revision = job.revision();
    jobs.set_prompt(&id, Unit::Body, Some("Split her in ten."))
        .unwrap();
    let again = CharacterJobs::new(dir.path().join("jobs"));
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
    let text = std::fs::read_to_string(again.dir(&id).join(RECORD)).unwrap();
    assert!(!text.contains("prompts"), "{text}");
}

#[test]
fn a_run_sends_the_jobs_own_prompts_and_each_reply_keeps_its_prompt() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_drawing(&drawing(240), "girl.png").unwrap();
    jobs.set_prompt(&id, Unit::Face, Some("Only the face, please."))
        .unwrap();
    jobs.set_prompt(&id, Unit::MouthSheet, Some("Six mouths."))
        .unwrap();
    let services = Services::default();
    let (outcome, _) = run(&jobs, &id, &[Unit::MouthSheet, Unit::ClosedEyes], &services);
    assert!(
        outcome.units.iter().all(|(_, end)| *end == UnitEnd::Done),
        "{outcome:?}"
    );
    assert_eq!(
        *services.splitter.prompts.lock().unwrap(),
        [Unit::Body.default_prompt(), "Only the face, please."]
    );
    let mut drawn = services.editor.prompts.lock().unwrap().clone();
    drawn.sort();
    let mut expected = vec![Unit::ClosedEyes.default_prompt(), "Six mouths."];
    expected.sort_unstable();
    assert_eq!(drawn, expected);

    let mut kept: Vec<_> = jobs
        .open(&id)
        .unwrap()
        .responses()
        .into_iter()
        .map(|r| (r.unit, r.prompt))
        .collect();
    kept.sort();
    assert_eq!(
        kept,
        [
            (Unit::Body, None),
            (Unit::Face, Some("Only the face, please.".to_owned())),
            (Unit::MouthSheet, Some("Six mouths.".to_owned())),
            (Unit::ClosedEyes, None),
        ]
    );
}

#[test]
fn a_record_written_before_prompts_loads_with_the_defaults() {
    let (_dir, jobs) = store();
    let id = jobs.create_from_drawing(&drawing(240), "girl.png").unwrap();
    jobs.set_prompt(&id, Unit::HeadGraph, Some("Turn her head."))
        .unwrap();
    let path = jobs.dir(&id).join(RECORD);
    let mut record: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert!(record.as_object_mut().unwrap().remove("prompts").is_some());
    std::fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    let job = jobs.open(&id).unwrap();
    assert!(!job.prompt_edited(Unit::HeadGraph));
    assert_eq!(
        job.prompt(Unit::HeadGraph),
        Unit::HeadGraph.default_prompt()
    );
}

#[test]
fn a_job_exports_its_record_and_content_to_a_zip() {
    let (dir, jobs) = store();
    let id = jobs.create_from_drawing(&drawing(240), "girl.png").unwrap();
    jobs.give(&id, DRAWING, &drawing(120), "girl.png").unwrap();
    jobs.thumbnail(&id, DRAWING, None, 30).unwrap();
    let job = jobs.dir(&id);
    assert!(job.join(DERIVED).is_dir() && job.join(LOCK).is_file());

    let to = dir.path().join("girl.zip");
    jobs.export_zip(&id, &to).unwrap();
    let mut zip = zip::ZipArchive::new(File::open(&to).unwrap()).unwrap();
    let mut expected = vec![(
        format!("{id}/{RECORD}"),
        std::fs::read(job.join(RECORD)).unwrap(),
    )];
    for entry in std::fs::read_dir(job.join(CONTENT)).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        expected.push((
            format!("{id}/{CONTENT}/{name}"),
            std::fs::read(entry.path()).unwrap(),
        ));
    }
    assert_eq!(expected.len(), 3, "the record and both drawings");
    let mut names: Vec<String> = zip
        .file_names()
        .map(|name| name.unwrap().into_owned())
        .collect();
    names.sort();
    let mut wanted: Vec<String> = expected.iter().map(|(name, _)| name.clone()).collect();
    wanted.sort();
    assert_eq!(names, wanted, "no lock and no thumbnails");
    for (name, bytes) in expected {
        let mut read = Vec::new();
        io::Read::read_to_end(&mut zip.by_name(&name).unwrap(), &mut read).unwrap();
        assert_eq!(read, bytes, "{name}");
    }

    let unknown = JobId::parse("0000000000000-00000000").unwrap();
    assert!(
        jobs.export_zip(&unknown, &dir.path().join("none.zip"))
            .is_err()
    );
    assert!(!dir.path().join("none.zip").exists());
}

#[test]
fn an_exported_job_imports_as_a_copy_under_a_new_id() {
    let (dir, jobs) = store();
    let id = jobs.create_from_layers(&given_face()).unwrap();
    jobs.give(&id, DRAWING, &drawing(240), "girl.png").unwrap();
    jobs.give(&id, DRAWING, &drawing(120), "girl.png").unwrap();
    jobs.rename(&id, "Mira").unwrap();
    let to = dir.path().join("mira.zip");
    jobs.export_zip(&id, &to).unwrap();

    let copy = jobs.import_zip(&to).unwrap();
    assert_ne!(copy, id);
    let (kept, imported) = (jobs.open(&id).unwrap(), jobs.open(&copy).unwrap());
    assert_eq!(imported.name(), "Mira");
    assert_eq!(imported.files(), kept.files());
    assert_eq!(imported.layer_sets(), kept.layer_sets());
    let names = |id: &JobId| {
        let mut names: Vec<_> = std::fs::read_dir(jobs.dir(id).join(CONTENT))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        names
    };
    assert_eq!(names(&copy), names(&id));
    assert_eq!(
        jobs.drawing(&copy).unwrap(),
        Some(drawing(120)),
        "the current drawing"
    );
    assert_eq!(jobs.list().len(), 2);

    // Again: the same zip file makes another copy.
    let again = jobs.import_zip(&to).unwrap();
    assert!(again != copy && again != id);
}

/// A zip file of `entries`, named as given.
fn zipped(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        io::Write::write_all(&mut zip, bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn an_import_refuses_anything_but_one_whole_job() {
    let (dir, jobs) = store();
    let id = jobs.create_from_drawing(&drawing(240), "girl.png").unwrap();
    let record = std::fs::read(jobs.dir(&id).join(RECORD)).unwrap();
    let picture = drawing(240);
    let hash = crate::lifecycle::sha256(&picture);
    let content = format!("j/{CONTENT}/{hash}");
    let newer = String::from_utf8(record.clone())
        .unwrap()
        .replace("\"format\": 2", "\"format\": 99");
    let wrong = format!("j/{CONTENT}/{}", "0".repeat(64));
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        (
            "traversal",
            zipped(&[
                ("j/job.json", &record),
                (&content, &picture),
                ("j/../../evil", b"x"),
            ]),
            "not part of a character job",
        ),
        (
            "stray",
            zipped(&[
                ("j/job.json", &record),
                (&content, &picture),
                ("j/notes.txt", b"x"),
            ]),
            "not part of a character job",
        ),
        (
            "two folders",
            zipped(&[("j/job.json", &record), ("k/job.json", &record)]),
            "more than one folder",
        ),
        (
            "mismatch",
            zipped(&[("j/job.json", &record), (&wrong, &picture)]),
            "do not match its name",
        ),
        (
            "missing",
            zipped(&[("j/job.json", &record)]),
            "lacks content",
        ),
        (
            "newer",
            zipped(&[("j/job.json", newer.as_bytes()), (&content, &picture)]),
            "made by a newer Catchlight",
        ),
        (
            "no record",
            zipped(&[(&content, &picture)]),
            "holds no job.json",
        ),
        ("not a zip", picture.clone(), "is not a zip file"),
    ];
    for (case, bytes, words) in cases {
        let path = dir.path().join(format!("{case}.zip"));
        std::fs::write(&path, bytes).unwrap();
        let error = jobs.import_zip(&path).unwrap_err().to_string();
        assert!(error.contains(words), "{case}: {error}");
        assert_eq!(jobs.list().len(), 1, "{case}");
        let left: Vec<_> = std::fs::read_dir(jobs.root())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left, [std::ffi::OsString::from(id.as_str())], "{case}");
    }

    // A staging folder left by a crash is never listed as a job.
    std::fs::create_dir_all(jobs.root().join(".import-0").join(CONTENT)).unwrap();
    assert_eq!(jobs.list().len(), 1);
}

use catchlight_editor_protocol::*;

use catchlight_core::NodeId;

use crate::{Attachments, Editor};

const SIZE: [u32; 2] = [192, 192];

struct Bench {
    editor: Editor,
    session: SessionId,
    next: u64,
}

impl Bench {
    fn new() -> Self {
        let model = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/characters/lan.clm"
        ))
        .unwrap();
        let editor = Editor::new();
        let mut attachments = Attachments::none();
        attachments.insert("model", model);
        let session = match editor
            .handle_with(
                Request::new(
                    1,
                    Command::SessionNew {
                        name: None,
                        source: Some(SessionSource::Clm {}),
                    },
                ),
                attachments,
            )
            .0
        {
            Reply::Ok {
                body: ResponseBody::Session { session, .. },
                ..
            } => session,
            other => panic!("{other:?}"),
        };
        Self {
            editor,
            session,
            next: 1,
        }
    }

    fn put(&mut self, lanes: Vec<ClipLane>, sound: Option<Vec<u8>>) -> u64 {
        self.next += 1;
        let mut attachments = Attachments::none();
        if let Some(sound) = sound {
            attachments.insert("sound", sound);
        }
        let command = Command::ReviewClipPut {
            session: self.session,
            clip: None,
            title: "shot".into(),
            timestep: 1.0 / 60.0,
            length: 180,
            lanes,
            camera: Vec::new(),
            author: ReviewAuthor::Agent {
                id: "claude:s1".into(),
                name: "claude".into(),
            },
            version: None,
            note: None,
            key: None,
            no_sound: false,
        };
        match self
            .editor
            .handle_with(Request::new(self.next, command), attachments)
            .0
        {
            Reply::Ok {
                body: ResponseBody::ReviewClipPut { clip, .. },
                ..
            } => clip,
            other => panic!("{other:?}"),
        }
    }

    fn render(&mut self, clip: u64, frames: ClipFrames) -> (ClipRenderInfo, Vec<u8>) {
        self.render_at(clip, frames, None)
    }

    fn render_at(
        &mut self,
        clip: u64,
        frames: ClipFrames,
        revision: Option<u64>,
    ) -> (ClipRenderInfo, Vec<u8>) {
        self.render_with(clip, frames, |command| {
            if let Command::ClipRender { revision: at, .. } = command {
                *at = revision;
            }
        })
    }

    /// As [`Self::render`], with `look` changing the command first.
    fn render_with(
        &mut self,
        clip: u64,
        frames: ClipFrames,
        look: impl FnOnce(&mut Command),
    ) -> (ClipRenderInfo, Vec<u8>) {
        self.next += 1;
        let mut command = Command::ClipRender {
            session: self.session,
            clip: Some(clip),
            animation: None,
            frames,
            version: None,
            revision: None,
            camera: None,
            size: Some(SIZE),
            columns: None,
            transparent: false,
            clip_revision: None,
            focus: None,
            still: false,
            labels: false,
            beside: None,
            keep: None,
        };
        look(&mut command);
        match self
            .editor
            .handle_with(Request::new(self.next, command), Attachments::none())
        {
            (
                Reply::Ok {
                    body: ResponseBody::ClipRender { render },
                    ..
                },
                Some(payload),
            ) => (render, payload.bytes),
            other => panic!("{other:?}"),
        }
    }

    fn at(&mut self, clip: u64, time: f32) -> Vec<u8> {
        self.render(clip, ClipFrames::At { time }).1
    }
}

/// The head turns right, left and back over three seconds.
fn head_turn() -> Vec<ClipLane> {
    vec![ClipLane {
        param: None,
        control: Some("head_yaw".into()),
        expression: None,
        viseme: None,
        interpolation: LaneInterpolation::Linear,
        keyframes: [(0, 0.0), (45, 1.0), (135, -1.0), (179, 0.0)]
            .into_iter()
            .map(|(frame, value)| ClipKeyframe { frame, value })
            .collect(),
    }]
}

fn pixels(png: &[u8]) -> image::RgbaImage {
    image::load_from_memory(png).unwrap().to_rgba8()
}

#[test]
fn a_time_draws_the_same_frame_however_it_is_reached() {
    let _gpu = super::test_gpu();
    let mut a = Bench::new();
    let clip = a.put(head_turn(), None);
    let straight = a.at(clip, 2.5);
    assert_ne!(a.at(clip, 1.0), straight, "the head turns");
    assert_eq!(
        a.at(clip, 2.5),
        straight,
        "on from the checkpoint at 2 s, past the frame drawn last"
    );

    let mut b = Bench::new();
    let clip = b.put(head_turn(), None);
    b.at(clip, 2.9);
    assert_eq!(
        b.at(clip, 2.5),
        straight,
        "back to the checkpoint at 2 s, in an editor that never stepped there from the start"
    );

    let (sheet, png) = b.render(
        clip,
        ClipFrames::Span {
            from: Some(0.0),
            to: Some(2.5),
            count: 6,
        },
    );
    assert_eq!(
        sheet.cells.iter().map(|c| c.time).collect::<Vec<_>>(),
        [0.0, 0.5, 1.0, 1.5, 2.0, 2.5]
    );
    assert_eq!(sheet.cell, SIZE);
    let drawn = pixels(&png);
    assert_eq!((sheet.width, sheet.height), drawn.dimensions());
    let last = sheet.cells.last().unwrap();
    let cell = image::imageops::crop_imm(&drawn, last.x, last.y, SIZE[0], SIZE[1]).to_image();
    assert_eq!(
        cell,
        pixels(&straight),
        "a sheet's cell is the frame at its time"
    );
}

#[test]
fn a_revision_draws_the_model_as_it_was_then() {
    let _gpu = super::test_gpu();
    let mut b = Bench::new();
    let clip = b.put(head_turn(), None);
    let then = b.at(clip, 1.0);
    let (rev, node) = b
        .editor
        .with_model_status(b.session, |model, status| {
            let root = model.root().unwrap();
            (status.rev, model.node(root).unwrap().children()[0].clone())
        })
        .unwrap();
    b.next += 1;
    let hide = Command::NodeSet {
        session: b.session,
        node,
        patch: NodePatch {
            enabled: Some(false),
            ..NodePatch::default()
        },
    };
    assert!(matches!(
        b.editor.handle(Request::new(b.next, hide)),
        Reply::Ok { .. }
    ));
    assert_ne!(b.at(clip, 1.0), then, "the live model changed");
    let (_, png) = b.render_at(clip, ClipFrames::At { time: 1.0 }, Some(rev));
    assert_eq!(png, then);
}

/// A vowel on a 120 Hz voice, `seconds` long.
fn vowel(rate: u32, seconds: f32) -> Vec<f32> {
    let fs = rate as f32;
    let (mut phase, mut source) = (0.0f32, 0.0f32);
    let mut voice: Vec<f32> = (0..(seconds * fs) as usize)
        .map(|_| {
            phase += 120.0 / fs;
            let pulse = if phase >= 1.0 {
                phase -= 1.0;
                1.0
            } else {
                0.0
            };
            source = 0.9 * source + pulse;
            source
        })
        .collect();
    for (hz, bandwidth) in [(750.0f32, 80.0f32), (1200.0, 100.0), (2600.0, 120.0)] {
        let radius = (-std::f32::consts::PI * bandwidth / fs).exp();
        let pull = 2.0 * radius * (std::f32::consts::TAU * hz / fs).cos();
        let (mut last, mut before) = (0.0, 0.0);
        for sample in &mut voice {
            let out = *sample + pull * last - radius * radius * before;
            (before, last) = (last, out);
            *sample = out;
        }
    }
    let peak = voice.iter().fold(0.0f32, |peak, s| peak.max(s.abs()));
    voice.iter().map(|s| 0.3 * s / peak).collect()
}

#[test]
fn a_clips_sound_moves_the_mouth_while_it_sounds() {
    let _gpu = super::test_gpu();
    let rate = 22_050;
    let mut samples = vec![0.0; rate as usize];
    samples.extend(vowel(rate, 1.0));
    let mut f = Bench::new();
    let talking = f.put(
        Vec::new(),
        Some(catchlight_player::write_wav(&samples, rate, 1)),
    );
    let silent = f.put(Vec::new(), None);
    assert_eq!(
        f.at(talking, 0.5),
        f.at(silent, 0.5),
        "nothing moves before the voice"
    );
    let spoken = f.at(talking, 1.5);
    let quiet = f.at(silent, 1.5);
    let (spoken, quiet) = (pixels(&spoken), pixels(&quiet));
    let changed = spoken
        .pixels()
        .zip(quiet.pixels())
        .filter(|(a, b)| a != b)
        .count();
    assert!(changed > 0, "the vowel opens the mouth");
    assert!(
        changed < (SIZE[0] * SIZE[1] / 50) as usize,
        "and moves only the face: {changed} pixels"
    );
}

#[test]
fn an_earlier_clip_revision_draws_as_it_did() {
    let _gpu = super::test_gpu();
    let mut b = Bench::new();
    let clip = b.put(head_turn(), None);
    let then = b.at(clip, 1.0);
    b.next += 1;
    let replace = Command::ReviewClipPut {
        session: b.session,
        clip: Some(clip),
        title: "shot".into(),
        timestep: 1.0 / 60.0,
        length: 180,
        lanes: Vec::new(),
        camera: Vec::new(),
        author: ReviewAuthor::Agent {
            id: "claude:s1".into(),
            name: "claude".into(),
        },
        version: None,
        note: None,
        key: None,
        no_sound: false,
    };
    assert!(matches!(
        b.editor.handle(Request::new(b.next, replace)),
        Reply::Ok { .. }
    ));
    assert_ne!(b.at(clip, 1.0), then, "the latest revision holds still");
    let (info, png) = b.render_with(clip, ClipFrames::At { time: 1.0 }, |command| {
        if let Command::ClipRender { clip_revision, .. } = command {
            *clip_revision = Some(1);
        }
    });
    assert_eq!(info.revision, Some(1));
    assert_eq!(png, then);
}

#[test]
fn a_sheet_writes_each_time_when_asked_and_a_zone_frames_it_close() {
    let _gpu = super::test_gpu();
    let mut b = Bench::new();
    let clip = b.put(head_turn(), None);
    let span = ClipFrames::Span {
        from: Some(0.0),
        to: Some(1.0),
        count: 2,
    };
    let (bare_info, bare) = b.render(clip, span.clone());
    let (info, labelled) = b.render_with(clip, span.clone(), |command| {
        if let Command::ClipRender { labels, .. } = command {
            *labels = true;
        }
    });
    let (bare, labelled) = (pixels(&bare), pixels(&labelled));
    let corner =
        |image: &image::RgbaImage, cell: &SheetCell| *image.get_pixel(cell.x + 1, cell.y + 1);
    for cell in &info.cells {
        assert_eq!(
            corner(&labelled, cell),
            image::Rgba([0x20, 0x20, 0x20, 0xff])
        );
        assert_ne!(corner(&bare, cell), corner(&labelled, cell));
        let far = (cell.x + SIZE[0] - 2, cell.y + SIZE[1] - 2);
        assert_eq!(
            bare.get_pixel(far.0, far.1),
            labelled.get_pixel(far.0, far.1),
            "a label covers its corner and nothing else"
        );
    }

    let (close, _) = b.render_with(clip, span, |command| {
        if let Command::ClipRender { focus, .. } = command {
            *focus = Some("head".into());
        }
    });
    let (whole, near) = (bare_info.cells[0].camera, close.cells[0].camera);
    assert!(
        near.height < whole.height * 0.6,
        "the head fills the frame: {near:?} against {whole:?}"
    );
    assert_eq!(
        close.cells[0].camera, close.cells[1].camera,
        "one camera for the sheet"
    );
}

#[test]
fn a_still_render_holds_motion_responses() {
    let _gpu = super::test_gpu();
    let mut b = Bench::new();
    let clip = b.put(head_turn(), None);
    let still = |b: &mut Bench, time: f32| {
        b.render_with(clip, ClipFrames::At { time }, |command| {
            if let Command::ClipRender { still, .. } = command {
                *still = true;
            }
        })
        .1
    };
    let swaying = b.at(clip, 0.8);
    let held = still(&mut b, 0.8);
    assert_ne!(swaying, held, "the hair lags the turn unless held still");
    assert_eq!(still(&mut b, 0.8), held);
}

#[test]
fn a_face_clip_is_framed_on_the_head_and_a_sheet_shows_no_empty_frame() {
    let _gpu = super::test_gpu();
    let mut b = Bench::new();
    let blink = b.put(
        vec![ClipLane {
            param: None,
            control: Some("eye_left_open".into()),
            expression: None,
            viseme: None,
            interpolation: LaneInterpolation::Linear,
            keyframes: [(0, 0.0), (60, -1.0)]
                .into_iter()
                .map(|(frame, value)| ClipKeyframe { frame, value })
                .collect(),
        }],
        None,
    );
    let times = |n: u32| ClipFrames::Times {
        times: (0..n).map(|i| i as f32 * 0.1).collect(),
    };
    let (five, _) = b.render(blink, times(5));
    assert_eq!(five.focus.as_deref(), Some("head"), "a face clip");
    assert_eq!(five.columns, 5, "one full row");

    let (seven, png) = b.render(blink, times(7));
    assert_eq!(seven.columns, 3);
    let last = seven.cells[6];
    assert_eq!(last.x, SIZE[0] + 4, "the short last row is centred");
    let sheet = pixels(&png);
    assert_eq!(
        *sheet.get_pixel(5, last.y + 5),
        image::Rgba([0xff, 0xff, 0xff, 0xff]),
        "no grey frame beside it"
    );

    let turn = b.put(head_turn(), None);
    assert!(
        b.render(turn, times(1)).0.focus.is_none(),
        "not a face clip"
    );
}

#[test]
fn a_sheet_takes_as_many_columns_as_fill_its_rows() {
    for (count, columns) in [(1, 1), (4, 2), (5, 5), (6, 3), (7, 3), (12, 4), (64, 8)] {
        assert_eq!(super::columns_for(count), columns, "{count}");
    }
}

impl Bench {
    fn save_version(&mut self) -> u64 {
        self.next += 1;
        let command = Command::VersionSave {
            session: self.session,
            label: Some("then".into()),
            summary: None,
            author: ReviewAuthor::Agent {
                id: "claude:s1".into(),
                name: "claude".into(),
            },
            key: None,
        };
        match self.editor.handle(Request::new(self.next, command)) {
            Reply::Ok {
                body: ResponseBody::Version { version },
                ..
            } => version.version,
            other => panic!("{other:?}"),
        }
    }

    fn refused(&mut self, clip: u64, look: impl FnOnce(&mut Command)) -> String {
        self.next += 1;
        let mut command = Command::ClipRender {
            session: self.session,
            clip: Some(clip),
            animation: None,
            frames: ClipFrames::Times {
                times: vec![0.0, 1.0],
            },
            version: None,
            revision: None,
            camera: None,
            size: Some(SIZE),
            columns: None,
            transparent: false,
            clip_revision: None,
            focus: None,
            still: false,
            labels: false,
            beside: None,
            keep: None,
        };
        look(&mut command);
        match self
            .editor
            .handle_with(Request::new(self.next, command), Attachments::none())
            .0
        {
            Reply::Err { message, .. } => message,
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn beside_a_version_each_draws_the_same_moments_in_a_labelled_row() {
    let _gpu = super::test_gpu();
    let mut b = Bench::new();
    let clip = b.put(head_turn(), None);
    let version = b.save_version();
    let times = ClipFrames::Times {
        times: vec![0.5, 1.5],
    };
    let (info, png) = b.render_with(clip, times, |command| {
        if let Command::ClipRender { beside, labels, .. } = command {
            *beside = Some(version);
            *labels = true;
        }
    });
    assert_eq!(info.beside, Some(version));
    assert_eq!(info.version, None, "the first row is the live model");
    let later = b.save_version();
    let (drawn, _) = b.render_with(clip, ClipFrames::At { time: 0.5 }, |command| {
        if let Command::ClipRender {
            beside, version: v, ..
        } = command
        {
            *beside = Some(version);
            *v = Some(later);
        }
    });
    assert_eq!(
        drawn.version,
        Some(later),
        "the first row names its version"
    );
    assert_eq!(info.columns, 2);
    assert_eq!(info.cells.len(), 4);
    let (ours, theirs) = info.cells.split_at(2);
    let sheet = pixels(&png);
    assert_eq!(sheet.height(), info.height);
    for (a, b) in ours.iter().zip(theirs) {
        assert_eq!((a.version, b.version), (None, Some(version)));
        assert_eq!(
            (a.time, a.frame, a.camera, a.x),
            (b.time, b.frame, b.camera, b.x)
        );
        assert!(b.y > a.y + SIZE[1]);
        let cell = |c: &SheetCell| {
            image::imageops::crop_imm(&sheet, c.x, c.y + 40, SIZE[0], SIZE[1] - 40).to_image()
        };
        assert_eq!(cell(a), cell(b), "the version saved is the model as it is");
    }
    let plate = image::Rgba([0x20, 0x20, 0x20, 0xff]);
    assert!(ours[0].y > 0, "a band above the first row");
    assert_eq!(
        *sheet.get_pixel(SIZE[0] * 2, 1),
        plate,
        "the band spans the row"
    );
    assert_eq!(*sheet.get_pixel(SIZE[0] * 2, theirs[0].y - 2), plate);

    assert!(
        b.refused(clip, |c| {
            if let Command::ClipRender {
                beside, columns, ..
            } = c
            {
                *beside = Some(version);
                *columns = Some(1);
            }
        })
        .contains("one row")
    );
    assert!(
        b.refused(clip, |c| if let Command::ClipRender { beside, .. } = c {
            *beside = Some(99);
        })
        .contains("99")
    );
    assert!(
        b.refused(clip, |c| {
            if let Command::ClipRender {
                beside, version: v, ..
            } = c
            {
                *beside = Some(version);
                *v = Some(version);
            }
        })
        .contains("drawn already")
    );
}

#[test]
fn keeping_a_zone_draws_only_its_parts() {
    let _gpu = super::test_gpu();
    let mut b = Bench::new();
    let clip = b.put(head_turn(), None);
    let painted = |png: &[u8]| {
        pixels(png)
            .pixels()
            .filter(|p| **p != image::Rgba([0xff, 0xff, 0xff, 0xff]))
            .count()
    };
    let whole = painted(&b.at(clip, 0.0));
    let (_, head) = b.render_with(clip, ClipFrames::At { time: 0.0 }, |command| {
        if let Command::ClipRender { keep, .. } = command {
            *keep = Some(vec![NodeId::new("head").unwrap()]);
        }
    });
    let head = painted(&head);
    assert!(head > 0 && head < whole / 2, "{head} of {whole}");
    assert!(
        b.refused(clip, |c| if let Command::ClipRender { keep, .. } = c {
            *keep = Some(vec![NodeId::new("tail").unwrap()]);
        })
        .contains("tail")
    );
}

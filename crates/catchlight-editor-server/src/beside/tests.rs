use catchlight_editor_protocol::*;

use crate::{Attachments, Editor};

/// The sample character, drawn into a drawing at one pixel a world unit
/// with a grey square over its chest, as the session's job drawing.
fn bench() -> (Editor, SessionId) {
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
    (editor, session)
}

/// Where the square sits in the drawing, in pixels, and its world centre.
const SQUARE: [u32; 4] = [290, 560, 330, 600];
const SQUARE_AT: [f32; 2] = [-90.0, 420.0];
const DRAWING: [u32; 2] = [800, 2000];

fn give_drawing(editor: &Editor, session: SessionId) {
    let (_, png) = preview(
        editor,
        session,
        PreviewOptions {
            size: Some(DRAWING),
            camera: Some(Camera {
                center: [0.0, 0.0],
                height: DRAWING[1] as f32,
            }),
            ..PreviewOptions::default()
        },
    )
    .unwrap();
    let mut drawing = png;
    let [x0, y0, x1, y1] = SQUARE;
    for y in y0..y1 {
        for x in x0..x1 {
            drawing.put_pixel(x, y, image::Rgba([128, 128, 128, 255]));
        }
    }
    let mut bytes = std::io::Cursor::new(Vec::new());
    drawing
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    editor
        .character_jobs()
        .create_from_drawing(session, &bytes.into_inner(), "drawing.png")
        .unwrap();
}

fn preview(
    editor: &Editor,
    session: SessionId,
    options: PreviewOptions,
) -> Result<(PreviewInfo, image::RgbaImage), String> {
    match editor.handle_with(
        Request::new(2, Command::Preview { session, options }),
        Attachments::none(),
    ) {
        (
            Reply::Ok {
                body: ResponseBody::Preview { preview },
                ..
            },
            Some(payload),
        ) => Ok((
            preview,
            image::load_from_memory(&payload.bytes)
                .unwrap()
                .into_rgba8(),
        )),
        (Reply::Err { message, .. }, _) => Err(message),
        other => panic!("{other:?}"),
    }
}

fn labels(info: &PreviewInfo) -> Vec<&str> {
    info.panels.iter().map(|p| p.label.as_str()).collect()
}

#[test]
fn the_model_beside_its_drawing_paints_where_they_differ_and_tiles_find_it() {
    let _gpu = crate::clip_render::test_gpu();
    let (editor, session) = bench();
    give_drawing(&editor, session);
    let beside = PreviewOptions {
        beside: Some(Beside::Drawing),
        ..PreviewOptions::default()
    };
    let (whole, picture) = preview(&editor, session, beside.clone()).unwrap();
    assert_eq!(labels(&whole)[..2], ["drawing", "live"]);
    assert!(labels(&whole)[2].starts_with("differs "));
    let differs = whole.differs.unwrap();
    // The square, give or take the 1 px allowance at its edge, and a thin
    // line along the hair's outer edge, which the drawing, drawn over
    // white, antialiased otherwise.
    let square = u64::from((SQUARE[2] - SQUARE[0]) * (SQUARE[3] - SQUARE[1]));
    assert!(
        differs.differing_pixels > square * 3 / 4 && differs.differing_pixels < square * 2,
        "{differs:?}"
    );
    assert_eq!(
        (picture.width(), picture.height()),
        (whole.width, whole.height)
    );
    let third = &whole.panels[2];
    let red = picture
        .enumerate_pixels()
        .filter(|(x, _, p)| *x >= third.x && **p == image::Rgba([220, 0, 0, 255]))
        .count();
    assert!(red > 0, "the third panel paints what differs red");

    let mut tiles = Vec::new();
    for row in 0..3 {
        for column in 0..2 {
            let (info, _) = preview(
                &editor,
                session,
                PreviewOptions {
                    tile: Some(PreviewTile {
                        grid: [2, 3],
                        at: [column, row],
                    }),
                    ..beside.clone()
                },
            )
            .unwrap();
            tiles.push(info);
        }
    }
    let most = tiles
        .iter()
        .max_by_key(|t| t.differs.unwrap().differing_pixels)
        .unwrap();
    let camera = most.camera.unwrap();
    let model = &most.panels[1];
    // The panel's height holds its label's band too, so this half width
    // is a little short.
    let half = [
        camera.height * model.width as f32 / model.height as f32 / 2.0,
        camera.height / 2.0,
    ];
    for axis in 0..2 {
        assert!(
            (SQUARE_AT[axis] - camera.center[axis]).abs() < half[axis],
            "the most differing tile {:?} holds the square",
            most.panels[0].label
        );
    }
    assert!(
        model.height as f32 >= camera.height,
        "a drawing pixel is at least an output pixel"
    );
}

#[test]
fn a_version_beside_the_same_model_differs_nowhere() {
    let _gpu = crate::clip_render::test_gpu();
    let (editor, session) = bench();
    let save = |label: &str| match editor
        .handle_with(
            Request::new(
                3,
                Command::VersionSave {
                    session,
                    label: Some(label.into()),
                    summary: None,
                    author: ReviewAuthor::Agent {
                        id: "claude:beside".into(),
                        name: "claude".into(),
                    },
                    key: None,
                },
            ),
            Attachments::none(),
        )
        .0
    {
        Reply::Ok {
            body: ResponseBody::Version { version, .. },
            ..
        } => version.version,
        other => panic!("{other:?}"),
    };
    let version = save("one");
    let (info, _) = preview(
        &editor,
        session,
        PreviewOptions {
            beside: Some(Beside::Version { version }),
            focus: Some("head".into()),
            ..PreviewOptions::default()
        },
    )
    .unwrap();
    assert_eq!(
        labels(&info),
        [
            format!("version {version}").as_str(),
            "live",
            "differs 0.0%"
        ]
    );
    let differs = info.differs.unwrap();
    assert!(differs.character_pixels > 0 && differs.differing_pixels == 0);

    // A saved version drawn as the model names itself, never `live`.
    let later = save("two");
    let (info, _) = preview(
        &editor,
        session,
        PreviewOptions {
            version: Some(later),
            beside: Some(Beside::Version { version }),
            focus: Some("head".into()),
            ..PreviewOptions::default()
        },
    )
    .unwrap();
    assert_eq!(
        labels(&info)[..2],
        [
            format!("version {version}").as_str(),
            format!("version {later}").as_str()
        ]
    );
}

#[test]
fn a_pose_sheet_labels_each_cell_with_its_pose() {
    let _gpu = crate::clip_render::test_gpu();
    let (editor, session) = bench();
    let pose = |name: &str, value: f32| PreviewPose {
        inputs: vec![PoseInput {
            kind: PoseInputKind::Control,
            name: name.into(),
            value,
        }],
    };
    let (info, picture) = preview(
        &editor,
        session,
        PreviewOptions {
            poses: vec![pose("head_yaw", -1.0), pose("head_yaw", 1.0)],
            focus: Some("head".into()),
            size: Some([128, 128]),
            columns: Some(2),
            ..PreviewOptions::default()
        },
    )
    .unwrap();
    assert_eq!(labels(&info), ["control:head_yaw=-1", "control:head_yaw=1"]);
    assert_eq!((info.panels[1].x, info.panels[1].y), (132, 0));
    assert_eq!(info.width, 2 * 128 + 4);
    let cell =
        |x0: u32| image::imageops::crop_imm(&picture, x0, info.height - 128, 128, 128).to_image();
    assert_ne!(cell(0), cell(132), "each cell is drawn in its own pose");
}

#[test]
fn a_preview_refuses_what_it_cannot_draw() {
    let _gpu = crate::clip_render::test_gpu();
    let (editor, session) = bench();
    let refused = |options: PreviewOptions| preview(&editor, session, options).unwrap_err();
    let tile = Some(PreviewTile {
        grid: [2, 2],
        at: [0, 0],
    });
    assert!(
        refused(PreviewOptions {
            tile,
            ..PreviewOptions::default()
        })
        .contains("name what to set beside")
    );
    assert!(
        refused(PreviewOptions {
            focus: Some("tail".into()),
            ..PreviewOptions::default()
        })
        .contains("marks no zone")
    );
    assert!(
        refused(PreviewOptions {
            beside: Some(Beside::Drawing),
            ..PreviewOptions::default()
        })
        .contains("no character job drawing")
    );
    assert!(
        !refused(PreviewOptions {
            beside: Some(Beside::Version { version: 99 }),
            ..PreviewOptions::default()
        })
        .is_empty()
    );
    assert!(
        refused(PreviewOptions {
            columns: Some(2),
            ..PreviewOptions::default()
        })
        .contains("name the poses")
    );
    assert!(
        refused(PreviewOptions {
            scale: Some(0.0),
            ..PreviewOptions::default()
        })
        .contains("scale")
    );
    give_drawing(&editor, session);
    assert!(
        refused(PreviewOptions {
            beside: Some(Beside::Drawing),
            tile: Some(PreviewTile {
                grid: [2, 2],
                at: [2, 0],
            }),
            ..PreviewOptions::default()
        })
        .contains("outside the grid")
    );
    assert!(
        refused(PreviewOptions {
            beside: Some(Beside::Drawing),
            poses: vec![PreviewPose { inputs: Vec::new() }],
            ..PreviewOptions::default()
        })
        .contains("pose sheet")
    );
}

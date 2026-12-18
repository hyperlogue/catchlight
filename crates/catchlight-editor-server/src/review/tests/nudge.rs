use catchlight_core::{Model, ModelNodeKind};

use super::clips::{moment, put};
use super::*;

fn code(reply: Reply) -> ErrorCode {
    match reply {
        Reply::Err { code, .. } => code,
        other => panic!("{other:?}"),
    }
}

fn nudged(node: &str, offsets: Vec<[f32; 2]>, translate: Option<[f32; 2]>) -> NudgedNode {
    NudgedNode {
        node: NodeId::new(node).unwrap(),
        offsets,
        translate,
        rotate: None,
        scale: None,
        approximate_under: None,
    }
}

fn nudge_at(place: Option<ReviewPlace>, nodes: Vec<NudgedNode>) -> ReviewPlace {
    ReviewPlace {
        nudge: Some(ReviewNudge { nodes }),
        ..place.unwrap_or(ReviewPlace {
            moment: None,
            camera: None,
            spot: None,
            parts: Vec::new(),
            compare: None,
            nudge: None,
        })
    }
}

impl Fixture {
    fn say_nudge(&mut self, place: ReviewPlace, body: &str) -> Reply {
        let session = self.session;
        self.send(Command::ReviewThreadAdd {
            session,
            target: ReviewTarget::Model,
            author: human(),
            body: body.into(),
            pose: Vec::new(),
            images: Vec::new(),
            key: None,
            version: None,
            place: Some(place),
            options: Vec::new(),
        })
    }
}

#[test]
fn a_nudge_is_kept_with_its_comment_and_stands_in_for_words() {
    let mut f = Fixture::new();
    let session = f.session;
    f.put_clip(put(session, None, "head turn", None), None)
        .unwrap();
    let rev = f.rev();
    let place = nudge_at(
        Some(moment(1, 1, 0.75, None)),
        vec![
            nudged("fringe", vec![[0.0, 0.0], [2.5, -4.0]], None),
            NudgedNode {
                rotate: Some(0.1),
                scale: Some([1.2, 1.2]),
                ..nudged("arm", Vec::new(), Some([3.0, 0.0]))
            },
        ],
    );
    let thread = match f.say_nudge(place.clone(), "  ") {
        Reply::Ok {
            body: ResponseBody::ReviewThread { thread },
            ..
        } => thread,
        other => panic!("a nudge alone is a comment: {other:?}"),
    };
    assert_eq!(thread.comments[0].place.as_ref(), Some(&place));
    assert_eq!(
        f.review().threads[0].comments[0].place.as_ref(),
        Some(&place)
    );
    assert_eq!(f.rev(), rev, "a nudge changes no model");

    // On its own it is a place, as a camera is.
    let alone = nudge_at(None, vec![nudged("fringe", Vec::new(), Some([1.0, 0.0]))]);
    let Reply::Ok {
        body: ResponseBody::ReviewThread { thread },
        ..
    } = f.say_nudge(alone.clone(), "like this")
    else {
        panic!("a nudge at the thread's pose is kept");
    };
    assert_eq!(thread.comments[0].place, Some(alone));
}

#[test]
fn a_nudge_moves_each_node_once_by_finite_amounts() {
    let mut f = Fixture::new();
    let refused =
        |f: &mut Fixture, nodes: Vec<NudgedNode>| code(f.say_nudge(nudge_at(None, nodes), "x"));
    assert_eq!(refused(&mut f, Vec::new()), ErrorCode::BadRequest);
    assert_eq!(
        refused(
            &mut f,
            vec![
                nudged("a", Vec::new(), Some([1.0, 0.0])),
                nudged("a", Vec::new(), Some([0.0, 1.0])),
            ]
        ),
        ErrorCode::BadRequest,
        "named twice"
    );
    assert_eq!(
        refused(&mut f, vec![nudged("a", vec![[f32::NAN, 0.0]], None)]),
        ErrorCode::BadRequest
    );
    assert_eq!(
        refused(
            &mut f,
            vec![NudgedNode {
                scale: Some([0.0, 1.0]),
                ..nudged("a", Vec::new(), None)
            }]
        ),
        ErrorCode::BadRequest,
        "a zero scale"
    );
    assert_eq!(
        refused(&mut f, vec![nudged("a", Vec::new(), None)]),
        ErrorCode::BadRequest,
        "moves nothing"
    );
    let many = (0..65)
        .map(|i| nudged(&format!("n{i}"), Vec::new(), Some([1.0, 0.0])))
        .collect();
    assert_eq!(refused(&mut f, many), ErrorCode::LimitExceeded);
    assert!(f.review().threads.is_empty());
}

/// Lan, with the review room's renderer.
fn lan() -> (Fixture, Model) {
    let bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/characters/lan.clm"
    ))
    .unwrap();
    let editor = Editor::new();
    let mut attachments = Attachments::none();
    attachments.insert("model", bytes.clone());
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
    let f = Fixture {
        editor,
        session,
        events: Arc::default(),
        next: 1,
    };
    (f, Model::from_clm_bytes(&bytes).unwrap())
}

/// The part with the most vertices, which draws something large.
fn largest_part(model: &Model) -> (NodeId, usize) {
    model
        .node_ids()
        .filter(|id| {
            matches!(
                model.node(id).map(|n| &n.kind),
                Some(ModelNodeKind::Part(_))
            )
        })
        .filter_map(|id| Some((id.clone(), model.node_mesh(id)?.vertex_count())))
        .max_by_key(|(_, count)| *count)
        .unwrap()
}

fn halves(png: &[u8], cell: [u32; 2]) -> (image::RgbaImage, image::RgbaImage) {
    let image = image::load_from_memory(png).unwrap().into_rgba8();
    let left = image::imageops::crop_imm(&image, 0, 0, cell[0], cell[1]).to_image();
    let right = image::imageops::crop_imm(&image, cell[0] + 4, 0, cell[0], cell[1]).to_image();
    (left, right)
}

impl Fixture {
    fn draw_nudge(&mut self, thread: ThreadId) -> (NudgeRenderInfo, Vec<u8>) {
        self.next += 1;
        let session = self.session;
        match self.editor.handle_with(
            Request::new(
                self.next,
                Command::ReviewNudgeRender {
                    session,
                    thread,
                    comment: None,
                    camera: None,
                    size: Some([160, 160]),
                },
            ),
            Attachments::none(),
        ) {
            (
                Reply::Ok {
                    body: ResponseBody::NudgeRender { render },
                    ..
                },
                Some(payload),
            ) => (render, payload.bytes),
            other => panic!("{other:?}"),
        }
    }

    fn thread_of(&mut self, reply: Reply) -> ThreadId {
        match reply {
            Reply::Ok {
                body: ResponseBody::ReviewThread { thread },
                ..
            } => thread.thread,
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn a_nudge_draws_beside_the_frame_it_was_made_on_and_commits_nothing() {
    let _gpu = crate::clip_render::test_gpu();
    let (mut f, model) = lan();
    let session = f.session;
    f.put_clip(put(session, None, "head turn", None), None)
        .unwrap();
    let rev = f.rev();
    let (part, vertices) = largest_part(&model);

    let shifted = vec![[60.0, 0.0]; vertices];
    let at_moment = nudge_at(
        Some(moment(1, 1, 1.0, None)),
        vec![NudgedNode {
            node: part.clone(),
            offsets: shifted,
            translate: None,
            rotate: None,
            scale: None,
            approximate_under: None,
        }],
    );
    let thread = f.say_nudge(at_moment, "lower");
    let thread = f.thread_of(thread);
    let (render, png) = f.draw_nudge(thread);
    assert_eq!([render.width, render.height], [160 * 2 + 4, 160]);
    assert!(render.skipped.is_empty(), "{:?}", render.skipped);
    let (before, after) = halves(&png, render.cell);
    assert_ne!(before, after, "the nudged frame differs");
    assert_eq!(f.rev(), rev, "drawing a nudge is no edit");

    // At the thread's pose, moved whole; and a node the model lacks is
    // named and left alone.
    let at_pose = nudge_at(
        None,
        vec![
            nudged(part.as_ref(), Vec::new(), Some([0.0, 80.0])),
            nudged("no_such_part", Vec::new(), Some([5.0, 0.0])),
        ],
    );
    let thread = f.say_nudge(at_pose, "up");
    let thread = f.thread_of(thread);
    let (render, png) = f.draw_nudge(thread);
    assert_eq!(render.skipped, [NodeId::new("no_such_part").unwrap()]);
    let (before, after) = halves(&png, render.cell);
    assert_ne!(before, after);

    // A mesh the offsets no longer fit is drawn unmoved.
    let misfit = nudge_at(None, vec![nudged(part.as_ref(), vec![[9.0, 9.0]], None)]);
    let thread = f.say_nudge(misfit, "x");
    let thread = f.thread_of(thread);
    let (render, png) = f.draw_nudge(thread);
    assert_eq!(render.skipped, [part]);
    let (before, after) = halves(&png, render.cell);
    assert_eq!(before, after);

    let plain = f.at(None, Vec::new(), human());
    let plain = f.thread_of(plain);
    assert_eq!(
        code(f.send(Command::ReviewNudgeRender {
            session,
            thread: plain,
            comment: None,
            camera: None,
            size: None,
        })),
        ErrorCode::BadRequest,
        "a thread with no nudge"
    );
}

#[test]
fn a_nudge_names_the_mesh_group_that_warps_each_part_after_it() {
    let (mut f, model) = lan();
    let group_above = |id: &NodeId| {
        let mut at = model.node(id)?.parent()?.clone();
        loop {
            let node = model.node(&at)?;
            if matches!(node.kind, ModelNodeKind::MeshGroup(_)) {
                return Some(at);
            }
            at = node.parent()?.clone();
        }
    };
    let warped = model
        .node_ids()
        .find(|id| {
            matches!(
                model.node(id).map(|n| &n.kind),
                Some(ModelNodeKind::Part(_))
            ) && group_above(id).is_some()
        })
        .unwrap();
    let free = model
        .node_ids()
        .find(|id| group_above(id).is_none())
        .unwrap();

    let mut claimed = nudged(free.as_ref(), Vec::new(), Some([1.0, 0.0]));
    claimed.approximate_under = Some(warped.clone());
    let place = nudge_at(
        None,
        vec![
            nudged(warped.as_ref(), Vec::new(), Some([1.0, 0.0])),
            claimed,
        ],
    );
    let thread = f.say_nudge(place, "like this");
    let thread = f.thread_of(thread);
    let kept = f
        .review()
        .threads
        .into_iter()
        .find(|t| t.thread == thread)
        .unwrap();
    let nodes = &kept.comments[0]
        .place
        .as_ref()
        .unwrap()
        .nudge
        .as_ref()
        .unwrap()
        .nodes;
    assert_eq!(nodes[0].approximate_under, group_above(warped));
    assert_eq!(
        nodes[1].approximate_under, None,
        "the editor's to say, not the client's"
    );
}

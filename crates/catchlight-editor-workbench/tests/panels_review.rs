#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

//! The review panel: threads from start to resolved, images and their
//! markup, an agent's work arriving while the panel is open, and the badges
//! other panels show.

mod common;

use std::io::Cursor;
use std::path::Path;
use std::time::Duration;

use catchlight_core::Vec2;
use catchlight_editor_protocol::{
    Command, NodeId, ResponseBody, ReviewAuthor, ReviewIdentity, ReviewTarget, SessionId, SlotId,
    ThreadId, ThreadStatus,
};
use catchlight_editor_workbench::panels::review::markup::{MarkupFrame, MarkupTool};
use catchlight_editor_workbench::panels::review::{
    AgentPhase, DraftAt, ImageState, ReviewPanel, Reviewer, SENDING, picture,
};
use catchlight_editor_workbench::workspace::{SidePanel, SideTab};
use catchlight_editor_workbench::{Clock as _, NoticeLevel, PointerEvent, Workbench};

use common::{Bench, add_group, add_param, body, gated, granted, root};

fn png(width: u32, height: u32) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(width, height, image::Rgba([200, 40, 40, 255]));
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn jpeg(width: u32, height: u32) -> Vec<u8> {
    let image = image::RgbImage::from_pixel(width, height, image::Rgb([20, 40, 200]));
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
    out.into_inner()
}

/// A session with a `Head` group selected.
fn review() -> (Bench, SessionId, NodeId) {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    let wb = &mut bench.workbench;
    // The review room's: the setup's edits draft no threads.
    wb.set_manual_mode(false).unwrap();
    let session = wb.new_session().unwrap();
    let top = root(wb, session);
    let head = match wb.send(add_group(session, top, "Head")).unwrap().body {
        ResponseBody::Node { node, .. } => node,
        other => panic!("expected Node, got {other:?}"),
    };
    wb.select(session, Some(head.clone())).unwrap();
    (bench, session, head)
}

/// `welded_seam.clm`, whose parts `upper` and `lower` carry vertex slots.
fn welded() -> (Bench, SessionId, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("welded_seam.clm");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/models/welded_seam.clm"),
        &file,
    )
    .unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    bench.workbench.set_manual_mode(false).unwrap();
    let session = common::open_copy(&mut bench, &file);
    (bench, session, dir)
}

fn node_named(wb: &Workbench, session: SessionId, name: &str) -> NodeId {
    let model = wb.replica(session).unwrap().model();
    model
        .node_ids()
        .find(|id| {
            model
                .node(id)
                .is_some_and(|n| n.properties.name.as_str() == name)
        })
        .unwrap()
        .clone()
}

fn panel(wb: &Workbench, session: SessionId) -> ReviewPanel {
    wb.review_panel(session).unwrap()
}

fn agent() -> ReviewIdentity {
    ReviewIdentity {
        id: "agent-1".into(),
        name: "Fixer".into(),
    }
}

/// The agent takes what was sent, as an agent's harness does.
fn agent_takes(bench: &Bench, session: SessionId) {
    let fetched = body(bench.agent(Command::ReviewFetch {
        session,
        agent: agent(),
    }));
    let ResponseBody::ReviewFetched {
        batch: Some(batch), ..
    } = fetched
    else {
        panic!("nothing waited: {fetched:?}");
    };
    body(bench.agent(Command::ReviewAck {
        session,
        agent: agent(),
        batch,
    }));
}

fn errors(wb: &Workbench) -> Vec<String> {
    wb.notices()
        .iter()
        .filter(|n| n.level == NoticeLevel::Error)
        .map(|n| n.text.clone())
        .collect()
}

#[test]
fn an_empty_review_invites_a_comment_on_the_selection() {
    let (bench, session, head) = review();
    let wb = &bench.workbench;
    let shown = panel(wb, session);
    assert_eq!(shown.agent.phase, AgentPhase::Absent);
    assert_eq!(shown.agent.name, "No agent connected");
    assert_eq!(shown.agent.detail, "Comments wait here until one joins");
    assert!(shown.connect);
    assert!(!shown.send.enabled);
    assert_eq!(shown.send.label, "Send to agent");
    assert_eq!(shown.send.title, "Nothing new to send");
    assert_eq!(
        (
            shown.tabs[0].label,
            shown.tabs[0].count,
            shown.tabs[0].active
        ),
        ("Open", 0, true)
    );
    let new = shown.new_comment.unwrap();
    assert_eq!(new.target, ReviewTarget::Node { node: head });
    assert_eq!((new.label, new.name.as_str()), ("Comment on", "Head"));
    assert!(shown.composer.is_none() && shown.threads.is_empty());
    assert!(shown.empty.unwrap().starts_with("Select anything"));
    assert!(shown.kept.is_none(), "nothing to keep yet");

    let status = wb.review_status(session);
    assert_eq!(
        (status.label.as_str(), status.send),
        ("Connect an agent", None)
    );
    assert!(status.connect, "choosing it opens the connect card");
    assert_eq!(status.tab_count, 0);
}

#[test]
fn a_thread_goes_from_written_to_resolved() {
    let (mut bench, session, head) = review();
    let param = add_param(&mut bench.workbench, session);
    let wb = &mut bench.workbench;
    wb.set_reviewer(Some(Reviewer {
        id: "u1".into(),
        name: "Ana".into(),
    }));
    wb.replica_mut(session)
        .unwrap()
        .select_param(Some(param.clone()));
    wb.replica_mut(session).unwrap().set_param(&param, 0.5);

    wb.comment_on_selection(session).unwrap();
    let composer = panel(wb, session).composer.unwrap();
    let offered: Vec<_> = composer.choices.iter().map(|c| c.target.clone()).collect();
    assert_eq!(
        offered,
        [
            ReviewTarget::Node { node: head },
            ReviewTarget::Param {
                param: param.clone()
            },
            ReviewTarget::Model,
        ]
    );
    assert!(composer.choices[0].active);
    assert_eq!(composer.choices[0].title, "Node: Head");
    assert_eq!(composer.field, "Comment on Head");
    assert!(composer.attachments.needs_text && composer.attachments.can_attach);
    assert!(!composer.attachments.can_submit("  ") && composer.attachments.can_submit("ok"));
    assert!(panel(wb, session).new_comment.is_none());

    assert!(wb.submit_comment(session, "  ").is_err(), "nothing to say");
    assert_eq!(errors(wb), ["Write a comment or attach an image."]);
    let thread = wb.submit_comment(session, "  Tilt the head more ").unwrap();
    let shown = panel(wb, session);
    assert!(shown.composer.is_none(), "the composer closes");
    let card = &shown.threads[0];
    assert!(card.focused && card.has_pose && !card.attention);
    assert_eq!(card.target.name, "Head");
    assert_eq!(
        (card.target_note, card.target_title.as_str()),
        ("Node", "Show Head")
    );
    let comment = &card.comments[0];
    assert_eq!(comment.body.as_deref(), Some("Tilt the head more"));
    assert_eq!(
        (comment.author.as_str(), comment.delivery),
        ("You", Some("Not sent"))
    );
    assert!(comment.deletable);
    assert_eq!(shown.send.label, "Send to agent · 1");
    assert!(shown.send.enabled);
    let send = wb.review_status(session).send.unwrap();
    assert_eq!((send.label.as_str(), send.enabled), ("Send · 1", true));
    assert_eq!(
        shown.kept.unwrap().text,
        "Save the model to keep these comments."
    );

    // The pose it was written at comes back.
    wb.replica_mut(session).unwrap().set_param(&param, -1.0);
    wb.restore_thread_pose(session, thread).unwrap();
    assert_eq!(wb.replica(session).unwrap().param_value(&param), Some(0.5));

    // Until the send's job is done, Send waits.
    wb.send_review(session).unwrap();
    assert!(!panel(wb, session).send.enabled);
    assert!(!wb.review_status(session).send.unwrap().enabled);
    assert_eq!(wb.send_review(session).unwrap_err().message, SENDING);
    bench.settle();
    let wb = &mut bench.workbench;
    assert!(wb.jobs().is_empty());
    let shown = panel(wb, session);
    assert_eq!(shown.threads[0].comments[0].delivery, Some("Sent"));
    assert!(!shown.threads[0].comments[0].deletable);
    assert_eq!(shown.agent.detail, "Comments wait here until one joins");

    // The agent takes it and replies; the change arrives through the host's
    // events while the panel is open.
    agent_takes(&bench, session);
    bench.workbench.pump();
    let shown = panel(&bench.workbench, session);
    assert_eq!(shown.agent.phase, AgentPhase::Working);
    assert_eq!(shown.agent.name, "Fixer");
    assert_eq!(shown.threads[0].comments[0].delivery, Some("Seen"));
    assert_eq!(
        shown.threads[0].holder.as_deref(),
        Some("Fixer is working on this…")
    );
    body(bench.agent(Command::ReviewCommentAdd {
        session,
        thread,
        author: ReviewAuthor::Agent {
            id: "agent-1".into(),
            name: "Fixer".into(),
        },
        body: "Done, see v1".into(),
        images: Vec::new(),
        key: None,
        version: None,
        place: None,
        options: Vec::new(),
    }));
    bench.workbench.pump();
    let wb = &mut bench.workbench;
    let shown = panel(wb, session);
    let card = &shown.threads[0];
    assert!(card.attention && card.holder.is_none(), "{card:?}");
    let reply = &card.comments[1];
    assert!(reply.agent && reply.delivery.is_none() && !reply.deletable);
    assert_eq!(reply.author, "Fixer");
    let status = wb.review_status(session);
    assert_eq!((status.replied, status.tab_count), (1, 1));
    assert!(status.attention);

    // A reply of our own, then resolving and reopening.
    wb.open_reply(session, thread).unwrap();
    let form = panel(wb, session).threads[0].reply.clone().unwrap();
    assert_eq!(form.field, "Reply on Head");
    wb.submit_reply(session, thread, "Thanks").unwrap();
    let shown = panel(wb, session);
    assert!(shown.threads[0].reply.is_none(), "the form closes");
    assert_eq!(shown.threads[0].comments.len(), 3);
    assert_eq!(shown.threads[0].resolve, "Resolve");
    assert_eq!(shown.threads[0].resolve_to, ThreadStatus::Resolved);

    wb.set_thread_status(session, thread, ThreadStatus::Resolved)
        .unwrap();
    let shown = panel(wb, session);
    assert!(shown.threads.is_empty());
    assert_eq!((shown.tabs[0].count, shown.tabs[1].count), (0, 1));
    assert_eq!(
        shown.empty,
        Some(
            "Select anything in the model and leave a comment. Send them together when you are ready."
        )
    );
    wb.focus_thread(session, Some(thread)).unwrap();
    let shown = panel(wb, session);
    assert!(shown.tabs[1].active, "focusing shows the thread's tab");
    assert_eq!(
        (shown.threads[0].resolve, shown.threads[0].resolve_icon),
        ("Reopen", "undo")
    );
    wb.set_thread_status(session, thread, ThreadStatus::Open)
        .unwrap();
    assert!(panel(wb, session).threads.is_empty(), "the tab stays put");
    wb.set_review_tab(session, ThreadStatus::Open).unwrap();
    assert_eq!(panel(wb, session).threads.len(), 1);
}

#[test]
fn a_webp_image_is_attached_and_drawn() {
    let (mut bench, session, _head) = review();
    let wb = &mut bench.workbench;
    let image = image::RgbaImage::from_pixel(6, 4, image::Rgba([10, 200, 30, 255]));
    let mut webp = Cursor::new(Vec::new());
    image.write_to(&mut webp, image::ImageFormat::WebP).unwrap();
    wb.compose(session, Some(ReviewTarget::Model)).unwrap();
    wb.attach_image(session, DraftAt::Composer, webp.into_inner())
        .unwrap();
    let strip = panel(wb, session).composer.unwrap().attachments;
    let attached = &strip.images[0].image;
    assert_eq!((attached.media_type, attached.size), ("image/webp", [6, 4]));
    let drawn = picture(&attached.bytes).unwrap();
    assert_eq!((drawn.width, drawn.height), (6, 4));
    assert_eq!(drawn.rgba[..4], [10, 200, 30, 255]);
}

#[test]
fn a_capture_of_the_canvas_lands_on_the_comment() {
    let (mut bench, session, _head) = review();
    let wb = &mut bench.workbench;
    wb.compose(session, Some(ReviewTarget::Model)).unwrap();
    wb.capture_for_review(session, DraftAt::Composer).unwrap();
    assert!(
        wb.export_frame(session).is_some(),
        "the app is asked to draw"
    );
    assert!(wb.capture_for_review(session, DraftAt::Composer).is_err());
    wb.deliver_export_frame(session, [4, 2], vec![9; 4 * 2 * 4])
        .unwrap();
    assert!(wb.export_frame(session).is_none());
    bench.settle();
    let strip = panel(&bench.workbench, session)
        .composer
        .unwrap()
        .attachments;
    assert_eq!(strip.images[0].image.size, [4, 2]);
    assert_eq!(strip.images[0].image.media_type, "image/png");
}

#[test]
fn the_workbench_bakes_the_marks_into_the_crop() {
    let (mut bench, session, _head) = review();
    let wb = &mut bench.workbench;
    wb.compose(session, Some(ReviewTarget::Model)).unwrap();
    wb.attach_image(session, DraftAt::Composer, png(600, 300))
        .unwrap();
    let replica = wb.replica_mut(session).unwrap();
    replica.open_markup(DraftAt::Composer, 0);
    let frame = MarkupFrame {
        min: Vec2::ZERO,
        size: Vec2::new(600.0, 300.0),
    };
    let at = |x: f32, y: f32| PointerEvent::primary(Vec2::new(x, y));
    replica.markup_pointer_down(&frame, &at(40.0, 40.0));
    replica.markup_pointer_move(&frame, &at(120.0, 80.0));
    replica.markup_pointer_up();
    replica.set_markup_tool(MarkupTool::Crop);
    replica.markup_pointer_down(&frame, &at(20.0, 20.0));
    replica.markup_pointer_move(&frame, &at(320.0, 220.0));
    replica.markup_pointer_up();
    wb.bake_markup(session).unwrap();
    bench.settle();

    let wb = &bench.workbench;
    assert!(wb.replica(session).unwrap().markup().is_none());
    let strip = panel(wb, session).composer.unwrap().attachments;
    let image = &strip.images[0].image;
    assert_eq!(image.size, [300, 200]);
    let baked = picture(&image.bytes).unwrap();
    let pixel = |x: u32, y: u32| {
        let at = ((y * baked.width + x) * 4) as usize;
        baked.rgba[at..at + 4].to_vec()
    };
    assert_eq!(
        pixel(20, 40),
        [0xff, 0x4d, 0x5e, 255],
        "the box's edge, inked"
    );
    assert_eq!(
        pixel(60, 40),
        [200, 40, 40, 255],
        "inside the box, untouched"
    );
}

#[test]
fn a_comment_carries_an_image_marked_up() {
    let (mut bench, session, _head) = review();
    let wb = &mut bench.workbench;
    wb.compose(session, Some(ReviewTarget::Model)).unwrap();
    wb.attach_image(session, DraftAt::Composer, png(600, 300))
        .unwrap();
    let strip = panel(wb, session).composer.unwrap().attachments;
    assert!(!strip.needs_text);
    assert!(strip.can_submit(""));
    assert_eq!(strip.images[0].image.size, [600, 300]);
    assert_eq!(strip.images[0].label, "Mark up attachment 1");

    let replica = wb.replica_mut(session).unwrap();
    assert!(replica.open_markup(DraftAt::Composer, 0));
    // Shown at half size, from (10, 10).
    let frame = MarkupFrame {
        min: Vec2::new(10.0, 10.0),
        size: Vec2::new(300.0, 150.0),
    };
    let at = |x: f32, y: f32| PointerEvent::primary(Vec2::new(x, y));
    assert!(
        !replica.markup_pointer_down(&frame, &at(400.0, 10.0)),
        "off the image"
    );
    assert!(replica.markup_pointer_down(&frame, &at(20.0, 20.0)));
    replica.markup_pointer_move(&frame, &at(60.0, 40.0));
    assert!(replica.markup_pointer_up());
    let (_, view) = replica.markup().unwrap();
    assert_eq!(view.stroke_width, 2.0);
    assert!(view.undo_enabled);
    let corners = [[20.0, 20.0], [100.0, 20.0], [100.0, 60.0], [20.0, 60.0]];
    for (point, [x, y]) in view.strokes[0].points.iter().zip(corners) {
        assert!(point.abs_diff_eq(Vec2::new(x, y), 1e-3), "{point}");
    }
    assert!(view.strokes[0].closed);

    // A slip is dropped; a crop replaces the one before it.
    replica.markup_pointer_down(&frame, &at(100.0, 100.0));
    replica.markup_pointer_move(&frame, &at(100.5, 100.5));
    assert!(!replica.markup_pointer_up());
    replica.set_markup_tool(MarkupTool::Crop);
    for to in [100.0, 160.0] {
        replica.markup_pointer_down(&frame, &at(10.0, 10.0));
        replica.markup_pointer_move(&frame, &at(to, 110.0));
        replica.markup_pointer_up();
    }
    let (_, view) = replica.markup().unwrap();
    assert_eq!(view.crops.len(), 1);
    assert_eq!(view.crops[0].max, Vec2::new(300.0, 200.0));
    let bake = replica.markup_bake().unwrap();
    assert_eq!((bake.size, bake.offset), ([300, 200], Vec2::ZERO));
    assert_eq!(bake.strokes.len(), 1, "the box; a crop draws nothing");
    replica.markup_undo();
    assert_eq!(replica.markup_bake().unwrap().size, [600, 300]);

    // The app bakes it; the attachment becomes the result.
    wb.finish_markup(session, png(300, 200)).unwrap();
    assert!(wb.replica(session).unwrap().markup().is_none());
    let strip = panel(wb, session).composer.unwrap().attachments;
    assert_eq!(strip.images[0].image.size, [300, 200]);

    let thread = wb.submit_comment(session, "").unwrap();
    let shown = panel(wb, session);
    let cell = &shown.threads[0].comments[0].images[0];
    assert_eq!(cell.media_type, "image/png");
    assert_eq!(cell.state, ImageState::NotLoaded);
    assert!(shown.threads[0].comments[0].body.is_none());
    let image = cell.image;
    wb.load_review_image(session, image).unwrap();
    assert!(
        wb.load_review_image(session, image).is_none(),
        "already on its way"
    );
    bench.settle();
    let shown = panel(&bench.workbench, session);
    let ImageState::Ready(bytes) = &shown.threads[0].comments[0].images[0].state else {
        panic!("not loaded");
    };
    assert_eq!(&bytes[..], &png(300, 200)[..]);
    assert_eq!(shown.threads[0].thread, thread);
}

#[test]
fn attachments_take_only_images_and_only_four() {
    let (mut bench, session, _head) = review();
    let dir = tempfile::tempdir().unwrap();
    let file = |name: &str, bytes: Vec<u8>| {
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    };
    let paths = vec![
        file("a.png", png(4, 4)),
        file("b.jpg", jpeg(5, 3)),
        file("c.txt", b"hello".to_vec()),
        file("d.png", png(4, 4)),
        file("e.png", png(4, 4)),
        file("f.png", png(4, 4)),
    ];
    let wb = &mut bench.workbench;
    wb.compose(session, Some(ReviewTarget::Model)).unwrap();
    wb.attach_files(session, DraftAt::Composer, paths).unwrap();
    bench.settle();
    let wb = &bench.workbench;
    let strip = panel(wb, session).composer.unwrap().attachments;
    assert_eq!(strip.images.len(), 4);
    assert_eq!(strip.images[1].image.media_type, "image/jpeg");
    assert_eq!(strip.images[1].image.size, [5, 3]);
    assert!(!strip.can_attach, "full");
    assert_eq!(
        errors(wb),
        [
            "Attach PNG, JPEG or WebP images.",
            "A comment holds up to 4 images."
        ]
    );

    let wb = &mut bench.workbench;
    assert!(
        wb.replica_mut(session)
            .unwrap()
            .remove_attachment(DraftAt::Composer, 0)
    );
    let strip = panel(wb, session).composer.unwrap().attachments;
    assert_eq!(strip.images.len(), 3);
    assert_eq!(strip.images[0].image.media_type, "image/jpeg");
    // Changing the target keeps the images.
    wb.comment_on_selection(session).unwrap();
    assert_eq!(
        panel(wb, session)
            .composer
            .unwrap()
            .attachments
            .images
            .len(),
        3
    );
    wb.compose(session, None).unwrap();
    assert!(panel(wb, session).composer.is_none());
}

#[test]
fn an_agent_thread_arrives_and_rows_show_their_badges() {
    let (mut bench, session, _dir) = welded();
    let head = node_named(&bench.workbench, session, "upper");
    let before = panel(&bench.workbench, session);
    assert!(before.threads.is_empty());

    let slot = SlotId::new("s1").unwrap();
    for target in [
        ReviewTarget::Node { node: head.clone() },
        ReviewTarget::Slot {
            node: head.clone(),
            slot,
        },
    ] {
        body(bench.agent(Command::ReviewThreadAdd {
            session,
            target,
            author: ReviewAuthor::Agent {
                id: "agent-1".into(),
                name: "Fixer".into(),
            },
            body: "Should this bend?".into(),
            pose: Vec::new(),
            images: Vec::new(),
            key: None,
            version: None,
            place: None,
            options: Vec::new(),
        }));
    }
    bench.workbench.pump();
    let wb = &mut bench.workbench;
    let shown = panel(wb, session);
    assert_eq!(shown.threads.len(), 2);
    assert_eq!(shown.threads[0].target.name, "upper · s1");
    assert_eq!(shown.threads[0].target.kind, "Vertex slot");
    assert!(shown.threads.iter().all(|t| t.attention));
    assert_eq!(
        shown.agent.phase,
        AgentPhase::Away,
        "heard from, not polling"
    );

    let marks = wb.review_marks(session);
    let badge = marks
        .badge(&ReviewTarget::Node { node: head.clone() }, "upper")
        .unwrap();
    assert_eq!(badge.count, 2, "a slot's thread counts toward its node");
    assert_eq!(badge.label, "2 open threads on upper");
    assert!(badge.attention && !badge.working);
    assert!(marks.badge(&ReviewTarget::Model, "Model").is_none());

    // Choosing the badge focuses the newest; following a thread selects
    // its node.
    wb.select(session, None).unwrap();
    wb.focus_thread(session, Some(badge.newest)).unwrap();
    assert!(
        panel(wb, session)
            .threads
            .iter()
            .any(|t| t.focused && t.thread == badge.newest)
    );
    wb.locate_thread(session, ThreadId(1)).unwrap();
    assert_eq!(wb.replica(session).unwrap().selection(), Some(&head));

    // Its target removed, a thread says so and following it selects
    // nothing.
    wb.select(session, None).unwrap();
    wb.send(Command::NodeDelete {
        session,
        node: head,
    })
    .unwrap();
    let card = panel(wb, session).threads[0].clone();
    assert!(card.missing);
    assert_eq!(card.target_note, "removed");
    assert!(card.target_title.ends_with("is no longer in the model"));
    wb.locate_thread(session, card.thread).unwrap();
    assert_eq!(wb.replica(session).unwrap().selection(), None);
}

#[test]
fn unsent_comments_and_threads_can_be_deleted() {
    let (mut bench, session, _head) = review();
    let wb = &mut bench.workbench;
    wb.compose(session, Some(ReviewTarget::Model)).unwrap();
    let thread = wb.submit_comment(session, "one").unwrap();
    wb.open_reply(session, thread).unwrap();
    wb.submit_reply(session, thread, "two").unwrap();
    let comments = panel(wb, session).threads[0].comments.clone();
    wb.delete_comment(session, thread, comments[1].comment)
        .unwrap();
    assert_eq!(panel(wb, session).threads[0].comments.len(), 1);
    wb.delete_thread(session, thread).unwrap();
    assert!(panel(wb, session).threads.is_empty());
    assert!(
        wb.delete_thread(session, thread).is_err(),
        "a refusal is also a notice"
    );
    assert_eq!(errors(wb).len(), 1);
}

#[test]
fn a_listening_agent_is_read_again_until_it_stops() {
    let (mut bench, session, _head) = review();
    assert!(bench.workbench.next_wake().is_none());
    body(bench.agent(Command::ReviewPoll {
        session,
        agent: agent(),
    }));
    bench.workbench.pump();
    let status = bench.workbench.review_status(session);
    assert_eq!(status.phase, AgentPhase::Listening);
    assert_eq!(
        (status.label.as_str(), status.detail.as_str()),
        ("Fixer", "listening")
    );
    assert_eq!(status.title, "Fixer: agent listening");
    let wake = bench.workbench.next_wake().unwrap();
    bench.clock.advance(Duration::from_secs(5));
    assert!(bench.clock.now() >= wake);
    assert!(
        bench.workbench.pump(),
        "a review due to be read again is a change"
    );
}

#[test]
fn a_thread_on_a_param_is_followed_to_it() {
    let (mut bench, session, _head) = review();
    let param = add_param(&mut bench.workbench, session);
    let wb = &mut bench.workbench;
    wb.compose(
        session,
        Some(ReviewTarget::Param {
            param: param.clone(),
        }),
    )
    .unwrap();
    let composer = panel(wb, session).composer.unwrap();
    assert_eq!(composer.choices[0].name, "Angle", "its own target first");
    assert_eq!(composer.choices[0].icon, "settings");
    let thread = wb.submit_comment(session, "range?").unwrap();
    wb.locate_thread(session, thread).unwrap();
    assert_eq!(wb.replica(session).unwrap().selected_param(), Some(&param));
}

#[test]
fn commenting_or_reading_a_thread_shows_the_review_tab() {
    let (mut bench, session, head) = review();
    let wb = &mut bench.workbench;
    // Manual mode's side panel has tabs to leave the review for.
    wb.set_manual_mode(true).unwrap();
    let side = |wb: &Workbench| wb.workspace(session).unwrap().side;
    wb.toggle_focus();

    wb.compose(session, Some(ReviewTarget::Node { node: head }))
        .unwrap();
    assert_eq!(side(wb), SidePanel::Review);
    let workspace = wb.workspace(session).unwrap();
    assert!(!workspace.focus, "the panel shows");
    let thread = wb.submit_comment(session, "Too wide").unwrap();

    wb.choose_side_tab(SideTab::Properties);
    wb.compose(session, None).unwrap();
    wb.focus_thread(session, None).unwrap();
    assert_eq!(side(wb), SidePanel::Properties, "closing asks for nothing");
    wb.focus_thread(session, Some(thread)).unwrap();
    assert_eq!(side(wb), SidePanel::Review);
}

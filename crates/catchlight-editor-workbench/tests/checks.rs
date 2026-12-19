//! The round card's checks: the agent's self-check `check all` kept
//! beside the round's version, as one calm line that opens to each check
//! and its problems in plain words, and a problem shown where it is.

mod common;

use std::path::Path;

use catchlight_editor_protocol::{
    CheckLevel, ClipKeyframe, ClipLane, Command, LaneInterpolation, ParamId, ResponseBody,
    ReviewAuthor,
};
use catchlight_editor_workbench::room::checks::CheckKind;
use catchlight_editor_workbench::room::clips::ClipRef;

use common::{Bench, body, granted};

fn claude() -> ReviewAuthor {
    ReviewAuthor::Agent {
        id: "claude:s1".into(),
        name: "Claude".into(),
    }
}

#[test]
fn the_round_card_tells_what_the_checks_kept_and_shows_a_problem_on_its_clip() {
    // Two halves welded at a seam; its one param shifts the top half.
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("seam.clm");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/models/welded_seam.clm"),
        &file,
    )
    .unwrap();
    let (host, storage) = granted(dir.path());
    let mut bench = Bench::over(host, storage);
    bench.workbench.set_manual_mode(false).unwrap();
    let session = common::open_copy(&mut bench, &file);
    let replica = bench.workbench.replica_mut(session).unwrap();
    replica.set_viewport([800, 600]);
    replica.fit_view();

    let saved = body(bench.agent(Command::VersionSave {
        session,
        label: None,
        summary: Some("Snappier shift".into()),
        author: claude(),
        key: None,
    }));
    let ResponseBody::Version { version } = saved else {
        panic!("{saved:?}")
    };
    let version = version.version;
    bench.workbench.pump();
    let card = bench.workbench.round_card(session).unwrap();
    assert_eq!(card.checks, None, "the agent has not run the checks");

    // The shift snaps in one frame, half a second in.
    let put = body(bench.agent(Command::ReviewClipPut {
        session,
        clip: None,
        title: "Snap".into(),
        timestep: 1.0 / 60.0,
        length: 60,
        lanes: vec![ClipLane {
            param: Some(ParamId::new("param-0").unwrap()),
            control: None,
            expression: None,
            viseme: None,
            interpolation: LaneInterpolation::Linear,
            keyframes: [(0, 0.0), (29, 0.0), (30, 1.0), (59, 1.0)]
                .into_iter()
                .map(|(frame, value)| ClipKeyframe { frame, value })
                .collect(),
        }],
        camera: Vec::new(),
        author: claude(),
        version: Some(version),
        note: None,
        key: None,
        no_sound: false,
    }));
    let ResponseBody::ReviewClipPut { clip, .. } = put else {
        panic!("{put:?}")
    };
    body(bench.agent(Command::CheckAll {
        session,
        version: Some(version),
        clips: Vec::new(),
        animations: Vec::new(),
        image: false,
        rect: None,
        sheet: false,
    }));
    bench.workbench.pump();

    let wb = &mut bench.workbench;
    let checks = wb.round_card(session).unwrap().checks.unwrap();
    assert_eq!(
        checks.line, "Agent’s checks: 2 failed",
        "the seams and the motion"
    );
    assert!(
        checks.title.ends_with("fail, motion 2 fail"),
        "the agent's own line: {}",
        checks.title
    );
    assert_eq!(checks.level, CheckLevel::Fail);
    assert!(checks.failed);
    assert!(!checks.open, "closed until asked");
    assert_eq!(checks.toggle, "Show");
    let groups: Vec<(CheckKind, &str)> = checks
        .groups
        .iter()
        .map(|g| (g.check, g.line.as_str()))
        .collect();
    assert_eq!(
        groups[0],
        (CheckKind::Rest, "At rest: not held against a drawing")
    );
    assert_eq!(groups[1].0, CheckKind::Seams);
    assert!(
        groups[1].1.ends_with(" gaps or tears where parts meet"),
        "{groups:?}"
    );
    assert_eq!(groups[2], (CheckKind::Motion, "2 places move unsteadily"));
    let tears: Vec<&str> = checks.groups[1]
        .problems
        .iter()
        .map(|p| p.text.as_str())
        .collect();
    assert!(
        tears
            .iter()
            .all(|t| t.starts_with("Upper pulls away from lower in ")),
        "by the parts' names: {tears:?}"
    );
    assert!(
        tears.iter().any(|t| t.ends_with(" times)")),
        "the same tear in other poses is listed once: {tears:?}"
    );
    wb.show_check_details(session, true);
    let checks = wb.round_card(session).unwrap().checks.unwrap();
    assert!(checks.open);
    assert_eq!(checks.toggle, "Hide");
    let problem = checks
        .groups
        .iter()
        .flat_map(|g| &g.problems)
        .find(|p| p.detail.starts_with("\"node-1\" jumps"))
        .unwrap();
    assert_eq!(problem.level, CheckLevel::Fail);
    assert!(
        problem.text.ends_with(" jumps in “Snap” at 0.50 s") && !problem.text.contains('"'),
        "by the part's name, on its clip: {}",
        problem.text
    );
    wb.show_check_details(session, false);
    assert!(!wb.round_card(session).unwrap().checks.unwrap().open);

    // Its clip is held, paused at the jump, with the jump boxed.
    wb.show_check(session, version, problem.index).unwrap();
    let timeline = wb.clip_timeline(session).unwrap();
    let held: Vec<ClipRef> = timeline
        .list
        .groups
        .iter()
        .flat_map(|g| &g.clips)
        .filter(|c| c.selected)
        .map(|c| c.clip.clone())
        .collect();
    assert_eq!(held, [ClipRef::Review(clip)]);
    assert_eq!(timeline.transport.unwrap().time_text, "0.50 / 0.98 s");
    bench.workbench.pump();
    let marks = bench
        .workbench
        .shown(session)
        .unwrap()
        .scene()
        .lock()
        .marks()
        .to_vec();
    assert_eq!(marks.len(), 1, "the jump's box is drawn");
}

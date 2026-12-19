//! Settling the review room: desktop notifications when a round or a
//! question lands in the background, the manual mode use counted per
//! project, the settings that show both, and the connect card's text on
//! each platform and in each state.

#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use catchlight_editor_protocol::{
    Command, NodeKindArg, NodePatch, ResponseBody, ReviewAuthor, ReviewIdentity, ReviewTarget,
    SessionId,
};
use catchlight_editor_workbench::Workbench;
use catchlight_editor_workbench::panels::review::Reviewer;
use catchlight_editor_workbench::room::alerts::SETTLE;
use catchlight_editor_workbench::room::connect::{
    CLI_INSTALL_PS1, CLI_INSTALL_SH, CliAt, DoorAddress, Environment, Platform, SKILL,
    SKILL_INSTALL, SKILL_OPTION,
};
use catchlight_editor_workbench::room::{UsageFile, WindowMemory};

use common::{Bench, gated, root};

fn claude() -> ReviewAuthor {
    ReviewAuthor::Agent {
        id: "claude:1".into(),
        name: "Claude".into(),
    }
}

/// A workbench as the window starts one, manual mode off, with its window
/// in the background.
fn room() -> (Bench, SessionId) {
    let (host, storage) = gated();
    let mut bench = Bench::over(host, storage);
    bench.workbench.set_manual_mode(false).unwrap();
    let session = bench.workbench.new_session().unwrap();
    bench.workbench.set_reviewer(Some(Reviewer {
        id: "u1".into(),
        name: "Ana".into(),
    }));
    bench.workbench.pump();
    bench.workbench.set_window_active(false);
    (bench, session)
}

fn save_version(bench: &Bench, session: SessionId, summary: &str) -> u64 {
    match common::body(bench.agent(Command::VersionSave {
        session,
        label: None,
        summary: Some(summary.into()),
        author: claude(),
        key: None,
    })) {
        ResponseBody::Version { version } => version.version,
        other => panic!("{other:?}"),
    }
}

/// An agent's comment on the model, pointing at `version` and offering
/// `options`.
fn agent_comment(
    bench: &Bench,
    session: SessionId,
    body: &str,
    version: Option<u64>,
    options: Vec<u64>,
) {
    common::body(bench.agent(Command::ReviewThreadAdd {
        session,
        target: ReviewTarget::Model,
        author: claude(),
        body: body.into(),
        pose: Vec::new(),
        images: Vec::new(),
        key: None,
        version,
        place: None,
        options,
    }));
}

fn put_clip(bench: &Bench, session: SessionId, version: u64) {
    common::body(bench.agent(Command::ReviewClipPut {
        session,
        clip: None,
        title: "Head turn".into(),
        timestep: 1.0 / 30.0,
        length: 30,
        lanes: Vec::new(),
        camera: Vec::new(),
        author: claude(),
        version: Some(version),
        note: None,
        key: None,
    }));
}

/// Pumps past the settling of a round.
fn settle(bench: &mut Bench) {
    bench.workbench.pump();
    bench.clock.advance(SETTLE + Duration::from_millis(10));
    bench.workbench.pump();
}

#[test]
fn a_round_presented_in_the_background_raises_one_notification() {
    let (mut bench, session) = room();
    let title = bench.workbench.tabs()[0].title.clone();

    let v1 = save_version(&bench, session, "first pass");
    settle(&mut bench);
    assert!(
        bench.workbench.take_desktop_notifications().is_empty(),
        "a version alone is not yet a round"
    );

    agent_comment(
        &bench,
        session,
        "Round 1: rigged the head and hair.\nDetails follow.",
        Some(v1),
        Vec::new(),
    );
    bench.workbench.pump();
    assert!(
        bench.workbench.take_desktop_notifications().is_empty(),
        "waits for the round to settle"
    );
    assert!(bench.workbench.next_wake().is_some(), "and wakes for it");
    settle(&mut bench);
    let told = bench.workbench.take_desktop_notifications();
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(
        told[0].title,
        format!("Claude presented round 1 of {title}")
    );
    assert_eq!(told[0].body, "Round 1: rigged the head and hair.");
    settle(&mut bench);
    assert!(
        bench.workbench.take_desktop_notifications().is_empty(),
        "once"
    );

    // Clips written for the next version present it too; with no comment,
    // the version's summary is the note.
    let v2 = save_version(&bench, session, "calmer fringe");
    put_clip(&bench, session, v2);
    settle(&mut bench);
    let told = bench.workbench.take_desktop_notifications();
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(
        told[0].title,
        format!("Claude presented round 2 of {title}")
    );
    assert_eq!(told[0].body, "calmer fringe");
    assert_eq!(bench.workbench.manual_usage().overall.rounds, 2);
}

#[test]
fn a_focused_window_or_the_setting_off_notifies_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (mut bench, session) = room();
    bench
        .workbench
        .set_window_memory(Some(WindowMemory::in_dir(dir.path())));
    assert!(bench.workbench.round_notifications(), "on by default");

    bench.workbench.set_window_active(true);
    let v1 = save_version(&bench, session, "one");
    agent_comment(&bench, session, "Have a look", Some(v1), Vec::new());
    settle(&mut bench);
    assert!(bench.workbench.take_desktop_notifications().is_empty());
    assert_eq!(
        bench.workbench.manual_usage().overall.rounds,
        1,
        "counted all the same"
    );

    bench.workbench.set_window_active(false);
    bench.workbench.set_round_notifications(false);
    assert!(!WindowMemory::in_dir(dir.path()).read().notify_rounds);
    let v2 = save_version(&bench, session, "two");
    agent_comment(&bench, session, "Again", Some(v2), Vec::new());
    agent_comment(&bench, session, "Which?", None, vec![v1, v2]);
    settle(&mut bench);
    assert!(bench.workbench.take_desktop_notifications().is_empty());

    let (host, storage) = gated();
    let mut next = Bench::over(host, storage);
    next.workbench
        .set_window_memory(Some(WindowMemory::in_dir(dir.path())));
    assert!(!next.workbench.round_notifications(), "remembered off");
    let settings = {
        next.workbench.open_settings();
        next.workbench.settings_view().unwrap()
    };
    assert!(!settings.notify.on);
}

#[test]
fn a_question_notifies_at_once_and_a_click_brings_its_tab_forward() {
    let (mut bench, session) = room();
    let title = bench.workbench.tabs()[0].title.clone();
    let v1 = save_version(&bench, session, "sway A");
    let v2 = save_version(&bench, session, "sway B");
    bench.workbench.new_session().unwrap();
    bench.workbench.pump();
    assert_ne!(bench.workbench.active(), Some(session));

    agent_comment(
        &bench,
        session,
        "Which sway do you prefer?",
        None,
        vec![v1, v2],
    );
    bench.workbench.pump();
    let told = bench.workbench.take_desktop_notifications();
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0].title, format!("Claude asks about {title}"));
    assert_eq!(told[0].body, "Which sway do you prefer?");

    assert!(bench.workbench.open_notified(&told[0].tag));
    assert_eq!(bench.workbench.active(), Some(session));
    assert!(bench.workbench.take_raise(), "the window comes forward");
    assert!(!bench.workbench.open_notified("round:999:1"), "no such tab");
}

#[test]
fn what_was_there_before_a_tab_opened_is_not_told() {
    let (mut bench, _) = room();
    let made = match common::body(bench.agent(Command::SessionNew {
        name: Some("Mika".into()),
        source: None,
    })) {
        ResponseBody::Session { session, .. } => session,
        other => panic!("{other:?}"),
    };
    let v1 = save_version(&bench, made, "done");
    agent_comment(&bench, made, "Here it is", Some(v1), Vec::new());
    agent_comment(&bench, made, "Pick one", None, vec![v1]);
    settle(&mut bench);
    assert!(bench.workbench.tabs().iter().any(|t| t.session == made));
    assert!(bench.workbench.take_desktop_notifications().is_empty());
}

fn opacity(wb: &mut Workbench, session: SessionId, value: f32) {
    let top = root(wb, session);
    let hat = match wb
        .send(Command::NodeAdd {
            session,
            parent: top,
            kind: NodeKindArg::Group,
            name: Some("Hat".into()),
            node: None,
        })
        .unwrap()
        .body
    {
        ResponseBody::Node { node, .. } => node,
        other => panic!("{other:?}"),
    };
    wb.send(Command::NodeSet {
        session,
        node: hat,
        patch: NodePatch {
            opacity: Some(value),
            ..NodePatch::default()
        },
    })
    .unwrap();
}

#[test]
fn manual_mode_use_is_counted_per_project_and_kept() {
    let dir = tempfile::tempdir().unwrap();
    let (mut bench, session) = room();
    let title = bench.workbench.tabs()[0].title.clone();
    let file = UsageFile::in_dir(dir.path());
    bench.workbench.set_usage_file(Some(file.clone()));

    bench.workbench.set_manual_mode(true).unwrap();
    opacity(&mut bench.workbench, session, 0.5);
    bench.clock.advance(Duration::from_secs(90));
    bench.workbench.set_manual_mode(false).unwrap();
    let v1 = save_version(&bench, session, "one");
    agent_comment(&bench, session, "Look", Some(v1), Vec::new());
    settle(&mut bench);

    let usage = file.read();
    assert_eq!(usage, bench.workbench.manual_usage(), "kept as counted");
    let overall = &usage.overall;
    assert_eq!(
        (
            overall.switched_on,
            overall.millis_on,
            overall.edits,
            overall.rounds
        ),
        (1, 90_000, 2, 1)
    );
    assert_eq!(overall.edits_by_kind.get("added"), Some(&1));
    assert_eq!(overall.edits_by_kind.get("opacity"), Some(&1));
    let project = usage.projects.get(&title).unwrap();
    assert_eq!(project.title, title);
    assert_eq!(project.counts, *overall);
    let text = String::from_utf8(std::fs::read(file.path()).unwrap()).unwrap();
    assert!(
        text.contains("Nothing in this file is ever sent anywhere"),
        "{text}"
    );

    bench.workbench.open_settings();
    let settings = bench.workbench.settings_view().unwrap();
    assert_eq!(
        settings.usage.summary,
        "Manual mode: on once for 1 min, 2 edits by hand in 1 round"
    );
    assert_eq!(
        settings.usage.kinds.as_deref(),
        Some("By kind: added 1, opacity 1")
    );
    assert_eq!(settings.usage.projects[0].title, title);
    assert!(
        settings
            .usage
            .note
            .contains("Nothing in this file is ever sent anywhere")
    );
    assert!(settings.usage.can_clear);

    // A window that opens with manual mode remembered on counts its time,
    // but not as a switch.
    let memory = tempfile::tempdir().unwrap();
    WindowMemory::in_dir(memory.path())
        .write(catchlight_editor_workbench::room::Remembered {
            manual_mode: true,
            notify_rounds: true,
            left_panel: None,
        })
        .unwrap();
    let (host, storage) = gated();
    let mut next = Bench::over(host, storage);
    next.workbench.set_manual_mode(false).unwrap();
    next.workbench.set_usage_file(Some(file.clone()));
    next.workbench
        .set_window_memory(Some(WindowMemory::in_dir(memory.path())));
    next.clock.advance(Duration::from_secs(60));
    next.workbench.flush_usage();
    let usage = file.read();
    assert_eq!(usage.overall.switched_on, 1);
    assert_eq!(usage.overall.millis_on, 150_000);

    bench.workbench.clear_usage();
    let settings = bench.workbench.settings_view().unwrap();
    assert_eq!(
        settings.usage.summary,
        "Manual mode: never switched on, 0 edits by hand in 0 rounds"
    );
    assert!(!settings.usage.can_clear);
    assert_eq!(file.read().overall, Default::default());
    bench.workbench.close_settings();
    assert!(bench.workbench.settings_view().is_none());
}

/// An environment with nothing installed, on `platform`.
fn bare(platform: Platform, home: Option<&Path>) -> Environment {
    Environment {
        platform,
        home: home.map(Path::to_path_buf),
        path: None,
        install_dirs: Vec::new(),
        own_dir: None,
        claude_dir: None,
        codex_dir: None,
    }
}

fn touch(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, b"").unwrap();
}

#[test]
fn with_no_cli_the_card_gives_the_install_command_and_the_skill_stays_optional() {
    let home = tempfile::tempdir().unwrap();
    let (mut bench, _) = room();
    let wb = &mut bench.workbench;
    wb.set_environment(bare(Platform::Linux, Some(home.path())));
    wb.open_connect();
    let card = wb.connect_card().unwrap();
    assert_eq!(card.cli.heading, "1. The CLI");
    assert_eq!(card.cli.missing, Some("CLI not found"));
    assert_eq!(card.cli.copy.as_ref().unwrap().text, CLI_INSTALL_SH);
    assert!(card.cli.done.is_none());
    assert!(card.prompt.heading.starts_with("2. Paste this into"));
    assert!(
        card.prompt
            .text
            .contains("`catchlight-editor-cli guide` first")
    );
    assert_eq!(card.skill.label, SKILL_OPTION);
    assert!(!card.skill.open, "folded until asked for");
    assert!(card.skill.installed.is_none());
    assert_eq!(card.skill.install.text, SKILL_INSTALL);
    assert!(card.skill.hint.contains("Node.js"));
    assert_eq!(card.connected, None);
    assert_eq!(card.not_connected, "No agent is connected yet.");
    wb.toggle_connect_skill();
    assert!(wb.connect_card().unwrap().skill.open);

    // Installed since: the card looks again as it opens.
    let bin = home.path().join(".local/bin");
    touch(&bin.join("catchlight-editor-cli"));
    for harness in [".codex", ".claude"] {
        touch(
            &home
                .path()
                .join(harness)
                .join("skills")
                .join(SKILL)
                .join("SKILL.md"),
        );
    }
    let mut environment = bare(Platform::Linux, Some(home.path()));
    environment.install_dirs = vec![bin.clone()];
    wb.set_environment(environment);
    wb.open_connect();
    let card = wb.connect_card().unwrap();
    assert_eq!(
        card.cli.done,
        Some(format!(
            "Found at {}",
            bin.join("catchlight-editor-cli").display()
        ))
    );
    assert!(card.cli.missing.is_none() && card.cli.copy.is_none());
    assert_eq!(
        card.skill.installed.as_deref(),
        Some("Installed for Claude Code and Codex")
    );
}

#[test]
fn the_card_shows_the_cli_bundled_beside_the_editor_and_the_prompt_runs_it_by_its_path() {
    let app = tempfile::tempdir().unwrap();
    let own = app.path().join("Catchlight Editor.app/Contents/MacOS");
    let cli = own.join("catchlight-editor-cli");
    touch(&cli);
    let (mut bench, _) = room();
    let wb = &mut bench.workbench;
    let mut environment = bare(Platform::MacOs, None);
    environment.own_dir = Some(own);
    wb.set_environment(environment.clone());
    wb.open_connect();
    let card = wb.connect_card().unwrap();
    assert_eq!(card.cli.done.as_deref(), Some("Comes with this app"));
    assert!(card.cli.missing.is_none() && card.cli.hint.is_none());
    let copy = card.cli.copy.unwrap();
    assert_eq!(copy.text, cli.display().to_string());
    assert_eq!(copy.copy, "Copy");
    let quoted = format!("'{}'", cli.display());
    let title = wb.tabs()[0].title.clone();
    assert!(
        card.prompt.text.starts_with(&format!(
            "Work on “{title}”, which is open in my Catchlight Editor. Run `{quoted} guide` first \
             and follow it, read the brief and my design preferences, then `{quoted} review \
             listen`. Show your work as rounds of review clips and act on the comments I send \
             you."
        )),
        "{}",
        card.prompt.text
    );

    // On PATH it is the bare name, even with a copy beside the Editor.
    let path = tempfile::tempdir().unwrap();
    touch(&path.path().join("catchlight-editor-cli"));
    environment.path = Some(path.path().as_os_str().to_owned());
    wb.set_environment(environment);
    wb.open_connect();
    let card = wb.connect_card().unwrap();
    assert_eq!(
        card.cli.done,
        Some(format!(
            "Found at {}",
            path.path().join("catchlight-editor-cli").display()
        ))
    );
    assert!(card.cli.copy.is_none());
    assert!(
        card.prompt
            .text
            .contains("Run `catchlight-editor-cli guide` first")
    );
}

#[test]
fn the_card_finds_the_cli_on_path_by_each_platforms_name() {
    let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    touch(&dirs[1].path().join("catchlight-editor-cli.exe"));
    let mut windows = bare(Platform::Windows, None);
    windows.path =
        Some(format!("{};{}", dirs[0].path().display(), dirs[1].path().display()).into());
    assert_eq!(
        windows.find_cli(),
        Some(CliAt::Installed(
            dirs[1].path().join("catchlight-editor-cli.exe")
        ))
    );
    let mut linux = windows;
    linux.platform = Platform::Linux;
    assert_eq!(linux.find_cli(), None, "no .exe off Windows");
}

#[test]
fn the_card_words_its_commands_for_each_platform() {
    let cases = [
        (
            Platform::Linux,
            "/run/user/1000/catchlight-editor/connection.json",
            CLI_INSTALL_SH,
            "Run in a terminal:",
            "CATCHLIGHT_EDITOR_CONNECTION='/run/user/1000/catchlight-editor/connection.json' \
             catchlight-editor-cli session list",
        ),
        (
            Platform::MacOs,
            "/Users/ana o'neil/.cache/catchlight-editor/connection.json",
            CLI_INSTALL_SH,
            "Run in Terminal:",
            r"CATCHLIGHT_EDITOR_CONNECTION='/Users/ana o'\''neil/.cache/catchlight-editor/connection.json' catchlight-editor-cli session list",
        ),
        (
            Platform::Windows,
            r"C:\Users\Ana O'Neil\AppData\Local\catchlight-editor\connection.json",
            CLI_INSTALL_PS1,
            "Run in PowerShell:",
            r"$env:CATCHLIGHT_EDITOR_CONNECTION = 'C:\Users\Ana O''Neil\AppData\Local\catchlight-editor\connection.json'; catchlight-editor-cli session list",
        ),
    ];
    let (mut bench, _) = room();
    let wb = &mut bench.workbench;
    for (platform, connection, install, run_in, check) in cases {
        wb.set_environment(bare(platform, None));
        wb.set_door(Some(DoorAddress {
            url: "http://127.0.0.1:7123".into(),
            connection: PathBuf::from(connection),
            found_by_default: false,
        }));
        wb.open_connect();
        let card = wb.connect_card().unwrap();
        let copy = card.cli.copy.clone().unwrap();
        assert_eq!(copy.text, install, "{platform:?}");
        assert_eq!(copy.heading, run_in, "{platform:?}");
        assert_eq!(card.skill.install.text, SKILL_INSTALL, "{platform:?}");
        let hint = card.cli.hint.clone().unwrap();
        assert!(
            hint.contains(if platform == Platform::Windows {
                "adds them to your PATH"
            } else {
                "~/.local/bin"
            }),
            "{platform:?}: {hint}"
        );
        assert_eq!(card.door[1], ("Connection file", connection.to_owned()));
        assert_eq!(card.door[2], ("Check", check.to_owned()), "{platform:?}");
        assert!(
            card.prompt.text.contains(&format!(
                "connection file is `{connection}`: set the environment variable \
                 CATCHLIGHT_EDITOR_CONNECTION"
            )),
            "{platform:?}: {}",
            card.prompt.text
        );
        assert!(
            card.prompt
                .text
                .contains("`catchlight-editor-cli guide` first")
        );

        wb.set_door(Some(DoorAddress {
            url: "http://127.0.0.1:7123".into(),
            connection: PathBuf::from(connection),
            found_by_default: true,
        }));
        let card = wb.connect_card().unwrap();
        assert_eq!(
            card.door[2],
            ("Check", "catchlight-editor-cli session list".to_owned())
        );
        assert!(
            !card.prompt.text.contains("CATCHLIGHT_EDITOR_CONNECTION"),
            "the CLI finds it unaided"
        );
    }
}

#[test]
fn the_card_shows_the_agent_once_it_connects() {
    let (mut bench, session) = room();
    bench.workbench.open_connect();
    assert!(bench.workbench.connect_card().unwrap().connected.is_none());
    let agent = ReviewIdentity {
        id: "claude:1".into(),
        name: "Claude".into(),
    };
    common::body(bench.agent(Command::ReviewPoll { session, agent }));
    bench.workbench.pump();
    let card = bench.workbench.connect_card().unwrap();
    assert_eq!(
        card.connected.as_deref(),
        Some("Connected: Claude, listening")
    );
}

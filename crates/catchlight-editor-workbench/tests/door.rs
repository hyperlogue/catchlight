#![expect(clippy::unwrap_used, reason = "a test aborts on a broken fixture")]

//! The agents' door: a client over HTTP drives the same host the workbench
//! shows, and what it does shows there.

mod common;

use std::path::Path;

use catchlight_editor_protocol::{Command, Connection, ErrorCode, Reply, Request, ReviewIdentity};
use catchlight_editor_server::connection::read_connection;
use catchlight_editor_server::launch::post;
use catchlight_editor_workbench::panels::review::AgentPhase;
use catchlight_editor_workbench::{Door, DoorOptions};

use common::{Bench, add_group, body, model_file, root, unrooted};

/// A door on a private connection file and any free port, so a test never
/// meets an editor someone is running.
fn door(bench: &Bench, dir: &Path) -> (Door, Connection) {
    let options = DoorOptions {
        connection: dir.join("connection.json"),
        port: Some(0),
    };
    let door = Door::open(bench.host.clone(), &options).unwrap();
    let record = read_connection(door.connection()).unwrap();
    (door, record)
}

/// One request through the door, as `catchlight-editor <command>` sends it.
fn client(record: &Connection, command: Command) -> Reply {
    let request = serde_json::to_string(&Request { id: 7, command }).unwrap();
    let reply = post(record, "/request", &request).unwrap();
    serde_json::from_slice(&reply).unwrap()
}

#[test]
fn the_door_is_recorded_with_no_root_and_leaves_with_its_editor() {
    let dir = tempfile::tempdir().unwrap();
    let (host, grants) = unrooted();
    let bench = Bench::over(host, grants);
    let (door, record) = door(&bench, dir.path());
    assert_eq!(record.url, door.url());
    assert_eq!(record.root, None);
    assert_eq!(record.pid, std::process::id());
    assert!(catchlight_editor_server::launch::live(&record));
    drop(door);
    assert!(!dir.path().join("connection.json").exists());
}

#[test]
fn a_clients_edit_shows_in_the_workbench() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lan.clm");
    model_file(&file);
    let (host, grants) = unrooted();
    let mut bench = Bench::over(host, grants);
    bench.workbench.open_file(&file).unwrap();
    bench.settle();
    let session = bench.workbench.active().unwrap();
    let parent = root(&bench.workbench, session);
    let (_door, record) = door(&bench, dir.path());

    body(client(&record, add_group(session, parent, "Head")));
    assert!(bench.workbench.pump());
    let model = bench.workbench.replica(session).unwrap().model();
    assert!(
        model
            .node_ids()
            .any(|id| model.node(id).unwrap().properties.name.as_str() == "Head")
    );
}

#[test]
fn a_session_a_client_opens_in_a_granted_folder_becomes_a_tab() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("lan.clm");
    let second = dir.path().join("mei.clm");
    model_file(&first);
    model_file(&second);
    let (host, grants) = unrooted();
    let mut bench = Bench::over(host, grants);
    bench.workbench.open_file(&first).unwrap();
    bench.settle();
    let (_door, record) = door(&bench, dir.path());

    let path = second.to_str().unwrap().to_owned();
    body(client(&record, Command::SessionOpen { path }));
    assert!(bench.workbench.pump());
    let titles: Vec<&str> = bench
        .workbench
        .tabs()
        .iter()
        .map(|tab| tab.title.as_str())
        .collect();
    assert_eq!(titles, ["lan", "mei"]);
}

#[test]
fn a_model_outside_every_granted_folder_is_refused_saying_how_to_open_it() {
    let dir = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let outside = elsewhere.path().join("mei.clm");
    model_file(&outside);
    let (host, grants) = unrooted();
    let bench = Bench::over(host, grants);
    let (_door, record) = door(&bench, dir.path());

    let path = outside.to_str().unwrap().to_owned();
    let Reply::Err { code, message, .. } = client(&record, Command::SessionOpen { path }) else {
        panic!("a model outside the granted folders was opened");
    };
    assert_eq!(code, ErrorCode::Io, "{message}");
    assert!(
        message.contains("outside every folder granted"),
        "{message}"
    );
    assert!(
        message.contains("drop it on the Editor's window or choose File > Open"),
        "{message}"
    );
}

#[test]
fn an_agent_joining_through_the_door_shows_in_review() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lan.clm");
    model_file(&file);
    let (host, grants) = unrooted();
    let mut bench = Bench::over(host, grants);
    bench.workbench.open_file(&file).unwrap();
    bench.settle();
    let session = bench.workbench.active().unwrap();
    assert_eq!(
        bench.workbench.review_status(session).phase,
        AgentPhase::Absent
    );
    let (_door, record) = door(&bench, dir.path());

    let agent = ReviewIdentity {
        id: "agent-1".into(),
        name: "Fixer".into(),
    };
    body(client(&record, Command::ReviewPoll { session, agent }));
    bench.workbench.pump();
    let status = bench.workbench.review_status(session);
    assert_eq!(status.phase, AgentPhase::Listening);
    assert_eq!(status.label, "Fixer");
}

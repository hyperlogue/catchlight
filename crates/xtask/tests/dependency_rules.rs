#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]
//! Workspace dependency rules that no single crate's manifest can state; they
//! are checked against the resolved graph so transitive violations fail too.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::process::Command;

const CLI: &str = "catchlight-cli";

const PLAYERS: [&str; 2] = ["catchlight-player", "catchlight-player-wasm"];

const NEVER_IN_THE_PLAYER: [&str; 9] = [
    "catchlight-auto-rig",
    "catchlight-project",
    "catchlight-project-file",
    "catchlight-editor-core",
    "catchlight-editor-protocol",
    "catchlight-editor-server",
    "catchlight-editor-view",
    "catchlight-editor-wasm",
    "catchlight-importer",
];

const VIEW: &str = "catchlight-editor-view";

/// The view is shared by the web and native editors, beside the host rather
/// than over it.
const NEVER_IN_THE_VIEW: [&str; 6] = [
    "catchlight-editor-protocol",
    "catchlight-editor-server",
    "catchlight-editor-wasm",
    "catchlight-player-wasm",
    "catchlight-wgpu",
    "catchlight-ui",
];

const ROOM: &str = "catchlight-editor-room";

/// The review room's rules reach the browser through wasm, so they read the
/// host's wire types but never the host itself, a binding or a renderer.
const NEVER_IN_THE_ROOM: [&str; 5] = [
    "catchlight-editor-server",
    "catchlight-editor-wasm",
    "catchlight-player-wasm",
    "catchlight-wgpu",
    "catchlight-ui",
];

const WORKBENCH: &str = "catchlight-editor-workbench";

/// The native Editor's behaviour is tested by plain `cargo test`, so no UI
/// toolkit or browser binding lies under it.
const NEVER_IN_THE_WORKBENCH: [&str; 8] = [
    "catchlight-editor-frame",
    "catchlight-ui",
    "gpui-kit",
    "gpui-fast",
    "gpui-pre",
    "gpui-component",
    "catchlight-editor-wasm",
    "catchlight-player-wasm",
];

const FRAME: &str = "catchlight-editor-frame";

/// The native Editor's renderer draws into a texture it is handed; the
/// window and the toolkit that present it stay above it.
const NEVER_IN_THE_FRAME: [&str; 7] = [
    "catchlight-ui",
    "gpui-kit",
    "gpui-fast",
    "gpui-pre",
    "gpui-component",
    "catchlight-editor-wasm",
    "catchlight-player-wasm",
];

/// The native Editor's window is a program: nothing builds on it.
const NATIVE_EDITOR: &str = "catchlight-editor";

const CLIENT: &str = "catchlight-editor-cli";

/// The agents' client runs where no display or GPU may be, and ships on its
/// own: it speaks the protocol and nothing more.
const NEVER_IN_THE_CLIENT: [&str; 10] = [
    "catchlight-editor",
    "catchlight-editor-server",
    "catchlight-editor-workbench",
    "catchlight-editor-frame",
    "catchlight-ui",
    "catchlight-wgpu",
    "gpui-kit",
    "gpui-fast",
    "gpui-pre",
    "wgpu",
];

/// The audio output the native Editor plays a clip's sound through.
const SOUND_OUTPUT: &str = "cpal";

/// Sound plays from the native Editor's window alone: the player and core
/// load and seek a voice without a device, and the workbench and host run
/// headless, where none may be.
const NEVER_PLAY_SOUND: [&str; 9] = [
    "catchlight-core",
    "catchlight-player",
    "catchlight-player-wasm",
    "catchlight-editor-view",
    "catchlight-editor-server",
    "catchlight-editor-workbench",
    "catchlight-editor-frame",
    "catchlight-editor-cli",
    "catchlight-ui",
];

const ABOVE_THE_LINE: [&str; 4] = [
    "catchlight-editor-protocol",
    "catchlight-editor-server",
    "catchlight-editor-cli",
    "catchlight-editor-wasm",
];

#[test]
fn the_cli_never_depends_on_the_editor_server_its_protocol_or_a_client() {
    never_depends(CLI, &ABOVE_THE_LINE);
}

#[test]
fn the_editor_client_never_depends_on_a_window_a_gpu_or_the_host() {
    never_depends_in(&metadata(), CLIENT, &NEVER_IN_THE_CLIENT, Edges::Built);
}

#[test]
fn core_never_depends_on_authoring_or_project_storage() {
    never_depends("catchlight-core", &NEVER_IN_THE_PLAYER);
}

#[test]
fn the_player_never_depends_on_anything_that_edits() {
    for player in PLAYERS {
        never_depends(player, &NEVER_IN_THE_PLAYER);
    }
}

#[test]
fn the_editor_view_never_depends_on_the_host_a_browser_or_a_renderer() {
    never_depends(VIEW, &NEVER_IN_THE_VIEW);
}

#[test]
fn the_review_room_never_depends_on_the_host_a_browser_or_a_renderer() {
    never_depends(ROOM, &NEVER_IN_THE_ROOM);
}

#[test]
fn the_editor_workbench_never_depends_on_a_ui_toolkit_or_a_browser() {
    never_depends(WORKBENCH, &NEVER_IN_THE_WORKBENCH);
}

#[test]
fn the_editor_frame_never_depends_on_a_ui_toolkit_or_a_browser() {
    never_depends(FRAME, &NEVER_IN_THE_FRAME);
}

#[test]
fn only_the_native_editor_plays_sound() {
    let metadata = metadata();
    for crate_name in NEVER_PLAY_SOUND {
        never_depends_in(&metadata, crate_name, &[SOUND_OUTPUT], Edges::WithTests);
    }
}

#[test]
fn nothing_depends_on_the_native_editor() {
    let metadata = metadata();
    let members: Vec<&str> = metadata["workspace_members"]
        .as_array()
        .expect("cargo metadata lists the workspace members")
        .iter()
        .map(|id| id.as_str().expect("a member id"))
        .collect();
    let names: Vec<&str> = metadata["packages"]
        .as_array()
        .expect("cargo metadata lists packages")
        .iter()
        .filter(|package| members.contains(&package["id"].as_str().unwrap_or_default()))
        .map(|package| package["name"].as_str().expect("a package name"))
        .collect();
    assert!(
        names.contains(&NATIVE_EDITOR),
        "{NATIVE_EDITOR} is not in the workspace; fix this test"
    );
    for member in names.into_iter().filter(|name| *name != NATIVE_EDITOR) {
        never_depends_in(&metadata, member, &[NATIVE_EDITOR], Edges::WithTests);
    }
}

fn never_depends(from: &str, forbidden: &[&str]) {
    never_depends_in(&metadata(), from, forbidden, Edges::WithTests);
}

/// Whether the crate's own dev-dependencies count.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Edges {
    /// What its tests build too.
    WithTests,
    /// Only what its library and binaries build.
    Built,
}

fn never_depends_in(metadata: &serde_json::Value, from: &str, forbidden: &[&str], edges: Edges) {
    let names: HashMap<&str, &str> = metadata["packages"]
        .as_array()
        .expect("cargo metadata lists packages")
        .iter()
        .map(|package| {
            (
                package["id"].as_str().expect("a package id"),
                package["name"].as_str().expect("a package name"),
            )
        })
        .collect();
    let id_of = |name: &str| -> Option<&str> {
        names
            .iter()
            .find(|(_, package)| **package == name)
            .map(|(id, _)| *id)
    };

    let nodes: HashMap<&str, &serde_json::Value> = metadata["resolve"]["nodes"]
        .as_array()
        .expect("cargo metadata resolves the graph")
        .iter()
        .map(|node| (node["id"].as_str().expect("a node id"), node))
        .collect();

    let root = id_of(from).unwrap_or_else(|| panic!("{from} is a workspace member"));
    let reached = closure(&nodes, root, edges);

    for name in forbidden {
        let id = id_of(name)
            .unwrap_or_else(|| panic!("{name} is not in the workspace; fix this test's list"));
        assert!(
            !reached.contains_key(id),
            "{from} depends on {name}, which it must not: {}",
            trail(&reached, &names, root, id),
        );
    }
}

fn metadata() -> serde_json::Value {
    // crates/xtask/ -> crates/ -> workspace root.
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the workspace root above the xtask manifest");
    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--format-version", "1"])
        .arg("--manifest-path")
        .arg(root.join("Cargo.toml"))
        .output()
        .expect("run cargo metadata");
    assert!(
        output.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("cargo metadata writes json")
}

/// Every package reachable from `root`, mapped to the package that reached it
/// first. Dev-dependency edges are followed out of `root` only, and only
/// with [`Edges::WithTests`]: a deeper crate's dev-dependencies are never
/// built into it.
fn closure<'a>(
    nodes: &HashMap<&'a str, &'a serde_json::Value>,
    root: &'a str,
    edges: Edges,
) -> HashMap<&'a str, Option<&'a str>> {
    let mut reached: HashMap<&str, Option<&str>> = HashMap::from([(root, None)]);
    let mut queue: VecDeque<&str> = VecDeque::from([root]);
    while let Some(id) = queue.pop_front() {
        let Some(node) = nodes.get(id) else { continue };
        for dep in node["deps"].as_array().into_iter().flatten() {
            let pkg = dep["pkg"].as_str().expect("a dep names a package");
            let kinds = dep["dep_kinds"].as_array();
            let dev_only = kinds.is_some_and(|kinds| {
                !kinds.is_empty() && kinds.iter().all(|kind| kind["kind"] == "dev")
            });
            if dev_only && (id != root || edges == Edges::Built) {
                continue;
            }
            if !reached.contains_key(pkg) {
                reached.insert(pkg, Some(id));
                queue.push_back(pkg);
            }
        }
    }
    reached
}

fn trail(
    reached: &HashMap<&str, Option<&str>>,
    names: &HashMap<&str, &str>,
    root: &str,
    id: &str,
) -> String {
    let mut hops = vec![id];
    let mut at = id;
    while at != root {
        let Some(Some(from)) = reached.get(at) else {
            break;
        };
        hops.push(from);
        at = from;
    }
    hops.reverse();
    hops.iter()
        .map(|hop| *names.get(hop).unwrap_or(hop))
        .collect::<Vec<_>>()
        .join(" -> ")
}

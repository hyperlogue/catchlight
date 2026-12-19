//! Editing many nodes at once: Id patterns, relative amounts, and the one
//! batch that sets them.

use std::fmt::Write as _;

use anyhow::{Result, anyhow, bail};
use catchlight_editor_protocol::{
    Command, EditOp, MotionResponse, NodeId, NodeInfo, NodeKind, NodePatch, Reply, ResponseBody,
    TreeNode,
};
use serde_json::{Map, Value, json};

use crate::cli::Cli;
use crate::compose::CapturedClient;
use crate::print::print_reply;
use crate::transport::Transport;

/// A number given to many nodes: `xF` multiplies, `+=F` and `-=F` add, a
/// bare number sets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Amount {
    Set(f32),
    Times(f32),
    Add(f32),
}

impl Amount {
    #[must_use]
    pub fn of(self, old: f32) -> f32 {
        match self {
            Self::Set(v) => v,
            Self::Times(k) => old * k,
            Self::Add(d) => old + d,
        }
    }
}

pub fn parse_amount(s: &str) -> Result<Amount> {
    let s = s.trim();
    let number = |t: &str| {
        t.trim()
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite())
            .ok_or_else(|| anyhow!("{s:?}: a number, xF, +=F or -=F"))
    };
    if let Some(rest) = s.strip_prefix('x') {
        Ok(Amount::Times(number(rest)?))
    } else if let Some(rest) = s.strip_prefix("+=") {
        Ok(Amount::Add(number(rest)?))
    } else if let Some(rest) = s.strip_prefix("-=") {
        Ok(Amount::Add(-number(rest)?))
    } else if s.starts_with('+') {
        bail!("{s:?}: += adds; a bare number sets")
    } else {
        Ok(Amount::Set(number(s)?))
    }
}

/// Comma-separated amounts, one a component.
pub fn parse_amounts<const N: usize>(s: &str) -> Result<[Amount; N]> {
    let parts: Vec<Amount> = s.split(',').map(parse_amount).collect::<Result<_>>()?;
    parts
        .try_into()
        .map_err(|_| anyhow!("expected {N} comma-separated amounts, got {s:?}"))
}

/// Whether `text` matches the glob `pattern`: `*` any run, `?` one char.
#[must_use]
pub fn glob(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    let (mut i, mut j) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while j < t.len() {
        if i < p.len() && (p[i] == '?' || p[i] == t[j]) {
            i += 1;
            j += 1;
        } else if i < p.len() && p[i] == '*' {
            star = Some((i, j));
            i += 1;
        } else if let Some((si, sj)) = star {
            i = si + 1;
            j = sj + 1;
            star = Some((si, sj + 1));
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

fn walk<'a>(node: &'a TreeNode, out: &mut Vec<&'a TreeNode>) {
    out.push(node);
    for child in &node.children {
        walk(child, out);
    }
}

/// The tree's nodes in tree order.
fn nodes(root: &TreeNode) -> Vec<&TreeNode> {
    let mut out = Vec::new();
    walk(root, &mut out);
    out
}

fn tree(remote: &mut CapturedClient<'_>) -> Result<TreeNode> {
    let session = remote.session;
    match remote.read(Command::NodeTree { session })? {
        ResponseBody::Tree { root } => Ok(root),
        _ => bail!("node_tree_get returned an unexpected body"),
    }
}

fn info(remote: &mut CapturedClient<'_>, node: &NodeId) -> Result<NodeInfo> {
    let session = remote.session;
    match remote.read(Command::NodeInfo {
        session,
        node: node.clone(),
    })? {
        ResponseBody::NodeInfo { node } => Ok(*node),
        _ => bail!("node_info returned an unexpected body"),
    }
}

/// The Ids of `root`'s nodes `patterns` match, in tree order; each pattern
/// must match one.
fn matching(root: &TreeNode, patterns: &[String]) -> Result<Vec<NodeId>> {
    let all = nodes(root);
    for pattern in patterns {
        if !all.iter().any(|n| glob(pattern, n.id.as_str())) {
            bail!("no node matches {pattern:?}");
        }
    }
    Ok(all
        .into_iter()
        .filter(|n| patterns.iter().any(|p| glob(p, n.id.as_str())))
        .map(|n| n.id.clone())
        .collect())
}

/// One field of one node, before and after.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub field: &'static str,
    pub old: String,
    pub new: String,
}

fn shown(values: &[f32]) -> String {
    let parts: Vec<String> = values.iter().map(ToString::to_string).collect();
    parts.join(",")
}

fn change(field: &'static str, old: &[f32], new: &[f32], out: &mut Vec<Change>) {
    if old != new {
        out.push(Change {
            field,
            old: shown(old),
            new: shown(new),
        });
    }
}

fn each<const N: usize>(amounts: [Amount; N], old: [f32; N]) -> [f32; N] {
    std::array::from_fn(|i| amounts[i].of(old[i]))
}

/// The numeric fields `node set` takes, as amounts, and the rest as values.
#[derive(Debug, Clone, Default)]
pub struct SetFields {
    pub translate: Option<[Amount; 3]>,
    pub rotate: Option<[Amount; 3]>,
    pub scale: Option<[Amount; 2]>,
    pub z_order: Option<Amount>,
    pub opacity: Option<Amount>,
    pub tint: Option<[Amount; 3]>,
    pub screen_tint: Option<[Amount; 3]>,
    pub mask_threshold: Option<Amount>,
    /// Name, texture, flags and blend mode, set as given.
    pub rest: NodePatch,
}

impl SetFields {
    /// The patch for `node`, and what it changes there.
    fn patch(&self, node: &NodeInfo) -> (NodePatch, Vec<Change>) {
        let mut patch = self.rest.clone();
        let mut changes = Vec::new();
        if let Some(a) = self.translate {
            let new = each(a, node.translate);
            change("translate", &node.translate, &new, &mut changes);
            patch.translate = Some(new);
        }
        if let Some(a) = self.rotate {
            let new = each(a, node.rotate);
            change("rotate", &node.rotate, &new, &mut changes);
            patch.rotate = Some(new);
        }
        if let Some(a) = self.scale {
            let new = each(a, node.scale);
            change("scale", &node.scale, &new, &mut changes);
            patch.scale = Some(new);
        }
        if let Some(a) = self.z_order {
            let new = a.of(node.z_order);
            change("z_order", &[node.z_order], &[new], &mut changes);
            patch.z_order = Some(new);
        }
        let scalar = |a: Option<Amount>, old: Option<f32>, field, changes: &mut Vec<Change>| {
            let (a, old) = (a?, old?);
            let new = a.of(old);
            change(field, &[old], &[new], changes);
            Some(new)
        };
        patch.opacity = scalar(self.opacity, node.opacity, "opacity", &mut changes);
        patch.mask_threshold = scalar(
            self.mask_threshold,
            node.mask_threshold,
            "mask_threshold",
            &mut changes,
        );
        let colour =
            |a: Option<[Amount; 3]>, old: Option<[f32; 3]>, field, changes: &mut Vec<Change>| {
                let (a, old) = (a?, old?);
                let new = each(a, old);
                change(field, &old, &new, changes);
                Some(new)
            };
        patch.tint = colour(self.tint, node.tint, "tint", &mut changes);
        patch.screen_tint = colour(
            self.screen_tint,
            node.screen_tint,
            "screen_tint",
            &mut changes,
        );
        let other = serde_json::to_value(&self.rest).unwrap_or(Value::Null);
        let held = serde_json::to_value(node).unwrap_or(Value::Null);
        if let Value::Object(fields) = other {
            for (field, value) in fields {
                let old = held.get(&field).cloned().unwrap_or(Value::Null);
                if old != value {
                    changes.push(Change {
                        field: static_field(&field),
                        old: plain(&old),
                        new: plain(&value),
                    });
                }
            }
        }
        (patch, changes)
    }
}

/// A field name of [`NodePatch`] with a static lifetime.
fn static_field(field: &str) -> &'static str {
    const FIELDS: [&str; 17] = [
        "name",
        "translate",
        "rotate",
        "scale",
        "z_order",
        "opacity",
        "enabled",
        "texture",
        "lock_to_root",
        "blend_mode",
        "tint",
        "screen_tint",
        "mask_threshold",
        "propagate_meshgroup",
        "mg_translate_children",
        "inputs",
        "period_s",
    ];
    FIELDS.into_iter().find(|f| *f == field).unwrap_or("field")
}

fn plain(value: &Value) -> String {
    match value {
        Value::Null => "none".to_owned(),
        Value::String(s) => s.clone(),
        Value::Array(items) => items.iter().map(plain).collect::<Vec<_>>().join(","),
        other => other.to_string(),
    }
}

/// What a command over many nodes changes on each, and the batch.
struct Plan {
    nodes: Vec<(NodeId, Vec<Change>)>,
    edits: Vec<EditOp>,
}

/// Prints `plan`, then applies it as one batch unless `dry_run`.
fn finish(cli: &Cli, remote: &mut CapturedClient<'_>, plan: Plan, dry_run: bool) -> Result<i32> {
    let changed: Vec<&(NodeId, Vec<Change>)> =
        plan.nodes.iter().filter(|(_, c)| !c.is_empty()).collect();
    let mut rev = None;
    if !dry_run && !plan.edits.is_empty() {
        let command = remote.batch(plan.edits)?;
        let reply = remote.send(command, Map::new())?;
        match reply {
            Reply::Ok { rev: r, .. } => rev = r,
            other => {
                print_reply(cli, &other);
                return Ok(1);
            }
        }
    }
    if cli.json {
        let nodes: Vec<Value> = changed
            .iter()
            .map(|(id, changes)| {
                json!({
                    "node": id,
                    "changes": changes
                        .iter()
                        .map(|c| json!({"field": c.field, "old": c.old, "new": c.new}))
                        .collect::<Vec<_>>(),
                })
            })
            .collect();
        println!(
            "{}",
            json!({"dry_run": dry_run, "rev": rev, "nodes": nodes})
        );
        return Ok(0);
    }
    let mut out = String::new();
    for (id, changes) in &changed {
        let fields: Vec<String> = changes
            .iter()
            .map(|c| {
                if changes.len() == 1 {
                    format!("{} → {}", c.old, c.new)
                } else {
                    format!("{} {} → {}", c.field, c.old, c.new)
                }
            })
            .collect();
        let _ = writeln!(out, "{id}: {}", fields.join(", "));
    }
    let count = changed.len();
    let nodes = if count == 1 { "node" } else { "nodes" };
    if dry_run {
        let _ = writeln!(out, "{count} {nodes} would change; nothing was changed");
    } else if count == 0 {
        let _ = writeln!(out, "nothing to change");
    } else {
        let _ = writeln!(
            out,
            "{count} {nodes} changed in one edit; `undo` takes it back"
        );
    }
    print!("{out}");
    Ok(0)
}

/// `node set PATTERN…`: the fields set on every node the patterns match.
pub fn set(
    cli: &Cli,
    stream: &mut Transport,
    patterns: &[String],
    fields: &SetFields,
    dry_run: bool,
) -> Result<i32> {
    let mut remote = CapturedClient::new(cli, stream)?;
    let root = tree(&mut remote)?;
    let mut plan = Plan {
        nodes: Vec::new(),
        edits: Vec::new(),
    };
    for id in matching(&root, patterns)? {
        let node = info(&mut remote, &id)?;
        let (patch, changes) = fields.patch(&node);
        if !changes.is_empty() {
            plan.edits.push(EditOp::NodeSet {
                node: id.clone(),
                patch,
            });
        }
        plan.nodes.push((id, changes));
    }
    finish(cli, &mut remote, plan, dry_run)
}

/// What `node response PATTERN…` changes on each motion response.
#[derive(Debug, Clone, Copy, Default)]
pub struct ResponseFields {
    pub gain: Option<Amount>,
    pub period: Option<Amount>,
    pub damping: Option<Amount>,
}

impl ResponseFields {
    fn apply(&self, old: &MotionResponse) -> (MotionResponse, Vec<Change>) {
        let mut new = old.clone();
        let mut changes = Vec::new();
        if let Some(a) = self.gain {
            for input in &mut new.inputs {
                input.gain = a.of(input.gain);
            }
            let gains = |r: &MotionResponse| r.inputs.iter().map(|i| i.gain).collect::<Vec<_>>();
            change("gain", &gains(old), &gains(&new), &mut changes);
        }
        if let Some(a) = self.period {
            new.period_s = a.of(old.period_s);
            change("period_s", &[old.period_s], &[new.period_s], &mut changes);
        }
        if let Some(a) = self.damping {
            new.damping_ratio = a.of(old.damping_ratio);
            change(
                "damping_ratio",
                &[old.damping_ratio],
                &[new.damping_ratio],
                &mut changes,
            );
        }
        (new, changes)
    }
}

/// `node response PATTERN…`: every motion response the patterns match.
pub fn response(
    cli: &Cli,
    stream: &mut Transport,
    patterns: &[String],
    fields: ResponseFields,
    dry_run: bool,
) -> Result<i32> {
    let mut remote = CapturedClient::new(cli, stream)?;
    let root = tree(&mut remote)?;
    let responses: Vec<NodeId> = nodes(&root)
        .into_iter()
        .filter(|n| n.kind == NodeKind::MotionResponse)
        .map(|n| n.id.clone())
        .collect();
    let mut plan = Plan {
        nodes: Vec::new(),
        edits: Vec::new(),
    };
    for pattern in patterns {
        if !responses.iter().any(|id| glob(pattern, id.as_str())) {
            bail!("no motion response matches {pattern:?}");
        }
    }
    for id in responses
        .iter()
        .filter(|id| patterns.iter().any(|p| glob(p, id.as_str())))
    {
        let node = info(&mut remote, id)?;
        let Some(old) = &node.motion_response else {
            continue;
        };
        let (new, changes) = fields.apply(old);
        if !changes.is_empty() {
            plan.edits.push(EditOp::MotionResponseSet {
                node: id.clone(),
                response: new,
            });
        }
        plan.nodes.push((id.clone(), changes));
    }
    finish(cli, &mut remote, plan, dry_run)
}

/// `node tree [--parts] --get FIELDS`: one line a node, the fields
/// tab-separated, as `node info` names them.
pub fn tree_get(cli: &Cli, stream: &mut Transport, parts: bool, fields: &[String]) -> Result<i32> {
    let mut remote = CapturedClient::new(cli, stream)?;
    let root = tree(&mut remote)?;
    let chosen: Vec<&TreeNode> = nodes(&root)
        .into_iter()
        .filter(|n| !parts || n.kind == NodeKind::Part)
        .collect();
    let in_tree = ["id", "name", "kind", "z_order", "enabled"];
    let full = fields.iter().any(|f| !in_tree.contains(&f.as_str()));
    let mut rows = Vec::new();
    for node in chosen {
        let value = if full {
            serde_json::to_value(info(&mut remote, &node.id)?)?
        } else {
            serde_json::to_value(node)?
        };
        let row: Vec<Value> = fields
            .iter()
            .map(|f| value.get(f).cloned().unwrap_or(Value::Null))
            .collect();
        rows.push(row);
    }
    if cli.json {
        let rows: Vec<Map<String, Value>> = rows
            .into_iter()
            .map(|row| fields.iter().cloned().zip(row).collect())
            .collect();
        println!("{}", serde_json::to_string(&rows)?);
        return Ok(0);
    }
    let mut out = String::new();
    for row in rows {
        let cells: Vec<String> = row.iter().map(plain).collect();
        let _ = writeln!(out, "{}", cells.join("\t"));
    }
    print!("{out}");
    Ok(0)
}

/// A fake editor over a Unix socket pair, for the commands that send
/// several requests.
#[cfg(test)]
#[cfg(unix)]
pub(crate) mod fake {
    use std::io::{BufRead, BufReader, Write};

    use catchlight_editor_protocol::{Command, Request, ResponseBody};
    use clap::{ArgMatches, Parser};

    use crate::cli::Cli;
    use crate::route::{Reached, Route};
    use crate::transport::{Endpoint, Transport};

    /// Runs the CLI with `args` against an editor answering each command
    /// with `answer`; the exit code and the commands it received.
    pub(crate) fn run(
        args: &[&str],
        mut answer: impl FnMut(&Command) -> ResponseBody + Send + 'static,
    ) -> (i32, Vec<Command>) {
        let cli = Cli::try_parse_from(args).unwrap();
        let (client, server) = std::os::unix::net::UnixStream::pair().unwrap();
        let editor = std::thread::spawn(move || {
            let mut reader = BufReader::new(server);
            let mut seen = Vec::new();
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() > 0 {
                let mut sent: serde_json::Value = serde_json::from_str(&line).unwrap();
                for sibling in ["files", "out"] {
                    sent.as_object_mut().unwrap().remove(sibling);
                }
                let request: Request = serde_json::from_value(sent).unwrap();
                let body = answer(&request.command);
                let reply = serde_json::json!({
                    "reply": "ok", "id": request.id, "rev": 12, "body": body,
                });
                writeln!(reader.get_mut(), "{reply}").unwrap();
                seen.push(request.command);
                line.clear();
            }
            seen
        });
        let code = {
            let mut transport = Transport::socket(BufReader::new(client));
            let endpoint = Endpoint::Socket("fake".into());
            let reached = Reached {
                program: "cli",
                endpoint: &endpoint,
            };
            match crate::route(&cli.cmd, &ArgMatches::default()) {
                Route::Typed(typed) => typed(&cli, &mut transport, &reached).unwrap(),
                Route::Plain(build) => {
                    let call = build(&cli).unwrap();
                    let request = Request::new(1, call.command);
                    transport.call(request, call.siblings).unwrap();
                    0
                }
                _ => panic!("not a typed or plain route"),
            }
        };
        (code, editor.join().unwrap())
    }
}

#[cfg(test)]
mod tests {
    use catchlight_editor_protocol::{BlendMode, ResponseInput, ResponseSource};

    use super::*;

    #[test]
    fn an_amount_sets_multiplies_or_adds() {
        assert_eq!(parse_amount("2.5").unwrap().of(1.0), 2.5);
        assert_eq!(parse_amount("-0.5").unwrap().of(1.0), -0.5);
        assert_eq!(parse_amount("x1.5").unwrap().of(2.0), 3.0);
        assert_eq!(parse_amount("+=70").unwrap().of(-10.0), 60.0);
        assert_eq!(parse_amount("-=0.12").unwrap().of(0.5), 0.38);
        assert!(parse_amount("x").is_err() && parse_amount("+70").is_err());
        let [a, b] = parse_amounts::<2>("x2,+=1").unwrap();
        assert_eq!((a.of(3.0), b.of(3.0)), (6.0, 4.0));
    }

    #[test]
    fn a_glob_matches_whole_ids() {
        assert!(glob(
            "motion/back_hair_strand_*",
            "motion/back_hair_strand_1_bend_2"
        ));
        assert!(glob("upper-arm-?-front", "upper-arm-l-front"));
        assert!(!glob("upper-arm-?-front", "upper-arm-l-front-2"));
        assert!(glob("ears-l", "ears-l") && !glob("ears", "ears-l"));
        assert!(glob("*", "") && glob("a*b*c", "aXbYc") && !glob("a*b*c", "aXbY"));
    }

    fn id(s: &str) -> NodeId {
        NodeId::new(s).unwrap()
    }

    fn leaf(node: &str, kind: NodeKind, z_order: f32) -> TreeNode {
        TreeNode {
            id: id(node),
            name: node.to_owned(),
            kind,
            z_order,
            enabled: true,
            children: Vec::new(),
        }
    }

    fn tree_of() -> TreeNode {
        TreeNode {
            children: vec![
                leaf("upper-arm-l-front", NodeKind::Part, -10.0),
                leaf("upper-arm-r-front", NodeKind::Part, -20.0),
                leaf("torso", NodeKind::Part, 0.0),
                leaf("motion/hair_1", NodeKind::MotionResponse, 0.0),
                leaf("motion/hair_2", NodeKind::MotionResponse, 0.0),
            ],
            ..leaf("root", NodeKind::Group, 0.0)
        }
    }

    fn info_of(node: &NodeId) -> NodeInfo {
        let z_order = match node.as_str() {
            "upper-arm-l-front" => -10.0,
            "upper-arm-r-front" => -20.0,
            _ => 0.0,
        };
        let response = node.as_str().starts_with("motion/");
        NodeInfo {
            id: node.clone(),
            kind: if response {
                NodeKind::MotionResponse
            } else {
                NodeKind::Part
            },
            parent: Some(id("root")),
            name: node.to_string(),
            translate: [0.0; 3],
            rotate: [0.0; 3],
            scale: [1.0, 1.0],
            z_order,
            enabled: true,
            lock_to_root: false,
            opacity: (!response).then_some(1.0),
            blend_mode: (!response).then_some(BlendMode::Normal),
            tint: (!response).then_some([1.0; 3]),
            screen_tint: (!response).then_some([0.0; 3]),
            mask_threshold: (!response).then_some(0.5),
            texture: None,
            vertex_count: None,
            triangle_count: None,
            propagate_meshgroup: None,
            mg_translate_children: None,
            motion_response: response.then(|| MotionResponse {
                inputs: vec![ResponseInput {
                    source: ResponseSource::Parent,
                    gain: 0.5,
                }],
                period_s: 0.4,
                damping_ratio: 0.5,
                output_param: None,
            }),
            masks: Vec::new(),
        }
    }

    fn answer(command: &Command) -> ResponseBody {
        match command {
            Command::NodeTree { .. } => ResponseBody::Tree { root: tree_of() },
            Command::NodeInfo { node, .. } => ResponseBody::NodeInfo {
                node: Box::new(info_of(node)),
            },
            Command::EditApply { .. } => ResponseBody::EditResults {
                changed: true,
                results: Vec::new(),
            },
            _ => ResponseBody::Empty,
        }
    }

    fn batch(commands: &[Command]) -> Option<&Vec<EditOp>> {
        commands.iter().find_map(|c| match c {
            Command::EditApply { if_rev, edits, .. } => {
                assert_eq!(*if_rev, 12, "guarded by the revision read");
                Some(edits)
            }
            _ => None,
        })
    }

    #[test]
    fn node_set_over_patterns_is_one_batch_of_every_match() {
        let args = ["cli", "--session", "7", "node", "set", "upper-arm-*-front"];
        let (code, seen) = fake::run(&[&args[..], &["--z-order", "+=70"]].concat(), answer);
        assert_eq!(code, 0);
        let edits = batch(&seen).expect("one batch");
        let set: Vec<(String, Option<f32>)> = edits
            .iter()
            .map(|op| match op {
                EditOp::NodeSet { node, patch } => (node.to_string(), patch.z_order),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            set,
            [
                ("upper-arm-l-front".to_owned(), Some(60.0)),
                ("upper-arm-r-front".to_owned(), Some(50.0))
            ]
        );
        assert_eq!(
            seen.iter()
                .filter(|c| matches!(c, Command::EditApply { .. }))
                .count(),
            1
        );

        let (code, seen) = fake::run(
            &[&args[..], &["--z-order", "x2", "--dry-run"]].concat(),
            answer,
        );
        assert_eq!(code, 0);
        assert!(batch(&seen).is_none(), "a dry run changes nothing");
    }

    #[test]
    fn node_set_refuses_a_pattern_that_matches_nothing() {
        use clap::Parser;
        let cli = Cli::try_parse_from([
            "cli",
            "--session",
            "7",
            "node",
            "set",
            "nothing-*",
            "--z-order",
            "1",
        ]);
        let cli = cli.unwrap();
        let crate::cli::Cmd::Node {
            action: super::super::node::NodeCmd::Set { nodes, .. },
        } = &cli.cmd
        else {
            panic!("not node set");
        };
        assert!(matching(&tree_of(), &nodes[..]).is_err());
    }

    #[test]
    fn node_response_over_patterns_scales_each_response() {
        let (code, seen) = fake::run(
            &[
                "cli",
                "--session",
                "7",
                "node",
                "response",
                "motion/hair_*",
                "--gain",
                "x2",
                "--period",
                "x1.5",
                "--damping",
                "-=0.1",
            ],
            answer,
        );
        assert_eq!(code, 0);
        let edits = batch(&seen).expect("one batch");
        assert_eq!(edits.len(), 2);
        for op in edits {
            let EditOp::MotionResponseSet { response, .. } = op else {
                panic!("{op:?}");
            };
            assert_eq!(response.inputs[0].gain, 1.0);
            assert!((response.period_s - 0.6).abs() < 1e-6);
            assert!((response.damping_ratio - 0.4).abs() < 1e-6);
        }
    }

    #[test]
    fn node_response_of_one_node_still_takes_json() {
        let dir = std::env::temp_dir().join(format!("many{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("r.json");
        let json = serde_json::to_string(&info_of(&id("motion/hair_1")).motion_response).unwrap();
        std::fs::write(&file, json).unwrap();
        let args = ["cli", "--session", "7", "node", "response", "motion/hair_1"];
        let (_, seen) = fake::run(&[&args[..], &[file.to_str().unwrap()]].concat(), answer);
        assert!(
            matches!(&seen[..], [Command::MotionResponseSet { node, .. }] if node.as_str() == "motion/hair_1"),
            "{seen:?}"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn node_tree_get_reads_only_what_the_fields_need() {
        let args = ["cli", "--session", "7", "node", "tree", "--parts", "--get"];
        let (_, seen) = fake::run(&[&args[..], &["id,z_order"]].concat(), answer);
        assert!(matches!(&seen[..], [Command::NodeTree { .. }]), "{seen:?}");
        let (_, seen) = fake::run(&[&args[..], &["id,opacity"]].concat(), answer);
        let infos = seen
            .iter()
            .filter(|c| matches!(c, Command::NodeInfo { .. }))
            .count();
        assert_eq!(infos, 3, "one a part");
        assert_eq!(plain(&serde_json::json!([1.0, 0.5])), "1.0,0.5");
        assert_eq!(plain(&serde_json::json!("torso")), "torso");
    }

    #[test]
    fn node_duplicate_takes_the_copys_id() {
        let (_, seen) = fake::run(
            &[
                "cli",
                "--session",
                "7",
                "node",
                "duplicate",
                "eyebrow-r",
                "--as",
                "brow-over",
            ],
            answer,
        );
        assert!(
            matches!(&seen[..], [Command::NodeDuplicate { node, copy: Some(copy), .. }]
                if node.as_str() == "eyebrow-r" && copy.as_str() == "brow-over"),
            "{seen:?}"
        );
    }
}

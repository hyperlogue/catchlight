//! `node`: the node tree.

use catchlight_editor_protocol::{
    BlendMode, Command, EditOp, NodeId, NodeKindArg, NodePatch, NodeReorderArgs, NodeReparentArgs,
    Reply, Request, ResponseBody, TexId,
};
use clap::Subcommand;

use anyhow::bail;

use super::many::{self, Amount, ResponseFields, SetFields, parse_amount, parse_amounts};
use crate::args::{parse_kind, read_json, wire_enum};
use crate::cli::resolve_session;
use crate::print::print_reply;
use crate::route::Route;

/// What `node duplicate` says: the copy's Id alone on the last line.
fn duplicated(node: &NodeId, copy: &NodeId) -> String {
    format!("copied {node} and everything under it as a new sibling; the copy's Id:\n{copy}\n")
}

#[derive(Subcommand)]
pub enum NodeCmd {
    /// Print the node tree (Ids and names). With `--get`, one line a node:
    /// the named fields, as `node info` names them, tab-separated.
    Tree {
        /// Parts only.
        #[arg(long)]
        parts: bool,
        /// Fields to print, comma-separated, such as `id,z_order`.
        #[arg(long, value_delimiter = ',')]
        get: Vec<String>,
    },
    /// Print one node in full, with the field names `node set` takes.
    Info { node: NodeId },
    /// Add a child node.
    Add {
        #[arg(long)]
        parent: NodeId,
        /// group | part | composite | meshgroup | `motion_response`
        #[arg(long, value_parser = parse_kind)]
        kind: NodeKindArg,
        #[arg(long)]
        name: Option<String>,
        /// The Id to create it under; without one the editor draws a free one.
        #[arg(long)]
        id: Option<NodeId>,
    },
    /// Change fields on every node the patterns match, as one edit: an Id,
    /// or a glob over Ids with `*` and `?`. A number field takes `xF` to
    /// multiply, `+=F` or `-=F` to add, or a number to set; a vector, one
    /// of those per component. Lists each node changed, old → new.
    Set {
        #[arg(required = true)]
        nodes: Vec<String>,
        /// The label a person reads; nothing is addressed by it.
        #[arg(long)]
        name: Option<String>,
        #[arg(long, allow_hyphen_values = true, value_parser = parse_amounts::<3>, value_name = "X,Y,Z")]
        translate: Option<[Amount; 3]>,
        /// Radians.
        #[arg(long, allow_hyphen_values = true, value_parser = parse_amounts::<3>, value_name = "X,Y,Z")]
        rotate: Option<[Amount; 3]>,
        #[arg(long, allow_hyphen_values = true, value_parser = parse_amounts::<2>, value_name = "X,Y")]
        scale: Option<[Amount; 2]>,
        #[arg(long, allow_hyphen_values = true, value_parser = parse_amount)]
        z_order: Option<Amount>,
        #[arg(long, allow_hyphen_values = true, value_parser = parse_amount)]
        opacity: Option<Amount>,
        #[arg(long)]
        enabled: Option<bool>,
        #[arg(long)]
        texture: Option<TexId>,
        /// Draw no texture; the last part drawing a texture takes it with it.
        #[arg(long = "clear-texture", conflicts_with = "texture")]
        clear_texture: bool,
        #[arg(long = "lock-to-root")]
        lock_to_root: Option<bool>,
        /// normal | multiply | `color_dodge` | …
        #[arg(long = "blend-mode", value_parser = wire_enum::<BlendMode>)]
        blend_mode: Option<BlendMode>,
        #[arg(long, allow_hyphen_values = true, value_parser = parse_amounts::<3>, value_name = "R,G,B")]
        tint: Option<[Amount; 3]>,
        #[arg(long = "screen-tint", allow_hyphen_values = true, value_parser = parse_amounts::<3>,
              value_name = "R,G,B")]
        screen_tint: Option<[Amount; 3]>,
        #[arg(long = "mask-threshold", allow_hyphen_values = true, value_parser = parse_amount)]
        mask_threshold: Option<Amount>,
        #[arg(long = "propagate-meshgroup")]
        propagate_meshgroup: Option<bool>,
        #[arg(long = "mg-translate-children")]
        mg_translate_children: Option<bool>,
        /// List what would change and change nothing.
        #[arg(long = "dry-run")]
        dry_run: bool,
    },
    /// Move a node under a new parent (its Id does not change).
    Reparent {
        node: NodeId,
        #[arg(long)]
        to: NodeId,
    },
    /// Move a node within its parent's children (index clamps to the end).
    Reorder {
        node: NodeId,
        #[arg(long)]
        index: u32,
    },
    /// Reparent + position in one step: become `--parent`'s child at `--index`.
    Move {
        node: NodeId,
        #[arg(long)]
        parent: NodeId,
        #[arg(long)]
        index: u32,
    },
    /// Deep-copy a node's subtree as its next sibling, with fresh Ids.
    /// Prints the copy's Id alone on its last line.
    Duplicate {
        node: NodeId,
        /// The copy's own Id, so it means the same after a re-rig.
        #[arg(long = "as")]
        id: Option<NodeId>,
    },
    /// Delete a node and its subtree.
    Delete { node: NodeId },
    /// Change motion responses. `NODE FILE` sets one node's `inputs`,
    /// `period_s`, `damping_ratio` and `output_param` from JSON, a file or
    /// `-` for stdin, in the shape `node info` prints as its
    /// `motion-response`. With `--gain`, `--period` or `--damping`, every
    /// motion response the patterns match changes as one edit; each takes
    /// `xF`, `+=F`, `-=F` or a number, `--gain` for every input's gain.
    Response {
        #[arg(required = true)]
        nodes: Vec<String>,
        #[arg(long, allow_hyphen_values = true, value_parser = parse_amount)]
        gain: Option<Amount>,
        /// `period_s`.
        #[arg(long, allow_hyphen_values = true, value_parser = parse_amount)]
        period: Option<Amount>,
        /// `damping_ratio`.
        #[arg(long, allow_hyphen_values = true, value_parser = parse_amount)]
        damping: Option<Amount>,
        /// List what would change and change nothing.
        #[arg(long = "dry-run")]
        dry_run: bool,
    },
}

pub fn route(action: &NodeCmd) -> Route<'_> {
    match action {
        NodeCmd::Response {
            nodes,
            gain,
            period,
            damping,
            dry_run,
        } => {
            let fields = ResponseFields {
                gain: *gain,
                period: *period,
                damping: *damping,
            };
            if gain.is_none() && period.is_none() && damping.is_none() {
                return Route::plain(move |cli| {
                    let [node, file] = nodes.as_slice() else {
                        bail!("give NODE FILE, or patterns with --gain, --period or --damping");
                    };
                    if *dry_run {
                        bail!("--dry-run goes with --gain, --period or --damping");
                    }
                    Ok(Command::MotionResponseSet {
                        session: resolve_session(cli)?,
                        node: NodeId::new(node)?,
                        response: serde_json::from_str(&read_json(file)?)?,
                    })
                });
            }
            Route::typed(move |cli, stream, _| many::response(cli, stream, nodes, fields, *dry_run))
        }
        NodeCmd::Tree { parts, get } if *parts || !get.is_empty() => {
            let fields = if get.is_empty() {
                vec!["id".to_owned()]
            } else {
                get.clone()
            };
            Route::typed(move |cli, stream, _| many::tree_get(cli, stream, *parts, &fields))
        }
        NodeCmd::Tree { .. } => Route::on_session(|session| Command::NodeTree { session }),
        NodeCmd::Info { node } => Route::on_session(move |session| Command::NodeInfo {
            session,
            node: node.clone(),
        }),
        NodeCmd::Add {
            parent,
            kind,
            name,
            id,
        } => Route::on_session(move |session| Command::NodeAdd {
            session,
            parent: parent.clone(),
            kind: *kind,
            name: name.clone(),
            node: id.clone(),
        }),
        NodeCmd::Set {
            nodes,
            name,
            translate,
            rotate,
            scale,
            z_order,
            opacity,
            enabled,
            texture,
            clear_texture,
            lock_to_root,
            blend_mode,
            tint,
            screen_tint,
            mask_threshold,
            propagate_meshgroup,
            mg_translate_children,
            dry_run,
        } => {
            let fields = SetFields {
                translate: *translate,
                rotate: *rotate,
                scale: *scale,
                z_order: *z_order,
                opacity: *opacity,
                tint: *tint,
                screen_tint: *screen_tint,
                mask_threshold: *mask_threshold,
                rest: NodePatch {
                    name: name.clone(),
                    enabled: *enabled,
                    texture: match (clear_texture, texture) {
                        (true, _) => Some(None),
                        (false, Some(tex)) => Some(Some(tex.clone())),
                        (false, None) => None,
                    },
                    lock_to_root: *lock_to_root,
                    blend_mode: *blend_mode,
                    propagate_meshgroup: *propagate_meshgroup,
                    mg_translate_children: *mg_translate_children,
                    ..NodePatch::default()
                },
            };
            Route::typed(move |cli, stream, _| many::set(cli, stream, nodes, &fields, *dry_run))
        }
        NodeCmd::Reparent { node, to } => Route::on_session(move |session| Command::NodeReparent {
            session,
            edit: NodeReparentArgs {
                node: node.clone(),
                to: to.clone(),
            },
        }),
        NodeCmd::Reorder { node, index } => {
            Route::on_session(move |session| Command::NodeReorder {
                session,
                edit: NodeReorderArgs {
                    node: node.clone(),
                    index: *index,
                },
            })
        }
        NodeCmd::Move {
            node,
            parent,
            index,
        } => Route::composed(move |remote| {
            remote.batch(vec![
                EditOp::NodeReparent {
                    edit: NodeReparentArgs {
                        node: node.clone(),
                        to: parent.clone(),
                    },
                },
                EditOp::NodeReorder {
                    edit: NodeReorderArgs {
                        node: node.clone(),
                        index: *index,
                    },
                },
            ])
        }),
        NodeCmd::Duplicate { node, id } => Route::typed(move |cli, stream, _| {
            let command = Command::NodeDuplicate {
                session: resolve_session(cli)?,
                node: node.clone(),
                copy: id.clone(),
            };
            let reply = stream.call(Request::new(1, command), serde_json::Map::new())?;
            match &reply {
                Reply::Ok {
                    body: ResponseBody::Node { node: copy, .. },
                    ..
                } if !cli.json => print!("{}", duplicated(node, copy)),
                _ => print_reply(cli, &reply),
            }
            Ok(i32::from(matches!(reply, Reply::Err { .. })))
        }),
        NodeCmd::Delete { node } => Route::on_session(move |session| Command::NodeDelete {
            session,
            node: node.clone(),
        }),
    }
}

// It drives a fake editor over the Unix socket.
#[cfg(test)]
#[cfg(unix)]
mod tests {
    use catchlight_editor_protocol::{Reply, Request, SessionId};
    use clap::Parser;

    use super::*;
    use crate::cli::Cli;
    use crate::{execute, transport};

    fn id(value: &str) -> NodeId {
        NodeId::new(value).unwrap()
    }

    #[test]
    fn a_duplicate_ends_with_the_copys_id_alone() {
        let said = duplicated(&id("hair-front"), &id("hair-front-2"));
        assert_eq!(said.lines().last(), Some("hair-front-2"));
    }

    #[test]
    fn move_is_one_guarded_batch_after_one_captured_read() {
        use std::io::{BufRead, BufReader, Write};
        let cli = Cli::try_parse_from([
            "cli",
            "--session",
            "7",
            "node",
            "move",
            "panel",
            "--parent",
            "head",
            "--index",
            "2",
        ])
        .unwrap();
        let (client, server) = std::os::unix::net::UnixStream::pair().unwrap();
        let mut client = transport::Transport::socket(BufReader::new(client));
        let handler = std::thread::spawn(move || {
            let mut reader = BufReader::new(server);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let request: Request = serde_json::from_str(&line).unwrap();
            assert!(matches!(
                request.command,
                Command::Status {
                    session: SessionId(7)
                }
            ));
            writeln!(reader.get_mut(), "{}", serde_json::json!({"reply":"ok", "id":request.id, "rev":12, "body":{"result":"empty"}})).unwrap();
            line.clear();
            reader.read_line(&mut line).unwrap();
            let request: Request = serde_json::from_str(&line).unwrap();
            let Command::EditApply { if_rev, edits, .. } = request.command else {
                panic!()
            };
            assert_eq!(if_rev, 12);
            assert_eq!(edits.len(), 2);
            assert!(
                matches!(&edits[0], EditOp::NodeReparent { edit: NodeReparentArgs { node, to } } if node == &id("panel") && to == &id("head"))
            );
            assert!(matches!(
                &edits[1],
                EditOp::NodeReorder {
                    edit: NodeReorderArgs { index: 2, .. },
                    ..
                }
            ));
            writeln!(reader.get_mut(), "{}", serde_json::json!({"reply":"ok", "id":request.id, "rev":13, "body":{"result":"edit_results", "changed":true,"results":[]}})).unwrap();
        });
        assert!(matches!(
            execute(&cli, &mut client).unwrap(),
            Some(Reply::Ok { rev: Some(13), .. })
        ));
        handler.join().unwrap();
    }
}

#![expect(clippy::panic, reason = "a test aborts on a broken fixture")]

//! The protocol names things by the Id the `.clm` stores, and `RenameId` is
//! the one command that changes what a name means; the new Id is what every
//! following command must use.

use catchlight_editor_protocol::{
    BindingCellValue, BindingCellWrite, BindingCellsSetArgs, BindingCellsUnsetArgs, BindingParams,
    BindingTarget, Command, ErrorCode, MeshSetArgs, NodeId, NodeKindArg, NodePatch, ParamId,
    Rename, Reply, Request, ResponseBody, SlotAddr, SlotClearArgs, SlotDeleteArgs, SlotFillArgs,
    SlotId, SlotPair, WeldDeleteArgs, WeldSetArgs,
};
use catchlight_editor_server::Editor;

fn reply(ed: &Editor, id: u64, command: Command) -> Reply {
    ed.handle(Request::new(id, command))
}

fn body(ed: &Editor, id: u64, command: Command) -> ResponseBody {
    match reply(ed, id, command) {
        Reply::Ok { body, .. } => body,
        other => panic!("expected Ok, got {other:?}"),
    }
}

fn node_of(b: ResponseBody) -> NodeId {
    match b {
        ResponseBody::Node { node, .. } => node,
        other => panic!("expected a node, got {other:?}"),
    }
}

fn param_of(b: ResponseBody) -> ParamId {
    match b {
        ResponseBody::Param { param } => param,
        other => panic!("expected a param, got {other:?}"),
    }
}

fn session_of(b: ResponseBody) -> catchlight_editor_protocol::SessionId {
    match b {
        ResponseBody::Session { session, .. } => session,
        other => panic!("expected a session, got {other:?}"),
    }
}

fn root(ed: &Editor, id: u64, session: catchlight_editor_protocol::SessionId) -> NodeId {
    match body(ed, id, Command::NodeTree { session }) {
        ResponseBody::Tree { root } => root.id,
        other => panic!("{other:?}"),
    }
}

fn unfilled(ed: &Editor, session: catchlight_editor_protocol::SessionId) -> Vec<SlotAddr> {
    let ResponseBody::Tree { root } = body(ed, 1000, Command::NodeTree { session }) else {
        panic!("tree")
    };
    let mut stack = vec![root];
    let mut result = Vec::new();
    while let Some(node) = stack.pop() {
        if node.kind == catchlight_editor_protocol::NodeKind::Part {
            let ResponseBody::Slots { slots } = body(
                ed,
                1001,
                Command::Slots {
                    session,
                    node: node.id.clone(),
                },
            ) else {
                panic!("slots")
            };
            result.extend(
                slots
                    .into_iter()
                    .filter(|s| s.vertex.is_none())
                    .map(|s| SlotAddr {
                        node: node.id.clone(),
                        slot: s.id,
                    }),
            );
        }
        stack.extend(node.children);
    }
    result
}

fn quad(session: catchlight_editor_protocol::SessionId, node: NodeId) -> Command {
    Command::MeshSet {
        if_rev: None,
        session,
        edit: MeshSetArgs {
            deform_mapping: None,
            node,
            verts: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            uvs: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
            indices: vec![[0, 1, 2], [0, 2, 3]],
            origin: [0.0, 0.0],
        },
    }
}

#[test]
fn a_renamed_node_answers_to_its_new_id_and_not_its_old_one() {
    let ed = Editor::new();
    let session = session_of(body(
        &ed,
        1,
        Command::SessionNew {
            source: None,
            name: None,
        },
    ));
    let root = root(&ed, 2, session);
    let generated = node_of(body(
        &ed,
        3,
        Command::NodeAdd {
            session,
            parent: root.clone(),
            kind: NodeKindArg::Group,
            name: Some("Hat".into()),
            node: None,
        },
    ));
    // The Id the editor minted carries its parent as a reading aid, not a
    // path — the rename below replaces the whole string.
    assert!(generated.as_str().starts_with(&format!("{root}/group-")));

    let hat = NodeId::new("hat").unwrap();
    assert!(matches!(
        reply(
            &ed,
            4,
            Command::RenameId {
                session,
                rename: Rename::Node {
                    from: generated.clone(),
                    to: hat.clone(),
                },
            },
        ),
        Reply::Ok { .. }
    ));

    assert!(matches!(
        reply(
            &ed,
            5,
            Command::NodeSet {
                session,
                node: hat.clone(),
                patch: NodePatch {
                    z_order: Some(3.0),
                    ..Default::default()
                },
            },
        ),
        Reply::Ok { .. }
    ));
    assert!(matches!(
        reply(
            &ed,
            6,
            Command::NodeSet {
                session,
                node: generated,
                patch: NodePatch {
                    z_order: Some(4.0),
                    ..Default::default()
                },
            },
        ),
        Reply::Err {
            code: ErrorCode::NoNode,
            ..
        }
    ));

    match body(&ed, 7, Command::NodeTree { session }) {
        ResponseBody::Tree { root } => {
            let child = &root.children[0];
            assert_eq!(child.id, hat);
            assert_eq!(child.name, "Hat");
            assert!((child.z_order - 3.0).abs() < 1e-6);
        }
        other => panic!("{other:?}"),
    }
}

/// Renaming a param has to carry the bindings that name it, or the next
/// command against the new Id would author a second, empty binding.
#[test]
fn a_renamed_param_keeps_the_binding_that_named_it() {
    let ed = Editor::new();
    let session = session_of(body(
        &ed,
        1,
        Command::SessionNew {
            source: None,
            name: None,
        },
    ));
    let root = root(&ed, 2, session);
    let node = node_of(body(
        &ed,
        3,
        Command::NodeAdd {
            session,
            parent: root,
            kind: NodeKindArg::Group,
            name: None,
            node: None,
        },
    ));
    let generated = param_of(body(
        &ed,
        4,
        Command::ParamAdd {
            session,
            name: "Pull".into(),
            min: 0.0,
            max: 1.0,
            default: 0.0,
            param: None,
        },
    ));
    body(
        &ed,
        5,
        Command::BindingCellsSet {
            if_rev: ed.revision(session).unwrap(),
            session,
            params: BindingParams::one(generated.clone()),
            edit: BindingCellsSetArgs {
                node: node.clone(),
                target: BindingTarget::Tx,
                cells: vec![BindingCellWrite {
                    cell: [1, 0],
                    value: BindingCellValue::Scalar(25.0),
                }],
            },
        },
    );

    let pull = ParamId::new("pull").unwrap();
    assert!(matches!(
        reply(
            &ed,
            6,
            Command::RenameId {
                session,
                rename: Rename::Param {
                    from: generated.clone(),
                    to: pull.clone(),
                },
            },
        ),
        Reply::Ok { .. }
    ));

    match body(&ed, 7, Command::ParamList { session }) {
        ResponseBody::Params { params } => {
            assert_eq!(params.len(), 1);
            assert_eq!(params[0].id, pull);
            assert_eq!(params[0].name, "Pull", "the label is not the Id");
            assert_eq!(params[0].bindings, 1, "the binding followed the rename");
        }
        other => panic!("{other:?}"),
    }

    // Addressing the binding by the new Id reaches the same one: unsetting
    // the only key leaves the binding with none rather than creating a
    // second binding to unset a key from.
    assert!(matches!(
        reply(
            &ed,
            8,
            Command::BindingCellsUnset {
                if_rev: ed.revision(session).unwrap(),
                session,
                params: BindingParams::one(pull),
                edit: BindingCellsUnsetArgs {
                    node,
                    target: BindingTarget::Tx,
                    cells: vec![[1, 0]],
                },
            },
        ),
        Reply::Ok { .. }
    ));
    match body(&ed, 9, Command::ParamList { session }) {
        ResponseBody::Params { params } => assert_eq!(params[0].bindings, 1),
        other => panic!("{other:?}"),
    }
    assert!(
        matches!(
            reply(
                &ed,
                10,
                Command::ParamDelete {
                    session,
                    param: generated
                }
            ),
            Reply::Err {
                code: ErrorCode::NoParam,
                ..
            }
        ),
        "the old param Id is gone"
    );
}

#[test]
fn a_slot_survives_a_mesh_edit_and_says_what_it_lost() {
    let ed = Editor::new();
    let session = session_of(body(
        &ed,
        1,
        Command::SessionNew {
            source: None,
            name: None,
        },
    ));
    let root = root(&ed, 2, session);
    let mut next = 3;
    let mut step = |cmd: Command| -> ResponseBody {
        next += 1;
        body(&ed, next, cmd)
    };

    let mut part = |name: &str| -> NodeId {
        let id = node_of(step(Command::NodeAdd {
            session,
            parent: root.clone(),
            kind: NodeKindArg::Part,
            name: Some(name.into()),
            node: None,
        }));
        step(quad(session, id.clone()));
        id
    };
    let (body_part, hem_part) = (part("Body"), part("Skirt"));

    let (left, right) = (SlotId::new("left").unwrap(), SlotId::new("right").unwrap());

    for node in [&body_part, &hem_part] {
        for slot in [&left, &right] {
            step(Command::SlotAdd {
                session,
                node: node.clone(),
                slot: Some(slot.clone()),
            });
        }
    }
    for (i, slot) in [&left, &right].into_iter().enumerate() {
        step(Command::SlotFill {
            session,
            edit: SlotFillArgs {
                node: body_part.clone(),
                slot: slot.clone(),
                vertex: i as u32,
            },
        });
        step(Command::SlotFill {
            session,
            edit: SlotFillArgs {
                node: hem_part.clone(),
                slot: slot.clone(),
                vertex: (i + 2) as u32,
            },
        });
    }

    match step(Command::Slots {
        session,
        node: body_part.clone(),
    }) {
        ResponseBody::Slots { slots } => {
            assert_eq!(
                slots
                    .iter()
                    .map(|s| (s.id.to_string(), s.vertex))
                    .collect::<Vec<_>>(),
                vec![("left".into(), Some(0)), ("right".into(), Some(1))],
            );
        }
        other => panic!("{other:?}"),
    }
    assert!(unfilled(&ed, session).is_empty());

    let pairs = |weight: f32| {
        [&left, &right]
            .into_iter()
            .map(|s| SlotPair {
                a: s.clone(),
                b: s.clone(),
                weight,
            })
            .collect::<Vec<_>>()
    };
    step(Command::WeldSet {
        session,
        edit: WeldSetArgs {
            a: body_part.clone(),
            b: hem_part.clone(),
            pairs: pairs(catchlight_core::DEFAULT_SLOT_WEIGHT),
        },
    });
    match step(Command::Welds { session }) {
        ResponseBody::Welds { welds } => {
            assert_eq!(welds.len(), 1);
            assert_eq!(welds[0].a, body_part);
            assert_eq!(welds[0].b, hem_part);
            assert_eq!(welds[0].pairs.len(), 2);
            assert!(
                welds[0]
                    .pairs
                    .iter()
                    .all(|p| (p.weight - catchlight_core::DEFAULT_SLOT_WEIGHT).abs() < 1e-6)
            );
        }
        other => panic!("{other:?}"),
    }
    // Setting the same pair of parts again replaces the weld rather than
    // stacking one the model would refuse.
    step(Command::WeldSet {
        session,
        edit: WeldSetArgs {
            a: hem_part,
            b: body_part.clone(),
            pairs: pairs(catchlight_core::DEFAULT_SLOT_WEIGHT),
        },
    });
    assert!(matches!(
        step(Command::Welds { session }),
        ResponseBody::Welds { welds } if welds.len() == 1
    ));

    // Re-author the body's mesh: every slot on it empties, and the reply says
    // which. The weld keeps both pairs and skips the ones nothing fills.
    match step(quad(session, body_part.clone())) {
        ResponseBody::Emptied { node, slots } => {
            assert_eq!(node, body_part);
            assert_eq!(
                slots.iter().map(ToString::to_string).collect::<Vec<_>>(),
                vec!["left".to_string(), "right".to_string()],
            );
        }
        other => panic!("{other:?}"),
    }
    let slots = unfilled(&ed, session);
    assert_eq!(slots.len(), 2);
    assert!(slots.iter().all(|s| s.node == body_part));
    assert!(matches!(
        step(Command::Welds { session }),
        ResponseBody::Welds { welds } if welds.len() == 1 && welds[0].pairs.len() == 2
    ));

    for (i, slot) in [&left, &right].into_iter().enumerate() {
        step(Command::SlotFill {
            session,
            edit: SlotFillArgs {
                node: body_part.clone(),
                slot: slot.clone(),
                vertex: i as u32,
            },
        });
    }
    assert!(unfilled(&ed, session).is_empty());

    for slot in [&left, &right] {
        step(Command::SlotDelete {
            session,
            edit: SlotDeleteArgs {
                node: body_part.clone(),
                slot: slot.clone(),
            },
        });
    }
    assert!(matches!(
        step(Command::Welds { session }),
        ResponseBody::Welds { welds } if welds.len() == 1 && welds[0].pairs.is_empty()
    ));
}

fn slot_of(b: ResponseBody) -> SlotAddr {
    match b {
        ResponseBody::Slot { slot } => slot,
        other => panic!("expected a slot, got {other:?}"),
    }
}

/// The editor draws the Id because "free" is scoped to the part, so a client
/// counting its own slots gets it wrong once one is deleted.
#[test]
fn a_slot_can_be_added_without_naming_one() {
    let ed = Editor::new();
    let session = session_of(body(
        &ed,
        1,
        Command::SessionNew {
            source: None,
            name: None,
        },
    ));
    let root = root(&ed, 2, session);

    let mut next = 3;
    let mut step = |command: Command| {
        next += 1;
        body(&ed, next, command)
    };

    let part = node_of(step(Command::NodeAdd {
        session,
        parent: root,
        kind: NodeKindArg::Part,
        name: None,
        node: None,
    }));
    step(quad(session, part.clone()));

    let named = SlotId::new("collar").unwrap();
    let addr = slot_of(step(Command::SlotAdd {
        session,
        node: part.clone(),
        slot: Some(named.clone()),
    }));
    assert_eq!(
        addr,
        SlotAddr {
            node: part.clone(),
            slot: named.clone()
        }
    );

    let drawn = slot_of(step(Command::SlotAdd {
        session,
        node: part.clone(),
        slot: None,
    }));
    assert_eq!(drawn.node, part);
    assert_ne!(drawn.slot, named);
    assert!(drawn.slot.as_str().starts_with("slot-"), "{}", drawn.slot);

    match step(Command::Slots {
        session,
        node: part,
    }) {
        ResponseBody::Slots { slots } => {
            assert_eq!(
                slots.iter().map(|s| s.id.clone()).collect::<Vec<_>>(),
                vec![named, drawn.slot],
            );
        }
        other => panic!("{other:?}"),
    }

    next += 1;
    assert!(matches!(
        reply(
            &ed,
            next,
            Command::SlotAdd {
                session,
                node: NodeId::new("root").unwrap(),
                slot: None,
            }
        ),
        Reply::Err { .. }
    ));
}

/// A slot is renamed through the same command every other Id is, because it
/// is the same kind of breaking change — and a weld pairs slots, so the
/// rename has to reach the pairs or one of them points at nothing.
#[test]
fn renaming_a_slot_carries_its_weld_pairs_and_refuses_a_name_in_use() {
    let ed = Editor::new();
    let session = session_of(body(
        &ed,
        1,
        Command::SessionNew {
            source: None,
            name: None,
        },
    ));
    let root = root(&ed, 2, session);

    let mut next = 3;
    let mut step = |command: Command| {
        next += 1;
        body(&ed, next, command)
    };
    let slot = SlotId::new("left").unwrap();
    let mut part = || {
        let node = node_of(step(Command::NodeAdd {
            session,
            parent: root.clone(),
            kind: NodeKindArg::Part,
            name: None,
            node: None,
        }));
        step(quad(session, node.clone()));
        step(Command::SlotAdd {
            session,
            node: node.clone(),
            slot: Some(slot.clone()),
        });
        node
    };
    let (top, bottom) = (part(), part());
    step(Command::WeldSet {
        session,
        edit: WeldSetArgs {
            a: top.clone(),
            b: bottom,
            pairs: vec![SlotPair {
                a: slot.clone(),
                b: slot.clone(),
                weight: 0.5,
            }],
        },
    });

    let neck = SlotId::new("neck").unwrap();
    step(Command::RenameId {
        session,
        rename: Rename::Slot {
            node: top.clone(),
            from: slot.clone(),
            to: neck.clone(),
        },
    });

    match step(Command::Slots {
        session,
        node: top.clone(),
    }) {
        ResponseBody::Slots { slots } => assert_eq!(slots[0].id, neck),
        other => panic!("{other:?}"),
    }
    match step(Command::Welds { session }) {
        ResponseBody::Welds { welds } => {
            assert_eq!(welds[0].pairs[0].a, neck, "the pair followed the rename");
            assert_eq!(
                welds[0].pairs[0].b, slot,
                "and the far part's slot is not this rename's business"
            );
        }
        other => panic!("{other:?}"),
    }

    step(Command::SlotAdd {
        session,
        node: top.clone(),
        slot: Some(slot.clone()),
    });
    for (rename, code) in [
        (
            Rename::Slot {
                node: top.clone(),
                from: SlotId::new("gone").unwrap(),
                to: SlotId::new("x").unwrap(),
            },
            ErrorCode::UnknownSlot,
        ),
        (
            Rename::Slot {
                node: top,
                from: neck,
                to: slot.clone(),
            },
            ErrorCode::DuplicateSlot,
        ),
    ] {
        next += 1;
        match reply(&ed, next, Command::RenameId { session, rename }) {
            Reply::Err { code: got, .. } => assert_eq!(got, code),
            other => panic!("expected an error, got {other:?}"),
        }
    }
}

/// One weight at a time, which is what a slider sends. `weld_set` can only
/// rewrite a weld whole, so moving one weight through it means reading every
/// other one back and sending it again unchanged.
#[test]
fn replacing_a_weld_preserves_other_pairs_and_explicit_orientation() {
    let ed = Editor::new();
    let session = session_of(body(
        &ed,
        1,
        Command::SessionNew {
            source: None,
            name: None,
        },
    ));
    let root = root(&ed, 2, session);

    let mut next = 3;
    let mut step = |command: Command| {
        next += 1;
        body(&ed, next, command)
    };
    let (left, right) = (SlotId::new("left").unwrap(), SlotId::new("right").unwrap());
    let mut part = || {
        let node = node_of(step(Command::NodeAdd {
            session,
            parent: root.clone(),
            kind: NodeKindArg::Part,
            name: None,
            node: None,
        }));
        step(quad(session, node.clone()));
        for slot in [&left, &right] {
            step(Command::SlotAdd {
                session,
                node: node.clone(),
                slot: Some(slot.clone()),
            });
        }
        node
    };
    let (a, b) = (part(), part());
    step(Command::WeldSet {
        session,
        edit: WeldSetArgs {
            a: a.clone(),
            b: b.clone(),
            pairs: [&left, &right]
                .into_iter()
                .map(|s| SlotPair {
                    a: s.clone(),
                    b: s.clone(),
                    weight: 0.5,
                })
                .collect(),
        },
    });

    let weights = |ed: &Editor, id: u64| match body(ed, id, Command::Welds { session }) {
        ResponseBody::Welds { welds } => welds[0]
            .pairs
            .iter()
            .map(|p| (p.a.to_string(), p.weight))
            .collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };

    step(Command::WeldSet {
        session,
        edit: WeldSetArgs {
            a: a.clone(),
            b: b.clone(),
            pairs: vec![
                SlotPair {
                    a: left.clone(),
                    b: left.clone(),
                    weight: 0.25,
                },
                SlotPair {
                    a: right.clone(),
                    b: right.clone(),
                    weight: 0.5,
                },
            ],
        },
    });
    assert_eq!(
        weights(&ed, 900),
        vec![("left".into(), 0.25), ("right".into(), 0.5)]
    );

    // A caller changing orientation supplies the desired share of its new A.
    step(Command::WeldSet {
        session,
        edit: WeldSetArgs {
            a: b.clone(),
            b: a.clone(),
            pairs: vec![
                SlotPair {
                    a: left.clone(),
                    b: left.clone(),
                    weight: 0.75,
                },
                SlotPair {
                    a: right.clone(),
                    b: right.clone(),
                    weight: 0.5,
                },
            ],
        },
    });
    assert_eq!(
        weights(&ed, 901),
        vec![("left".into(), 0.75), ("right".into(), 0.5)]
    );
    match body(&ed, 902, Command::Welds { session }) {
        ResponseBody::Welds { welds } => {
            assert_eq!(welds.len(), 1);
            assert_eq!(welds[0].a, b);
            assert_eq!(welds[0].b, a);
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        reply(
            &ed,
            903,
            Command::WeldSet {
                session,
                edit: WeldSetArgs {
                    a,
                    b,
                    pairs: vec![SlotPair {
                        a: left.clone(),
                        b: left,
                        weight: 1.5
                    }],
                },
            }
        ),
        Reply::Err {
            code: ErrorCode::WeldWeightOutOfRange,
            ..
        }
    ));
}

/// A weld comes undone two ways, and only one of them keeps the parts.
#[test]
fn a_weld_is_unmade_without_taking_the_parts_with_it() {
    let ed = Editor::new();
    let session = session_of(body(
        &ed,
        1,
        Command::SessionNew {
            source: None,
            name: None,
        },
    ));
    let root = root(&ed, 2, session);

    let mut next = 3;
    let mut step = |command: Command| {
        next += 1;
        body(&ed, next, command)
    };

    let slot = SlotId::new("left").unwrap();
    let mut part = || {
        let node = node_of(step(Command::NodeAdd {
            session,
            parent: root.clone(),
            kind: NodeKindArg::Part,
            name: None,
            node: None,
        }));
        step(quad(session, node.clone()));
        step(Command::SlotAdd {
            session,
            node: node.clone(),
            slot: Some(slot.clone()),
        });
        step(Command::SlotFill {
            session,
            edit: SlotFillArgs {
                node: node.clone(),
                slot: slot.clone(),
                vertex: 0,
            },
        });
        node
    };
    let (top, bottom) = (part(), part());

    step(Command::WeldSet {
        session,
        edit: WeldSetArgs {
            a: top.clone(),
            b: bottom.clone(),
            pairs: vec![SlotPair {
                a: slot.clone(),
                b: slot.clone(),
                weight: 0.5,
            }],
        },
    });
    assert!(matches!(
        step(Command::Welds { session }),
        ResponseBody::Welds { welds } if welds.len() == 1
    ));

    // Named the other way round: a weld has no Id, its two ends are what
    // names it, so B-then-A finds the same one.
    step(Command::WeldDelete {
        session,
        edit: WeldDeleteArgs {
            a: bottom.clone(),
            b: top.clone(),
        },
    });
    assert!(matches!(
        step(Command::Welds { session }),
        ResponseBody::Welds { welds } if welds.is_empty()
    ));

    for node in [&top, &bottom] {
        match step(Command::Slots {
            session,
            node: node.clone(),
        }) {
            ResponseBody::Slots { slots } => {
                assert_eq!(
                    slots
                        .iter()
                        .map(|s| (s.id.to_string(), s.vertex))
                        .collect::<Vec<_>>(),
                    vec![("left".into(), Some(0))],
                    "the slot outlives the weld",
                );
            }
            other => panic!("{other:?}"),
        }
    }
    assert!(unfilled(&ed, session).is_empty());

    step(Command::Undo {
        session,
        if_rev: ed.revision(session).unwrap(),
    });
    assert!(matches!(
        step(Command::Welds { session }),
        ResponseBody::Welds { welds } if welds.len() == 1
    ));

    step(Command::WeldDelete {
        session,
        edit: WeldDeleteArgs {
            a: top.clone(),
            b: bottom.clone(),
        },
    });
    next += 1;
    assert!(matches!(
        reply(
            &ed,
            next,
            Command::WeldDelete {
                session,
                edit: WeldDeleteArgs { a: top, b: bottom },
            }
        ),
        Reply::Err {
            code: ErrorCode::UnknownWeld,
            ..
        }
    ));
}

/// Every slot refusal a client has to react to gets its own code, so a mesh
/// editor can tell "you already used that name" from "that vertex is not on
/// this part" without reading English.
#[test]
fn the_slot_errors_a_client_reacts_to_have_their_own_codes() {
    let ed = Editor::new();
    let session = session_of(body(
        &ed,
        1,
        Command::SessionNew {
            source: None,
            name: None,
        },
    ));
    let root = root(&ed, 2, session);
    let part = node_of(body(
        &ed,
        3,
        Command::NodeAdd {
            session,
            parent: root.clone(),
            kind: NodeKindArg::Part,
            name: None,
            node: None,
        },
    ));
    body(&ed, 4, quad(session, part.clone()));
    let slot = SlotId::new("left").unwrap();
    body(
        &ed,
        5,
        Command::SlotAdd {
            session,
            node: part.clone(),
            slot: Some(slot.clone()),
        },
    );

    let code = |id: u64, cmd: Command| match reply(&ed, id, cmd) {
        Reply::Err { code, .. } => code,
        other => panic!("expected an error, got {other:?}"),
    };
    assert_eq!(
        code(
            6,
            Command::SlotAdd {
                session,
                node: part.clone(),
                slot: Some(slot.clone()),
            }
        ),
        ErrorCode::DuplicateSlot
    );
    assert_eq!(
        code(
            7,
            Command::SlotClear {
                session,
                edit: SlotClearArgs {
                    node: part.clone(),
                    slot: SlotId::new("nope").unwrap(),
                },
            }
        ),
        ErrorCode::UnknownSlot
    );
    let other = node_of(body(
        &ed,
        8,
        Command::NodeAdd {
            session,
            parent: root.clone(),
            kind: NodeKindArg::Part,
            name: None,
            node: None,
        },
    ));
    body(&ed, 9, quad(session, other.clone()));
    let pair = |a: &str, b: &str| SlotPair {
        a: SlotId::new(a).unwrap(),
        b: SlotId::new(b).unwrap(),
        weight: 0.5,
    };
    assert_eq!(
        code(
            10,
            Command::WeldSet {
                session,
                edit: WeldSetArgs {
                    a: part.clone(),
                    b: other.clone(),
                    pairs: vec![pair("left", "nope")],
                },
            }
        ),
        ErrorCode::WeldUnknownSlot,
        "a pair naming a slot the far part does not carry"
    );
    body(
        &ed,
        11,
        Command::SlotAdd {
            session,
            node: other.clone(),
            slot: Some(slot.clone()),
        },
    );
    assert_eq!(
        code(
            12,
            Command::WeldSet {
                session,
                edit: WeldSetArgs {
                    a: part.clone(),
                    b: other.clone(),
                    pairs: vec![pair("left", "left"), pair("left", "left")],
                },
            }
        ),
        ErrorCode::WeldSlotPairedTwice
    );
    assert_eq!(
        code(
            13,
            Command::WeldSet {
                session,
                edit: WeldSetArgs {
                    a: part.clone(),
                    b: other,
                    pairs: vec![SlotPair {
                        a: slot.clone(),
                        b: slot,
                        weight: 1.5,
                    }],
                },
            }
        ),
        ErrorCode::WeldWeightOutOfRange
    );
    assert_eq!(
        code(
            14,
            Command::WeldSet {
                session,
                edit: WeldSetArgs {
                    a: part.clone(),
                    b: part.clone(),
                    pairs: Vec::new(),
                },
            }
        ),
        ErrorCode::BadWeldEnd,
        "a part is not welded to itself"
    );
    assert_eq!(
        code(
            15,
            Command::WeldSet {
                session,
                edit: WeldSetArgs {
                    a: part,
                    b: root,
                    pairs: Vec::new(),
                },
            }
        ),
        ErrorCode::BadWeldEnd,
        "and only a part carries slots to pair"
    );
}

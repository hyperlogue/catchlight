#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]

//! A replica answers the model-only reads exactly as the editor does.

use std::collections::BTreeSet;
use std::io::Cursor;

use catchlight_editor_protocol::{
    BindingAddArgs, BindingCellValue, BindingCellWrite, BindingCellsSetArgs, BindingCellsUnsetArgs,
    BindingInfo, BindingInterpolationSetArgs, BindingKeyInsertArgs, BindingTarget, BlendMode,
    COMMAND_KINDS, Command, CommandKind, ErrorCode, GeometryField, Interpolate, MeshSetArgs,
    NodeId, NodeKind, NodeKindArg, NodePatch, ParamId, Presence, PreviewOptions, Reply, Request,
    ResponseBody, SessionId, SlotFillArgs, SlotId, SlotPair, TextureEncoding, WeldSetArgs,
};
use catchlight_editor_server::{Attachments, Editor, model_query, replica_query, replica_reply};

fn ok(reply: Reply) -> ResponseBody {
    match reply {
        Reply::Ok { body, .. } => body,
        other => panic!("expected Ok, got {other:?}"),
    }
}

fn json(reply: &Reply) -> serde_json::Value {
    serde_json::to_value(reply).expect("a reply serializes")
}

/// A 2x3 PNG, so `texture_list` reports dimensions somebody had to decode.
fn png() -> Vec<u8> {
    let mut bytes = Vec::new();
    image::RgbaImage::from_pixel(2, 3, image::Rgba([200, 40, 40, 255]))
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .expect("png encodes");
    bytes
}

struct Fixture {
    editor: Editor,
    session: SessionId,
    body_part: NodeId,
    group: NodeId,
    next: std::cell::Cell<u64>,
}

impl Fixture {
    fn build() -> Self {
        let editor = Editor::new();
        let next = std::cell::Cell::new(1);
        let session = match ok(editor.handle(Request {
            id: 0,
            command: Command::SessionNew {
                source: None,
                name: Some("replica".into()),
            },
        })) {
            ResponseBody::Session { session, .. } => session,
            other => panic!("expected Session, got {other:?}"),
        };
        let fixture = Self {
            editor,
            session,
            body_part: NodeId::new("placeholder").unwrap(),
            group: NodeId::new("placeholder").unwrap(),
            next,
        };

        let root = match fixture.step(Command::NodeTree { session }) {
            ResponseBody::Tree { root } => root.id,
            other => panic!("expected Tree, got {other:?}"),
        };
        let group = fixture.node(Command::NodeAdd {
            session,
            parent: root,
            kind: NodeKindArg::Group,
            name: Some("Torso".into()),
            node: None,
        });
        let body_part = fixture.part(&group, "Body");
        let skirt = fixture.part(&group, "Skirt");

        let param = match fixture.step(Command::ParamAdd {
            session,
            name: "Pull".into(),
            min: -1.0,
            max: 1.0,
            default: 0.0,
            param: Some(ParamId::new("pull").unwrap()),
        }) {
            ResponseBody::Param { param } => param,
            other => panic!("expected Param, got {other:?}"),
        };
        fixture.step(Command::BindingCellsSet {
            session,
            if_rev: fixture.editor.revision(session).unwrap(),
            params: catchlight_editor_protocol::BindingParams::one(param),
            edit: BindingCellsSetArgs {
                node: body_part.clone(),
                target: BindingTarget::Tx,
                cells: vec![
                    BindingCellWrite {
                        cell: [0, 0],
                        value: BindingCellValue::Scalar(0.0),
                    },
                    BindingCellWrite {
                        cell: [1, 0],
                        value: BindingCellValue::Scalar(12.0),
                    },
                ],
            },
        });

        let mut texture = Attachments::none();
        texture.insert("texture", png());
        let (reply, _) = fixture.editor.handle_with(
            Request {
                id: fixture.id(),
                command: Command::TextureAdd {
                    session,
                    node: body_part.clone(),
                    encoding: TextureEncoding::Png,
                    texture: None,
                },
            },
            texture,
        );
        ok(reply);

        // Two parts, welded. `left` is filled on both ends; `right` is left
        // empty on the skirt, so slot inspection has an authored hole.
        let (left, right) = (SlotId::new("left").unwrap(), SlotId::new("right").unwrap());
        for node in [&body_part, &skirt] {
            for slot in [&left, &right] {
                fixture.step(Command::SlotAdd {
                    session,
                    node: node.clone(),
                    slot: Some(slot.clone()),
                });
            }
        }
        for (i, slot) in [&left, &right].into_iter().enumerate() {
            fixture.step(Command::SlotFill {
                session,
                edit: SlotFillArgs {
                    node: body_part.clone(),
                    slot: slot.clone(),
                    vertex: i as u32,
                },
            });
        }
        fixture.step(Command::SlotFill {
            session,
            edit: SlotFillArgs {
                node: skirt.clone(),
                slot: left.clone(),
                vertex: 2,
            },
        });
        fixture.step(Command::HumanoidMarkLandmark {
            session,
            landmark: "waist".into(),
            part: skirt.clone(),
            vertex: 1,
            nonstandard: false,
        });
        fixture.step(Command::WeldSet {
            session,
            edit: WeldSetArgs {
                a: body_part.clone(),
                b: skirt,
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
        fixture.step(Command::HumanoidMarkZone {
            session,
            zone: "full_body".into(),
            nodes: vec![group.clone()],
            nonstandard: false,
        });

        Self {
            body_part,
            group,
            ..fixture
        }
    }

    fn id(&self) -> u64 {
        let id = self.next.get();
        self.next.set(id + 1);
        id
    }

    fn step(&self, command: Command) -> ResponseBody {
        ok(self.editor.handle(Request {
            id: self.id(),
            command,
        }))
    }

    fn node(&self, command: Command) -> NodeId {
        match self.step(command) {
            ResponseBody::Node { node, .. } => node,
            other => panic!("expected Node, got {other:?}"),
        }
    }

    fn part(&self, parent: &NodeId, name: &str) -> NodeId {
        let node = self.node(Command::NodeAdd {
            session: self.session,
            parent: parent.clone(),
            kind: NodeKindArg::Part,
            name: Some(name.into()),
            node: None,
        });
        self.step(Command::MeshSet {
            if_rev: None,
            session: self.session,
            edit: MeshSetArgs {
                deform_mapping: None,
                node: node.clone(),
                verts: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
                uvs: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
                indices: vec![[0, 1, 2], [0, 2, 3]],
                origin: [0.0, 0.0],
            },
        });
        node
    }

    fn params(&self) -> Vec<catchlight_editor_protocol::ParamInfo> {
        match self.step(Command::ParamList {
            session: self.session,
        }) {
            ResponseBody::Params { params } => params,
            other => panic!("expected Params, got {other:?}"),
        }
    }

    fn bindings(&self, node: &NodeId) -> Vec<BindingInfo> {
        match ok(self.agree(Command::BindingList {
            session: self.session,
            node: node.clone(),
        })) {
            ResponseBody::Bindings { bindings } => bindings,
            other => panic!("expected Bindings, got {other:?}"),
        }
    }

    fn model(&self) -> catchlight_core::Model {
        self.editor
            .with_model(self.session, Clone::clone)
            .expect("the session is open")
    }

    fn agree(&self, command: Command) -> Reply {
        let request = Request {
            id: self.id(),
            command,
        };
        let tag = request.command.tag();
        let server = self.editor.handle(request.clone());
        let rev = match &server {
            Reply::Ok { rev, .. } => rev.expect("a session read reports a revision"),
            // An error carries no revision; a replica knows its own either way.
            Reply::Err { .. } => self.rev(),
            other => panic!("expected Ok or Err, got {other:?}"),
        };
        let model = self.model();
        let uncapped = model_query(&model, &request.command);
        let replica = replica_reply(&model, rev, request);
        assert_eq!(json(&server), json(&replica), "{tag} disagreed");
        if let Reply::Ok { body, .. } = &server {
            let uncapped = uncapped.unwrap_or_else(|e| panic!("{tag} refused uncapped: {e}"));
            assert_eq!(
                serde_json::to_value(body).expect("a body serializes"),
                serde_json::to_value(uncapped).expect("a body serializes"),
                "{tag} disagreed uncapped"
            );
        }
        server
    }

    fn rev(&self) -> u64 {
        match self.editor.handle(Request {
            id: self.id(),
            command: Command::Status {
                session: self.session,
            },
        }) {
            Reply::Ok {
                body: ResponseBody::Status { status },
                ..
            } => status.rev,
            other => panic!("expected Status, got {other:?}"),
        }
    }
}

fn replica_commands(session: SessionId, node: NodeId) -> Vec<Command> {
    vec![
        Command::Check { session },
        Command::NodeTree { session },
        Command::NodeInfo {
            session,
            node: node.clone(),
        },
        Command::TextureList { session },
        Command::ParamList { session },
        Command::BindingList {
            session,
            node: node.clone(),
        },
        Command::Slots {
            session,
            node: node.clone(),
        },
        Command::Welds { session },
        Command::MeshGet {
            session,
            if_rev: None,
            node: node.clone(),
        },
        Command::ModelGet {
            session,
            if_rev: None,
        },
        Command::GeometryGet {
            session,
            if_rev: None,
            nodes: vec![node.clone()],
            pose: vec![],
            fields: vec![GeometryField::World, GeometryField::Triangles],
            vertices: None,
            triangles: None,
        },
        Command::BindingCellsGet {
            session,
            if_rev: None,
            node,
            params: catchlight_editor_protocol::BindingParams::one(ParamId::new("pull").unwrap()),
            target: BindingTarget::Tx,
            cells: vec![[0, 0]],
            include_derived: true,
            vertices: None,
        },
        Command::Extensions { session },
        Command::ExtensionWarnings { session },
        Command::HumanoidGet { session },
        Command::ExpressionList { session },
        Command::ClipList { session },
    ]
}

fn other_commands(session: SessionId, node: NodeId) -> Vec<Command> {
    vec![
        Command::SessionList,
        Command::Status { session },
        Command::PresenceGet { session },
        Command::Preview {
            session,
            options: PreviewOptions {
                pose: Vec::new(),
                size: None,
                camera: None,
                ..PreviewOptions::default()
            },
        },
        Command::PresenceSet {
            session,
            presence: Presence::default(),
        },
        Command::NodeDelete { session, node },
        Command::Undo { session, if_rev: 0 },
        Command::ParamDelete {
            session,
            param: ParamId::new("pull").unwrap(),
        },
        Command::Save {
            session,
            path: None,
        },
        Command::HumanoidUnmap {
            session,
            control: "head_yaw".into(),
        },
        Command::VisemeAddStandard {
            session,
            replace: false,
        },
    ]
}

#[test]
fn a_replica_answers_every_model_only_read_exactly_as_the_editor_does() {
    let f = Fixture::build();
    let session = f.session;

    match ok(f.agree(Command::NodeTree { session })) {
        ResponseBody::Tree { root } => {
            assert_eq!(root.children.len(), 1, "the group hangs off the root");
            assert_eq!(root.children[0].children.len(), 2, "two parts under it");
        }
        other => panic!("expected Tree, got {other:?}"),
    }
    match ok(f.agree(Command::ParamList { session })) {
        ResponseBody::Params { params } => {
            assert_eq!(params.len(), 1);
            assert_eq!(params[0].bindings, 1, "the binding is counted");
        }
        other => panic!("expected Params, got {other:?}"),
    }
    match ok(f.agree(Command::BindingList {
        session,
        node: f.body_part.clone(),
    })) {
        ResponseBody::Bindings { bindings } => {
            assert_eq!(bindings.len(), 1, "the fixture's one binding");
            assert_eq!(bindings[0].target, BindingTarget::Tx);
        }
        other => panic!("expected Bindings, got {other:?}"),
    }
    match ok(f.agree(Command::TextureList { session })) {
        ResponseBody::Textures { textures } => {
            assert_eq!(textures.len(), 1);
            assert_eq!((textures[0].width, textures[0].height), (2, 3));
            use sha2::{Digest, Sha256};
            assert_eq!(
                textures[0].sha256,
                Sha256::digest(png())
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>()
            );
        }
        other => panic!("expected Textures, got {other:?}"),
    }
    match ok(f.agree(Command::Slots {
        session,
        node: f.body_part.clone(),
    })) {
        ResponseBody::Slots { slots } => assert_eq!(slots.len(), 2),
        other => panic!("expected Slots, got {other:?}"),
    }
    match ok(f.agree(Command::Welds { session })) {
        ResponseBody::Welds { welds } => assert_eq!(welds.len(), 1),
        other => panic!("expected Welds, got {other:?}"),
    }
    match ok(f.agree(Command::HumanoidGet { session })) {
        ResponseBody::Humanoid {
            zones, landmarks, ..
        } => {
            assert_eq!(zones.len(), 1);
            assert_eq!(zones[0].nodes, std::slice::from_ref(&f.group));
            assert_eq!(landmarks.len(), 1);
            assert_eq!(landmarks[0].slot.as_ref().and_then(|s| s.vertex), Some(1));
        }
        other => panic!("expected Humanoid, got {other:?}"),
    }

    match ok(f.agree(Command::NodeInfo {
        session,
        node: f.body_part.clone(),
    })) {
        ResponseBody::NodeInfo { node } => {
            assert_eq!(node.id, f.body_part);
            assert_eq!(node.kind, NodeKind::Part);
            assert_eq!(node.parent.as_ref(), Some(&f.group));
            assert_eq!(node.name, "Body");
            assert_eq!(node.vertex_count, Some(4), "the fixture's quad");
            assert_eq!(node.triangle_count, Some(2));
        }
        other => panic!("expected NodeInfo, got {other:?}"),
    }
    match ok(f.agree(Command::Check { session })) {
        ResponseBody::Warnings { .. } => {}
        other => panic!("expected Warnings, got {other:?}"),
    }
}

#[test]
fn node_info_reads_back_what_a_node_set_wrote() {
    let f = Fixture::build();
    let session = f.session;
    let texture = match ok(f.agree(Command::TextureList { session })) {
        ResponseBody::Textures { textures } => textures[0].id.clone(),
        other => panic!("expected Textures, got {other:?}"),
    };

    f.step(Command::NodeSet {
        session,
        node: f.body_part.clone(),
        patch: NodePatch {
            name: Some("Torso skin".into()),
            translate: Some([1.0, -2.0, 3.0]),
            rotate: Some([0.0, 0.0, 0.5]),
            scale: Some([2.0, 0.5]),
            z_order: Some(4.0),
            opacity: Some(0.25),
            enabled: Some(false),
            lock_to_root: Some(true),
            blend_mode: Some(BlendMode::Multiply),
            tint: Some([0.1, 0.2, 0.3]),
            screen_tint: Some([0.4, 0.5, 0.6]),
            mask_threshold: Some(0.75),
            ..NodePatch::default()
        },
    });

    let node = match ok(f.agree(Command::NodeInfo {
        session,
        node: f.body_part.clone(),
    })) {
        ResponseBody::NodeInfo { node } => node,
        other => panic!("expected NodeInfo, got {other:?}"),
    };

    assert_eq!(node.id, f.body_part);
    assert_eq!(node.kind, NodeKind::Part);
    assert_eq!(node.parent.as_ref(), Some(&f.group));
    assert_eq!(node.name, "Torso skin");
    assert_eq!(node.translate, [1.0, -2.0, 3.0]);
    assert_eq!(node.rotate, [0.0, 0.0, 0.5]);
    assert_eq!(node.scale, [2.0, 0.5]);
    assert_eq!(node.z_order, 4.0);
    assert!(!node.enabled);
    assert!(node.lock_to_root);
    assert_eq!(node.opacity, Some(0.25));
    assert_eq!(node.blend_mode, Some(BlendMode::Multiply));
    assert_eq!(node.tint, Some([0.1, 0.2, 0.3]));
    assert_eq!(node.screen_tint, Some([0.4, 0.5, 0.6]));
    assert_eq!(node.mask_threshold, Some(0.75));
    assert_eq!(node.texture, Some(texture));
    assert_eq!(node.propagate_meshgroup, None);
    assert_eq!(node.mg_translate_children, None);

    // A group is drawn by nothing, so the colour half is absent rather than
    // reported at a default a patch would then write back.
    let group = match ok(f.agree(Command::NodeInfo {
        session,
        node: f.group.clone(),
    })) {
        ResponseBody::NodeInfo { node } => node,
        other => panic!("expected NodeInfo, got {other:?}"),
    };
    assert_eq!(group.kind, NodeKind::Group);
    assert_eq!(group.opacity, None);
    assert_eq!(group.blend_mode, None);
    assert_eq!(group.tint, None);
    assert_eq!(group.texture, None);
    assert_eq!(group.mask_threshold, None);
    assert_eq!(group.vertex_count, None, "a group holds no mesh");
    assert_eq!(group.triangle_count, None);
}

#[test]
fn node_info_reports_the_fields_a_composite_and_a_mesh_group_carry() {
    let f = Fixture::build();
    let session = f.session;

    let composite = f.node(Command::NodeAdd {
        session,
        parent: f.group.clone(),
        kind: NodeKindArg::Composite,
        name: Some("Face".into()),
        node: None,
    });
    f.step(Command::NodeSet {
        session,
        node: composite.clone(),
        patch: NodePatch {
            propagate_meshgroup: Some(true),
            ..NodePatch::default()
        },
    });
    let mesh_group = f.node(Command::NodeAdd {
        session,
        parent: f.group.clone(),
        kind: NodeKindArg::MeshGroup,
        name: Some("Cloth".into()),
        node: None,
    });
    // A mesh group the editor makes carries its meshless descendants; the
    // flag is the escape, so the patch below turns it off rather than on.
    match ok(f.agree(Command::NodeInfo {
        session,
        node: mesh_group.clone(),
    })) {
        ResponseBody::NodeInfo { node } => {
            assert_eq!(node.mg_translate_children, Some(true));
        }
        other => panic!("expected NodeInfo, got {other:?}"),
    }
    f.step(Command::NodeSet {
        session,
        node: mesh_group.clone(),
        patch: NodePatch {
            mg_translate_children: Some(false),
            ..NodePatch::default()
        },
    });

    match ok(f.agree(Command::NodeInfo {
        session,
        node: composite,
    })) {
        ResponseBody::NodeInfo { node } => {
            assert_eq!(node.kind, NodeKind::Composite);
            assert_eq!(node.propagate_meshgroup, Some(true));
            assert_eq!(node.opacity, Some(1.0), "a composite is drawn");
            assert_eq!(node.texture, None, "and never carries one");
            assert_eq!(node.vertex_count, None, "and holds no mesh");
            assert_eq!(node.mg_translate_children, None);
        }
        other => panic!("expected NodeInfo, got {other:?}"),
    }
    match ok(f.agree(Command::NodeInfo {
        session,
        node: mesh_group,
    })) {
        ResponseBody::NodeInfo { node } => {
            assert_eq!(node.kind, NodeKind::MeshGroup);
            assert_eq!(node.mg_translate_children, Some(false));
            // A mesh group is never drawn, so it has no colour to show — but
            // it does hold a mesh, so it reports an empty one rather than
            // none at all.
            assert_eq!(node.opacity, None);
            assert_eq!(node.blend_mode, None);
            assert_eq!(node.propagate_meshgroup, None);
            assert_eq!(node.vertex_count, Some(0));
            assert_eq!(node.triangle_count, Some(0));
        }
        other => panic!("expected NodeInfo, got {other:?}"),
    }
}

#[test]
fn node_info_counts_the_mesh_a_part_holds() {
    let f = Fixture::build();
    let session = f.session;
    let counts = |node: &NodeId| match ok(f.agree(Command::NodeInfo {
        session,
        node: node.clone(),
    })) {
        ResponseBody::NodeInfo { node } => (node.vertex_count, node.triangle_count),
        other => panic!("expected NodeInfo, got {other:?}"),
    };

    let bare = f.node(Command::NodeAdd {
        session,
        parent: f.group.clone(),
        kind: NodeKindArg::Part,
        name: Some("Bare".into()),
        node: None,
    });
    assert_eq!(counts(&bare), (Some(0), Some(0)));

    f.step(Command::MeshSet {
        if_rev: None,
        session,
        edit: MeshSetArgs {
            deform_mapping: None,
            node: bare.clone(),
            verts: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]],
            uvs: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]],
            indices: vec![[0, 1, 2]],
            origin: [0.0, 0.0],
        },
    });
    assert_eq!(counts(&bare), (Some(3), Some(1)));

    let ResponseBody::MeshInfo { mesh, .. } = f.step(Command::MeshGet {
        session,
        if_rev: None,
        node: f.body_part.clone(),
    }) else {
        panic!("mesh reply")
    };
    f.step(Command::MeshSet {
        session,
        if_rev: Some(f.editor.revision(session).unwrap()),
        edit: MeshSetArgs {
            node: bare.clone(),
            verts: mesh.verts,
            uvs: mesh.uvs,
            indices: mesh.indices,
            origin: mesh.origin,
            deform_mapping: None,
        },
    });
    assert_eq!(counts(&bare), (Some(4), Some(2)), "the fixture's quad");
}

/// A refusal has to match too: a client that fell back to the editor after a
/// local error must not get a different answer.
#[test]
fn a_replica_refuses_a_bad_read_the_way_the_editor_does() {
    let f = Fixture::build();
    match f.agree(Command::Slots {
        session: f.session,
        node: f.group.clone(),
    }) {
        Reply::Err { code, .. } => assert_eq!(code, ErrorCode::Edit, "a group carries no slots"),
        other => panic!("expected Err, got {other:?}"),
    }
    match f.agree(Command::Slots {
        session: f.session,
        node: NodeId::new("nobody").unwrap(),
    }) {
        Reply::Err { code, .. } => assert_eq!(code, ErrorCode::NoNode),
        other => panic!("expected Err, got {other:?}"),
    }
    match f.agree(Command::NodeInfo {
        session: f.session,
        node: NodeId::new("nobody").unwrap(),
    }) {
        Reply::Err { code, .. } => assert_eq!(code, ErrorCode::NoNode),
        other => panic!("expected Err, got {other:?}"),
    }
    match f.agree(Command::BindingList {
        session: f.session,
        node: NodeId::new("nobody").unwrap(),
    }) {
        Reply::Err { code, .. } => assert_eq!(code, ErrorCode::NoNode),
        other => panic!("expected Err, got {other:?}"),
    }
}

/// The kinds table is the one place a command's kind is written down, so what
/// a replica answers is held equal to it in both directions: a command
/// reclassified into `ReplicaQuery` and not implemented here fails, and one
/// reclassified out of it while still implemented fails too.
#[test]
fn what_a_replica_answers_is_exactly_the_replica_queries_of_the_kinds_table() {
    let f = Fixture::build();
    let model = f.model();
    let node = f.body_part.clone();

    let answered: BTreeSet<&str> = replica_commands(f.session, node.clone())
        .iter()
        .map(Command::tag)
        .collect();
    let table: BTreeSet<&str> = COMMAND_KINDS
        .iter()
        .filter(|(_, kind)| *kind == CommandKind::ReplicaQuery)
        .map(|(tag, _)| *tag)
        .collect();
    assert_eq!(answered, table);

    for command in replica_commands(f.session, node.clone()) {
        let tag = command.tag();
        assert_eq!(command.kind(), CommandKind::ReplicaQuery, "{tag}");
        // It may still fail on this particular model; what it may not do is
        // refuse to be a replica query at all.
        if let Err(e) = replica_query(&model, &command) {
            assert_ne!(e.code(), ErrorCode::BadRequest, "{tag} was not answered");
        }
    }
    for command in other_commands(f.session, node) {
        let tag = command.tag();
        assert_ne!(command.kind(), CommandKind::ReplicaQuery, "{tag}");
        let err = replica_query(&model, &command).expect_err(tag);
        assert_eq!(err.code(), ErrorCode::BadRequest, "{tag}");
        assert!(err.to_string().contains(tag), "{err} should name {tag}");
    }
}

#[test]
fn a_replica_stamps_the_revision_it_was_given_on_the_request_that_asked() {
    let f = Fixture::build();
    let model = f.model();

    match replica_reply(
        &model,
        7,
        Request {
            id: 41,
            command: Command::Undo {
                session: f.session,
                if_rev: 7,
            },
        },
    ) {
        Reply::Err { id, code, .. } => {
            assert_eq!(id, 41);
            assert_eq!(code, ErrorCode::BadRequest);
        }
        other => panic!("expected Err, got {other:?}"),
    }

    match replica_reply(
        &model,
        7,
        Request {
            id: 42,
            command: Command::ParamList { session: f.session },
        },
    ) {
        Reply::Ok { id, rev, .. } => {
            assert_eq!(id, 42);
            assert_eq!(rev, Some(7), "the caller's revision, not the model's");
        }
        other => panic!("expected Ok, got {other:?}"),
    }
}

/// The grid is the product of the binding's axes and the model stores
/// only the cells somebody authored, so the read has to report both: the
/// numbers, and the holes between them. A hole is a state a rigger acts on —
/// reporting the target's identity there instead would hand a panel a number
/// to write back that nobody wrote.
#[test]
fn binding_list_reports_the_authored_grid_and_the_holes_in_it() {
    let f = Fixture::build();
    let session = f.session;
    let pull = f.params()[0].id.clone();

    // Only this binding receives a new column; another property can sample
    // the same input at entirely different positions.
    f.step(Command::BindingKeyInsert {
        session,
        if_rev: None,
        params: catchlight_editor_protocol::BindingParams::one(pull.clone()),
        edit: BindingKeyInsertArgs {
            node: f.body_part.clone(),
            target: BindingTarget::Tx,
            axis: pull.clone(),
            value: 0.5,
        },
    });
    let lean = match f.step(Command::ParamAdd {
        session,
        name: "Lean".into(),
        min: -1.0,
        max: 1.0,
        default: 0.0,
        param: None,
    }) {
        ResponseBody::Param { param } => param,
        other => panic!("{other:?}"),
    };
    let pair = catchlight_editor_protocol::BindingParams::two(pull.clone(), lean.clone());
    f.step(Command::BindingAdd {
        session,
        params: pair.clone(),
        edit: BindingAddArgs {
            node: f.body_part.clone(),
            target: BindingTarget::Ty,
            key_positions: Some(vec![vec![0.0, 0.25, 1.0], vec![0.0, 0.5, 1.0]]),
        },
    });
    f.step(Command::BindingCellsSet {
        session,
        if_rev: f.editor.revision(session).unwrap(),
        params: pair.clone(),
        edit: BindingCellsSetArgs {
            node: f.body_part.clone(),
            target: BindingTarget::Ty,
            cells: vec![BindingCellWrite {
                cell: [0, 2],
                value: BindingCellValue::Scalar(-3.0),
            }],
        },
    });
    f.step(Command::BindingInterpolationSet {
        session,
        params: pair,
        edit: BindingInterpolationSetArgs {
            node: f.body_part.clone(),
            target: BindingTarget::Ty,
            mode: Interpolate::Cubic,
        },
    });
    f.step(Command::BindingCellsSet {
        session,
        if_rev: f.editor.revision(session).unwrap(),
        params: catchlight_editor_protocol::BindingParams::one(pull.clone()),
        edit: BindingCellsSetArgs {
            node: f.body_part.clone(),
            target: BindingTarget::Deform,
            cells: vec![BindingCellWrite {
                cell: [1, 0],
                value: BindingCellValue::Offsets(vec![
                    [1.0, 0.0],
                    [1.0, 0.0],
                    [0.0, 0.0],
                    [0.0, 0.0],
                ]),
            }],
        },
    });

    let bindings = f.bindings(&f.body_part);
    assert_eq!(bindings.len(), 3, "tx, ty and the deform");

    let tx = find(&bindings, BindingTarget::Tx);
    assert_eq!(tx.param, pull);
    assert_eq!(tx.param_y, None);
    assert_eq!((tx.width, tx.height), (3, 1));
    assert_eq!(
        tx.interpolate,
        Interpolate::Linear,
        "what a new binding reads at"
    );
    assert_eq!(tx.keys, vec![vec![Some(0.0), None, Some(12.0)]]);
    assert_eq!(tx.authored, vec![vec![true, false, true]]);

    // Two inputs: the binding's grid is indexed `[y][x]` — the
    // transpose of the `cell: [x, y]` that authored it.
    let ty = find(&bindings, BindingTarget::Ty);
    assert_eq!(ty.param, pull);
    assert_eq!(ty.param_y.as_ref(), Some(&lean));
    assert_eq!((ty.width, ty.height), (3, 3));
    assert_eq!(
        ty.interpolate,
        Interpolate::Cubic,
        "the mode `binding_interpolate` took"
    );
    assert_eq!(ty.keys[2][0], Some(-3.0), "cell [0, 2] is keys[2][0]");
    assert_eq!(ty.keys[1][1], None, "raw writes do not seed a rest cell");
    assert_eq!(ty.key_positions[0], vec![0.0, 0.25, 1.0]);
    assert_eq!(ty.keys[0], vec![None, None, None]);
    assert!(ty.authored[2][0]);
    assert!(!ty.authored[2][1]);

    // A deform cell is authored and has no scalar to report, so `keys` says
    // nothing about it and `authored` says everything.
    let deform = find(&bindings, BindingTarget::Deform);
    assert_eq!(deform.keys, vec![vec![None, None]]);
    assert_eq!(deform.authored, vec![vec![false, true]]);
    assert_eq!(deform.key_positions, vec![vec![0.0, 1.0]]);

    let params: BTreeSet<String> = f
        .params()
        .iter()
        .map(|p| p.id.as_str().to_string())
        .collect();
    for b in &bindings {
        assert!(params.contains(b.param.as_str()), "{}", b.param);
        if let Some(y) = &b.param_y {
            assert!(params.contains(y.as_str()), "{y}");
        }
    }
}

#[test]
fn un_authoring_a_cell_reports_it_unset_again() {
    let f = Fixture::build();
    let session = f.session;
    let pull = f.params()[0].id.clone();
    let params = catchlight_editor_protocol::BindingParams::one(pull);

    // The fixture explicitly authored both the changed key and rest identity.
    let bindings = f.bindings(&f.body_part);
    assert_eq!(
        find(&bindings, BindingTarget::Tx).keys,
        vec![vec![Some(0.0), Some(12.0)]]
    );

    f.step(Command::BindingCellsUnset {
        if_rev: f.editor.revision(session).unwrap(),
        session,
        params: params.clone(),
        edit: BindingCellsUnsetArgs {
            node: f.body_part.clone(),
            target: BindingTarget::Tx,
            cells: vec![[0, 0]],
        },
    });
    let bindings = f.bindings(&f.body_part);
    let tx = find(&bindings, BindingTarget::Tx);
    assert_eq!(tx.keys, vec![vec![None, Some(12.0)]]);
    assert_eq!(tx.authored, vec![vec![false, true]]);

    f.step(Command::BindingCellsSet {
        if_rev: f.editor.revision(session).unwrap(),
        session,
        params,
        edit: BindingCellsSetArgs {
            node: f.body_part.clone(),
            target: BindingTarget::Tx,
            cells: vec![BindingCellWrite {
                cell: [0, 0],
                value: BindingCellValue::Scalar(0.0),
            }],
        },
    });
    assert_eq!(
        find(&f.bindings(&f.body_part), BindingTarget::Tx).keys,
        vec![vec![Some(0.0), Some(12.0)]],
        "a reset authors the target's identity"
    );
}

#[test]
fn a_node_with_no_bindings_reports_an_empty_list() {
    let f = Fixture::build();
    assert!(f.bindings(&f.group).is_empty());
}

fn find(bindings: &[BindingInfo], target: BindingTarget) -> &BindingInfo {
    bindings
        .iter()
        .find(|b| b.target == target)
        .unwrap_or_else(|| panic!("no {target:?} binding in {bindings:?}"))
}

#[test]
fn replica_and_server_share_the_request_byte_limit() {
    let f = Fixture::build();
    let command = Command::GeometryGet {
        session: f.session,
        if_rev: None,
        nodes: vec![f.body_part.clone()],
        pose: vec![
            catchlight_editor_protocol::ParamPose {
                param: ParamId::new("pull").unwrap(),
                value: 0.5
            };
            40_000
        ],
        fields: vec![GeometryField::World],
        vertices: None,
        triangles: None,
    };
    assert!(
        matches!(f.agree(command), Reply::Err { code: ErrorCode::LimitExceeded, limit: Some(catchlight_editor_protocol::LimitInfo { resource, limit: 1_048_576, .. }), .. } if resource == "request_bytes")
    );
}

#[test]
fn response_settings_round_trip_through_edits_and_replica_inspection() {
    use catchlight_editor_protocol::{MotionResponse, ResponseInput, ResponseSource};
    let f = Fixture::build();
    let upper = f.node(Command::NodeAdd {
        session: f.session,
        parent: f.group.clone(),
        kind: NodeKindArg::MotionResponse,
        name: Some("upper".into()),
        node: None,
    });
    let tip = f.node(Command::NodeAdd {
        session: f.session,
        parent: upper,
        kind: NodeKindArg::MotionResponse,
        name: Some("tip".into()),
        node: None,
    });
    let settings = MotionResponse {
        inputs: vec![ResponseInput {
            source: ResponseSource::Parent,
            gain: 0.85,
        }],
        period_s: 0.6,
        damping_ratio: 0.74,
        output_param: None,
    };
    for (node, expected) in [
        (NodeId::new("missing").unwrap(), ErrorCode::NoNode),
        (f.group.clone(), ErrorCode::BadTarget),
    ] {
        let reply = f.editor.handle(Request {
            id: f.id(),
            command: Command::MotionResponseSet {
                session: f.session,
                node,
                response: settings.clone(),
            },
        });
        assert!(matches!(reply, Reply::Err {code, ..} if code == expected));
    }
    f.step(Command::MotionResponseSet {
        session: f.session,
        node: tip.clone(),
        response: settings.clone(),
    });
    let ResponseBody::NodeInfo { node } = ok(f.agree(Command::NodeInfo {
        session: f.session,
        node: tip,
    })) else {
        panic!("expected node info")
    };
    assert_eq!(node.motion_response, Some(settings));
}

#[test]
fn the_param_list_names_the_response_that_drives_a_param() {
    use catchlight_editor_protocol::MotionResponse;
    let f = Fixture::build();
    let sway = match f.step(Command::ParamAdd {
        session: f.session,
        name: "Sway".into(),
        min: -1.0,
        max: 1.0,
        default: 0.0,
        param: Some(ParamId::new("sway").unwrap()),
    }) {
        ResponseBody::Param { param } => param,
        other => panic!("expected Param, got {other:?}"),
    };
    let response = f.node(Command::NodeAdd {
        session: f.session,
        parent: f.group.clone(),
        kind: NodeKindArg::MotionResponse,
        name: Some("hair".into()),
        node: None,
    });
    let set_output = |output_param: Option<ParamId>| {
        f.step(Command::MotionResponseSet {
            session: f.session,
            node: response.clone(),
            response: MotionResponse {
                output_param,
                ..MotionResponse::default()
            },
        });
    };
    let drivers = || match ok(f.agree(Command::ParamList { session: f.session })) {
        ResponseBody::Params { params } => params
            .into_iter()
            .map(|p| (p.id.to_string(), p.driven_by))
            .collect::<Vec<_>>(),
        other => panic!("expected Params, got {other:?}"),
    };

    set_output(Some(sway));
    assert_eq!(
        drivers(),
        vec![
            ("pull".to_string(), None),
            ("sway".to_string(), Some(response.clone()))
        ]
    );
    set_output(None);
    assert!(drivers().iter().all(|(_, owner)| owner.is_none()));
}

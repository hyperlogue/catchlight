"""The Client's own method for each model command, against a real editor."""

from __future__ import annotations

import json
from pathlib import Path

import pytest

from catchlight import Client, ErrorCode, ProtocolError
from catchlight.client import AGENT
from catchlight.protocol_gen import (
    BindingCellValueScalar,
    BindingCellWrite,
    BindingTarget,
    Camera,
    ClipData,
    ClipFramesAt,
    ClipKeyframe,
    ClipLane,
    GeometryField,
    Interpolate,
    LaneInterpolation,
    MaskMode,
    MotionResponse,
    NodeAdd,
    NodeKindArg,
    ParamAdd,
    ParamList,
    RenameNode,
    ResponseBodyNode,
    ResponseBodyParam,
    ResponseBodyParams,
    SlotPair,
)
from support import png_size, write_png


QUAD = [(-16.0, 16.0), (16.0, 16.0), (16.0, -16.0), (-16.0, -16.0)]
CORNERS = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]


def two_parts(client: Client, root: Path) -> int:
    """A session holding parts `a` and `b`, each a textured quad."""
    session = client.new()
    skin = write_png(root / "skin.png")
    for node in ("a", "b"):
        client.send(
            NodeAdd(session=session, parent="root", kind=NodeKindArg.PART, name=node, node=node)
        )
        client.add_texture(session, node, skin)
        client.mesh_set(session, node, QUAD, CORNERS, [(0, 1, 2), (0, 2, 3)])
    return session


def ids(node) -> list[str]:
    return [node.id] + [i for child in node.children for i in ids(child)]


def add(client: Client, session: int, kind: NodeKindArg, name: str) -> str:
    body = client.send(NodeAdd(session=session, parent="root", kind=kind, name=name))
    assert isinstance(body, ResponseBodyNode)
    return body.node


def test_nodes_move_copy_rename_and_go(client: Client, tmp_path: Path) -> None:
    session = two_parts(client, tmp_path)
    assert ids(client.node_tree(session)) == ["root", "a", "b"]

    client.node_set(session, "a", opacity=0.5, name="Arm")
    (a,) = [n for n in client.model_structure(session).structure["nodes"] if n["id"] == "a"]
    assert (a["name"], a["kind"]["Part"]["opacity"]) == ("Arm", 0.5)

    copy = client.node_duplicate(session, "b")
    assert ids(client.node_tree(session)) == ["root", "a", "b", copy]
    client.node_reorder(session, copy, 0)
    assert ids(client.node_tree(session)) == ["root", copy, "a", "b"]
    assert client.node_delete(session, copy) == []

    group = add(client, session, NodeKindArg.GROUP, "Body")
    client.node_reparent(session, "a", group)
    client.rename(session, RenameNode(from_="a", to="arm"))
    assert ids(client.node_tree(session)) == ["root", "b", group, "arm"]

    client.mask_add(session, "b", "arm", MaskMode.MASK)
    client.mask_delete(session, "b", 0)

    spring = add(client, session, NodeKindArg.MOTION_RESPONSE, "Sway")
    client.motion_response_set(
        session, spring, MotionResponse(inputs=[], period_s=0.5, damping_ratio=0.6)
    )
    assert client.status(session).node_count == 5
    assert [s.session for s in client.session_list()] == [session]
    assert len(client.textures(session)) == 2


def test_a_binding_is_keyed_authored_and_removed(client: Client, tmp_path: Path) -> None:
    session = two_parts(client, tmp_path)
    body = client.send(ParamAdd(session=session, name="Turn", min=-1.0, max=1.0))
    assert isinstance(body, ResponseBodyParam)
    turn = body.param
    client.param_set(session, turn, name="Head turn", max=2.0)
    listed = client.send(ParamList(session=session))
    assert isinstance(listed, ResponseBodyParams)
    assert [(p.name, p.max) for p in listed.params] == [("Head turn", 2.0)]

    tx = BindingTarget.TX
    client.binding_add(session, "a", turn, tx)
    client.binding_key_insert(session, "a", turn, tx, turn, 0.5)
    client.binding_key_move(session, "a", turn, tx, turn, 1, 0.25)
    (binding,) = client.bindings(session, "a")
    assert binding.key_positions == [[0.0, 0.25, 1.0]]

    write = BindingCellWrite(cell=(1, 0), value=BindingCellValueScalar(scalar=3.0))
    client.binding_cells_set(session, "a", turn, tx, [write])
    read = client.binding_cells(session, "a", turn, tx, [(1, 0)])
    assert [(c.authored, c.value) for c in read.cells] == [(True, write.value)]
    client.binding_cells_unset(session, "a", turn, tx, [(1, 0)])
    assert not client.binding_cells(session, "a", turn, tx, [(1, 0)]).cells[0].authored

    client.binding_interpolation_set(session, "a", turn, tx, Interpolate.CUBIC)
    assert client.binding_cells(session, "a", turn, tx, [(0, 0)]).interpolate is Interpolate.CUBIC
    client.binding_key_delete(session, "a", turn, tx, turn, 1)
    client.binding_delete(session, "a", turn, tx)
    assert client.bindings(session, "a") == []
    client.param_delete(session, turn)
    with pytest.raises(ProtocolError) as raised:
        client.param_set(session, turn, name="gone")
    assert raised.value.code is ErrorCode.NO_PARAM


def test_slots_weld_and_a_new_mesh_empties_them(client: Client, tmp_path: Path) -> None:
    session = two_parts(client, tmp_path)
    assert client.slot_add(session, "a", "joint") == "joint"
    picked = client.slot_add(session, "b")
    client.slot_fill(session, "a", "joint", 0)
    client.slot_fill(session, "b", picked, 1)
    pair = SlotPair(a="joint", b=picked, weight=0.5)
    client.weld_set(session, "a", "b", [pair])
    assert [(w.a, w.b, w.pairs) for w in client.welds(session)] == [("a", "b", [pair])]
    client.slot_clear(session, "b", picked)
    assert [(s.id, s.vertex) for s in client.slots(session, "b")] == [(picked, None)]
    client.weld_delete(session, "a", "b")
    assert client.welds(session) == []
    client.slot_delete(session, "b", picked)
    assert client.slots(session, "b") == []

    mesh = client.mesh(session, "a")
    assert (mesh.verts, mesh.indices) == (QUAD, [(0, 1, 2), (0, 2, 3)])
    client.slot_fill(session, "a", "joint", 3)
    emptied = client.mesh_set(session, "a", QUAD[:3], CORNERS[:3], [(0, 1, 2)], mesh.origin)
    assert emptied == ["joint"]
    (sampled,) = client.geometry(session, ["a"], [GeometryField.WORLD]).nodes
    assert (sampled.node, sampled.vertex_count, len(sampled.world or [])) == ("a", 3, 3)


def test_presence_is_published_and_read_back(client: Client) -> None:
    session = client.new()
    assert client.presence(session) is None
    client.presence_set(session, camera=Camera(center=(1.0, 2.0), height=300.0))
    shown = client.presence(session)
    assert shown is not None
    assert (shown.camera, shown.agent) == (Camera(center=(1.0, 2.0), height=300.0), AGENT)
    client.presence_set(session, agent=None)
    shown = client.presence(session)
    assert shown is not None and shown.agent is None


def test_tuning_is_read_and_a_model_without_it_takes_no_update(client: Client) -> None:
    session = client.new()
    report = client.tuning(session)
    assert (report["tuning"], report["revision"]) == (None, client.revision(session))
    for change in (client.tuning_preview, client.tuning_update):
        with pytest.raises(ProtocolError) as raised:
            change(session, {})
        assert raised.value.code is ErrorCode.EDIT
        assert "no tunings" in raised.value.message
    assert client.revision(session) == report["revision"]


def test_a_model_animation_is_set_drawn_and_removed(client: Client, tmp_path: Path) -> None:
    session = two_parts(client, tmp_path)
    turn = client.send(ParamAdd(session=session, name="Turn"))
    assert isinstance(turn, ResponseBodyParam)
    lane = ClipLane(
        param=turn.param,
        interpolation=LaneInterpolation.LINEAR,
        keyframes=[ClipKeyframe(frame=0, value=0.0), ClipKeyframe(frame=29, value=1.0)],
    )
    clip = ClipData(name="wave", timestep=1 / 60, length=30, lanes=[lane])
    assert client.clip_set(session, clip).replaced is None
    assert [c.name for c in client.clips(session)] == ["wave"]

    out = tmp_path / "frame.png"
    png = client.clip_render(
        session, ClipFramesAt(time=0.25), animation="wave", size=(40, 30), out=out
    )
    assert png_size(png) == (40, 30) and out.read_bytes() == png
    assert client.clip_remove(session, "wave").name == "wave"
    assert client.clips(session) == []


def test_the_manifest_is_written_where_asked(client: Client, tmp_path: Path) -> None:
    session = two_parts(client, tmp_path)
    target = tmp_path / "out" / "model.json"
    target.parent.mkdir()
    client.export_manifest(session, str(target))
    written = json.loads(target.read_text())
    assert len(written["nodes"]) == 2
    assert all((target.parent / t["path"]).is_file() for t in written["textures"])

"""Bytes beside a command, exercised over both transports."""

from __future__ import annotations

from pathlib import Path

import pytest

from catchlight import (
    Camera,
    Client,
    ErrorCode,
    ExportTexturesWebp,
    ExportTexturesWebpAuto,
    ExportTexturesWebpLossless,
    HttpTransport,
    LaunchedServer,
    NodeTree,
    PreviewBackground,
    ProtocolError,
)
from catchlight.protocol_gen import ResponseBodyTextures, ResponseBodyTree, TextureList
from support import minimal_structure, png_size, write_manifest, write_png


@pytest.fixture(params=["socket", "http"])
def either(
    request: pytest.FixtureRequest, served: LaunchedServer
) -> Client:
    if request.param == "socket":
        return served.client()
    return served.connect()


def test_a_preview_answers_with_the_png_it_rendered(either: Client) -> None:
    session = either.new()
    png = either.preview(session, size=(48, 32))
    assert png_size(png) == (48, 32)


def test_a_preview_writes_the_file_it_is_asked_for(
    either: Client, tmp_path: Path
) -> None:
    session = either.new()
    out = tmp_path / "shot.png"
    returned = either.preview(session, size=(24, 24), out=out)
    assert out.read_bytes() == returned


def test_a_camera_is_the_commands_and_nobody_elses(
    either: Client, tmp_path: Path
) -> None:
    session = either.from_manifest(write_manifest(tmp_path))
    near = either.preview(
        session, size=(64, 64), camera=Camera(center=(0.0, 0.0), height=48.0)
    )
    far = either.preview(
        session, size=(64, 64), camera=Camera(center=(0.0, 0.0), height=512.0)
    )
    assert near != far


def test_a_preview_keeps_parts_and_takes_a_background(
    either: Client, tmp_path: Path
) -> None:
    session = either.from_manifest(write_manifest(tmp_path))
    tree = either.send(NodeTree(session=session))
    assert isinstance(tree, ResponseBodyTree)
    face = tree.root.children[0].id
    frame = {"size": (32, 32), "camera": Camera(center=(0.0, 0.0), height=512.0)}
    plain = either.preview(session, **frame)
    green = either.preview(
        session, **frame, background=PreviewBackground(srgb=(0.0, 1.0, 0.0), alpha=1.0)
    )
    kept = either.preview(session, **frame, keep=[face])
    assert len({plain, green, kept}) == 3
    with pytest.raises(ProtocolError) as refused:
        either.preview(session, **frame, controls={"head_yaw": 0.5})
    assert refused.value.code == ErrorCode.BAD_REQUEST
    assert "mappings" in str(refused.value)


def test_a_model_imports_into_a_fresh_session(
    either: Client, served: LaunchedServer, tmp_path: Path
) -> None:
    authored = either.new()
    either.add_part(authored, name="Body")
    source = Path(served.client().export(authored, str(tmp_path / "authored.clm")))

    into = either.from_file(source)
    body = either.send(NodeTree(session=into))
    assert isinstance(body, ResponseBodyTree)
    assert [child.name for child in body.root.children] == ["Body"]


def test_a_failed_source_creates_no_session(either: Client, tmp_path: Path) -> None:
    from catchlight import SessionList
    before = either.send(SessionList()).sessions
    source = tmp_path / "invalid.clm"
    source.write_bytes(b"not a model")
    with pytest.raises(ProtocolError):
        either.from_file(source)
    assert either.send(SessionList()).sessions == before


def test_a_json_structure_and_its_images_import_over_either_door(
    either: Client, tmp_path: Path
) -> None:
    into = either.from_json(
        minimal_structure(),
        {"tex-0": write_png(tmp_path / "face.png")},
    )

    body = either.send(NodeTree(session=into))
    assert isinstance(body, ResponseBodyTree)
    assert [child.name for child in body.root.children] == ["Body"]


def test_a_json_import_that_leaves_out_a_texture_is_refused(
    either: Client, tmp_path: Path
) -> None:
    with pytest.raises(ProtocolError) as raised:
        either.from_json(minimal_structure(), {})
    assert "tex-0" in str(raised.value)


def test_a_json_structure_installs_under_a_parent(
    either: Client, tmp_path: Path
) -> None:
    into = either.from_json(
        minimal_structure(),
        {"tex-0": write_png(tmp_path / "face.png")},
    )
    structure = minimal_structure(texture="tex-1")
    structure["nodes"][0]["id"] = "copy-root"
    structure["nodes"][1]["id"] = "copy-node-1"
    structure["nodes"][1]["parent"] = "copy-root"
    structure["nodes"][1]["name"] = "Copy"
        # The command's `parent` overrides the root's own parent.
    structure["nodes"] = structure["nodes"][1:]
    either.import_json(
        into,
        structure,
        {"tex-1": write_png(tmp_path / "other.png")},
        parent="root",
    )

    body = either.send(NodeTree(session=into))
    assert isinstance(body, ResponseBodyTree)
    assert [child.name for child in body.root.children] == ["Body", "Copy"]


def test_a_manifest_and_its_images_travel_with_the_command(
    either: Client, tmp_path: Path
) -> None:
    manifest = write_manifest(tmp_path)
    session = either.from_manifest(manifest)

    body = either.send(NodeTree(session=session))
    assert isinstance(body, ResponseBodyTree)
    assert len(body.root.children) == 1

    textures = either.send(TextureList(session=session))
    assert isinstance(textures, ResponseBodyTextures)
    assert len(textures.textures) == 1


def test_a_texture_travels_with_the_command_over_either_door(
    either: Client, served: LaunchedServer, tmp_path: Path
) -> None:
    source = write_png(tmp_path / "body.png")
    session = either.new()
    part = either.add_part(session, name="Body")
    texture = either.add_texture(session, part, source)

    reader = HttpTransport(served.http_url or "", served.token or "")
    with Client(reader):
        assert reader.get_texture(session, texture) == source.read_bytes()


def test_guarded_export_round_trips_without_saving(either: Client) -> None:
    from catchlight import SessionList
    session = either.new("Export")
    either.add_part(session, name="Body")
    before = either.revision(session)
    exported = either.export_model(session)
    assert exported
    assert either.revision(session) == before
    info = next(item for item in either.send(SessionList()).sessions if item.session == session)
    assert info.dirty
    assert info.file is None


def test_an_export_compresses_textures_and_leaves_the_model_alone(
    either: Client, tmp_path: Path
) -> None:
    session = either.new("Compressed")
    part = either.add_part(session, name="Body")
    source = write_png(tmp_path / "body.png", 256, 256)
    texture = either.add_texture(session, part, source)
    plain = either.export_model(session)
    for textures in (
        ExportTexturesWebpAuto(),
        ExportTexturesWebp(quality=90),
        ExportTexturesWebpLossless(),
    ):
        packed = either.export_model(session, textures=textures)
        assert b"WEBP" in packed and b"WEBP" not in plain
        assert len(packed) < len(plain)
        out = either.export_to(session, tmp_path / "out.clm", textures=textures)
        assert Path(out).read_bytes() == packed
    assert either.texture_bytes(session, texture) == source.read_bytes()
    with pytest.raises(ProtocolError) as refused:
        either.export_model(session, textures=ExportTexturesWebp(quality=0))
    assert refused.value.code == ErrorCode.BAD_REQUEST

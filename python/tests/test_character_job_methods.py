"""Character jobs and image models through the client. Nothing here pays:
paid commands go to a stand-in transport, or are refused before a request."""

from __future__ import annotations

from collections.abc import Mapping
from pathlib import Path
from typing import Any

import pytest

from catchlight import Client, ProtocolError
from catchlight.protocol_gen import (
    ExpressionArtKind,
    ImageService,
    JobServiceChoice,
    JobUnit,
)
from support import png_bytes, write_png


class Recording:
    """Answers every command with `body` and a payload, keeping what was sent."""

    def __init__(self, body: dict[str, Any]) -> None:
        self.body = body
        self.sent: list[tuple[dict[str, Any], dict[str, bytes]]] = []

    def request(self, command_wire: dict[str, Any]) -> dict[str, Any]:
        return self.request_with(command_wire)[0]

    def request_with(
        self, command_wire: dict[str, Any], attachments: Mapping[str, bytes] | None = None
    ) -> tuple[dict[str, Any], bytes | None]:
        self.sent.append((command_wire, dict(attachments or {})))
        return {"reply": "ok", "id": 1, "body": self.body}, b"drawn"

    def close(self) -> None:
        pass


def test_a_drawing_of_expression_art_sends_the_artwork(tmp_path: Path) -> None:
    recording = Recording({"result": "expression_art", "art": "mouth_sheet"})
    info = tmp_path / "info.json"
    info.write_text("{}")
    out = tmp_path / "mouths.png"
    drawn = Client(recording).expression_art_draw(
        ExpressionArtKind.MOUTH_SHEET,
        info=info,
        textures={"hair": b"hair-png"},
        service=ImageService.GEMINI,
        out=out,
    )
    assert drawn == out.read_bytes() == b"drawn"
    ((wire, attachments),) = recording.sent
    assert wire == {"cmd": "expression_art_draw", "art": "mouth_sheet", "service": "gemini"}
    assert attachments == {"info": b"{}", "texture:hair": b"hair-png"}


def test_an_image_model_is_chosen_without_a_key() -> None:
    recording = Recording({"result": "image_model", "model": "gpt-image-2", "key": "saved"})
    chosen = Client(recording).image_model_set("gpt-image-2", service=ImageService.OPENAI)
    assert chosen.model == "gpt-image-2"
    ((wire, attachments),) = recording.sent
    assert attachments == {}
    assert wire["model"] == "gpt-image-2" and not wire.get("remove_key")


def test_a_run_asks_for_its_units_and_services() -> None:
    run = {"run": 1, "going": True, "stopping": False, "time": 0, "units": []}
    plan = {"units": [], "requests": 1, "usd": 0.04, "unpriced": 0, "seconds": 60}
    recording = Recording({"result": "character_job_run", "run": run, "plan": plan})
    started = Client(recording).character_job_run(
        3,
        [JobUnit.MOUTH_SHEET],
        services=[JobServiceChoice(unit=JobUnit.MOUTH_SHEET, service=ImageService.OPENAI)],
        if_revision=7,
    )
    assert started.run.going
    ((wire, _),) = recording.sent
    assert wire == {
        "cmd": "character_job_run",
        "session": 3,
        "units": ["mouth_sheet"],
        "services": [{"unit": "mouth_sheet", "service": "openai"}],
        "if_revision": 7,
    }


def test_a_folder_of_layers_goes_file_by_file(tmp_path: Path) -> None:
    folder = tmp_path / "mika"
    (folder / "parts").mkdir(parents=True)
    (folder / "info.json").write_text("{}")
    write_png(folder / "parts" / "hair.png")
    write_png(folder / "parts" / "hair_depth.png")
    (folder / "notes.txt").write_text("not a layer")
    recording = Recording({"result": "empty"})
    Client(recording).character_job_create(5, layers=folder)
    ((wire, attachments),) = recording.sent
    assert wire == {"cmd": "character_job_create", "session": 5, "file_name": "mika"}
    assert sorted(attachments) == ["folder:mika/info.json", "folder:mika/parts/hair.png"]


def test_a_job_keeps_its_files_versions_and_settings(client: Client, tmp_path: Path) -> None:
    session = client.new("mika")
    client.save(session, str(tmp_path / "mika.clp"))
    assert client.character_job(session) is None
    with pytest.raises(ProtocolError):
        client.character_job_run(session)

    first = write_png(tmp_path / "drawing.png", 32, 32)
    client.character_job_create(session, drawing=first)
    job = client.character_job(session)
    assert job is not None
    assert client.character_job_file(session, "drawing") == first.read_bytes()

    given = client.character_job_file_give(session, "drawing", png_bytes(24, 24))
    assert given.version == 2
    out = tmp_path / "copy.png"
    assert client.character_job_file(session, "drawing", 2, out=out) == png_bytes(24, 24)
    assert out.read_bytes() == png_bytes(24, 24)
    client.character_job_file_select(session, "drawing", 1)
    assert client.character_job_file(session, "drawing") == first.read_bytes()

    client.character_job_settings_set(session, blush=False)
    changed = client.character_job(session)
    assert changed is not None and changed.revision > job.revision
    with pytest.raises(ProtocolError):
        client.character_job_rig(session)

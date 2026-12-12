"""A model saved in format 5 opens through the client with its few warnings."""

from __future__ import annotations

import shutil
import warnings
from pathlib import Path

import pytest

from catchlight import (
    Client,
    MigrationWarning,
    NodeKind,
    NodeTree,
    ResponseBodyTree,
)

LEGACY = Path(__file__).resolve().parents[2] / "tests" / "models" / "legacy" / "format5_spines.clm"

WARNINGS = [
    'Removed 4 spines, "Body" (body), "Arm" (arm), "Tail" (tail) and 1 more: '
    "this version of Catchlight has no spine nodes.",
    'The art beneath 3 spines, "Body" (body), "Arm" (arm) and "Head" (head), '
    "no longer bends. The 3 nodes directly beneath them moved up, each to its "
    "nearest ancestor that remains.",
    'Dropped 1 binding on spine "Body" (body); its params stay in the model.',
]


@pytest.fixture
def legacy(tmp_path: Path) -> Path:
    assert not LEGACY.read_bytes().startswith(b"version https://git-lfs"), (
        f"{LEGACY} is a Git LFS pointer; fetch it with `git lfs pull`"
    )
    return Path(shutil.copy(LEGACY, tmp_path / "format5_spines.clm"))


def test_opening_a_format_5_model_warns_once_per_kind_of_change(
    client: Client, legacy: Path
) -> None:
    with pytest.warns(MigrationWarning) as caught:
        session = client.open(legacy)
    assert [str(w.message) for w in caught] == WARNINGS
    assert {w.filename for w in caught} == {__file__}

    body = client.send(NodeTree(session=session))
    assert isinstance(body, ResponseBodyTree)
    assert body.root.id == "root"
    assert [(c.id, c.kind, c.children) for c in body.root.children] == [
        ("torso", NodeKind.PART, []),
        ("hand", NodeKind.PART, []),
        ("face", NodeKind.PART, []),
    ]

    with pytest.warns(MigrationWarning) as caught:
        client.from_file(legacy)
    assert [str(w.message) for w in caught] == WARNINGS


def test_the_saved_model_opens_without_warnings(
    client: Client, legacy: Path, tmp_path: Path
) -> None:
    with pytest.warns(MigrationWarning):
        session = client.open(legacy)
    saved = client.export_to(session, tmp_path / "migrated.clm")
    with warnings.catch_warnings():
        warnings.simplefilter("error")
        client.open(saved)

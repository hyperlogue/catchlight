"""The brief, who set a job's settings and the person's design preferences,
through a launched editor. Nothing here pays: no run starts."""

from __future__ import annotations

from pathlib import Path

import pytest

from catchlight import Client, launch
from catchlight.protocol_gen import ReviewAuthorAgent
from support import write_png


def test_a_brief_is_its_art_and_words(client: Client, tmp_path: Path) -> None:
    session = client.new("mika")
    client.save(session, str(tmp_path / "mika.clp"))
    assert client.brief(session) is None
    client.character_job_create(session, drawing=write_png(tmp_path / "girl.png"))
    brief = client.brief_set(session, art="drawing", words="shy, lively hair")
    assert brief.art is not None and (brief.art.key, brief.art.version) == ("drawing", 1)
    assert brief.art_name == "girl.png"
    assert client.brief_set(session, art="drawing").words == "shy, lively hair"
    assert not hasattr(brief, "budget")


def test_a_setting_is_kept_as_the_agent_s(client: Client, tmp_path: Path) -> None:
    session = client.new("mika")
    client.save(session, str(tmp_path / "mika.clp"))
    client.character_job_create(session, drawing=write_png(tmp_path / "girl.png"))
    client.character_job_settings_set(session, blush=False)
    job = client.character_job(session)
    assert job is not None
    ((set_by,),) = [[s for s in job.set_by if s.setting == "blush"]]
    assert isinstance(set_by.by, ReviewAuthorAgent)


def test_the_design_preferences_are_kept_in_the_configuration_folder(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    config = tmp_path / "config"
    config.mkdir()
    (config / "taste.md").write_text("subtle hair\n")
    monkeypatch.setenv("CATCHLIGHT_CONFIG_DIR", str(config))
    root = tmp_path / "root"
    root.mkdir()
    with launch(root=root) as server:
        client = server.client()
        kept = config / "design-preferences.md"
        assert client.preferences() == "subtle hair", "the old file is moved once"
        assert not (config / "taste.md").exists()
        assert client.preferences_add("never noodle arms") == 2
        assert client.preferences() == "subtle hair\nnever noodle arms"
        assert kept.read_text() == "subtle hair\nnever noodle arms\n"
        assert client.preferences_set("") == 0
        assert not kept.exists()

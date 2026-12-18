"""The brief, its budget on paid runs, who set a job's settings and the
person's taste note, through a launched editor. Nothing here pays: every
run is refused by the budget before a request is sent."""

from __future__ import annotations

from pathlib import Path

import pytest

from catchlight import Client, ProtocolError, launch
from catchlight.protocol_gen import CharacterUse, ErrorCode, ReviewAuthorAgent
from support import write_png


def test_a_brief_is_kept_and_holds_runs_to_its_budget(client: Client, tmp_path: Path) -> None:
    session = client.new("mika")
    client.save(session, str(tmp_path / "mika.clp"))
    assert client.brief(session) is None
    client.character_job_create(session, drawing=write_png(tmp_path / "girl.png"))
    brief = client.brief_set(
        session,
        art="drawing",
        words="shy, lively hair",
        purpose=CharacterUse.STREAMING,
        budget=0,
    )
    assert brief.art is not None and (brief.art.key, brief.art.version) == ("drawing", 1)
    assert brief.art_name == "girl.png"
    assert (brief.budget, brief.spent) == (0, 0)
    assert client.brief_set(session, budget=1).words == "shy, lively hair"

    with pytest.raises(ProtocolError) as refused:
        client.character_job_run(session)
    assert refused.value.code == ErrorCode.OVER_BUDGET
    assert "Nothing was asked for" in str(refused.value)
    job = client.character_job(session)
    assert job is not None and job.budget == 1 and job.run is None


def test_a_setting_is_kept_as_the_agent_s(client: Client, tmp_path: Path) -> None:
    session = client.new("mika")
    client.save(session, str(tmp_path / "mika.clp"))
    client.character_job_create(session, drawing=write_png(tmp_path / "girl.png"))
    client.character_job_settings_set(session, blush=False)
    job = client.character_job(session)
    assert job is not None
    ((set_by,),) = [[s for s in job.set_by if s.setting == "blush"]]
    assert isinstance(set_by.by, ReviewAuthorAgent)


def test_the_taste_note_is_kept_in_the_configuration_folder(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    config = tmp_path / "config"
    monkeypatch.setenv("CATCHLIGHT_CONFIG_DIR", str(config))
    root = tmp_path / "root"
    root.mkdir()
    with launch(root=root) as server:
        client = server.client()
        assert client.taste() == ""
        assert client.taste_add("subtle hair") == "subtle hair"
        assert client.taste_add("never noodle arms") == "subtle hair\nnever noodle arms"
        assert (config / "taste.md").read_text() == "subtle hair\nnever noodle arms\n"
        assert client.taste_set("") == ""
        assert not (config / "taste.md").exists()

"""What migrating an older model changed reaches whoever opens it."""

from __future__ import annotations

import pytest

from catchlight import Client, MigrationWarning, ResponseBodySession, SessionId


def test_opening_a_model_warns_once_per_kind_of_change(
    client: Client, monkeypatch: pytest.MonkeyPatch
) -> None:
    changes = ['Moved "Hair" (hair).', 'Dropped 1 binding on "Hair" (hair).']
    opened = ResponseBodySession(session=SessionId(1), warnings=changes)
    monkeypatch.setattr(client, "send", lambda _: opened)
    with pytest.warns(MigrationWarning) as caught:
        assert client.open("old.clm") == 1
    assert [str(w.message) for w in caught] == changes
    assert {w.filename for w in caught} == {__file__}

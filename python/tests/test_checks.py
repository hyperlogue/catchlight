"""The checks an agent runs before a round, over both doors."""

from __future__ import annotations

from pathlib import Path

import pytest

from catchlight import Builder, Client, LaunchedServer
from catchlight.protocol_gen import (
    Camera,
    CheckLevel,
    CheckSourcePoses,
    ClipKeyframe,
    ClipLane,
    LaneInterpolation,
    ReviewIdentity,
    ScalarTarget,
)
from support import png_size, write_png

CLAUDE = ReviewIdentity(id="claude:s1", name="claude")


@pytest.fixture(params=["socket", "http"])
def either(request: pytest.FixtureRequest, served: LaunchedServer) -> Client:
    if request.param == "socket":
        return served.client()
    return served.connect()


def test_a_clean_model_passes_and_its_checks_are_kept_with_its_version(
    either: Client, tmp_path: Path
) -> None:
    built = Builder.new(either, "Doll")
    body = built.part("Body", write_png(tmp_path / "body.png", 64, 64), z=1.0)
    lift = built.param("Lift", min=-1.0, max=1.0, default=0.0)
    built.bind(lift, body, ScalarTarget.TY, [(-1.0, -4.0), (0.0, 0.0), (1.0, 4.0)])
    session = built.session

    camera = Camera(center=(0.0, 0.0), height=128.0)
    drawing = either.preview(session, size=(128, 128), camera=camera)
    rest = either.check_rest(session, image=drawing, rect=(-64.0, -64.0, 128.0, 128.0))
    assert rest.level is CheckLevel.PASS and rest.differs < 0.5

    seams = either.check_seams(session)
    assert (seams.level, seams.gaps, seams.tears, seams.detached) == (CheckLevel.PASS, 0, 0, 0)
    assert seams.runs[0].source == CheckSourcePoses()

    lane = ClipLane(
        param=lift,
        interpolation=LaneInterpolation.LINEAR,
        keyframes=[ClipKeyframe(frame=0, value=-1.0), ClipKeyframe(frame=59, value=1.0)],
    )
    clip = either.review_clip_put(session, "Lift", 1 / 60, 60, [lane], agent=CLAUDE).clip
    motion = either.check_motion(session, clip=clip)
    assert motion.level is CheckLevel.PASS and motion.runs[0].frames == 60

    either.version_save(session, agent=CLAUDE)
    assert either.check_get(session, 1) is None
    sheet = tmp_path / "sheet.png"
    run = either.check_all(session, version=1, clips=[clip], sheet=sheet)
    assert run.version == 1 and run.rest is None and run.rest_skipped
    assert run.line == "seams 0, motion 0"
    assert not sheet.exists(), "nothing to show"
    assert either.check_get(session, 1) == run

    sheet = tmp_path / "rest.png"
    either.check_rest(session, image=drawing, rect=(-64.0, -64.0, 128.0, 128.0), sheet=sheet)
    width, height = png_size(sheet.read_bytes())
    assert height == 128 and width > 3 * 128, "drawing, rest and where they differ"

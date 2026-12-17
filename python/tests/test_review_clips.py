"""Review clips, and the person's side of a review written through the
client; each case runs over both doors."""

from __future__ import annotations

import io
import wave
from pathlib import Path

import pytest

from catchlight import Client, ErrorCode, LaunchedServer, ProtocolError
from catchlight.protocol_gen import (
    CameraKey,
    ClipFramesSpan,
    ClipKeyframe,
    ClipLane,
    ClipMoment,
    LaneInterpolation,
    NodeAdd,
    NodeKindArg,
    NudgedNode,
    ParamAdd,
    ParamPose,
    ResponseBodyParam,
    ReviewAuthorHuman,
    ReviewDelivery,
    ReviewIdentity,
    ReviewNudge,
    ReviewPlace,
    ReviewSpot,
    ThreadStatus,
)
from support import png_size

CLAUDE = ReviewIdentity(id="claude:s1", name="claude")


@pytest.fixture(params=["socket", "http"])
def either(request: pytest.FixtureRequest, served: LaunchedServer) -> Client:
    if request.param == "socket":
        return served.client()
    return served.connect()


def silence(seconds: float = 0.5, rate: int = 16000) -> bytes:
    out = io.BytesIO()
    with wave.open(out, "wb") as wav:
        wav.setnchannels(1)
        wav.setsampwidth(2)
        wav.setframerate(rate)
        wav.writeframes(b"\0\0" * int(seconds * rate))
    return out.getvalue()


def turn_clip(client: Client, session: int) -> tuple[str, int]:
    """A param `Turn` and a one-second review clip sweeping it."""
    body = client.send(ParamAdd(session=session, name="Turn", min=-1.0, max=1.0))
    assert isinstance(body, ResponseBodyParam)
    lane = ClipLane(
        param=body.param,
        interpolation=LaneInterpolation.LINEAR,
        keyframes=[ClipKeyframe(frame=0, value=-1.0), ClipKeyframe(frame=59, value=1.0)],
    )
    put = client.review_clip_put(
        session,
        "Head turn",
        1 / 60,
        60,
        [lane],
        camera=[CameraKey(frame=0, center=(0.0, 0.0), height=200.0)],
        sound=silence(),
        note="watch the ear",
        agent=CLAUDE,
    )
    assert put.revision == 1
    return body.param, put.clip


def test_a_review_clip_is_written_read_drawn_and_removed(
    either: Client, tmp_path: Path
) -> None:
    session = either.new()
    _, clip = turn_clip(either, session)

    (listed,) = either.review_clips(session)
    assert (listed.clip, listed.title, listed.length) == (clip, "Head turn", 60)
    got = either.review_clip(session, clip)
    assert (got.note, got.sound is not None, len(got.camera)) == ("watch the ear", True, 1)
    out = tmp_path / "voice.wav"
    assert either.review_clip_sound(session, clip, out=out) == silence()
    assert out.read_bytes() == silence()

    sheet = either.clip_render(
        session, ClipFramesSpan(count=4), clip=clip, size=(32, 32), columns=2
    )
    width, height = png_size(sheet)
    assert width == height and 64 <= width < 96, "two frames by two, with gaps"

    either.review_clip_remove(session, clip)
    assert either.review_clips(session) == []
    with pytest.raises(ProtocolError):
        either.review_clip(session, clip)


def test_the_person_comments_on_a_span_and_settles_the_thread(either: Client) -> None:
    session = either.new()
    turn, clip = turn_clip(either, session)
    span = ReviewPlace(
        moment=ClipMoment(clip=clip, revision=1, from_=0.2, to=0.6),
        spot=ReviewSpot(min=(10.0, 20.0), max=(-10.0, 0.0)),
    )
    opened = either.review_open(
        session,
        "the fringe snaps back here",
        agent=None,
        pose=[ParamPose(param=turn, value=0.5)],
        place=span,
    )
    assert opened.pose == [ParamPose(param=turn, value=0.5)]
    (first,) = opened.comments
    assert first.author == ReviewAuthorHuman()
    assert first.place is not None and first.place.moment == span.moment
    assert first.place.spot == ReviewSpot(min=(-10.0, 0.0), max=(10.0, 20.0))

    moment = ReviewPlace(moment=ClipMoment(clip=clip, revision=1, from_=0.4))
    replied = either.review_reply(session, opened.thread, "and here", agent=None, place=moment)
    assert replied.comments[-1].place == moment
    edited = either.review_comment_edit(
        session, opened.thread, replied.comments[-1].comment, "and settle here"
    )
    assert edited.comments[-1].body == "and settle here"
    either.review_send(session)
    sent = either.review(session).threads[0].comments
    assert [c.delivery for c in sent] == [ReviewDelivery.SENT, ReviewDelivery.SENT]

    assert either.resolve(session, opened.thread).status is ThreadStatus.RESOLVED
    assert either.resolve(session, opened.thread, resolved=False).status is ThreadStatus.OPEN
    either.review_comment_delete(session, opened.thread, replied.comments[-1].comment)
    assert len(either.review(session).threads[0].comments) == 1
    either.review_thread_delete(session, opened.thread)
    assert either.review(session).threads == []


def test_the_person_picks_one_of_an_agents_options(either: Client) -> None:
    session = either.new()
    calmer = either.version_save(session, label="calmer", agent=CLAUDE).version
    slower = either.version_save(session, label="slower", agent=CLAUDE).version
    asked = either.review_open(
        session, "how calm should the fringe be?", agent=CLAUDE, options=[calmer, slower]
    )
    assert asked.comments[0].options == [calmer, slower]
    picked = either.review_reply(session, asked.thread, "this one", agent=None, version=slower)
    assert picked.comments[-1].version == slower
    with pytest.raises(ProtocolError) as raised:
        either.review_reply(session, asked.thread, "mine", agent=None, options=[calmer])
    assert raised.value.code is ErrorCode.BAD_REQUEST


def test_a_nudge_rides_on_a_comment_and_draws_beside_its_frame(
    either: Client, tmp_path: Path
) -> None:
    session = either.new()
    _, clip = turn_clip(either, session)
    either.send(NodeAdd(session=session, parent="root", kind=NodeKindArg.GROUP, node="arm"))
    nudge = ReviewNudge(nodes=[NudgedNode(node="arm", translate=(4.0, -2.0), rotate=0.2)])
    place = ReviewPlace(moment=ClipMoment(clip=clip, revision=1, from_=0.5), nudge=nudge)
    opened = either.review_open(session, "", agent=None, place=place)
    (first,) = opened.comments
    assert first.place is not None and first.place.nudge == nudge

    out = tmp_path / "nudge.png"
    drawn = either.review_nudge_render(session, opened.thread, size=(40, 30), out=out)
    assert png_size(drawn) == (40 * 2 + 4, 30), "the frame, then the nudged frame"
    assert out.read_bytes() == drawn
    plain = either.review_open(session, "no nudge", agent=None)
    with pytest.raises(ProtocolError) as raised:
        either.review_nudge_render(session, plain.thread)
    assert raised.value.code is ErrorCode.BAD_REQUEST


def test_an_agent_says_what_it_is_doing(either: Client) -> None:
    session = either.new()
    either.review_poll(session, agent=CLAUDE)
    either.review_status(session, "fitting hair sway, 3 of 5", agent=CLAUDE)
    (agent,) = either.review(session).agents
    assert (agent.name, agent.activity) == ("claude", "fitting hair sway, 3 of 5")
    either.review_status(session, agent=CLAUDE)
    assert either.review(session).agents[0].activity is None

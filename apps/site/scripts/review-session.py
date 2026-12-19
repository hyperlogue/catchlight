"""Records an authoring session through an editor's socket, and exports it
for the site's editor demo to replay.

`record` stands between `catchlight-editor-cli` and a running
`catchlight-editor-server`: one socket for the agent's seat and one for the
person's, each passed through to the server, with every request and its
reply appended to a journal as JSON lines.

    catchlight-editor-server --http 127.0.0.1:7520 --socket rec/server.sock \\
        --root rec/models Sample.clp
    python3 apps/site/scripts/review-session.py record rec/server.sock rec/journal.jsonl \\
        agent=rec/agent.sock person=rec/person.sock
    catchlight-editor-cli --socket rec/agent.sock ...          # the agent
    catchlight-editor-cli --socket rec/person.sock review ... --human  # the person

`export` keeps what the session wrote, in order: the edits, the review and
the versions, each with who sent it, when, and the Ids its reply made, so a
replay can map them onto the Ids its own host hands out. Queries are
dropped. A write the host in a tab cannot run (`check_all`) is kept as a
line of what it found, not sent.

    python3 apps/site/scripts/review-session.py export rec/journal.jsonl \\
        apps/site/src/replay/session.json
"""

import json
import os
import re
import socket
import sys
import threading
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
PROTOCOL = ROOT / "packages" / "editor-core" / "src" / "protocol.gen.ts"
# Their replies hand out the Ids later commands name.
ID_KEYS = {"thread", "comment", "version", "clip", "clips"}
# A fetched batch, which the acknowledgment names.
BATCH = "batch"
# Writes only a native host runs; their result is told, not replayed.
NATIVE_ONLY = {"check_all"}
# Presence and the agent's heartbeat show who is there, not what was done.
DROPPED = {"presence_set", "review_poll", "review_image_add", "session_save"}


def record(server: str, journal: str, seats: list[str]) -> None:
    start = time.time()
    lock = threading.Lock()
    log = open(journal, "a", buffering=1)

    def serve(who: str, client: socket.socket) -> None:
        upstream = socket.socket(socket.AF_UNIX)
        upstream.connect(server)
        replies = upstream.makefile("rb")
        try:
            for line in client.makefile("rb"):
                if not line.strip():
                    continue
                request = json.loads(line)
                at = round(time.time() - start, 3)
                upstream.sendall(line)
                reply = None
                for answer in replies:
                    client.sendall(answer)
                    if not answer.strip():
                        continue
                    reply = json.loads(answer)
                    if "event" not in reply and reply.get("id") == request.get("id"):
                        break
                with lock:
                    log.write(json.dumps({"who": who, "at": at, "request": request, "reply": reply}) + "\n")
        finally:
            client.close()
            upstream.close()

    def listen(who: str, path: str) -> None:
        if os.path.exists(path):
            os.unlink(path)
        door = socket.socket(socket.AF_UNIX)
        door.bind(path)
        door.listen(16)
        while True:
            client, _ = door.accept()
            threading.Thread(target=serve, args=(who, client), daemon=True).start()

    for seat in seats:
        who, path = seat.split("=", 1)
        threading.Thread(target=listen, args=(who, path), daemon=True).start()
    print("recording", flush=True)
    while True:
        time.sleep(3600)


def queries() -> set[str]:
    """The query tags, read from the generated protocol."""
    source = PROTOCOL.read_text()
    tags: set[str] = set()
    for union in ("ReplicaQueryCommandTag", "ServerQueryCommandTag"):
        body = re.search(rf"export type {union} =(.*?);", source, re.S)
        if body is None:
            raise SystemExit(f"{PROTOCOL} has no {union}")
        tags.update(re.findall(r'"([a-z_]+)"', body.group(1)))
    return tags


def ids(value):
    """Only the Ids in a reply, where they lie in it."""
    if isinstance(value, dict):
        kept = {}
        for key, inner in value.items():
            if key == BATCH and isinstance(inner, str):
                kept[key] = inner
            elif key in ID_KEYS and (isinstance(inner, int) or (isinstance(inner, list) and all(isinstance(i, int) for i in inner))):
                kept[key] = inner
            else:
                found = ids(inner)
                if found not in (None, {}, []):
                    kept[key] = found
        return kept
    if isinstance(value, list):
        found = [ids(inner) for inner in value]
        return found if any(item not in (None, {}, []) for item in found) else []
    return None


def found(body: dict) -> str:
    """What a native-only check found, in its own line."""
    run = body.get("run") or {}
    return run.get("line") or run.get("level") or "done"


def export(journal: str, out: str) -> None:
    skip = queries() | DROPPED
    events = []
    first = None
    for line in Path(journal).read_text().splitlines():
        entry = json.loads(line)
        request = dict(entry["request"])
        reply = entry.get("reply") or {}
        command = request.get("cmd")
        if command in skip or command.startswith("session_") or reply.get("reply") != "ok":
            continue
        stamp = request.pop("stamp", None)
        for local in ("id", "session", "files", "out"):
            request.pop(local, None)
        first = entry["at"] if first is None else first
        event = {"who": entry["who"], "at": round(entry["at"] - first, 1), "command": request}
        if stamp:
            event["stamp"] = stamp
        if command in NATIVE_ONLY:
            event["replay"] = False
            event["found"] = found(reply.get("body") or {})
        elif made := ids(reply.get("body") or {}):
            event["ids"] = made
        events.append(event)
    recording = {
        "model": "Sample.clm",
        "events": events,
    }
    Path(out).parent.mkdir(parents=True, exist_ok=True)
    Path(out).write_text(json.dumps(recording, separators=(",", ":")) + "\n")
    print(f"{out}: {len(events)} events, {Path(out).stat().st_size} bytes")


if __name__ == "__main__":
    match sys.argv[1:]:
        case ["record", server, journal, *seats] if seats:
            record(server, journal, seats)
        case ["export", journal, out]:
            export(journal, out)
        case _:
            raise SystemExit(__doc__)

#!/usr/bin/env python3
"""Rigs `assets/characters/lan.clm`, the sample character, anew.

The auto-rig makes her from her layers and her mouth sheet in `assets/characters/lan`, in an editor
as an agent would, and her idle clips go over from the model that is replaced.

Run it from the repository root after `cargo build --release -p catchlight-editor-server`:

    python3 apps/site/scripts/sample-model.py

Then run `hero-model.py` and `making-of.py`, whose pictures are made from her.
"""

import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / 'python'))
import catchlight as cl  # noqa: E402

# A debug build rigs for longer than the client waits for an answer.
SERVER = ROOT / 'target/release/catchlight-editor-server'
ART = ROOT / 'assets/characters/lan'
LAN = ROOT / 'assets/characters/lan.clm'


def main():
    with cl.launch(binary=SERVER, root='/') as server:
        client = server.client()
        # Taking a clip out of a copy is what answers with its keys.
        old = client.fork(client.open(LAN))
        clips = [client.clip_remove(old, clip.name) for clip in client.clips(old)]
        session = client.new('Sample')
        client.character_job_create(session, layers=ART / 'layers')
        client.character_job_file_give(session, 'mouth_sheet', ART / 'mouth-sheet.png')
        rigged = client.character_job_rig(session)
        for clip in clips:
            client.clip_set(session, clip)
        for note in [*rigged.notes, *client.extension_warnings(session)]:
            print('note:', note)
        client.export_to(session, LAN, textures=cl.ExportTexturesWebpLossless())
    print(f'{LAN.relative_to(ROOT)}: {LAN.stat().st_size} bytes')


if __name__ == '__main__':
    main()

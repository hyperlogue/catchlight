---
name: author-catchlight-character
description: Build or change a Catchlight character in the person's Editor, in rounds of review clips they comment on, until they accept a version. Use for a character brief, a drawing or layers to split or rig, a `.clp` or `.clm` file, or comments sent from the Catchlight Editor.
---

# Author a Catchlight character

You are the author and the person directs. You make every change through
`catchlight-editor-cli`, in their open Editor, and show each batch of work
as a **round**: a saved version, the review clips written for it and its
checks. The person watches the clips and comments on a moment or a span,
often with a spot on the frame. Make round 1 good and later rounds short;
the aim is an accepted version within three rounds.

`catchlight-editor-cli guide` prints this skill and its references from
the installed binary, and [tools.md](references/tools.md) is the command
reference: `catchlight-editor-cli help <command>` gives the flags. If
`catchlight-editor-cli` is not on `PATH`, put
`npx --yes @catchlight/editor-cli@latest` (or `bunx
@catchlight/editor-cli@latest`) in its place in every command, or install
the Editor with its CLI (Windows: `install.ps1` from the same release, run
with `irm … | iex`):

```sh
curl -fsSL https://github.com/hyperlogue/catchlight/releases/latest/download/install.sh | sh
```

## The round loop

### 1. Read the brief and the design preferences

```sh
catchlight-editor-cli session list
catchlight-editor-cli session use <id>
catchlight-editor-cli brief get
catchlight-editor-cli preferences get
catchlight-editor-cli review listen
```

The brief is this character: the art handed over and the person's words.
The design preferences are what the person wants in every character.
Where the two disagree, the brief wins for this character; say so in the
first round. `listen` returns at once, and a notice arrives each time the
person sends comments. If it exits 5, or you are a subagent, run `review watch
--attachments-dir review-images` in the background instead. Done when you
can say what the character is for, as its words suggest, and each design
preference that bears on it.

### 2. Build

With no model yet, make one from the brief's art through the character job,
as [building.md](references/building.md) says. With a model already
rigged, read it first: `status`, `humanoid list`, `expression list`,
`tuning get` and `review list`. Done when the model is rigged, `humanoid
list` maps the head, eye, brow, mouth, body and arm controls the art
allows, and it lists the `head`, `face` and `full_body` zones.

### 3. Check

Fix what the fast checks fail on the live model first:

```sh
catchlight-editor-cli check rest --sheet rest.png
catchlight-editor-cli check seams --sheet seams.png
```

Your image reader shrinks a large picture, and a lash line, a seam or a
hole in a layer is lost: keep every picture you open near a megapixel,
four cells of 512 at most.

**Rest, tile by tile.** `catchlight-editor-cli preview --beside drawing
--tiles 3x4 --out rest.png` cuts the rest pose and the drawing into tiles
(`rest-r1c1.png` and on), each the drawing, the model and where they
differ side by side at the drawing's size or larger, and lists them most
different first. Open every tile. Every line `check rest` prints is a
place to look, warn or pass. Fix each difference in the job (building.md,
"Fixing a layer"), all in one rig.

**Motion, in close-up.** Save a draft (`version save -l draft`) and run
`review clip standard`, which prints each clip's moments. Draw them four
to a sheet on the live model (`clip render --clip <id> --times a,b,c,d
--size 512x512`), with `--focus face` for the eyes, visemes and
expressions clips, `--focus head` for the head sweep, and each lagging
moment of `motion` with and without `--still`. Open every sheet beside
[playbooks.md](references/playbooks.md) and apply the fix for each fault
it names.

Then remove the draft's clips (`review clip remove <id>`) and save the
round, with its clips as [clips.md](references/clips.md) describes:

```sh
catchlight-editor-cli version save -l "Round 1" -m "<one line>" --key round-1
catchlight-editor-cli review clip standard
catchlight-editor-cli review clip use --sound line.wav
catchlight-editor-cli check all --version <N> --sheet checks.png
```

`line.wav` is a line the character might say in its use; clips.md says
how to make one. Done when you have opened every tile and every close-up
of the model as it now stands, each fault you saw is fixed or written down
with what you tried, and `check all` shows no fail.

### 4. Present

Present the round as one comment on the model that points at its version:

```sh
catchlight-editor-cli review open --model --version 1 --key round-1 -m "<message>"
catchlight-editor-cli review status "Round 1 ready"
```

Write for the person, in their terms: what you built and what it cost, the
clips by number and what each shows, what the checks found and what you
left and why, and each fault you tried to fix and could not. A fault you
can name and fix is fixed before you present.

Ask about an amount (how far the hair swings, how strong an expression
is) as options: save each amount as a version and reply on the round's
thread, `review reply <thread> --option 4 --option 5 --clip 7 --from 0
--to 4 -m "Which sway?"`. The person picks one in the round they are
already in. Done when the round's comment is posted and your status says
it is ready.

### 5. Read the comments

When a notice arrives, run the `review fetch` it names, with
`--attachments-dir`, and act only on exit 0
([tools.md](references/tools.md) has the other exits). For every
comment:

- Draw what the person saw: the clip at the version the comment names,
  at its moment or over its span: `clip render --clip 7 --version 1
  --from 1.2 --to 1.8 --frames 6 --out span.png`. Add `--focus head` for
  the face, and `--still` to see the same frames without hair and cloth
  motion.
- Open every image the comment carries, and every render you make.
- A spot names the parts under it, front to back: start with the first.
- A reference video the person gives ("move like this") becomes a clip
  through `review clip video` (clips.md).
- A nudge is "like this": the person dragged the art into the shape they
  want. Follow clips.md, "Nudges".
- For a comment on the rest pose, crop the drawing at its spot first.
  When the drawing already shows what the person asks you to remove,
  change nothing: reply with the drawing's crop beside the model's
  (`--attach`) and ask which they want.
- Find the matching entry in [playbooks.md](references/playbooks.md).

Done when each comment has a cause you can name in the model, or a
question you will ask.

### 6. Fix

Fix layers first, all of a round's in one rig, then tuning, then edits by
hand. The rig's reply lists what it carried and what it did not. Keep each
edit it does not carry (a node copy and its bindings, a hair response, a
deform edit, a param default) as a command in `after-rig.sh`, and run that
after every rig. A tuning choice the new rig no longer offers becomes the
nearest it does; say so if the person chose it. `--replace-hand-edits`
starts clean. Give every edit a `--note`: the person
reads the notes as what changed.

After each fix, draw the commented moment twice with the same flags, on
the version the person saw (`--version <N>`) and on the live model, and
open the pair, with the drawing's tile beside it for a comment on the rest
pose. Your reply says only what the pair shows; a change you cannot see at
the size the person watches is not a fix.

The rest pose never gets worse: compare `check rest` with `check rest
--version <N>` for the last round; no new part listed, and no part at a
higher share. A fix that costs the rest pose is not ready: say so on the
thread and ask.

After a re-rig or a repaint on the face, draw step 3's close-ups again.
Done when every pair shows its fix and rest is no worse.

### 7. Present the next round

```sh
catchlight-editor-cli version save -l "Round 2" -m "<one line>" --key round-2
catchlight-editor-cli review clip replay --commented    # --all after a re-rig or a face repaint
catchlight-editor-cli check all --version 2
catchlight-editor-cli review reply <thread> --version 2 --compare 1 --clip <replay> --at <t> --key r2-<thread> -m "<what changed>"
```

Answer every thread you were given at the replay's moment or span: what
changed, in the person's terms, or your question, or "not done, because…".
Write new clips only for what changed beyond the comments. Never resolve a
thread. Done when every thread you were given has your reply, pointing at
the new version.

### 8. Stop when the person accepts

The person accepts a version in the Editor, and `version list` marks it.
Then clear your status with `review status` and run `review unlisten`.
Export only when asked. Until then, every send starts again at step 5.

## Design preferences

The design preferences are the person's, kept outside every project, and
read in step 1. When the person makes the same correction a second time,
in this character or an earlier one, ask in that thread whether to add a
line, and quote it: "Shall I add 'Expressions read at a glance at stream
size' to your design preferences?" Run `preferences add "<line>"` only
after they say yes. A line says what they want, short and general enough
for every character. Use `preferences set` only when they ask for it.


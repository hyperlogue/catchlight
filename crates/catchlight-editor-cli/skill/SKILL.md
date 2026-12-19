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
allows, and the `head` and `full_body` zones are marked.

### 3. Check

Fix what the fast checks fail on the live model first:

```sh
catchlight-editor-cli check rest --sheet rest.png
catchlight-editor-cli check seams --sheet seams.png
```

Then save the round and write its clips, as
[clips.md](references/clips.md) describes:

```sh
catchlight-editor-cli version save -l "Round 1" -m "<one line>" --key round-1
catchlight-editor-cli review clip standard
catchlight-editor-cli review clip use --for streaming --sound line.wav
catchlight-editor-cli check all --version 1 --sheet checks.png
```

`--for` is the use the brief's words suggest: streaming, game or video.
`line.wav` is a line the character might say in its use; clips.md says how
to make one. `check all` runs every check over every frame of the
version's clips and keeps what it finds on the round card; each problem
names its clip, and a check it skipped says why. `check rest` judges the
face, eyes, brows and mouth alone as well as the whole body: a fail there
is a redrawn feature, however small its share of the body. Meanwhile draw each clip's review
sheet with the `clip render` line `standard` printed, and look at every
cell against [signatures.md](references/signatures.md), the failures people
named most. For a fail, or a signature you see, fix it, save the next
version, `review clip replay <clip>...` and check again. Done when `check
all` shows no fail, every warn has a reason you will give, and you have
looked at every clip.

### 4. Present

Present the round as one comment on the model that points at its version:

```sh
catchlight-editor-cli review open --model --version 1 --key round-1 -m "<message>"
catchlight-editor-cli review status "Round 1 ready"
```

Write for the person, in their terms: what you built and what it cost, the
clips by number and what each shows, what the checks found and what you
left and why, the weak spots you know, and what you need them to choose.
To offer a choice of feel, save each option as a version and ask on one
comment with the same clip for each: `review reply <thread> --option 4
--option 5 --clip 7 --from 0 --to 4 -m "Which sway?"`. Done when the
round's comment is posted and your status says it is ready.

### 5. Read the comments

When a notice arrives, run the `review fetch` it names, with
`--attachments-dir`, and act only on exit 0
([tools.md](references/tools.md) has the other exits). For every
comment:

- Draw what the person saw: the clip at the revision and version the
  comment names, at its moment or over its span: `clip render --clip 7
  --clip-revision 1 --version 1 --from 1.2 --to 1.8 --frames 6 --out
  span.png`. Add `--focus head` for the face, and `--still` to see the
  same frames without hair and cloth motion.
- Open every image the comment carries, and every render you make.
- A spot names the parts under it, front to back: start with the first.
- A reference video the person gives ("move like this") becomes a clip
  through `review clip video` (clips.md).
- A nudge is "like this": the person dragged the art into the shape they
  want at that moment, or at the thread's pose, and `review show` lists the
  parts it moved. Draw it with `review nudge show <thread> --comment <id>
  --out nudge.png --offsets nudge` and open `nudge.png`: the frame it was
  made on, then the nudged one. Each `nudge/<part>.json` holds the part's
  offsets per vertex, in its own frame. Find the cause in the model, not in
  the offsets. A shape that belongs to the pose is a deform key: add the
  offsets, vertex by vertex, to what `deform get --param <p> --node <part>
  --cell <i>` prints for the cell nearest the moment's value, write the sum
  with `deform vertices … --file`, and ease the cells beside it. A part
  with `approximate_under` in `--json` sits under that mesh group, which
  warps it after the nudge: its offsets redraw the nudge exactly at that
  pose, but as distances they are approximate, so to move the whole region
  key the group's deform by eye against `nudge.png`. A shape wrong at every
  pose is a tuning or mesh change; art that cannot bend that far needs a
  new drawing.
- Find the matching entry in [playbooks.md](references/playbooks.md).

Done when each comment has a cause you can name in the model, or a
question you will ask.

### 6. Fix

Change the job (layers, rig settings, rig tuning keys) and rig again
whenever a layer needs fixing: the rig carries what was set by hand since
the last rig onto the new one by name (tuning selections, control limits,
zones, landmarks, expressions, visemes, textures given to parts) and its
reply lists what it carried and what it could not, such as a mesh edit.
Redo only what it lists as not carried. A tuning choice the new rig no
longer offers becomes the nearest it does; say so if the person chose it.
`--replace-hand-edits` starts clean. Give every edit a `--note`: the person
reads the notes as what changed.

After each fix, render the commented moment again on the live model. After
repainting anything on the face, also render the head sweep's extremes and
the eyes clip's gaze, blink and half blink: face repaints broke something
else in 6 of the 16 characters agents have built. Done when every commented
moment renders right, and `check rest` and `check seams` fail nothing new.

### 7. Present the next round

```sh
catchlight-editor-cli version save -l "Round 2" -m "<one line>" --key round-2
catchlight-editor-cli review clip replay --commented    # --all after a re-rig or a face repaint
catchlight-editor-cli check all --version 2
catchlight-editor-cli review reply <thread> --version 2 --compare 1 --clip <replay> --at <t> --key r2-<thread> -m "<what changed>"
```

Answer every thread you were given at the replay's moment or span: what
changed, in the person's terms, or your question, or "not done, because…".
`diff --from v1 --to v2` says what changed between the rounds, a re-rig as
one line with the tuning it changed.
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

## References

- [building.md](references/building.md): the character job, layers, paid
  units, and rigging outside the Editor.
- [clips.md](references/clips.md): the clip library, use and talk clips,
  clips of your own, replays, review sheets, checks and placing your
  comments.
- [tools.md](references/tools.md): sessions and the connection file,
  reading and editing the model, versions, export, and the review commands.
- [signatures.md](references/signatures.md): what the common failures look
  like in a clip, and the check that finds each.
- [playbooks.md](references/playbooks.md): the feedback people gave, most
  frequent first, with the change that fixes each.

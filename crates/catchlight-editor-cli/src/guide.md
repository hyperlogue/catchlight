# Working in the Catchlight Editor

Catchlight characters are 2D parts that deform as params move, edited in a
`.clp` project and exported as a `.clm` for players. The person works in
the Catchlight Editor; you drive the same session with
`catchlight-editor-cli`, and each edit appears in their window as it
lands. You author the character and show your work as rounds of review
clips; the person comments on a moment or a span of a clip, and accepts a
version when it is right.

This guide is the command reference, in the order of the work. The
`author-catchlight-character` skill carries the round loop in depth, with
playbooks for the feedback people give, failure signatures and the clip
library. Install it once with `npx skills add hyperlogue/catchlight
--skill author-catchlight-character --global`. `catchlight-editor-cli help
<command>` gives every flag, and `--json` any reply as the protocol sends
it.

## 1. Connect

```sh
catchlight-editor-cli session list              # what is open, yours and the person's
catchlight-editor-cli session use <id>          # the session later commands target
catchlight-editor-cli session open /absolute/path/character.clp
```

The CLI finds the Editor on this machine through the connection file it
writes. With none running, ask the person to open it, or start it in the
background (`catchlight-editor /absolute/path/character.clp`); close only
an editor you started. An editor serving HTTP, such as
`catchlight-editor-server`, is reached with `--server <url> --token
<token>` or `CATCHLIGHT_EDITOR_URL` and `CATCHLIGHT_EDITOR_TOKEN`, on
loopback only. `--session <id>` targets another session for one command.

A project saves itself as it is edited. A `.clm` opens read-only: `session
fork`, then `save /absolute/path/character.clp` to keep the copy. One
program writes a project at a time; `session list` marks a session
`read-only` while another holds it, and `session open <path> --unlocked`
takes it only when that program is gone for good.

## 2. Read the brief and the taste note

```sh
catchlight-editor-cli brief get                 # the art, the person's words, the use, the budget
catchlight-editor-cli taste get                 # what the person wants in every character
```

Read both before you start on any character, and work to both; where they
disagree, the brief wins for this character. A paid run beyond the budget
is refused with `over_budget` and asks for nothing: run `brief ask-budget
--key budget-1`, which asks the person with the estimate. The budget and
the image-model keys are the person's; never raise or set them, and never
ask for a key. When the person makes the same correction a second time,
ask in the thread whether to add a line to their taste note, and run
`taste add "<line>"` only once they say yes.

## 3. Build with the character job

The job keeps the drawing, the layers, every picture and paid reply, and
the rig settings in the project, so every rig starts from them.

```sh
catchlight-editor-cli character-job get                 # files, units and prices, settings, budget
catchlight-editor-cli character-job get --tuning        # every rig tuning key and what it does
catchlight-editor-cli character-job create --layers portrait.psd   # or --drawing portrait.png
catchlight-editor-cli character-job run body face --wait           # paid: split a drawing into layers
catchlight-editor-cli character-job copy "layers/<tag>" --out x.png
catchlight-editor-cli character-job give "layers/<tag>" x.png      # a fixed layer, kept for every rig
catchlight-editor-cli character-job select "layers/<tag>" 3        # an earlier version
catchlight-editor-cli character-job set --blush off --tune brow_scale=1.5
catchlight-editor-cli character-job rig --note "first rig"
```

`create` needs the session kept in a project first. Layers are a colour
PSD, a See-through folder or a folder with `layers.json`. Layers are
enough to rig: without mouth shapes the rig opens the drawn mouth, and
without closed eyes it closes the drawn lids; `mouth_sheet`, `closed_eyes`
and `head_graph` are paid units, or `give` them as files. Fitting a head
graph needs a 39 MB face landmark model: the editor asks the person before
downloading it, so an unattended run needs it cached, or a local copy named
by `CATCHLIGHT_HRNETV2`. `run` answers at once unless `--wait`; `cancel`
stops it and keeps what was paid for.
`image-model` says which model draws and where its key comes from; `draw`
makes one picture outside any job.

`rig` replaces the model as one undoable edit, after saving it as an
automatic version when that is needed (`version list --all` shows those).
What was set by hand since the last rig is set again on the new one by
name: tuning selections (a choice it no longer offers becomes the nearest
it does), control mappings and their stops, zones, landmarks (pinned to
the nearest vertex of the same part), expressions, visemes and textures
given to parts, with the copies the rig cuts from them. The reply lists
what it carried and what it could not, such as a mesh edit: redo those.
`--replace-hand-edits` starts clean. Without a window, `catchlight-editor split` and
`catchlight-editor rig` (each with `--help`) write a project to open.

## 4. Read and look

```sh
catchlight-editor-cli status
catchlight-editor-cli node tree
catchlight-editor-cli node info <node>
catchlight-editor-cli param list
catchlight-editor-cli humanoid list             # control mappings, zones, landmarks, warnings
catchlight-editor-cli check                     # the model's structure: untextured parts, bad meshes
catchlight-editor-cli preview --out view.png --control head_yaw=0.5 --expression happy=1
catchlight-editor-cli texture get <texture> --out t.png
```

Nodes, params and textures are named by Id, the string the `.clm` stores.
`preview` changes nothing: it poses with `--param`, `--control`,
`--expression` and `--viseme`, draws only `--keep <node|zone,…>` (a group
for every part under it, a zone for its parts), frames
`--camera <centre x>,<centre y>,<height>` in world units, and draws a saved
version with `--version N`. `structure get` prints the whole model as JSON
(`--node <id> --detail` for one subtree's vertices), and `geometry` posed
vertices.

## 5. Edit

Prefer the typed commands (`node`, `param`, `binding`, `mesh`, `weld`,
`deform`, `texture add`, `humanoid`, `expression`, `viseme`); several
changes that belong together go in one `edit` batch, one undo step:

```sh
catchlight-editor-cli edit edits.json --validate
catchlight-editor-cli edit edits.json --note "fit the fringe to the drawing"
catchlight-editor-cli expression set angry --control brow_left_inner_height=-1 --control eye_left_squint=0.7
catchlight-editor-cli humanoid mark-zone head mg-face mg-ear-l mg-ear-r
catchlight-editor-cli node response <motion-node> response.json   # a hair chain's response
catchlight-editor-cli history                   # each entry: who, and their note
```

Say why with every edit: `--note "<one line>"` is kept beside your name
and the person reads it as what changed. Pass `--if-rev <rev>` from your
last read to refuse an edit if the person changed the model since; then
read again. `undo` and `redo` step through everyone's edits.

The rig's tuning controls (hair swing, mouth lead) set groups of
properties at once. `update.json` holds `if_revision` from `tuning get`
and `selections`, such as `{"hair-swing": {"choice": "livelier"}}`:

```sh
catchlight-editor-cli tuning get
catchlight-editor-cli tuning preview update.json --out tuned.png
catchlight-editor-cli tuning update update.json
```

## 6. Present a round

A round is a saved version, the review clips written for it, its checks and
your comment presenting it:

```sh
catchlight-editor-cli version save -l "Round 1" -m "<one line>" --key round-1
catchlight-editor-cli review clip standard                 # rest, head, eyes, visemes, expressions, body, motion, idle
catchlight-editor-cli review clip use --sound line.wav     # the brief's use
catchlight-editor-cli review clip talk --sound line.wav --text "<what it says>"
catchlight-editor-cli review clip video --file ref.mp4 --from 2 --to 8 --sound   # "move like this"
catchlight-editor-cli review clip replay --commented       # later rounds; --all for every clip
catchlight-editor-cli check all --version 1 --sheet checks.png
catchlight-editor-cli review open --model --version 1 --key round-1 -m "<what you built, the clips, what to look at>"
catchlight-editor-cli review status "Round 1 ready"
```

Review clips are kept with the review, never in the model; the library
writes them from what the model has and prints each one's moments with the
`clip render` line that draws them. `review clip put <file.json>` writes
your own (`get` prints the shape; `--clip <id>` replaces one), and the WAV
of a talk or use clip plays with it, its lip sync moving the mouth. There
is no speech synthesiser here: record or synthesise the line yourself.
`video` turns a reference video the person gave into a clip: the editor
tracks one face (head, blinks, mouth; `--body` adds the body's sway from
the head's travel) and needs ffmpeg on its PATH. It sees no arms; write
those lanes yourself.

`clip render` draws a clip at `--at <t>` or as a review sheet (`--frames
N`, `--times`, `--from`/`--to`), on a saved `--version`, at an earlier
`--clip-revision`, framed on a zone with `--focus head` (a clip that moves
only the face is framed on the head by itself), or with hair held
`--still`. Look at every clip before you present it. A replay frames its
camera again on the new version's character.

`check all` checks the rest pose against the drawing (the whole body, and
the face, eyes, brows and mouth alone), seams over every frame of the
version's clips and the standard poses, and motion, and keeps the result on
the person's round card; each problem names its clip, and a check it
skipped says why. `check rest`,
`check seams` and `check motion` run alone on the live model. A fail is one
a person would name: fix it first. A warning may be one they never notice:
look at it in `--sheet` and say why you left it.

## 7. Answer comments

```sh
catchlight-editor-cli review listen
```

It returns at once. Each time the person sends comments, a notice arrives
in your session (Claude Code, Codex or Antigravity) with the `review
fetch` command to run; carry on or end your turn meanwhile. Exit 5, or a
subagent, which notices never reach: run `review watch --attachments-dir
review-images` in the background instead. `fetch` and `watch` print each
thread, then acknowledge it and claim it for you. Exit 0: act on them; 3:
`--timeout` passed; 4: they changed first, fetch again; 1: they stay
pending, fix the cause and fetch again.

A comment may sit at a moment (`at review clip 7 (revision 1), 1.40 s`) or
over a span of a clip, with a spot and the parts under it, and may carry
images. Render that moment or span at that clip revision and version, and
open every image, before you act.

A comment may also carry a nudge: the person paused a clip or posed the
character and dragged the art into the shape they want, changing nothing.
`review show` names each part it moved. Draw it before you act:

```sh
catchlight-editor-cli review nudge show <thread> --out nudge.png --offsets nudge
```

`nudge.png` holds the frame it was made on beside the nudged one, and
`nudge/<part>.json` each part's offsets per vertex, in the part's own frame:
the file `deform vertices --file` reads. In `--json`, `translate` is in the
parent's frame, `rotate` in radians and `scale` a factor, on top of the
pose; `approximate_under` names a mesh group that warps the part after the
nudge, so its offsets redraw the nudge exactly there but are approximate as
distances. A shape that belongs to a pose is a deform key: add the offsets to the
binding cell of the param the clip moves there (`deform get`), easing the
cells beside it. A shape wrong at every pose is a tuning or mesh change, and
art that cannot bend that far needs a new drawing. Build the change, never
paste the offsets as a one-off, and reply at the same moment.

Then answer every thread you were given:

```sh
catchlight-editor-cli review reply <thread> --version 2 --compare 1 --clip 9 --at 1.4 --key r2-4 -m "It settles in two swings now."
catchlight-editor-cli review reply <thread> --save-version "Round 2" --key r2-5 -m "Shortened the fringe."
catchlight-editor-cli review reply <thread> --option 4 --option 5 --clip 7 --from 0 --to 4 -m "Which sway?"
```

`--compare` lets the person's Show play the clip on both versions;
`--option` makes the comment a question. Repeat a failed reply or open
with the same `--key`: it writes nothing twice. Never resolve a thread;
the person does. `review list`, `review show <thread>`, `review claim` and
`review release` handle threads among several agents; `review open --node
<id>` (or `--model`, with a place) asks something of your own. To review
for the person when they ask, write as them with `--human` and `review
send`.

## 8. Versions, accept and export

```sh
catchlight-editor-cli version list              # newest first; marks the accepted one; --all adds automatic ones
catchlight-editor-cli diff --from v1 --to v2    # what changed, in the person's terms; a re-rig in one line
catchlight-editor-cli version open 3            # read-only, to inspect or preview
catchlight-editor-cli version restore 3         # one undoable edit, only when asked
catchlight-editor-cli export character.clm      # the model for a player, when asked
```

A version is a numbered snapshot kept with the model; a revision (`rev`)
counts edits within a session. Accepting is the person's call: run `version
accept <n>` only when they ask. When they accept, clear your status with
`review status` and run `review unlisten`.

When the person or a maintainer asks how much the Editor's manual mode was
used, `catchlight-editor-cli usage show` prints what the Editor counted on
this computer: how often it was switched on, for how long and the edits made
by hand in it by kind, beside the rounds agents presented. Read it only when
asked; it never leaves the machine.

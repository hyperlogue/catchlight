# Working in the Catchlight editor

Catchlight models are 2.5D characters built from 2D parts that deform as
params move, edited in `.clp` projects and shipped as `.clm` files. The user works in the Catchlight Editor, a desktop
app; you drive the same session from the command line with
`catchlight-editor-cli`. Every edit you make appears in their window as it
lands, and theirs appear in your reads.

## 1. Find or start the editor

```sh
catchlight-editor-cli session list
```

This reaches the Editor running on this machine through the connection file
it records. If it reports that no editor is running, ask the user to open the
Catchlight Editor, or start it yourself as a background process; it opens a
window on their screen and runs until they close it:

```sh
catchlight-editor /absolute/path/character.clp  # or a .clm to look at, or nothing
```

Running it again while one is up opens the model in that window instead of
starting a second editor. Close an editor only if you started it.

Another editor, such as a `catchlight-editor-server` listening over HTTP, is
reached by its URL: pass `--server <url> --token <token>` to every command, or
set `CATCHLIGHT_EDITOR_URL` and `CATCHLIGHT_EDITOR_TOKEN` once. The URL must be
on loopback (`http://127.0.0.1:<port>`); reach another machine's editor
through a tunnel to a local port.

To rig segmented artwork, use the directory containing `layers.json`,
`drawing.png` and the named textures. Include joint coordinates, individual
mouth pictures and left and right blinks in the manifest when available.
This command runs without a window.
`catchlight-editor rig --help` lists the steps it can skip and the mouth,
closed-eye and head-graph art it also takes. `--gpt` (OpenAI) or `--gemini`
(Gemini) draws that art with up to three paid image edits. Ask the user first.
Fitting a head graph needs a 39 MB face landmark model. The editor asks
before downloading it from Hugging Face. Unattended runs need a cached
model or a local copy named by `CATCHLIGHT_HRNETV2`. Only the
user sets the key, with `catchlight-editor config set-key [--gemini]` or in
the Editor's character job, in Manual mode. Never ask for the key itself. The Editor keeps the drawing, layers and paid responses in the
character's `.clp` project. The command below writes a standalone model.

```sh
catchlight-editor rig portrait.layers -o portrait.clm
```

A drawing with no layers is split first, with two paid Gemini requests that
take about four minutes together, into a folder `rig` reads:

```sh
catchlight-editor split portrait.png -o portrait-layers
catchlight-editor rig portrait-layers -o portrait.clm
```

Inside an editor the same work is the session's character job, which the
person starts from a brief under **File › New Character…**. It keeps every
version of the drawing, layers, pictures and paid replies in the session's
project, so save the session to a `.clp` first. A job starts from a drawing,
from layers (a colour PSD, a See-through folder or a layer folder with
`layers.json`, which it rigs as `catchlight-editor rig` does), or from
nothing. `get` lists its files, each unit with its price and state, what a
run of the whole job would ask for, the latest run, the rig settings and
what was spent; `get --tuning` lists every rig tuning key with its range and
what it does. Layers are enough to rig: without mouth shapes the rig opens
the drawn mouth, and without closed eyes it closes the drawn lids.
`run` asks the paid image models and answers at once; follow it with
`--wait` or `get`. Run within the brief's budget, below; with no brief, ask
the user before each run. One character generates at a time. A file given
by `give` is a new version, so mouth shapes and closed
eyes can come from a file instead of a paid run.

```sh
catchlight-editor-cli character-job create --layers portrait.psd   # or --drawing portrait.png
catchlight-editor-cli character-job get
catchlight-editor-cli character-job give mouth_sheet mouths.png    # or layers/ with a PSD or folder
catchlight-editor-cli character-job select layers/ 1               # an earlier version
catchlight-editor-cli character-job set --blush off --tune <key>=0.3 --service mouth_sheet=openai
catchlight-editor-cli character-job run --wait                     # paid: within the budget
catchlight-editor-cli character-job run face --wait                # a unit and those it needs
catchlight-editor-cli character-job cancel                         # paid replies are kept
catchlight-editor-cli character-job copy layers/ --out layers.png  # a file, or the layers put together
catchlight-editor-cli character-job rig
```

`rig` replaces the model as one undoable edit. While the model holds edits
made by hand since its last rig, `rig` is refused with `hand_edited`; rig
again with `--replace-hand-edits` only when the user agrees, which first saves
the model as a version unless one holds it already. A texture you gave a part
(`texture add`) is kept through a re-rig while the rig draws that part as it
did before, and the rig's warnings say which; when a layer itself is wrong,
fix it in the job instead (`copy layers/<tag> --out x.png`, edit, `give
layers/<tag> x.png`), so every later rig starts from it.

`character-job image-model [--service gemini]` says which model draws for a
service and where its key comes from; `--model <name>` changes it. `character-job
draw mouth_sheet --psd layers.psd --out mouths.png` draws one picture outside
any job, a paid edit outside any budget: ask first.

### The brief, its budget and the taste note

The person starts a character with a brief: the drawing or layers they
handed over, a few words, what the character is for and a budget of paid
image requests for its character job. It is kept with the review in the
project, never in the model. Read the brief and the person's taste note
before you start on every character, and work to both:

```sh
catchlight-editor-cli brief get
catchlight-editor-cli taste get
```

A run that asks for more paid requests than the budget leaves is refused
with `over_budget`, and nothing is asked for. Do not work around it. Open
the question with what the job needs and what it costs; the person raises
the budget in the Editor, or gives you the pictures as files instead:

```sh
catchlight-editor-cli brief ask-budget --key budget-1   # --print shows it and opens nothing
```

The budget is the person's, as the keys are: never raise it yourself.
`brief set` keeps what the person tells you in words (`--words`, `--for
streaming|game|video|other`, `--art drawing|layers[@N]`).

The taste note is the person's own, kept in their configuration folder for
every character they make. When they correct the same thing a second time,
ask in a review thread whether to add it to the note, and run `taste add
"<line>"` only once they say yes. Never change it unasked.

## 2. Pick the session

```sh
catchlight-editor-cli session list              # what is open, yours and theirs
catchlight-editor-cli session open /absolute/path/character.clp
catchlight-editor-cli session use <id>          # target for later commands
```

`session open` takes a path the editor process can read; pass it absolute.
`--session <id>` overrides the remembered session for one command.

What is edited is a project, a `.clp` file: it holds the model and saves
itself as the model is edited, so there is nothing to remember to save. A
`.clm` is what a project exports for a player to load, and opens read-only.
To edit one, fork it and give the fork a project:

```sh
catchlight-editor-cli session open /absolute/path/model.clm   # read-only
catchlight-editor-cli session fork                            # an editable copy, kept nowhere yet
catchlight-editor-cli save /absolute/path/model.clp           # kept there from now on
```

One program writes a project at a time. `session list` marks a session
`read-only` when another has its project open to write; close it there, or
if that program is gone for good, `session open <path> --unlocked`.

## 3. Read before writing

```sh
catchlight-editor-cli status
catchlight-editor-cli node tree
catchlight-editor-cli node info <node>
catchlight-editor-cli param list
catchlight-editor-cli check                     # untextured parts, bad meshes, unfilled vertex slots
catchlight-editor-cli preview --out view.png    # what the model looks like now
catchlight-editor-cli structure get             # all a .clm holds as JSON, meshes as their counts
catchlight-editor-cli structure get --node <id> --detail   # one subtree, every vertex and offset
catchlight-editor-cli geometry --node <part> --fields world,uvs --param <id>=<value>   # posed vertices
catchlight-editor-cli texture list              # Ids, sizes and digests
catchlight-editor-cli texture get <texture> --out t.png   # its bytes, PNG or TGA as stored
```

Nodes, params, textures and vertex slots are named by their Id, the string the
`.clm` stores, so an Id from `node tree` stays valid across sessions of the
same file. Add `--json` to any command for the exact protocol reply.

`preview` poses and draws as `catchlight-cli render` does, without changing
the model or what the user sees: `--param <id>=<value>`, `--control
<name>=<value>` through the model's humanoid mappings, `--expression` and
`--viseme <name>=<weight>`, `--keep <part>,…` to draw only those parts over
transparency, `--background white|transparent|#rrggbb[aa]`, `--camera
<centre x>,<centre y>,<height>` in world units, `--size <w>x<h>`, and
`--version N` to draw a saved version rather than the live model:

```sh
catchlight-editor-cli preview --out smile.png --expression happy=1 --control head_yaw=0.5
catchlight-editor-cli preview --out eyes.png --keep eye_l,eye_r --camera 0,180,300
```

## 4. Edit

Prefer the typed commands (`node set`, `node add`, `param …`, `binding …`,
`mesh …`, `weld …`, `deform …`); `catchlight-editor-cli help <command>` shows each
one. For several changes that belong together, write a JSON array of edit
operations and apply it as one undo step, validating first:

```sh
catchlight-editor-cli edit edits.json --validate
catchlight-editor-cli edit edits.json
```

```json
[
  {"op": "node_set", "node": "panel", "opacity": 0.8},
  {"op": "node_reorder", "node": "panel", "index": 0}
]
```

Operation names follow the commands. A shape the editor does not accept is
refused before anything changes, with the reason. `request -` sends any
protocol command as JSON on stdin when no typed command fits.

`mesh get <node>` prints a mesh as the JSON `mesh set <node> --file`
reads back. `deform get --node <node> --param <id>` prints the per-vertex
offsets of a deform binding, such as a mesh group's, cell by cell, and
`deform scale --node <node> --param <id> --by 0.5` scales them in one edit
(`--by 1,0.5` scales only the vertical part; `--cell x,y` picks one cell).

`node response <node> response.json` sets a motion response's inputs,
period and damping as `node info` prints them. `structure import
<structure.json> --parent <node> --texture <id>=<file.png>` adds the nodes of
a structure, as `structure get --detail` prints one, under a node as one
undo step; its Ids must be new to the model. On a large model `--detail` is
over the reply limit for the whole model: ask for one `--node` at a time.

Say why with every edit. `--note "<why>"` goes with any edit command, a
batch included, as one line of at most 280 bytes; the editor keeps it in
history beside your name and shows the user "claude: calmer hair sway" as
the change lands. Your edits carry the identity your review comments do
(section 6), named by `CATCHLIGHT_AGENT` when it is set.

```sh
catchlight-editor-cli param set hair.sway --default 0.25 --note "calmer hair sway"
catchlight-editor-cli edit edits.json --note "fit the fringe to the drawing"
catchlight-editor-cli history          # each entry: revisions, who, their note
```

A model can map the standard humanoid controls onto its params, mark its
zones by node and its landmarks by vertex, and carry named expressions
and visemes. Each of these edits is one undo step, prints its result as
JSON and then the extension's warnings:

```sh
catchlight-editor-cli humanoid controls         # the standard controls
catchlight-editor-cli humanoid map mouth_open <param> [--stops 0,0.2,1]
catchlight-editor-cli humanoid list             # mappings, zones, landmarks, unmapped controls, warnings
catchlight-editor-cli humanoid unmap mouth_open
catchlight-editor-cli humanoid mark-zone head <node>...   # head, full_body, or your own key with a dot: mystudio.tail
catchlight-editor-cli humanoid unmark-zone head
catchlight-editor-cli humanoid mark-landmark chest <part> --vertex 12   # chest or waist
catchlight-editor-cli humanoid unmark-landmark chest
catchlight-editor-cli expression set happy --control mouth_smile=0.8 --param <param>=0.3
catchlight-editor-cli expression list
catchlight-editor-cli viseme add-standard       # then tune with `viseme set`
catchlight-editor-cli clip list                 # clips, what each lane drives, warnings
catchlight-editor-cli clip set sway.json        # create or replace one, as `catchlight-cli clip list` prints it
catchlight-editor-cli clip remove sway
catchlight-editor-cli extension warnings        # every extension's findings
```

A typo in a control name is refused with the nearest standard name;
`--nonstandard` keeps a name of your own. `extension list|get|set|delete`
edits the data a vendor's tool keeps under its own key, such as `acme.camera`;
`catchlight.` keys are edited only through the commands above.

A model rigged from a drawing carries tuning controls, each setting a group
of properties at once. Read them, try an update, then apply it as one undo
step:

```sh
catchlight-editor-cli tuning get                # controls, selections, conflicts and the revision
catchlight-editor-cli tuning preview update.json --out tuned.png   # changes nothing
catchlight-editor-cli tuning update update.json
```

`update.json` is what `catchlight-cli project tuning --update` takes: the
`if_revision` that `tuning get` printed, then `selections` such as
`{"<id>": {"slider": 0.5}}` (null resets one), `keep_offsets` and `edits`.
A hand edit to a property a control sets pauses that control and shows under
`conflicts`; `keep_offsets` keeps the hand edit as an offset over it.

## 5. Share the session safely

The user may edit while you work. Each reply that changes the model carries
the session's new `rev` (visible with `--json`). Pass `--if-rev <rev>` from your
last read to make an edit fail instead of overwriting a change you have not
seen; on that failure, read again and redo the edit against what is there now.
Never retry a refused edit blindly.

- `undo` / `redo` step through history, the user's edits included.
  `history` says who made each entry: an agent by name, `the person` for
  the user's own, `someone` for a client that declared nobody.
- `presence get` shows the pose and selection the user's Editor last published:
  how to tell which part they mean by "this one".
- `presence set --param <id>=<value> --camera <centre x>,<centre y>,<height>`
  (or `--pose <file>` with a JSON array of `{"param", "value"}`) shows the
  user a pose and a view when their Editor follows you; it changes nothing
  in the model, and the user stops following as soon as they move.
- The editor schedules an autosave after 200 ms without edits or after
  one second of continuous editing. Writing can take longer. Run `save`
  without a path to wait for completion or see a failure. `session list`
  shows `*` while edits are unsaved and `not saved: <why>` after a
  failure. Use an unused path for `save <path.clp>`. This creates a project
  for a session without one, or moves all sessions of an existing project
  to a copy at the new path. The current path works like `save`.
- `export <path.clm>` writes the model for a player. Do it when the user
  asks for a `.clm`; the project is where the work is kept. `export-clm
  <path>` has the editor write it itself, where its store reaches.

## 6. Review threads

The user can comment on a node, param, texture, vertex slot or the whole model in
the Editor, then send those comments to you. Listen for them once:

```sh
catchlight-editor-cli review listen
```

It returns at once. From then on a background worker shows you as listening
in their Editor, and each time they press Send a short notice arrives in this
session naming the editor session, the model and the exact `review fetch`
command to run. Nothing waits in your turn: do not poll, watch or announce
that you are waiting; carry on or end your turn. It works from Claude Code,
Codex and Antigravity (`agy`). Running `listen` again replaces your
registration, and `review unlisten` ends it. Exit 5 means this harness or
platform cannot receive a notice; then wait instead with:

```sh
catchlight-editor-cli review watch              # run it in the background
```

which shows you as listening and returns when they send. A notice reaches
the harness's parent session, never a subagent, so a subagent waits with
`review watch` instead of listening.

`review fetch`, which a notice asks for, and `watch` print each thread with
its Id, what it is about, the pose the user was looking at,
and the conversation so far, the new comments marked `(new)`. Only once that
is printed does it acknowledge them, which marks them delivered and claims
their threads for you, so the Editor shows you working. Its exit code says what
happened:

- `0`: the comments were delivered; act on them.
- `3`: `watch --timeout <seconds>` passed with nothing sent.
- `4`: they changed before the acknowledgment (deleted, or taken by another
  agent); disregard the output and run `review fetch` or `watch` again.
- `1`: they could not be saved, printed or acknowledged; they stay pending,
  so fix the cause and fetch again, expecting the same comments.

Then, for every thread printed:

1. Read the target (`node info <id>`, `preview --param …` at the thread's
   pose) and make the change, or decide what to ask.
2. Answer on the thread, saying what you changed in the user's terms:

   ```sh
   catchlight-editor-cli review reply <thread> -m "Raised the ear's z order above the hair." --key ear-1
   ```

   The reply ends your claim on the thread. If a reply or `review open` fails
   or you cannot tell whether it landed, run it again with the same `--key`:
   a repeat writes nothing twice, and a key reused for other content is
   refused.
3. If you wait with `watch` rather than listen, run `review watch` again.

Reply to every open thread you were given, even when the answer is a
question or "not done, because …": the thread shows as yours until you do.
A thread the user resolved comes with their last words on it and needs no
reply. Never resolve a thread; the user does that when they are satisfied.
`review list` shows the open threads, who is working on each and which
agents are around, `review show <thread>` one thread with every comment on
it, numbered in order, and
`review open --node <id> -m "…"` (or `--param`, `--texture`, `--slot <node>
<slot>`, `--model`) starts one of your own when you need to ask about
something.

Several agents can attend one review. Each is its harness session
(`claude:<session>`, `codex:<thread>`, `antigravity:<conversation>`), or
`CATCHLIGHT_AGENT_SESSION` when set; with neither, every agent is the same
one, `agent`. `--name` (or `CATCHLIGHT_AGENT`) is only the name the user
sees, by default the harness's. `review claim <thread>...` takes a 60-minute
claim, renewed by claiming again before it lapses, and is refused for a thread
another agent holds; `review release <thread>...` gives yours up. New comments
on a thread another agent holds wait for that agent. When several agents
listen on one session, each is notified of a Send; whoever fetches a thread
first claims it, and the others see it held.

One worker serves every listening agent of the user; it exits when none is
left, and drops an agent whose harness process has exited or whose session
closed. `review worker status` shows it, who listens, and a notice that could
not be delivered: that agent stops showing as listening until it runs
`listen` again. `review worker stop` stops the worker and keeps the
registrations for the next `listen` or `review worker start`.

Threads and versions (section 7) of a session kept in a project are saved in
the project file with its model, so they travel with the file and are there
wherever it is next opened; those of a session never given a project last
only as long as it does, and go into the project it is first saved to.

A comment can carry images: a screenshot, or one the user drew on to point at
the problem. Such a comment lists `image <id> (…)` and may have no text at
all, so always ask for the files:

```sh
catchlight-editor-cli review watch --attachments-dir review-images
```

Each image is then saved and printed under its comment as `image: <path>`
(`review fetch` and `review list` take the same flag). Open every one of those
files with a tool that shows you the picture before you answer; a reply written
without looking misses what the user pointed at. Show your own evidence the
same way, up to four images a comment:

```sh
catchlight-editor-cli preview --out after.png
catchlight-editor-cli review reply <thread> -m "Ear now draws above the hair." --attach after.png
```

## 7. Versions

A version is a numbered snapshot of the model (1, 2, 3…, never reused) that
the user can open beside the live model and restore. It is not a revision:
`rev` counts every edit and lasts as long as the session, while versions are
kept with the model. Saving one moves no revision; it is kept in the
session's project with the model.

When a batch of review work is done, save a version and point each reply at
it, so the user can compare before and after; `--save-version` does both in
one step, and with `--key` a retry saves nothing twice:

```sh
catchlight-editor-cli review reply <thread> -m "Ear now draws above the hair." --save-version "ear fix" --key ear-1
catchlight-editor-cli review reply <other> -m "Shortened the fringe." --version 4
```

The user sees a `v4` chip on the reply that opens that version. Otherwise:

```sh
catchlight-editor-cli version save -l "before rig" -m "one line on what changed"
catchlight-editor-cli version list              # newest first
catchlight-editor-cli version export 3 --out v3.clm # the exact bytes saved
catchlight-editor-cli version open 3            # a read-only session to inspect or preview
catchlight-editor-cli version restore 3         # one undoable edit
```

Restore only when the user asks; `undo` takes a restore back. Accepting a
version is the user's call: `version list` marks the accepted one, and run
`version accept <n>` (or `--clear`) only when the user asks you to.

`diff` says what changed between two of the session's models: a version
(`v3`), a revision `history` lists (`r12`), or `live`, the default `--to`.
It prints at most twenty plain lines that name items as the user does,
such as `hair back: motion damping 0.69 → 0.89` or `added expression
"smile"`; `--json` gives every changed item by its Id, with its fields
before and after. Tuning is compared too.

```sh
catchlight-editor-cli diff --from v3               # what changed since version 3
catchlight-editor-cli diff --from v3 --to v4
catchlight-editor-cli diff --from r12 --to r15     # across a few edits
```

Read it before you write a reply or save a version's summary, so what you
tell the user is what the model holds.

To ask which of several versions the user prefers, offer them as options on
one comment; their pick comes back as a reply pointing at one with
`--version`:

```sh
catchlight-editor-cli review reply <thread> -m "Which sway?" --option 4 --option 5 --clip 3 --from 0 --to 4
```

Each option the user chooses plays the comment's clip on that version
beside the other, before they pick.

## 8. Review clips

Show motion as a review clip: a short clip you write, kept with the review
in the project (never in the model, never undone, not carried into a fork),
which the user plays once from start to end on the character. Its JSON is
`title`, `timestep`, `length` in frames, and `lanes` as `clip list` prints
a model's, with an optional `camera` (keys of `frame`, `center`, `height`,
straight between keys), `note` and `version`. A WAV sound plays with it and
its lip sync moves the mouth: 16-bit or float PCM, mono or stereo, any rate.

```sh
catchlight-editor-cli review clip put turn.json --sound line.wav --key turn-1   # prints its Id and revision
catchlight-editor-cli review clip put turn.json --clip 2   # replaces clip 2 whole, revision +1
catchlight-editor-cli review clip list
catchlight-editor-cli review clip get 2 > turn.json   # what put reads back
catchlight-editor-cli review clip remove 2
```

Start from the clip library rather than keyframes by hand. It makes clips
from what the model has, for the newest version (`--version N` for another;
the live model while none is saved), and prints each with the moments worth
a frame and the `clip render` line that draws them. `--list` prints what it
would write and writes nothing:

```sh
catchlight-editor-cli review clip standard                 # the standard clips
catchlight-editor-cli review clip standard --only head,body --list
catchlight-editor-cli review clip talk --sound line.wav --text "Hello there" --expression happy@0.5-3:0.8
catchlight-editor-cli review clip use                     # the brief's use, or --for game; --seconds N, or --sound line.wav
catchlight-editor-cli review clip video --file ref.mp4 --from 2 --to 8 --sound
catchlight-editor-cli review clip replay --commented       # for the new version
```

Present every first round with the standard clips and one use clip from the
brief, and later rounds with clips for what changed and a replay. The
standard clips are `rest` (the rest pose, full body then face), `head` (turn,
nod and tilt to each extreme), `eyes` (looking around, blinks, winks, wide,
squint, brows), `visemes` (a sentence, then each viseme held),
`expressions`, `body` (torso, each arm and leg to both extremes, arms
raised, crossed and hands together), `motion` (quick steps left to settle,
for hair and clothes) and `idle` (the model's `idle` animation, or a
breathing one). Each moves only the controls the model maps, as far as each
mapping reaches; what the model lacks is left out, and a clip it cannot
play at all is printed as skipped. Face clips are framed close on the head
and body clips on the full body, from the marked zones and landmarks or,
unmarked, from what the head controls move. Making a clip again for the
same version writes nothing.

`talk` writes the visemes lip sync reads from the WAV as lanes, and the clip
carries the sound. There is no speech synthesiser here: record or
synthesise the line with what your machine has, and pass what it says with
`--text`. `use` is a template: `get` it, edit it and `put` it back with
`--clip`. `replay` puts each clip the user commented on in an open thread
(or each clip named) again as it is for the newest version, naming the clip
it replays; their comments keep naming the old one, so they see the two side
by side.

`video` turns a short reference video the user gave ("move like this") into
a clip. The editor tracks the face in each frame on its own machine, as
Stage tracks a webcam, and writes the face and the head's turn (`--face`)
and the body's sway as the head shows it (`--body`) on the controls the
model maps; without either flag, both. `--sound` carries the video's sound
and writes the visemes lip sync hears in it over the tracked mouth. It
follows at most 60 s (`--from`, `--to`), prints the share of frames a face
was found in, and refuses a video with one in fewer than half. The tracker
needs one real face, lit and turned mostly toward the camera; it often
loses a drawn one, and it sees no arms or hands, so write those yourself.
The editor needs ffmpeg on its PATH.

Look at a clip before you send it. `clip render` draws a review clip, or one
of the model's animations with `--animation`, at one time or as a review
sheet: a grid of frames, each cell's time printed in reading order. A time
always draws the same frame, however it is reached:

```sh
catchlight-editor-cli clip render --clip 2 --frames 6 --out sheet.png   # six frames across the clip
catchlight-editor-cli clip render --clip 2 --frames 4 --from 1 --to 2 --out span.png
catchlight-editor-cli clip render --clip 2 --at 1.4 --size 1024x1024 --out frame.png
```

`--times 0,0.5,1.2` picks the times, `--version N` draws a saved version,
`--camera-height` and `--camera-center` replace the clip's camera (to look
closer), `--focus head` frames every frame on the face (any humanoid zone
the model marks), `--still` holds hair, cloth and other motion responses
still to compare a moment with and without them, and `--transparent` drops
the white background. A sheet writes each cell's time in its corner unless
`--no-labels`. Each cell's line names the camera it was drawn through: its
centre and height (world units, Y up) turn a pixel into the world point a
`--spot` takes. Open the PNG before you answer.

A clip written again keeps its earlier revisions: `--clip-revision N` draws
the one a comment was made on (`review show` names it), and `review clip get
ID --revision N` prints it. `review clip list` marks a clip written for an
older version than the newest any clip names.

A comment can name a place in a clip: a moment, `--clip ID --at T`, or a
span, `--clip ID --from T --to T`, in seconds from its start, and a spot on
the frame in world units, `--spot X,Y` or `--box X0,Y0,X1,Y1`, or as pixels
of a rendered cell, `--pixel X,Y` or `--pixel-box X0,Y0,X1,Y1` from its
top-left corner, with the cell's `--camera` and, unless it is 512 by 512,
`--frame-size WxH`. `review fetch` prints the place under each comment the
user made at one; render that moment or span to see what they saw.

```sh
catchlight-editor-cli review open --model -m "The fringe lags here." --clip 2 --from 1.2 --to 1.8
```

To show a change, reply with the version that holds it and `--compare N`,
the version before: the user's "Show" plays the clip on both side by side.

```sh
catchlight-editor-cli review reply <thread> --version 8 --compare 7 --clip 2 --from 1.2 --to 1.8 -m "It settles in two swings now."
```

When the user asks you to review for them, write as them with `--human`:
their comments wait unsent until `review send`, as from their Editor. A
thread keeps the pose it was opened at (`--pose <file>|-`, a JSON array of
`{"param", "value"}`); any comment takes a place, with `--part <node>` for
what lies under its spot, or for what a span or moment is about without one,
and `--camera <centre x>,<centre y>,<height>` for the view. The pick of an
option is a reply with `--version N`.

```sh
catchlight-editor-cli review open --node fringe --human --pose pose.json --clip 2 --from 1.2 --to 1.8 --spot -10,140 --part fringe -m "It snaps back here."
catchlight-editor-cli review reply <thread> --human --version 5 -m "This one."
catchlight-editor-cli review send
catchlight-editor-cli review resolve <thread>      # or reopen
catchlight-editor-cli review edit <thread> -m "…"     # your last unsent comment on it
catchlight-editor-cli review edit <thread> 2 -m "…"   # the second comment, as `review show` numbers it
catchlight-editor-cli review delete <thread> 2        # a comment; without a number, the thread
```

While you work through a long batch, say what you are on in one line; the
user sees it beside your name until you stop listening:

```sh
catchlight-editor-cli review status "Fitting hair sway, 3 of 5"
```

## 9. Checks

Run `check all` before you present a round, and fix what fails first: the
user's round card shows what it kept beside the version, one line and each
problem under it, and a click shows the problem on the character.

```sh
catchlight-editor-cli check all --version 4 --sheet checks.png   # the version's review clips
catchlight-editor-cli check all --version 4 --clip 2 --animation idle
catchlight-editor-cli check show --version 4                     # what it kept
```

Each check runs alone too, on the live model or `--version N`, and prints
a level (pass, warn, fail), numbers, and each problem with its time or pose,
its parts and its box in world units; `--json` gives them all, `--sheet`
draws each problem boxed at its frame.

```sh
catchlight-editor-cli check rest                       # against the character job's drawing
catchlight-editor-cli check rest --image drawing.png   # or a drawing you give
catchlight-editor-cli check seams                      # over the standard poses
catchlight-editor-cli check seams --clip 2             # over every frame of a clip
catchlight-editor-cli check motion --animation idle
```

`rest` is the share of the character's pixels that differ from the drawing
after a 1 px allowance, by the parts that draw them. `seams` finds gaps
(background showing where the drawing had paint), tears (two joined parts
pulling apart) and pieces cut off a part. Hair and other parts a motion
response moves may part from what they lay on: only a tear between two
such parts is told, and only as a warning. `motion` finds jitter, jumps,
and motion still moving three seconds after the clip ends. A seam already
there at rest is reported once, at rest. A fail is one a reviewer would
name; fix it before the round. A warning may be one a person never
notices: look at it in `--sheet` and say why you left it. A bare `check`
still checks the model's structure.

## 10. Report

Tell the user what you changed in their terms (which parts, params or
motions), mention anything `check` still reports, and offer a `preview` image
when a visual result matters.

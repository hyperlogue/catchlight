# Tools

The person works in the Catchlight Editor; you drive the same session with
`catchlight-editor-cli`, and each edit appears in their window as it
lands. `catchlight-editor-cli help <command>` gives every flag, and
`--json` any reply as the protocol sends it.

## Connect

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

## Read and look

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

## Edit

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

## Versions, accept and export

```sh
catchlight-editor-cli version list              # newest first; marks the accepted one; --all adds automatic ones
catchlight-editor-cli diff --from v1 --to v2    # what changed, in the person's terms; a re-rig in one line
catchlight-editor-cli version open 3            # read-only, to inspect or preview
catchlight-editor-cli version restore 3         # one undoable edit, only when asked
catchlight-editor-cli export character.clm      # the model for a player, when asked
```

A version is a numbered snapshot kept with the model; a revision (`rev`)
counts edits within a session. Accepting is the person's call: run `version
accept <n>` only when they ask.

When the person or a maintainer asks how much the Editor's manual mode was
used, `catchlight-editor-cli usage show` prints what the Editor counted on
this computer: how often it was switched on, for how long and the edits made
by hand in it by kind, beside the rounds agents presented. Read it only when
asked; it never leaves the machine.

## Comments

After `review listen`, each notice in your session (Claude Code, Codex or
Antigravity) names the `review fetch` command to run; carry on or end your
turn meanwhile. `fetch` and `watch` print each thread, then acknowledge it
and claim it for you. Exit 0: act on them; 3: `--timeout` passed; 4: they
changed first, fetch again; 1: they stay pending, fix the cause and fetch
again.

A comment may sit at a moment (`at review clip 7 (revision 1), 1.40 s`) or
over a span of a clip, with a spot and the parts under it, and may carry
images.

## Nudges

`review nudge show --offsets nudge` writes `nudge/<part>.json`, the file `deform vertices --file` reads. In
`--json`, `translate` is in the parent's frame, `rotate` in radians and
`scale` a factor, on top of the pose. Build the change, never paste the
offsets as a one-off, and reply at the same moment.

## Replies and your own threads

```sh
catchlight-editor-cli review reply <thread> --version 2 --compare 1 --clip 9 --at 1.4 --key r2-4 -m "It settles in two swings now."
catchlight-editor-cli review reply <thread> --save-version "Round 2" --key r2-5 -m "Shortened the fringe."
catchlight-editor-cli review reply <thread> --option 4 --option 5 --clip 7 --from 0 --to 4 -m "Which sway?"
```

Repeat a failed reply or open with the same `--key`: it writes nothing
twice. `review list`, `review show <thread>`, `review claim` and `review
release` handle threads among several agents; `review open --node <id>`
(or `--model`, with a place) asks something of your own. To review for
the person when they ask, write as them with `--human` and `review send`.

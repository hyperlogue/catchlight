# Review clips

A review clip is a short performance you write: lanes on controls,
expressions, visemes or params, an optional moving camera and an optional
sound whose lip sync moves the mouth. It plays on the character, so the
same clip replays on any version, and Compare plays it on two versions in
sync. Review clips are kept with the review, never in the model, and only
you write them.

Start from the clip library, which writes clips from what the model has,
for the newest version. It prints each clip with the moments worth a frame
and the `clip render` line that draws them. `--list` prints what it would
write and writes nothing; making a clip again for the same version writes
nothing.

## The standard clips

Every round 1 brings all eight (`review clip standard`; `--only head,body`
for some). Each moves only the controls the model maps, to both extremes
its mapping reaches; what the model lacks is left out.

| Clip | Shows | Watch |
|---|---|---|
| `rest` | the defaults, full body then face | that it looks like the drawing |
| `head` | turn, nod and tilt to each extreme, then two corners | the neck, the ears, the far side of the face |
| `eyes` | gaze around, blinks, half blink, winks, wide, squint, brows | the lids, the whites, the lashes |
| `visemes` | a sentence, then each viseme held | the mouth's shape, the teeth, the face around it |
| `expressions` | each expression in turn | that each reads at a glance and stays on model |
| `body` | torso, arms and legs to each extreme, arms raised, crossed, hands together | the shoulders, elbows, sleeves and hands |
| `motion` | quick steps, each left to settle | hair and clothes lag, swing and settle without jitter |
| `idle` | the model's `idle` animation, or breathing, blinking and glancing | alive without drifting |

signatures.md says which moment of which clip shows each common failure.

## The use clip and talk clips

`review clip use` writes a template of the brief's use: streaming (head and
shoulders, 20 s), a game (full body, 12 s) or a video (waist up, 20 s),
talking, idling, glancing, with an expression or two. Make it fit the
brief: `review clip get <id> > use.json`, edit it, `review clip put
use.json --clip <id>`. With `--sound line.wav` it talks to that line and
takes its length.

`review clip talk --sound line.wav --text "<what it says>"` writes a clip
whose visemes come from the WAV's lip sync, and the clip carries the sound;
`--expression happy@0.5-3:0.8` holds an expression over a span. Catchlight
has no speech synthesiser. Record or synthesise the line with what the
machine has (`say` on macOS, `espeak-ng`, `flite` or a voice the person
gives), as 16-bit or float PCM WAV, mono or stereo, any rate. `ffmpeg -i
line.m4a -ac 1 line.wav` converts other audio. Write a line the character
would say in its use, in the brief's voice.

## Clips from a reference video

When the person gives a video ("move like this"), make it a clip rather
than keying the motion by hand:

```sh
catchlight-editor-cli review clip video --file ref.mp4 --from 2 --to 8 --sound
```

The editor tracks the face in each frame, as Stage tracks a webcam, and
writes what the model maps: head turn, nod and tilt, blinks, brows and the
mouth (`--face`), and the body's sway as the head's travel shows it
(`--body`); without either flag, both. `--sound` carries the video's sound
and writes lip sync's visemes over the tracked mouth. It follows at most
60 s (`--from`, `--to`), prints the share of frames it found a face in,
and refuses a video with a face in fewer than half.

It needs one real face, lit and turned mostly toward the camera. A drawn
face is often lost, and tracks at about half the motion. It sees no arms
or hands: add those lanes yourself (`review clip get`, edit, `put
--clip`). The editor needs ffmpeg on its PATH, and an Editor built with
Nix leaves tracking out and refuses video clips; then write the clip by
hand from what you see in the video.

## Nudges

A nudge is "like this": the person dragged the art into the shape they
want at that moment, or at the thread's pose, and `review show` lists the
parts it moved. Draw it with `review nudge show <thread> --comment <id>
--out nudge.png --offsets nudge` and open `nudge.png`: the frame it was
made on, then the nudged one. Each `nudge/<part>.json` holds the part's
offsets per vertex, in its own frame. Find the cause in the model, not in
the offsets. A shape that belongs to the pose is a deform key: add the
offsets, vertex by vertex, to what `deform get --param <p> --node <part>
--cell <i>` prints for the cell nearest the moment's value, write the sum
with `deform vertices … --file`, and ease the cells beside it. A part with
`approximate_under` in `--json` sits under that mesh group, which warps it
after the nudge: its offsets redraw the nudge exactly at that pose, but as
distances they are approximate, so to move the whole region key the
group's deform by eye against `nudge.png`. A shape wrong at every pose is
a tuning or mesh change; art that cannot bend that far needs a new
drawing.

## Clips of your own

Write one when no library clip shows what a comment asked for or what you
changed: a wave, a nod while talking, a tight span around one moment. Start
from a library clip's JSON (`review clip get <id>`) and cut it down. The
shape is `title`, `timestep` (seconds a frame, 1/60), `length` in frames,
`lanes` and an optional `note` and `camera` (keys of `frame`, `center`,
`height` in world units, straight between keys):

```json
{
  "title": "Wave hello",
  "timestep": 0.016666668,
  "length": 180,
  "note": "Left arm up, three waves at the elbow. Watch the sleeve at the elbow.",
  "lanes": [
    {"control": "shoulder_left_swing", "interpolation": "Cubic",
     "keyframes": [{"frame": 0, "value": 0}, {"frame": 30, "value": -0.9}, {"frame": 150, "value": -0.9}, {"frame": 179, "value": 0}]},
    {"control": "elbow_left_bend", "interpolation": "Cubic",
     "keyframes": [{"frame": 0, "value": 0}, {"frame": 30, "value": -0.6}, {"frame": 60, "value": -1}, {"frame": 90, "value": -0.6}, {"frame": 179, "value": 0}]},
    {"expression": "happy", "interpolation": "Linear",
     "keyframes": [{"frame": 0, "value": 0}, {"frame": 30, "value": 0.8}, {"frame": 179, "value": 0.8}]}
  ]
}
```

```sh
catchlight-editor-cli review clip put wave.json --key wave-1
catchlight-editor-cli review clip put wave.json --clip 15   # replace clip 15 whole
```

A lane holds its first key's value before it, so start every lane at the
first frame. Without a camera, each frame is framed on what the clip's
first frame draws. When the person wants a clip in the model, as its idle say, `clip
set` writes the model's animation from the same lanes, under a `name`.

## Replays

`review clip replay --commented` puts each clip the person commented on in
an open thread again for the newest version; `replay <id>...` names clips,
and `--all` puts every clip of the round before again. The person sees the
old and the new side by side, and their comments keep naming the old one.
Each replay's camera is framed again on what it framed, so a re-rig that
moved or rescaled the character keeps the shot. `review clip put --clip`
on a replay keeps it a replay.

Replay `--all` after a re-rig, after a repaint of anything on the face, and
before you present a round that changed more than the comments asked: the
person then sees on every clip that nothing else moved. With only the
commented clips replayed, a regression elsewhere goes unseen.

## Looking at clips

`clip render` draws a review clip, or the model's own animation with
`--animation`, at one time or as a review sheet with each cell's time in
its corner. A time always draws the same frame.

```sh
catchlight-editor-cli clip render --clip 2 --times 1.2,2.6,4.35 --size 240x480 --out head.png
catchlight-editor-cli clip render --clip 7 --from 0.7 --to 3.4 --frames 6 --focus head --out span.png
catchlight-editor-cli clip render --clip 7 --at 1.4 --still --out still.png
catchlight-editor-cli clip render --clip 7 --clip-revision 1 --version 1 --at 1.4 --out seen.png
```

`--version` draws a saved version (the live model without it),
`--clip-revision` the revision a comment was made on, `--focus head`,
`face` or `full_body` frames a zone the rig marks, `--still` holds hair
and cloth still, and `--camera-center`/`--camera-height` replace the
camera. A clip that moves only the face is framed on the `head` zone by
itself. Cells are 768 pixels by default, and a sheet's rows are full. Each
cell's line names its camera, which turns a pixel into a world point.

## Placing your own comments

Any comment can name a place in a clip: a moment `--clip <id> --at <t>`, a
span `--from <t> --to <t>`, a spot in world units (`--spot x,y`, `--box
x0,y0,x1,y1`) or as a pixel of the PNG the last `clip render` of that
clip wrote (`--pixel x,y`, `--pixel-box x0,y0,x1,y1`: frame or whole sheet,
the CLI keeps each render's cameras), and `--part <node>` for what it is
about. A reply with `--version N --compare M` lets the person's Show play
the clip on both versions side by side; `--option N` (repeated) makes the
comment a question, and the person's pick comes back as a reply pointing
at one version.

# Playbooks

The feedback reviewers gave on 16 characters, most frequent first, with
the change that fixed it. The count is how many characters drew it in
round 1. Where the rig now does better by default, the entry says so:
a model rigged before that shows the old failure is fixed by rigging
again. The numbers match [signatures.md](signatures.md).

Fix in the order SKILL.md step 6 gives: job changes and a rig first, then
tuning selections, then edits. Verify each fix at the moment the person
commented on, and at the signature's moments.

## 1. "Expressions barely read" (16 of 16)

Angry and sad looked like rest, surprised was only a small mouth, the
brows moved under the fringe. The rig now opens, squints and slants the
lids and doubles the brows' travel, which reads in most faces; the person
often still wants more, and a brief may ask for big expressions.

Name each expression from its close-up with the label covered. One you
cannot name, or two you cannot tell apart, does not read. What read in the
last runs, as values for `expression set <name> --control …` (both sides
where a control has `*`):

- happy changes the eyes, not only the mouth: `mouth_smile=1
  cheek_*_raise=0.9 eye_*_squint=0.6 blush=0.6`. With an open mouth keep
  `mouth_smile` under 0.5, or the corners hook.
- angry keeps the eyes open: `brow_*_inner_height=-1 brow_*_height=-0.7
  eye_*_squint=0.35 mouth_smile=-0.5 mouth_press=0.8`. Past 0.5 the squint
  reads as sleepy wherever a fringe hides the brows.
- sad: `brow_*_inner_height=1 brow_*_height=-0.3 eye_*_open=-0.35
  mouth_smile=-0.8 mouth_press=0.2`. Angry presses the mouth flat, sad
  turns its corners down.
- relaxed: `eye_*_open=-0.45 mouth_smile=0.5 cheek_*_raise=0.3`.
- surprised: `brow_*_height=1 eye_*_open=0.6 mouth_open=0.7
  mouth_funnel=0.6`. Open the eyes further only while the white stays
  inside the lash line.

Brows the fringe hides: when the drawing shows them through the fringe, or
the person asks for brows that show, draw a copy of each over the fringe
while it moves. Otherwise offer it as an option, one version with and one
without. Keep the copy in `after-rig.sh` (SKILL.md step 6), since a rig
drops it:

```sh
N=$(catchlight-editor-cli node duplicate eyebrow-l | awk '{print $2}')
catchlight-editor-cli node set $N --z-order 0.5 --tint 0.6,0.55,0.55   # above every hair part's z in `node tree`; darker
catchlight-editor-cli mask delete $N --index 0                         # the copy keeps the brow's face mask
catchlight-editor-cli binding add --param brow_left_inner_height --node $N --target opacity --keys '[[0,0.5,1]]'
catchlight-editor-cli binding key --param brow_left_inner_height --node $N --target opacity --cell 0,0 --value 0.85
catchlight-editor-cli binding key --param brow_left_inner_height --node $N --target opacity --cell 1,0 --value 0
catchlight-editor-cli binding key --param brow_left_inner_height --node $N --target opacity --cell 2,0 --value 0.85
```

Then the same for `eyebrow-r` with `brow_right_inner_height`. For more
brow travel everywhere, `character-job set --tune brow_scale=1.5` before
the next rig. Check: the `expressions` clip in a `--focus face` close-up,
and the rest hold unchanged.

## 2. "The eyes are the split's redraw" (14 of 16)

The splitter repaints the face, so the eyes come back rounder, with
brighter whites and a thinner lash line. Repaint the eye layers in the job
from the drawing, keeping what they hide at rest, then rig (building.md,
"Fixing a layer"):

```sh
catchlight-editor-cli character-job copy drawing --out drawing.png
catchlight-editor-cli character-job copy layers/ --out composite.png
catchlight-editor-cli character-job copy "layers/eyelash-l" --out eyes/eyelash-l.png   # each eye layer
python scripts/from_drawing.py --drawing drawing.png --composite composite.png --out fixed --erode 0 eyes/eyelash-l.png eyes/irides-l.png
python scripts/from_drawing.py --drawing drawing.png --composite composite.png --out fixed --erode 1 eyes/eyewhite-l.png
catchlight-editor-cli character-job give "layers/eyelash-l" fixed/eyelash-l.png         # each one
catchlight-editor-cli character-job rig --note "eyes taken from the drawing"
```

Lashes and irises take no erosion, or their thin strokes vanish; the white
takes `--erode 1` so the drawn iris rim stays out of it. The white must be
plain where the iris moves, or the drawn iris shows as a ghost at full
gaze. Check against playbook 12: the `eyes` clip's gaze, half blink and
closed moments, and the `head` extremes.

## 3. "The neck stretches on nod up" or "a step under the ear" (14 of 16)

The rig now tips the head back on a nod up instead of lifting it, keeps the
upper neck under the jaw on turns and tilts, lets the jaw slide past the
neck's sides and paints the upper neck clean around them. A model rigged
before that shows the long neck or the step under the ear: rig it again.
If a current rig's nod still reads as a stretch for this character, give
it less nod: `character-job set --tune nod_degrees=7` (9 by default), then
rig. A step that a current rig still shows comes from the neck layer
itself: look at `copy layers/neck` and report the layer and the moment.
Check: the `head` clip's `head_pitch +1` and both corners, and `check
seams`.

## 4. "Arms vanish behind the torso on elbow bend" (13 of 16)

The rig now draws each arm in front of the body it crosses, fading the
hidden part in over the first quarter of an inward reach. A model that
still shows it was rigged before that: rig it again. Check: the `body`
clip's `elbow_* +1`, `shoulder_* +1` and hands together.

## 5. "The rest doesn't look like the drawing": hair colour, jaw line, blush (12 of 16)

- Hair, mouth line or another layer recoloured: repaint what it shows at
  rest with `scripts/from_drawing.py`, as in playbook 2. Hair hidden at
  rest and revealed by a turn keeps the split's colours: shift it toward
  the visible hair's, in the same layer.
- Blush showing at rest on a face the drawing leaves pale:

  ```sh
  catchlight-editor-cli --note "no blush at rest" param set blush --default 0
  catchlight-editor-cli --note "no blush at rest" humanoid map blush blush --stops 0,0,1
  ```

- A hard dark jaw line the drawing lacks: it is the rig's recovered jaw
  ink. Lighten it in the face-line parts' textures: `texture get <id> --out
  t.png`, edit, `texture add <part> t.png` (a re-rig keeps it while the rig
  draws that part the same way).

Check: `check rest` no longer lists the part, and the `rest` clip's face
beside the drawing.

## 6. "Hair is stiff" or "hair is noodly" (9 of 16)

For the whole head of hair, pick another fitted response (`livelier` or
`looser` for stiff, `calmer` or `subtler` for noodly), taking
`if_revision` from `tuning get`:

```sh
echo '{"if_revision": 12, "selections": {"hair-swing": {"choice": "livelier"}}}' > hair.json
catchlight-editor-cli tuning preview hair.json
catchlight-editor-cli --note "livelier hair for the brief" tuning update hair.json
```

For one group (a fringe, a ponytail), change its strands' motion
responses: each strand's first bend, `motion/<group>_strand_<n>_bend_1`
(`node tree | grep motion_response` lists them), takes the inputs. Read
it, scale it, set it back:

```sh
catchlight-editor-cli node info motion/front_hair_strand_2_bend_1 --json > bend.json
# save its body.node.motion_response as response.json, with inputs[].gain,
# period_s and damping_ratio changed
catchlight-editor-cli --note "livelier fringe" node response motion/front_hair_strand_2_bend_1 response.json
```

Gain is how far it swings, the period how slowly, and a lower damping
ratio lets it overshoot more. What worked: a fringe at gain x1.7, period
x1.15, damping -0.13; a ponytail at gain x4, period x1.5, damping 0.35.
For noodly hair go the other way. Hair that should swing on its own but
has no strands (a ponytail painted into the back hair, an ahoge) needs
its own layer in the job; the rig then gives it strands. A rig carries the
tuning choice but not response edits. Check: the `motion` clip's lagging moments with and without `--still`, and `check
motion` for jitter and hair that never settles.

## 7. "A white wedge at the crotch" (9 of 16)

The rig now swings a leg below the crotch, paints each leg on a little way
under what covers it, and cuts the legs apart along the drawn gap. Rig a
model from before that again. A sliver that still swings with the wrong
leg is on the wrong layer: move it to the other leg's layer in the job.
Check: the `body` clip's leg moments and `check seams`.

## 8. "Rounded visemes pinch the lip" or "the mouths all look alike" (8 of 16)

The rig now traces the mouth opening apart from the lip shading, eases the
pucker off beyond the lips, spreads the lower lip along the opening and
keeps pursed lips full, so a rounded viseme no longer drags the lower lip
into a point. A model rigged before that pinches: rig it again.

The rig's rounded visemes come out as one dark oval with no lips: they
hold the params `teeth_upper_raise` at 1 and `lip_lower_drop` near -0.4,
and its `iy` is as narrow as they are. `viseme set` replaces the whole
viseme (`viseme list` prints what each holds), so give each row's values
with `lip_lower_drop=-0.1` and `speech_weight=1`:

```sh
catchlight-editor-cli viseme set uw --control mouth_open=0.2 --control mouth_width=-0.8 --control mouth_funnel=0.6 --param teeth_upper_raise=0.1 --param lip_lower_drop=-0.1 --param speech_weight=1
```

| Viseme | `mouth_open` | `mouth_width` | `mouth_funnel` | `teeth_upper_raise` |
|---|---|---|---|---|
| `uw` | 0.2 | -0.8 | 0.6 | 0.1 |
| `ow`, `oy` | 0.3 | -0.5 | 0.4 | 0.1 |
| `ao` | 0.42 | -0.25 | 0.2 | 0.1 |
| `sh` | 0.15 | -0.5 | 0.5 | -0.8 |
| `rr` | 0.15 | -0.5 | 0.3 | -0.4 |
| `iy` | 0.15 | 0.5 | 0 | -0.6 |
| `ss` | 0.08 | 0.4, `mouth_smile=0.2` | 0 | -0.9 |

Drawn mouth shapes give the most distinct mouths: the paid `mouth_sheet`
unit, or a sheet the person gives. Check: in a `--focus face` close-up of
the `visemes` clip's held moments, each row of the table looks unlike the
others.

## 9. "A sleeve lump when both arms bend" (8 of 16)

The rig now scales both inward turns back together so the hands meet in
front instead of crossing. Rig a model from before that again. Check: the
`body` clip's arms crossed and hands together.

## 10. "Seam at the armpit" (6 of 16, 3 more in later rounds)

The rig now carries the sleeve's drawn outline under the shirt. A gap that
still opens on a full outward swing is hidden paint the layer never had:
extend the sleeve's hidden edge in the job, or keep the swing short of it
by mapping less of the param, such as `humanoid map shoulder_left_swing
shoulder_left_swing --stops -0.7,0,1`. Check: the `body` clip's
`shoulder_* -1` and `body_roll` moments, and `check seams`.

## 11. "A bow inflates the chest" (3 of 16)

The rig now leans forward half as far. Rig a model from before that again.

## 12. "The eyes broke after the fix" (6 of 16, in round 2)

Repaints of the eyes and face were the commonest cause of a worse round 2:
an iris ghost in the white at full gaze, an iris cut on a straight line, a
jagged or skin-coloured band where the lid closes over the fringe, seam
lines along the lids on a turn. Repaint in the job, take only what shows at
rest, keep the white plain under the iris and the lash solid, and look at
the `eyes` and `head` clips before you present. To go back, make the
layer's earlier version current and rig: `character-job select
"layers/<tag>" <version>` (`get` lists them).

## 13. "Her arm doesn't move" (both See-through runs)

The rig cuts an arm painted whole on its hand's layer, as See-through
paints it, into upper arm, forearm and hand. When the rig's reply still
notes that an arm is only a hand, its sleeve is painted into the top
garment. Give the job layers with the arm cut into upper arm,
forearm and hand on each side, with the joints, then rig again:

```sh
catchlight-editor-cli character-job give layers/ arm-layers   # a layer folder with layers.json
catchlight-editor-cli character-job rig
```

When the budget allows, the paid `body` and `face` units split the drawing
into such pieces. The rig carries your zones, landmarks, limits, tuning and
expressions onto the new pieces; redo what its reply lists as not carried.

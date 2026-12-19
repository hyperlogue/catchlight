# Playbooks

The faults people named in agents' first rounds, commonest first: what
each looks like, where it shows, what finds it, the fix and the check.

| # | Fault | Clip and moment | Found by |
|---|---|---|---|
| 1 | The rest pose differs in one place | `rest` tiles beside the drawing | `check rest` names the part |
| 2 | Expressions do not read | `expressions`, each one; the use clip | eye |
| 3 | Rounded visemes are one dark oval | `visemes`: `uw`, `ow`, `oy`, `ao`, `sh`, `rr` | eye |
| 4 | Brows and the fringe | `expressions`; `rest` face | eye; `check rest` brows |
| 5 | Hair is stiff, or noodly | `motion`: each "lagging" beside its "settled" | `check motion` for jitter and unsettled |
| 6 | A sleeve or armpit at a wide swing | `body`: `shoulder_* -1`, `body_roll ±1` | `check seams` |
| 7 | The eyes are the split's redraw | `rest` face beside the drawing | eye; `check rest` eyes |
| 8 | The neck stretches on a nod up | `head`: `head_pitch +1`, both corners | `check seams` at the corners |
| 9 | A face repaint broke motion | `eyes`: gaze, half blink, closed; `head` extremes | `check seams`, a pair of versions |
| 10 | The arms do not move | `body`: shoulder and elbow moments | eye; `binding list` |

Moments are named as `review clip standard` prints them; find their times
in its output. A moment's sign follows the control: `head_pitch +1` is a
nod up, `shoulder_left_swing -1` swings the arm out, `elbow_left_bend +1`
bends it in. A check's `--sheet` boxes each problem at its frame:

![check all --sheet: a cut-off piece boxed at its frame](../pictures/check-sheet.webp)

No check judges likeness, expression or how hair feels: those you find
only by looking, at the size the brief's use shows the character.

## 1. The rest pose differs in one place

A pale line across the neck or a waistband, skin over a collar, a knot
gone, smeared patches on the thighs, the hair another hue, a hard jaw line
or blush the drawing lacks. `check rest` lists the parts that draw the
most differing pixels, and "the drawing has paint no part draws" where
the layers have a hole; its whole-body sheet is too small to show them, so
open the tiles of SKILL.md step 3 at each part it names.

- A layer recoloured or smeared (hair, mouth line, thighs): repaint what
  it shows at rest with `scripts/from_drawing.py`, as in playbook 7.
- Hair hidden at rest that turns pale or washed out on a head turn keeps
  the split's colours: shift it toward the visible hair's, in the same
  layer.
- Paint no part draws, such as a collar or a knot under the neck's skin:
  the layer that should draw it is cut short or lies under another. Fix the
  layer, or its order, in the job.
- Blush showing at rest on a face the drawing leaves pale:

  ```sh
  catchlight-editor-cli --note "no blush at rest" param set blush --default 0
  catchlight-editor-cli --note "no blush at rest" humanoid map blush blush --stops 0,0,1
  ```

- A hard dark jaw line the drawing lacks: it is the rig's recovered jaw
  ink. Lighten it in the face-line parts' textures: `texture get <id> --out
  t.png`, edit, `texture add <part> t.png` (a re-rig keeps it while the rig
  draws that part the same way).

Check: the part's tile matches the drawing, and `check rest` no longer
lists the part.

## 2. Expressions do not read

Angry reads as sleepy, happy is only a mouth curve, relaxed is nearly the
rest face, surprised is only a small mouth: the brows move under an opaque
fringe and the eyes barely change.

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

`expression set` replaces the whole expression. Where the fringe hides
the brows, angry and sad lean on playbook 4. Check: the `expressions` clip
in a `--focus face` close-up, and the rest hold unchanged.

## 3. Rounded visemes are one dark oval

The rig's rounded visemes come out as one dark oval with no lips, and the
slits (`iy`, `ss`, `sh`, `rr`) look alike: they hold the params
`teeth_upper_raise` at 1 and `lip_lower_drop` near -0.4, and its `iy` is
as narrow as they are. `viseme set` replaces the whole viseme (`viseme
list` prints what each holds), so give each row's values with
`lip_lower_drop=-0.1` and `speech_weight=1`:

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

## 4. Brows and the fringe

Brows under an opaque fringe leave angry and sad to the lids; brows over
it read as bars painted on the hair. Keep the brows where the drawing puts
them. When the drawing shows them through the fringe, or the person asks
for brows that show, draw a copy of each over the fringe while it moves.
Otherwise offer it as an option, one version with and one without. Keep
the copy in `after-rig.sh` (SKILL.md step 6), since a rig drops it.

The copy draws the brow's own paint, so its strength is the opacity `A`
it is keyed to: start at 0.85 under dark hair, 0.5 under light hair, and
lower it until the copy is no darker than the brow the drawing shows
through the fringe. A `--tint` below 1 darkens it into a bar.

```sh
A=0.85                                                      # 0.5 under light hair
N=$(catchlight-editor-cli node duplicate eyebrow-l | awk '{print $2}')
catchlight-editor-cli node set $N --z-order 0.5             # above every hair part's z in `node tree`
catchlight-editor-cli mask delete $N --index 0              # the copy keeps the brow's face mask
catchlight-editor-cli binding add --param brow_left_inner_height --node $N --target opacity --keys '[[0,0.5,1]]'
catchlight-editor-cli binding key --param brow_left_inner_height --node $N --target opacity --cell 0,0 --value $A
catchlight-editor-cli binding key --param brow_left_inner_height --node $N --target opacity --cell 1,0 --value 0
catchlight-editor-cli binding key --param brow_left_inner_height --node $N --target opacity --cell 2,0 --value $A
```

Then the same for `eyebrow-r` with `brow_right_inner_height`. For more
brow travel everywhere, `character-job set --tune brow_scale=1.5` before
the next rig. Check: angry and sad in a `--focus face` close-up beside the
drawing's face, the copy no darker than the drawing's brows, and the rest
face unchanged.

## 5. Hair is stiff, or noodly

Stiff: the "lagging" frame looks like the "settled" one, the crown and
fringe move rigidly with the head, a ponytail swings as one block. Noodly:
strands bend into curves the drawing never had, or are still swinging at
the "settled" frame. Render the lagging moments with and without `--still`
to see how far the hair lags.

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
tuning choice but not response edits. Check: the `motion` clip's lagging
moments with and without `--still`, and `check motion` for jitter and hair
that never settles.

## 6. A sleeve or armpit at a wide swing

Swinging an arm out uncovers a white step, a jagged notch or a coloured
patch at the armpit, where the sleeve's hidden edge was never painted, or
stretches the upper sleeve like rubber. A gap that opens on a full
outward swing is hidden paint the layer never had: extend the sleeve's
hidden edge in the job, or keep the swing short of it by mapping less of
the param, such as `humanoid map shoulder_left_swing shoulder_left_swing
--stops -0.7,0,1`. Check: the `body` clip's `shoulder_* -1` and
`body_roll` moments, and `check seams`.

## 7. The eyes are the split's redraw

Side by side with the drawing, the eyes are rounder, the whites flat and
bright, the lash line thinner or lighter, the irises another shape. The
person reads it as another character. `check rest` counts pixels, and the
eyes are few of them, so it can pass while the face is wrong. Repaint the
eye layers in the job from the drawing, keeping what they hide at rest,
then rig (building.md, "Fixing a layer"):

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
gaze. Check against playbook 9: the `eyes` clip's gaze, half blink and
closed moments, and the `head` extremes.

## 8. The neck stretches on a nod up

If the nod reads as a stretch for this character, give it less nod:
`character-job set --tune nod_degrees=7` (9 by default), then rig. Check:
the `head` clip's `head_pitch +1` and both corners, and `check seams`.

## 9. A face repaint broke motion

After the eyes or face were repainted from the drawing: a grey ghost ring
of the iris left in the white at full gaze, the iris cut on a straight
edge, a jagged band or a skin patch over the fringe when the lid closes,
broken seam lines along the lids on a head turn. Repaint in the job, take
only what shows at rest, keep the white plain under the iris and the lash
solid, and draw the `eyes` and `head` clips on the version before and the
live model (`clip render --version`). To go back, make the layer's earlier
version current and rig: `character-job select "layers/<tag>" <version>`
(`get` lists them).

## 10. The arms do not move

The shoulder and elbow moments look like rest (left), while the wrist
moment swings a whole sleeve from the shoulder (right): the arm is one
piece, which the rig's reply notes.

![a shoulder swing that does nothing, a wrist bend that swings the sleeve](../pictures/arms-in-the-top.webp)

The rig cuts an arm painted whole on its hand's layer, as See-through
paints it, into upper arm, forearm and hand. When the rig's reply still
notes that an arm is only a hand, its sleeve is painted into the top
garment. Give the job layers with the arm cut into upper arm, forearm
and hand on each side, with the joints, then rig again:

```sh
catchlight-editor-cli character-job give layers/ arm-layers   # a layer folder with layers.json
catchlight-editor-cli character-job rig
```

When the budget allows, the paid `body` and `face` units split the drawing
into such pieces. The rig carries your zones, landmarks, limits, tuning and
expressions onto the new pieces; redo what its reply lists as not carried.

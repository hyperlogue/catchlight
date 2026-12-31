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
| 11 | Loose cloth is stiff | `body`, `motion`: each "lagging" moment | eye |
| 12 | A lock of hair breaks | `motion`: each "lagging" moment | eye |

Moments are named as `review clip standard` prints them; find their times
in its output. A moment's sign follows the control: `head_pitch +1` is a
nod up, `shoulder_left_swing -1` swings the arm out, `elbow_left_bend +1`
bends it in. A check's `--sheet` boxes each problem at its frame:

![check all --sheet: a cut-off piece boxed at its frame](../pictures/check-sheet.webp)

No check judges likeness, expression or how hair feels: those you find
only by looking, at the size the use clip shows the character.

## 1. The rest pose differs in one place

A pale line across the neck or a waistband, skin over a collar, a knot
gone, smeared patches on the thighs, the hair another hue, a hard jaw line
or blush the drawing lacks. `check rest` lists the parts that draw the
most differing pixels, and "the drawing has paint no part draws" where
the layers have a hole; its whole-body sheet is too small to show them, so
open the tiles of SKILL.md step 3 at each part it names.

- A layer recoloured or smeared (hair, mouth line, thighs): repaint what
  it shows at rest with `character-job repaint`, as in playbook 7.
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
  eye_*_smile=1 cheek_*_raise=0.5 eye_*_squint=0.2 blush=0.6`.
  `eye_*_smile` lifts the lower lid too, so a higher cheek or squint half
  shuts the eyes. It also shapes the eye when it shuts: a happy face
  blinks with upward arcs. With an open mouth keep `mouth_smile` under
  0.5, or the corners hook.
- angry keeps the eyes open: `brow_*_inner_height=-1 brow_*_height=-0.7
  eye_*_squint=0.35 mouth_smile=-0.5 mouth_press=0.8`. Past 0.5 the squint
  reads as sleepy wherever a fringe hides the brows.
- sad: `brow_*_inner_height=1 brow_*_height=-0.3 eye_*_open=-0.35
  eye_*_smile=-0.8 mouth_smile=-0.8 mouth_press=0.2`. Angry presses the
  mouth flat, sad turns its corners down.
- relaxed: `eye_*_open=-0.45 eye_*_smile=0.4 mouth_smile=0.5
  cheek_*_raise=0.3`.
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
Otherwise offer it as an option, one version with and one without.

The copy draws the brow's own paint, so its strength is the opacity `A`
it is keyed to: start at 0.85 under dark hair, 0.5 under light hair, and
lower it until the copy is no darker than the brow the drawing shows
through the fringe. A `--tint` below 1 darkens it into a bar.

```sh
A=0.85                                                      # 0.5 under light hair
N=eyebrow-l-over
catchlight-editor-cli node duplicate eyebrow-l --as $N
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

For the whole head of hair, pick another `hair-swing` choice `tuning get`
lists for this model, with `if_revision` from that read:

```sh
echo '{"if_revision": 12, "selections": {"hair-swing": {"choice": "<listed choice>"}}}' > hair.json
catchlight-editor-cli tuning preview hair.json
catchlight-editor-cli --note "hair swing for the brief" tuning update hair.json
```

For one group (a fringe, a ponytail), change its strands' motion
responses, every node under `motion/<group>_`, all at once: `xF`
multiplies, `+=F` and `-=F` add, and `--dry-run` lists without changing:

```sh
catchlight-editor-cli --note "livelier fringe" node response 'motion/front_hair_*' --gain x1.25 --damping -=0.05
```

Gain is how far it swings, the period how slowly, and a lower damping
ratio lets it overshoot more. Go in small steps: at gain x1.25 hair looks
lively, and at x1.5 side locks begin to cross the face. For noodly hair go
the other way.

The rig cuts every layer of hair into strands where a lock ends free, one
node group `motion/<layer>_strand_<n>_` each. Hair that should swing on its
own but got none, such as a lock with no free end in the drawing, needs its
own layer in the job.

When hair sways where it is tied or pinned (a bun, a braid across the
crown, hair gathered at the nape), give that layer a `hair_sway` map in the
job and rig again. The map only holds hair back: it frees none that got no
strand.

Make the map from the layer's own picture. Put the layer on a flat green
ground and ask an image model for the same picture with only the colours
changed: black where hair lies on the skull or is tied, white at each free
tip, a smooth ramp along each lock between them. Turn the green transparent
and save the result at the layer's proportions. Black hair stays completely
still, and a lock swings freely from about a third of its ramp on. Leave
transparent any hair the rig already moves well.

Check: the `motion` clip's lagging moments with and without `--still`,
and `check motion` for jitter and hair that never settles.

## 6. A sleeve or armpit at a wide swing

Swinging an arm out uncovers a white step, a jagged notch or a coloured
patch at the armpit, where the sleeve's hidden edge was never painted, or
stretches the upper sleeve like rubber. A gap that opens on a full
outward swing is hidden paint the layer never had: extend the sleeve's
hidden edge in the job, or keep the swing short of it by mapping less of
the param, such as `humanoid map shoulder_left_swing shoulder_left_swing
--stops -0.7,0,1 --travel -14,20`, where `--travel` records the degrees the
arm now swings at -1 and 1. Check: the `body` clip's `shoulder_* -1` and
`body_roll` moments, and `check seams`.

## 7. The eyes are the split's redraw

Side by side with the drawing, the eyes are rounder, the whites flat and
bright, the lash line thinner or lighter, the irises another shape. The
person reads it as another character. `check rest` counts pixels, and the
eyes are few of them, so it can pass while the face is wrong. Repaint the
eye layers in the job from the drawing, then rig; what lids, lashes and
shadows cover stays (building.md, "Fixing a layer"):

```sh
catchlight-editor-cli character-job repaint "layers/eyelash-l" "layers/irides-l" --erode 0
catchlight-editor-cli --note "eyes taken from the drawing" character-job repaint "layers/eyewhite-l" --erode 1 --rig
```

Lashes and irises take no erosion, or their thin strokes vanish. The
white must be plain where the iris moves: where `--preview` shows the
drawn iris's outline in it, raise `--erode`. Check against playbook 9: the `eyes` clip's gaze,
half blink and closed moments, and the `head` extremes.

## 8. The neck stretches on a nod up

If the nod reads as a stretch for this character, give it less nod:
`character-job set --tune nod_degrees=7` (9 by default), then rig. Check:
the `head` clip's `head_pitch +1` and both corners, and `check seams`.

## 9. A face repaint broke motion

After the eyes or face were repainted from the drawing: a grey ghost ring
of the iris left in the white at full gaze, the iris cut on a straight
edge, a jagged band or a skin patch over the fringe when the lid closes,
broken seam lines along the lids on a head turn. Keep the white plain
under the iris, and draw the `eyes` and `head` clips on the version
before and the live model (`clip render --version`). To go back, make the layer's earlier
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
garment.

For arms that keep their pose, such as folded, in the lap or around
something held, give the `torso` layer a `body_parts` map. The rig cuts the
arms, the hands and what they hold out of the garment, bends them as the
body leans and leaves the hands where they rest. Draw the character without
the hair on flat magenta, crop it to the figure, and ask an image model for
that picture again:

```text
The image shows one drawn character on a pure magenta background. Redraw it as
a flat body-part map: the same size, position, pose and silhouette, but every
pixel of the character replaced by one of the flat colours below. No shading,
no gradients, no texture, no text, and no lines but the seam lines described
at the end. Every region has a crisp edge exactly where that part ends in the
drawing. The background stays pure magenta #FF00FF. "Left" and "right" mean
the sides of the picture, not the character's own.
- Head, face, ears and neck: white #FFFFFF
- Torso: chest, belly and back with everything worn on them: collar, lapels,
  buttons, ribbon, tie, brooch, necklace, and the front and hem of a shirt,
  jacket or cardigan, also where they show below or behind an arm: blue
  #0000FF
- Upper arm, from the shoulder seam to the elbow, of the arm whose shoulder is
  on the left: red #FF0000
- Forearm of that same arm, all of it from the elbow to the wrist, in a sleeve
  or bare, with the cuff: orange #FF8000
- Hand of that same arm, only from the wrist to the fingertips, never bare
  forearm: yellow #FFFF00
- Upper arm of the other arm, whose shoulder is on the right: dark green
  #008000
- Forearm of that arm, from the elbow to the wrist, in a sleeve or bare, with
  the cuff: bright green #00FF00
- Hand of that arm, only from the wrist to the fingertips: cyan #00FFFF
- Things held in the hands or carried, and a bag or camera with its strap:
  black #000000
- Hips and legs: everything below the waistband, trousers, skirt, bare legs
  and shoes included: grey #808080
- A cape, cloak or shawl worn over the shoulders: all of it, down to its hem,
  also where an arm is beneath it: brown #8C4614
Where two parts overlap, paint the one that is in front. Leave out the parts
that cannot be seen.
Last, trace the outlines between the arms and the body. Wherever an arm, that
is its upper arm, forearm or hand, meets the torso, the legs or the head, the
drawing shows an outline between the two. That outline belongs to one of them,
the one that lies in front: it closes that part's shape, and the folds and
lines of the part behind stop at it. Trace the whole outline with one solid
line 10 pixels wide, in the colour that says whose outline it is:
- black #000000 if it is the outline of the arm or its sleeve, which covers a
  strip of the body.
- white #FFFFFF if it is the outline of the body or of a garment on it, which
  covers a strip of the arm, such as the armhole of a vest over a shirt
  sleeve, or the curve of the chest or back in front of the arm on the far
  side.
Look at each arm for itself: in a figure turned a little to one side the near
arm covers the body, and the body covers the far arm. An outline can pass from
one to the other on its way: change the colour there. Draw no line between two
parts of the same arm, and none along the background.
```

A transparent ground in the answer is as good. Scale the answer back to the
size you sent, cut it to the torso's `place` and rig again. Look at three
things in the map before you rig:

- Left and right are not swapped.
- Each border between an arm and the body runs along the outline in the
  drawing. A few pixels off are fine: the rig moves the border to the nearest
  drawn line. Where a strip of the body, such as a cardigan's button band, is
  painted as sleeve, it tears as the body leans: ask for the map again.
- At each shoulder and armpit the line has the colour of what covers the
  other. Repaint a wrong line, or leave it out to have the arm in front.

Then lean the body to both sides. A sleeve that slides over the vest it should
come out of needs a white line. The rig draws such an arm as `arm-l` behind the
`torso` and `arm-l-front` before it.

For arms that gesture, give the job layers with the arm cut into upper
arm, forearm and hand on each side, with the joints, then rig again:

```sh
catchlight-editor-cli character-job give layers/=arm-layers --rig   # a layer folder with layers.json
```

The paid `body` and `face` units split the drawing into such pieces. The rig keeps your edits on the new pieces by Id; redo what its reply
lists as not kept.

## 11. Loose cloth is stiff

The tails of a bow, drawstrings, an open jacket or a cape move as if they
were printed on the body. Give the layer they are painted on a `cloth_sway`
map: the rig cuts out each piece that ends free, paints what it hid and
swings it with a spring of its own, one node group `motion/cloth_<n>_` each.
Several garments may share one picture, each cut to its own `place`. Draw
the character without the hair on flat magenta, crop it to the figure, and
ask an image model for that picture again:

```text
The image shows one drawn character on a pure magenta background. Redraw it as
a map of which cloth hangs free: the same size, position, pose and silhouette,
in smooth greys without outlines, folds, texture, text or colour.
Pure black: the head, all skin, the hands and what they hold, the legs, shoes,
and every garment that closes around the body, such as a shirt, sweater, vest,
buttoned jacket, trousers, and all sleeves.
Brighter than black are only pieces that hang loose and would swing when the
body moves:
- the loops and tails of a ribbon or bow, the ends of a scarf or necktie,
  drawstrings and cords
- the two open fronts and the lower hem of an unbuttoned jacket, coat or
  cardigan
- a cape, cloak or shawl, the hem of a skirt or dress
- a pendant, a dangling ornament, a bag or camera on a strap
Each such piece goes evenly from black, where it is sewn on, knotted, buttoned
or resting on the body, to pure white at its free end.
The background stays pure magenta #FF00FF.
```

Lay the answer on magenta if its ground is transparent, and keep only its
green channel, which makes a grey picture with a black ground. Scale that back
to the size you sent, cut it to each layer's `place`, and paint black over any
piece that should stay still. Tune the swing as in
5. Check: the `body`
clip's lean both ways and back, for a gap or a doubled line where a piece
is sewn on, and `check seams`.

## 12. A lock of hair breaks

As the head shakes, one drawn lock comes apart in its middle: a line in it is
doubled, or skin shows through it. The rig cut it in two, mostly along a
stroke drawn inside it. Give the layer folder a `hair_strands` map and rig
again. The map only joins what the cut parted within one lock. It frees none,
so it does not help where two locks move as one.

Lay the drawing on white, crop it to the hair, enlarge a small crop to about
1.4 megapixels, and ask an image model for that picture again:

```text
The image shows one drawn character on a plain white background. Redraw it as
a flat map of the locks of hair: the same size, position, pose and outline of
the hair, but every lock of hair filled with one flat colour, from its root to
its very tip.
- A lock is a bundle of hair that would swing as one piece. It starts at the
  parting, the crown or the hair tie, runs between drawn lines and ends in a
  tip of its own.
- Follow each lock all the way down. Never change colour partway along a lock:
  not where it leaves the skull, passes the eye or the jaw, bends, gets
  darker, or lies on the clothes.
- Where another lock crosses over it, both of its visible parts have the same
  colour.
- The border between two locks lies exactly on the line drawn between them.
- A fringe is made of many narrow locks: part it wherever a drawn line or a
  gap runs up from between two of its tips.
- A braid is one lock from its start to its end. So is a bun.
- Thin stray hairs take the colour of the lock they grow from.
- Hair seen behind the neck and shoulders is made of locks of its own, in
  other colours than the hair in front of it.
- Every lock has a colour of its own that no other lock has.
Use 10 to 20 locks, and only these flat colours: red #FF0000, lime #00FF00,
blue #0000FF, yellow #FFFF00, magenta #FF00FF, cyan #00FFFF, orange #FF8000,
purple #8000FF, green #008000, brown #804000, pink #FF80C0, azure #0080FF,
olive #808000, maroon #800000, teal #008080, navy #000080, peach #FFC080,
lavender #C080FF, mint #80FFC0, rose #FF0080.
Everything that is not hair is plain white #FFFFFF: face, ears, neck, clothes,
hair ties, hair ornaments and background. Draw no lines at all, not around the
hair and not in the face or the clothes. No shading, no gradients, no texture,
no text.
```

Scale the answer back to the crop, lay it on a white picture of the drawing's
size and name that as `hair_strands`. A border may be a few pixels off, but
look for a lock that changes its colour along the way or shares it with a lock
beside it, and paint those over. Check: the same moments again.

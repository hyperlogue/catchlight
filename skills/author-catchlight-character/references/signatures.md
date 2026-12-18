# Failure signatures

What the failures people named most look like in a review sheet, where to
look, and what finds them. They come from 16 characters built by agents
and reviewed round by round; the count is how many showed it in round 1.
The numbers match [playbooks.md](playbooks.md), which has the fixes.

Moments are named as `review clip standard` prints them; find their times
in its output. A moment's sign follows the control: `head_pitch +1` is a
nod up, `shoulder_left_swing -1` swings the arm out, `elbow_left_bend +1`
bends it in.

A check's `--sheet` boxes each problem at its frame:

![check all --sheet: a cut-off piece boxed at its frame](../pictures/check-sheet.webp)

No check judges likeness, expression or how hair feels: those you find
only by looking, at the size the brief's use shows the character.

| # | Failure | Clip and moment | Found by |
|---|---|---|---|
| 1 | Expressions do not read (16) | `expressions`, each one; the use clip | eye |
| 2 | The eyes are the split's redraw (14) | `rest` face beside `character-job copy drawing` | eye; `check rest` only when large |
| 3 | The neck stretches or the jaw steps (14) | `head`: `head_pitch +1`, both corners | `check seams` at the corners |
| 4 | Arms vanish behind the body (13) | `body`: `elbow_* +1`, `shoulder_* +1`, hands together | eye |
| 5 | Rest colours drift (12) | `rest`, full body and face | `check rest` names the parts |
| 6 | Hair is stiff, or noodly (9) | `motion`: each "lagging" beside its "settled" | `check motion` for jitter and unsettled |
| 7 | A wedge at the crotch (9) | `body`: `leg_* ±1`, `body_pitch ±1` | `check seams` |
| 8 | Rounded visemes pinch the lip (8) | `visemes`: `uw`, `ow`, `oy`, `ao` | eye |
| 9 | A sleeve lump when both arms bend (8) | `body`: arms crossed, hands together | eye |
| 10 | A seam at the armpit (6) | `body`: `shoulder_* -1`, `body_roll ±1` | `check seams` |
| 11 | A bow inflates the chest (3) | `body`: `body_pitch +1` | eye |
| 12 | A face repaint broke motion (6, in round 2) | `eyes`: gaze, half blink, closed; `head` extremes | `check seams`, a compare |
| 13 | The arms do not move | `body`: shoulder and elbow moments | eye; `binding list` |

## 1. Expressions do not read

At stream size angry and sad look like the rest face and surprised is only
a small open mouth: the brows move under an opaque fringe and the eyes do
not change. Look at each expression framed as the use clip frames the
character, not only in the close-up. Left, the rig's angry; right, after
playbook 1:

![angry from the rig, then strengthened](../pictures/expressions-weak.webp)

## 2. The eyes are the split's redraw

Side by side with the drawing, the eyes are rounder, the whites flat and
bright, the lash line thinner or lighter, the irises another shape. The
person reads it as another character. `check rest` counts pixels, and the
eyes are few of them, so it can pass while the face is wrong.

## 3. The neck stretches or the jaw steps

At a full nod up the neck shows long under the chin, or a dark wedge
shadow hangs under the jaw. At the turn-and-nod corners a square skin
corner or a dark notch steps out where the jaw meets the neck by the ear.

## 4. Arms vanish behind the body

From half an inward swing or elbow bend, the forearm and hand slide behind
the torso, skirt or hair, and with both arms bent only fingertips poke out
at the hips. A current rig draws them in front; what the body clip's arm
moments should look like:

![arm out, elbow bent, arms crossed, hands together](../pictures/arms-in-front.webp)

## 5. Rest colours drift

At rest the hair is a different hue, a hard dark jaw line runs where the
drawing has none, blush shows on a face the drawing leaves pale, or the
mouth is a pale line where the drawing's is dark. `check rest` lists the
parts that draw the most differing pixels.

## 6. Hair is stiff, or noodly

Stiff: the "lagging" frame looks like the "settled" one, the crown and
fringe move rigidly with the head, a ponytail swings as one block. Noodly:
strands bend into curves the drawing never had, or are still swinging at
the "settled" frame. Render the lagging moments with and without
`--still` to see how far the hair lags.

## 7. A wedge at the crotch

A swung leg opens a white wedge or crack between the trouser legs, from
the waistband down, or leaves a sliver of the other leg behind.

## 8. Rounded visemes pinch the lip

The rounded visemes draw the lower lip into a point, a V or a diamond
reaching down the chin, and the open vowels share one D shape.

## 9. A sleeve lump when both arms bend

With both arms fully in, the forearms cross into an X, the sleeves crumple
into one lump, or the hands float sideways at the hips.

## 10. A seam at the armpit

Swinging an arm out uncovers a jagged notch, a comb of stripes or a
coloured patch under it, where the sleeve's hidden edge was never painted.

## 11. A bow inflates the chest

At a full forward lean the upper body swells past the hips.

## 12. A face repaint broke motion

After the eyes or face were repainted from the drawing: a grey ghost ring
of the iris left in the white at full gaze, the iris cut on a straight
edge, a jagged band or a skin patch over the fringe when the lid closes,
broken seam lines along the lids on a head turn. Compare the eyes and head
clips on the version before (`clip render --version`).

## 13. The arms do not move

The shoulder and elbow moments look like rest, while the wrist moment
swings a whole sleeve from the shoulder. The layers painted the sleeves
into the top garment, as a See-through export does. Left, a shoulder swing;
right, a wrist bend:

![a shoulder swing that does nothing, a wrist bend that swings the sleeve](../pictures/arms-in-the-top.webp)

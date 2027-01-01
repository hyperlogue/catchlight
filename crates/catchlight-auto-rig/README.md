# catchlight-auto-rig

Builds a Catchlight project or playback model from segmented artwork.
Each named piece keeps its texture and paint order. The rig fits the
face, body, articulated limbs and independent hair motion.

```sh
cargo add catchlight-auto-rig
```

```rust,no_run
use catchlight_auto_rig::{Character, ExpressionArt};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let character = Character::read_layer_stack("portrait.layers".as_ref())?;
let project = character.build_project("Portrait", &ExpressionArt::default())?;
let portrait = project.models.values().next().unwrap();
std::fs::write("portrait.clm", portrait.model.to_clm_bytes()?)?;
# Ok(())
# }
```

Save the result with `catchlight_project::Project::create` and a
`catchlight_project_file::ClpFile`, or run
`catchlight-editor rig portrait.layers -o portrait.clp`. Project builds bake
hair swings, mouth offsets and matched garment images into
the model’s `catchlight.tuning` controls where available. Inspect them with
`catchlight_project::tuning::read`, change one with `select`, or restore its
default with `reset`. Playback exports contain only the resulting pose and art.

Take the steps one by one to put your own among them. A character goes
through four values, and you can change each before you make the next:

- `Character`: the layers (`edit_layers`) and what was measured on them
  (`anchors_mut`)
- `Rig`: the pieces (`edit_pieces`) that the steps in `cut` make of the layers
- `motion::Motion`: the functions that carry each point of the pieces, and
  their springs
- `catchlight_core::Model`: what the steps in `finish` complete

A step is a plain function, so to swap one you call yours in its place:

```rust,no_run
use catchlight_auto_rig::motion::{Axis, Deform, Feel, HEAD_ROLL};
use catchlight_auto_rig::{Character, ExpressionArt, Rig, Strand, cut, finish};
use glam::dvec2;

/// Lets the back hair swing as one lock, and no other hair.
fn one_lock(rig: &mut Rig) {
    let hair = rig.pieces().iter().find(|piece| piece.name == "back hair");
    let lock = hair.map(|hair| {
        let [x, y, w, h] = hair.place;
        let middle = x + w / 2.0;
        let guide = [dvec2(middle, y), dvec2(middle, y + h)];
        let lock = Strand::new(hair, 1, vec![hair.name.clone()], &guide);
        lock.swinging(rig.anchors(), Feel::HAIR)
    });
    rig.set_strands(lock.into_iter().collect());
}

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let character = Character::read_layer_stack("portrait.layers".as_ref())?;
let guides = character.guides(&ExpressionArt::default())?;
let mut rig = character.uncut(&guides)?;
cut::blush(&mut rig);
cut::shut_lash(&mut rig);
cut::arms(&mut rig);
one_lock(&mut rig); // in the place of cut::hair
cut::limbs(&mut rig);
cut::cloth(&mut rig);
cut::gloss(&mut rig);
cut::hair_shadow(&mut rig);

// The neck keeps still at its root and goes along with the head at the jaw,
// twice as far up as the pivot of the tilt.
let (pivot, root) = rig.neck_bend();
let tilt = Axis::new(&HEAD_ROLL, [-30.0, 0.0, 30.0]);
let bend = Deform::each([tilt], |p, v| {
    let up = (root - p.y) / (2.0 * (root - pivot.y));
    p.lerp(rig.tilted(p, v[0] / 30.0), up.clamp(0.0, 1.0).powi(2))
});
let mut motion = rig.motion()?;
if let Some(neck) = motion.part("neck") {
    neck.deforms.retain(|deform| deform.axes[0].param != HEAD_ROLL);
    neck.deforms.push(bend);
}

let mut model = motion.model()?;
finish::controls(&mut model, &rig)?;
finish::thin(&mut model)?;
std::fs::write("portrait.clm", model.to_clm_bytes()?)?;
# Ok(())
# }
```

`cut::hair` also paints on what each strand hides. With a cut of your own, the
hair ends where its layer does, so bring the paint that its swing uncovers.

The documentation of `motion` names the groups that carry the pieces. To take
all steps but a few, name these to `Character::without` or `--without`.

To test changes without building the desktop editor, run
`cargo run --release -p catchlight-auto-rig --example catchlight-auto-rig -- portrait.layers -o portrait.clp`.
The example accepts repeated `--tune name=value` and `--without step` options.

The rig infers hair depth from the outline of each layer. To give it the
depth instead, set `hair_depth` on a hair or headwear layer in `layers.json`
to the key of a grayscale RGBA PNG, or call `Character::with_hair_depth`.
The map covers the layer's `place` and may have any resolution. Black
projects behind the head, 128 follows the head's centre and white projects
in front. Intermediate grays vary the depth continuously, so a lock can
curve toward the viewer. Alpha controls how much to trust the map. Leave the
rest transparent. The rig smooths details smaller than a mesh cell and eases
each patch into the surrounding hair. A layer without a map keeps its
inferred depth.

The rig cuts each layer of hair into the part that rests on the skull and the
strands that hang from it, and paints what they hide of each other. Every
strand swings by springs of its own. Strands that touch take each other along
and part only at a gap or a drawn line, or not at all where that would show
the background. The pieces are named after their layer, such as `front hair
strand 2`, and hang on nodes under `motion/`.

The strands are found from the drawn lines and the free tips. Where one still
breaks in its middle, set `hair_strands`, beside `layers` in `layers.json`, to
the key of a PNG that shows which hair belongs together, or call
`Character::with_hair_strands`. The map covers the whole drawing, may have any
resolution, and gives each lock a flat colour of its own from its root to its
tip. White, black, gray and transparent tell nothing. The rig joins what it
parted within one colour. It never cuts along the borders of the map, so they
may lie a few pixels off.

A drawing darkens the skin and the clothes next to the hair. The rig finds
that shade by comparing the drawing with its layers and lays it back as
`hair-shadow` pieces that go with the strand casting them. It also takes the
ring of gloss off the front hair and lays it over the hair in two halves that
slide as the head nods or turns and shine on the near side. A layer of your
own tagged `hair-shadow`, or `hair-gloss` and the like, moves the same way and
stands in for what the rig would find.

A head drawn turned can hide one ear behind its cheek. The rig paints it like
the other one, mirrored, and it comes out as the head turns to the viewer. An
`ears-l` or `ears-r` layer that shows most of that ear is used as it is.

To hold hair to the head, set `hair_sway` on a hair layer in `layers.json` to
the key of a grayscale RGBA PNG, or call `Character::with_hair_sway`. The map
covers the layer's `place` and may have any resolution. Black is held to the
head and does not swing at all. In front of the face it turns with the skin
under it. White is the free tip of its lock, and intermediate grays say how
far along the lock the hair is. It swings freely from about a third of the
way. Paint a smooth ramp from where the hair is held to its tip: a hard edge
between black and white tears the hair. Alpha controls how much to trust the
map, and where it is transparent the strands swing as they would without one.

A body drawn in one piece, sitting or leaning on something, bends above what
holds it up. To also bend its arms at their joints and keep its hands on what
they rest on, set `body_parts` on the `torso` layer to the key of a PNG that
shows what each place is, or call `Character::with_body_parts`. The map covers
the layer's `place`, may have any resolution, and says it in flat colours,
left and right as in the picture:

| Colour | Part |
| --- | --- |
| `#FF0000`, `#FF8000`, `#FFFF00` | upper arm, forearm and hand on the left |
| `#008000`, `#00FF00`, `#00FFFF` | upper arm, forearm and hand on the right |
| `#0000FF` | the trunk and what is worn on it |
| `#808080` | hips and legs |
| `#000000` | what the hands hold |
| `#8C4614` | a cape |
| `#FFFFFF` | neck and head |

Where an arm meets the body, a thin line in the map says which of the two lies
in front: the one whose outline is drawn there.

| Line | In front |
| --- | --- |
| black `#000000` | the arm, as it also is where the map has no line |
| white `#FFFFFF` | the body, such as a vest's armhole over a sleeve |

An upper arm may come out from under the body: change the colour there. A
forearm or a hand lies behind or in front as a whole. Draw a line about a
fortieth of the face's height wide and at least a third of it long. A stick
that thin, held along an arm, reads as a line too.

The rig cuts the arms, the hands with what they hold and the cape out of the
layer along the lines drawn near those borders, and paints what they hide. An
arm that the body covers in part becomes two pieces, `arm-l` behind the
`torso` and `arm-l-front` in front of it. The rig ignores the map where the
arms have layers of their own.

To let loose cloth swing, such as the tails of a bow, a drawstring, an open
jacket or a cape, set `cloth_sway` on a garment in `layers.json` to the key of
a grayscale RGBA PNG, or call `Character::with_cloth_sway`. The map covers the
layer's `place` and may have any resolution. Black, or transparent, goes along
with the body. Each loose piece grows evenly brighter from black where the
garment holds it to white at its free end, and swings by springs of its own.
The rig cuts the pieces out along the lines drawn near their borders and
paints what they hide. Cloth that lies on something which keeps still, as a
skirt on a lap does, stays there.

For already repaired artwork, start with `Character::from_stack` before the
head, chest and neck joins. Read the expression art once with
`Character::guides` and reuse it with `build_with_guides` on clones of that
character.

`Character::read_layer_stack` reads `layers.json` and `drawing.png` from a
directory. `Character::from_layer_stack` takes the manifest, a map of PNGs and
the drawing bytes directly. The
manifest gives `world` as the drawing's width and height and `layers` in
paint order. Each layer has a unique `name`, a `file` key, `place` in drawing
pixels (left, top, width, height), and optional `tag`, `opacity`, `blend` and
`masks` naming other layers. A cleaned garment may supply `drawn`, the key of
its original PNG with the same dimensions and alpha. A hair layer may supply
`hair_depth` and `hair_sway`, the torso `body_parts`, and a garment
`cloth_sway`, and the manifest itself `hair_strands`, described above.

Name the pieces from this list, where `*` is `l` or `r`, the character's own
left or right:

| | Pieces |
|---|---|
| Required | `face` |
| Eyes | `eyewhite-*`, `irides-*`, `eyelash-*` |
| Hair | `front hair` or `front-hair`, `back hair` or `back-hair`, `fringe`, `ponytail`, `side-hair-*`, `side hair`, `hair` |
| Face | `mouth`, `eyebrow-*`, `nose`, `ears-*`, `eyelash-bottom-*`, `eyelid-crease-*`, `eye-gloss-*`, `blush-*`, `blush-deep-*` |
| Body | `neck`, `torso`, `pelvis`, each arm and each leg |
| Worn or held | `headwear`, `eyewear`, `earwear`, `neckwear`, `collar-back`, `tail`, `wings`, `objects` |
| Shading | `neck-shadow` or `face-shadow`, `hair-shadow`, `eyelash-shadow-*`, `bottomwear-shadow`, `front-hair-gloss`, `side-hair-gloss`, `back-hair-gloss`, `hair-gloss`, and a garment's tag with `-cast-shadow` |
| Finer cuts | `head`, `eye-aperture-*`, `eye-close-*`, `eyelash-shut-*`, `eyelash-shut-below-*`, `eyelash-shut-above-*`, `eyelid-crease-shut-*`, `eyelid-smile-*`, `eyelid-top-*`, `eyelid-bottom-*`, `eyelid-bottom2-*`, `mouth-cavity`, `mouth-rim`, `mouth-teeth`, `mouth-tongue`, `mouth-upper`, `mouth-lower`, `mouth-under-shadow`, `mouth-contact-stroke` |

Each limb comes in one, two or three pieces, and the two sides may differ:

| | Arm | Leg |
|---|---|---|
| One | `arm-*` | `leg-*` |
| Two | `arm-*`, `hand-*` | `leg-*`, `foot-*` |
| Three | `upper-arm-*`, `forearm-*`, `hand-*` | `thigh-*`, `shin-*`, `foot-*` |

The rig cuts a limb given in one or two pieces at its joints, so every choice
has the same controls. Little paint is hidden under such a cut, so that joint
bends only slightly. Mark the `joints` of a limb drawn bent.

Leave out the pieces of an eye hidden by an eyepatch or a blindfold, and give
that as `eyewear`. An eye needs its `eyewhite-*` to blink and look. Without
one, as with dot eyes or eyes drawn shut, it only follows the head. Paint the
white only where the open eye shows it, and the lash in one piece: the rig makes
the `eye-aperture-*` the lids close and cuts off the lid crease. For a shut eye
it lays the paint of the open lash along the line the lids meet in:
`eyelash-shut-*`, with the hairs that hang from it (`eyelash-shut-below-*`) and
those that stand on it in a smile (`eyelash-shut-above-*`). It draws a clean
`eyelid-crease-shut-*` over that, and `eyelid-smile-*` is the edge of the lower
lid as a smile pushes it up.

A missing `face`, an unknown name or paint given twice, such as
`arm-l` beside `forearm-l`, is refused. `Character::notes` says what the
optional pieces left out would have moved.

A piece with a name of its own needs a `tag`: a hair, face, worn or shading
name above, or a garment. `torso` and the arms are `topwear`, hands are
`handwear-*`, `pelvis` is `bottomwear`, legs are `trouser-*` and feet are
`footwear-*`.

For joint pieces the importer makes near-opaque interiors solid and extends
touching sleeves slightly under the torso to keep seams closed when scaled
down. Where an upper arm overlaps the torso, from the shoulder down to the armpit, the rig welds the
two and holds that part of the sleeve on the body, so the rest stretches from
it when the shoulder turns. A `neck-shadow` layer with no `masks` is clipped to
`neck` and follows the jaw. Without one, a chin shadow painted on `neck` is
lifted onto its own `neck-shadow` part, shaped by the jaw, and the neck keeps
its lit skin and its own marks. As the head nods down, a copy of either cast,
`neck-shadow-chest`, carries it on over the torso. Any detached torso paint
lying wholly on the neck is dropped.

`joints` maps names such as `elbow-l` to `[x, y]` in drawing pixels. For each
side, `shoulder`, `elbow`, `wrist`, `hip`, `knee` and `ankle` rotate the
corresponding segment and its children. Missing pivots are estimated from the
painted pieces. They drive the standard humanoid controls
`shoulder_left_swing`, `elbow_left_bend`, `wrist_left_bend`, `leg_left_swing`,
`knee_left_bend` and `ankle_left_bend`, with matching right controls. An
`upper-arm-l` that reaches down to the fingers with no forearm or hand beside
it, or a `hand-l` that runs from the shoulder with no upper arm or forearm, as
a See-through `handwear` layer does, is cut into the three pieces.
`shoulder_left_lift` and `shoulder_right_lift` raise and drop a shoulder with
its arm on every body. A face without a `blush-*` or `blush-deep-*` layer gets
one that only the `blush` control shows. Omit absent parts and
their joints. Reserve garment tags such as `topwear` for the `tag` field. The
built model marks the humanoid `head`, `face` and `full_body` zones and the
`chest` and `waist` landmarks.

Supply individual transparent PNGs of mouths at a shared pixel scale through the
manifest or `guides_with_pictures`. For example, `"mouths": {"open": "open.png",
"round": "round.png"}` uses the neutral `mouth` layer as the closed shape and
infers the remaining poses. With a `closed` picture, the resting mouth takes most
of its form from there, along the line and in the colours that the layer has.
`--tune mouth_picture=0` leaves it as it is drawn, and 1 takes all of the
picture's. The editor also accepts `mouth:open` and
`mouth:half` attachments. Without a mouth sheet or mouth pictures, the open and
rounded mouths are drawn from the `mouth` layer itself: its line parts into the
opening's edges, with a cavity, teeth and tongue between them. An eye shuts with
its own lash and needs no picture.

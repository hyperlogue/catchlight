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
let character = Character::read_layer_stack("portrait.layers".as_ref(), true)?;
let project = character.build_project("Portrait", &ExpressionArt::default())?;
let portrait = project.models.values().next().unwrap();
std::fs::write("portrait.clm", portrait.model.to_clm_bytes()?)?;
# Ok(())
# }
```

Save the result with `catchlight_project::Project::create` and a
`catchlight_project_file::ClpFile`, or run
`catchlight-editor rig portrait.layers -o portrait.clp`. Project builds bake
verified
hair responses, calibrated mouth offsets and matched garment images into
the model’s `catchlight.tuning` controls where available. Inspect them with
`catchlight_project::tuning::read`, change one with `select`, or restore its
default with `reset`. Playback exports contain only the resulting pose and art.

To test changes without building the desktop editor, run
`cargo run --release -p catchlight-auto-rig --example catchlight-auto-rig -- portrait.layers -o portrait.clp`.
The example accepts repeated `--tune name=value` options. For `--head-graph`
set `CATCHLIGHT_HRNETV2` to a local copy of the face landmark weights.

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

For already repaired artwork, start with `Character::from_stack` before the
head, chest and neck joins. Read the expression art once with
`Character::guides` and reuse it with `build_with_guides` on clones of that
character. To compare hair settings, disable `tune_hair` and call
`rig::fits::fit_hair_with` on a fresh clone of the resulting model per variant.

`Character::read_layer_stack` reads `layers.json` and `drawing.png` from a
directory. `Character::from_layer_stack` takes the manifest, a map of PNGs and
the drawing bytes directly. The
manifest gives `world` as the drawing's width and height and `layers` in
paint order. Each layer has a unique `name`, a `file` key, `place` in drawing
pixels (left, top, width, height), and optional `tag`, `opacity`, `blend` and
`masks` naming other layers. A cleaned garment may supply `drawn`, the key of
its original PNG with the same dimensions and alpha. A hair layer may supply
`hair_depth`, described above. Several pieces can share a
rig tag. For example,
`fringe` uses `front hair`, `ponytail` uses `back hair`, and `side-hair-l` and
`side-hair-r` use
`side hair`. On each side (`l` or `r`), `upper-arm-l` and `forearm-l` use
`topwear` alongside `torso`, `hand-l` uses `handwear-l`, `thigh-l` and `shin-l`
use `trouser-l`, and `foot-l` uses `footwear-l`. For these joint pieces the
importer makes near-opaque interiors solid and extends touching sleeves
slightly under the torso to keep seams closed when scaled down. Where an upper
arm overlaps the torso, from the shoulder down to the armpit, the rig welds the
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
`knee_left_bend` and `ankle_left_bend`, with matching right controls. A `hand-l`
with no upper arm or forearm that runs from the shoulder, as a See-through
`handwear` layer does, is cut into the three pieces. Omit absent parts and
their joints. Reserve garment tags such as `topwear` for the `tag` field. The
built model marks the humanoid `head`, `face` and `full_body` zones and the
`chest` and `waist` landmarks.

Supply individual transparent PNGs at a shared pixel scale through the manifest
or `guides_with_pictures`. For example, `"mouths": {"open": "open.png",
"round": "round.png"}` uses the neutral `mouth` layer as the closed shape and
infers the remaining poses. `"blinks": ["left.png", "right.png"]` gives the
closed lashes in character left, right order. The editor also accepts
`mouth:open`, `mouth:half`, `blink:l` and `blink:r` attachments. Without a
mouth sheet or mouth pictures, the open and rounded mouths are drawn from the
`mouth` layer itself: its line parts into the opening's edges, with a cavity,
teeth and tongue between them.

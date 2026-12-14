# catchlight-auto-rig

Builds a Catchlight Project or playback model from the layers
[See-through](https://github.com/shitagaki-lab/see-through) V3 splits a
character drawing into: it repairs the paint, meshes the parts and fits the
face, body and hair motion.

```sh
cargo add catchlight-auto-rig
```

```rust,no_run
use catchlight_auto_rig::{ExpressionArt, Options, SeeThrough, build_project};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let source = SeeThrough::read("portrait.psd".as_ref())?;
let project = build_project("Portrait", &source, &ExpressionArt::default(), Options::default())?;
let portrait = project.models.values().next().unwrap();
std::fs::write("portrait.clm", portrait.model.to_clm_bytes()?)?;
# Ok(())
# }
```

Save the result with `catchlight_project::Project::create` and a
`catchlight_project_sqlite::ClpFile`, or run
`catchlight-editor rig portrait.psd -o portrait.clp`. The Project keeps
`catchlight.tuning` alongside each rig. Use `tuning::read` and `tuning::apply`
with that model and its store to adjust hair swing, mouth lead and garment
shading where available. Reset with `Settings::default()`. Tune before
hand-editing the model. Applying stale settings fails to protect those edits.
Only the result of tuning goes into a playback export.

For already repaired artwork, start with `Character::from_stack` before the
head, chest and neck joins. Read the expression art once with
`Character::guides` and reuse it with `build_with_guides` on clones of that
character. To compare hair settings, disable `tune_hair` and call
`rig::fits::fit_hair_with` on a fresh clone of the resulting model per variant.

`Character::from_layer_stack` reads a JSON manifest and a map of PNGs. The
manifest gives `world` as the drawing's width and height and `layers` in
paint order. Each layer has a unique `name`, a `file` key, `place` in drawing
pixels (left, top, width, height), and optional `tag`, `opacity`, `blend` and
`masks` naming other layers. A cleaned garment may supply `drawn`, the key of
its original PNG with the same dimensions and alpha. Several pieces can share a rig tag. For example,
`fringe` uses `front hair`, `ponytail` uses `back hair`, and both side locks use
`side hair`. On each side (`l` or `r`), `upper-arm-l` and `forearm-l` use
`topwear` alongside `torso`, `hand-l` uses `handwear-l`, `thigh-l` and `shin-l`
use `trouser-l`, and `foot-l` uses `footwear-l`. For these joint pieces the
importer makes near-opaque interiors solid and extends touching sleeves
slightly under the torso to keep seams closed when scaled down.

Use `guides_with_pictures` for individual transparent PNGs at a shared pixel
scale. Supply an open mouth and either a closed mouth or a neutral closed
`mouth` layer. Other poses are inferred unless supplied. Blinks take one
drawing per eye. The editor accepts these as `mouth:open`, `mouth:half`, etc.
and `blink:l`, `blink:r` with either a layer stack or a See-through export.

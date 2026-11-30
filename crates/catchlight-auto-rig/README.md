# catchlight-auto-rig

Builds a rigged catchlight model from the layers
[See-through](https://github.com/shitagaki-lab/see-through) V3 splits a
character drawing into: it repairs the paint, meshes the parts and fits the
face, body and hair motion.

```sh
cargo add catchlight-auto-rig
```

```rust,no_run
use catchlight_auto_rig::{ExpressionArt, Options, SeeThrough, build_model};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let source = SeeThrough::read("portrait.psd".as_ref())?;
let model = build_model(&source, &ExpressionArt::default(), Options::default())?;
std::fs::write("portrait.clm", model.to_clm_bytes()?)?;
# Ok(())
# }
```

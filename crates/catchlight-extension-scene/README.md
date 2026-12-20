# catchlight-extension-scene

The official `catchlight.scene` extension for Catchlight: a scene places
scenery and characters on depth planes, with slots a cast fills, a camera
and focus blur.

```sh
cargo add catchlight-core catchlight-extension-scene
```

```rust,no_run
use catchlight_core::{load_model, ModelFormat};
use catchlight_extension_scene::Scene;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let model = load_model(&std::fs::read("scene.clm")?, ModelFormat::Clm)?;
    let plan = model.extension::<Scene>()?.resolve(&model)?;
    for plane in &plan.layout.planes {
        println!("{} at depth {}: {} layers", plane.id, plane.depth, plane.layers.len());
    }
    Ok(())
}
```

Licensed under MIT OR Apache-2.0. See [LICENSE-MIT](LICENSE-MIT),
[LICENSE-APACHE](LICENSE-APACHE), and [third-party notices](THIRD-PARTY-NOTICES.md).

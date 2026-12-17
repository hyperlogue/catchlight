# catchlight-diff

What changed between two Catchlight models, item by item and keyed by Id:
nodes, meshes, motion responses, params, textures, bindings, welds,
animations, expressions, visemes, extensions and a Project's tuning. Each
change carries its fields' values before and after, and a diff reads as a
few plain lines a person can follow.

```sh
cargo add catchlight-diff
```

```rust,no_run
let a = catchlight_core::formats::clm::decode(&std::fs::read("a.clm")?)?;
let b = catchlight_core::formats::clm::decode(&std::fs::read("b.clm")?)?;
for line in catchlight_diff::files(&a, &b).summary() {
    println!("{line}");
}
# Ok::<(), Box<dyn std::error::Error>>(())
```

Licensed under MIT OR Apache-2.0. See [LICENSE-MIT](LICENSE-MIT),
[LICENSE-APACHE](LICENSE-APACHE), and [third-party notices](THIRD-PARTY-NOTICES.md).

# catchlight-project

The Catchlight authoring Project and the storage interface it is kept
behind: records in named collections, blobs named by their SHA-256, and
atomic commits guarded by a revision. Implement `ProjectStore` to keep
Projects somewhere new, and run `conformance::run` against it.

```sh
cargo add catchlight-project
```

```rust
use catchlight_project::{Change, MemoryStore, ProjectStore, Query, Record, Revision};

fn main() -> Result<(), catchlight_project::StoreError> {
    let store = MemoryStore::new();
    let put = Change::Put(Record {
        collection: "notes".into(),
        key: "first".into(),
        value: b"hello".to_vec(),
    });
    let revision = store.commit(Revision(0), &[put])?;
    let read = store.read(&[Query::all("notes")])?;
    assert_eq!(read.revision, revision);
    Ok(())
}
```

Each model's `Files` can hold named `ProjectExtension` tables. Use
`extensions` to discover keys, schema versions and JSON metadata without
reading rows. `extension` returns the named rows, with large payloads loaded
by `File::bytes` on demand. `put_extension` replaces one table.
`migrate_extension` runs the owner's migration one schema version at a time
and installs the result only if every step succeeds. Save the Project to
persist it. Unknown tables travel with the Project and stay out of `.clm`.

For a vendor extension, we recommend reversing the owner's domain and
appending the feature name. For example, `example.org` could use
`org.example.camera`. This is optional. Catchlight reserves `catchlight.`
for its own extensions.

Use `catchlight_project::tuning` to author a model’s choices, sliders and
two-axis grids. `define` adds a control whose default matches the current
model. `read` returns its catalog and sparse selections without loading
sample data. `select` and `reset` affect one control. `apply` takes a full
preset and resets omitted controls. Save the project to persist the edit.

Each property has one owner. After a manual edit, `preview_rebase` lists
conflicts. Pass reviewed numeric changes to `rebase` to keep them as offsets
across the control’s range. For a replacement or a remesh, use `define`
with new samples or `detach` to keep the current appearance without the
control. Unrelated controls remain usable.

Licensed under MIT OR Apache-2.0. See [LICENSE-MIT](LICENSE-MIT) and
[LICENSE-APACHE](LICENSE-APACHE).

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

Licensed under MIT OR Apache-2.0. See [LICENSE-MIT](LICENSE-MIT) and
[LICENSE-APACHE](LICENSE-APACHE).

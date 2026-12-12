# catchlight-project-sqlite

The `.clp` file: a Catchlight Project kept in one SQLite database, as a
`catchlight_project::ProjectStore`.

```rust,no_run
use catchlight_project::{ProjectStore, Query};
use catchlight_project_sqlite::ClpFile;

let project = ClpFile::open("character.clp")?;
let read = project.read(&[Query::all("notes")])?;
# Ok::<(), catchlight_project::StoreError>(())
```

Licensed under MIT OR Apache-2.0. See [LICENSE-MIT](LICENSE-MIT) and
[LICENSE-APACHE](LICENSE-APACHE).

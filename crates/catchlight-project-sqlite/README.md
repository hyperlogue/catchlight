# catchlight-project-sqlite

The `.clp` file: a Catchlight Project kept in one SQLite database, as a
`catchlight_project::ProjectStore`.

```sh
cargo add catchlight-project catchlight-project-sqlite
```

```rust,no_run
use catchlight_project::{ProjectStore, Query};
use catchlight_project_sqlite::ClpFile;

fn main() -> Result<(), catchlight_project::StoreError> {
    let project = ClpFile::open_read_only("character.clp")?;
    let read = project.read(&[Query::all("notes")])?;
    println!("{} notes", read.records.len());
    Ok(())
}
```

Licensed under MIT OR Apache-2.0. See [LICENSE-MIT](LICENSE-MIT) and
[LICENSE-APACHE](LICENSE-APACHE).

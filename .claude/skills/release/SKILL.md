---
name: release
metadata:
  internal: true
description: Prepare or cut a Catchlight release with changelog review, a shared Rust/npm version, and verified release-profile WASM packages.
---

# Releasing Catchlight

1. Inspect changes since the last release and the current registry versions.
   Resume an incomplete release before choosing a new version. Draft release
   notes in a temporary directory with a dated version heading, concise
   user-visible bullets with bold lead-ins, and only `New`, `Fixed`, and
   `Removed` sections (omit empty sections). Within a section, nest the
   bullets under one top-level bullet per area, in this order: `Auto-rig`,
   `Player`, `Editor`, `Core and rendering` (omit empty areas; add one only
   when a change fits none). Give each large feature, such as
   a new editing mode, one bullet for the whole feature and fold its parts
   into that bullet's sentences. Preserve existing changelog entries and
   include the version's compare link.
2. Run `allgather guide`, then use `allgather doc create --request-review`
   to publish the complete proposed `CHANGELOG.md` as a files doc titled
   `Catchlight vX.Y.Z changelog` in the catchlight project and assign the
   owner a review task. Share its link and revise that doc during
   review; keep repository release files unchanged until approval. The human
   approves in chat or in a comment on the doc. Read the doc's comments once
   more, then proceed without asking for a second confirmation. If allgather
   is unavailable, report the blocker and ask for an alternative review
   channel.
3. Apply approved notes to `CHANGELOG.md` (create it for the first release).
   `Cargo.toml`'s workspace package version is the release source of truth.
   Update its internal path dependency versions and every public npm manifest
   under `packages/` to that exact version. All public crates inherit it,
   including the `catchlight` facade. Refresh `Cargo.lock` with Cargo and
   `bun.lock` with Bun; private demo and generated npm package versions are
   outside the public release set. Set the `catchlight` install snippets in
   `README.md` and crate READMEs to the new `major.minor` (for example
   `catchlight = "0.4"`). Run `python3 scripts/release/check.py`; it checks
   Cargo versions and lockfile entries, public npm manifest versions and
   README dependency versions. Check the Bun lockfile separately.
4. Commit the approved release as `release: catchlight X.Y.Z`. Fixes that the
   checks below require land as separate commits after it; the tag goes last.
5. Verify on GitHub, not locally: do not run the CI suite, the WASM build, or
   the packaging checks on this machine. Locally, run only
   `python3 scripts/release/check.py`. Push `main` (the user does it unless
   they ask you to), wait for [ci.yml](../../../.github/workflows/ci.yml) on
   that commit to pass, then run `release.yml` from `main` as a dry run
   (`gh workflow run release.yml --ref main`). The dry run builds the
   release-profile WASM, packs and verifies the npm packages, dry-runs the
   crate uploads, and builds and smoke-tests the editor app and its client on
   all five platforms. Inspect both runs' actual results; land fixes as new
   commits on `main` and repeat until both pass. Never bypass the source
   packages' `prepublishOnly` guard.
6. Create an annotated `vX.Y.Z` tag on the last commit, with subject
   `Catchlight vX.Y.Z`, only after both runs pass. Both registries use this
   one tag. Leave publication to the user unless requested; changelog review
   alone does not authorize registry uploads.
7. Pushing the tag publishes: it starts `release.yml` live. Push the tag only
   after step 5's runs pass on the tagged commit. Inspect the tag-triggered
   runs' actual results, and rerun a failed one from the tag with dry-run off.
   Preserve the workflow name and `release` environment: trusted publisher
   registrations depend on them. The live run publishes the tag's GitHub
   release (macOS disk images, Linux tarballs and a Windows zip containing
   `catchlight-editor` and `catchlight-editor-cli`, install scripts,
   `SHA256SUMS`, and the version's changelog section as its body), then
   npm, then crates.io. Recover missing assets on an immutable GitHub
   release with a patch release. For a first npm publication, the user
   can run `npm login` and `node scripts/npm/publish.mjs --publish` for the
   verified libraries. Adding `--with-app` includes the Editor, CLI and
   their platform packages. Register the new package for trusted
   publishing from `hyperlogue/catchlight`, workflow
   `release.yml`, environment `release`. A new crate cannot be uploaded ahead
   of the workspace crates it depends on; the user reserves its name with
   `bash scripts/release/reserve-crates.sh publish <crate>...`, which uploads
   an empty 0.0.0, and registers the publisher before the tag is pushed. While any `@catchlight/editor` version
   below 0.2.0 is not deprecated, deprecate those versions with a pointer to
   `@catchlight/editor-web`, within the user's authorization. Rust
   uploads use `.github/scripts/publish-crates.sh publish` with a token
   supplied through `CARGO_REGISTRY_TOKEN`; never put credentials in
   repository files.
8. Verify every public package's exact version in both registries, and the
   GitHub release's editor assets, before reporting completion. Uploads across
   registries are not atomic. On a partial failure, report what remains and
   retry the same version using the scripts' already-published skipping
   behavior. Honor a rate limit's retry time; stop repeated auth or validation
   failures for correction. Preserve verified npm tarballs when retrying.
   Start a new version only after the coordinated release is complete; recover
   published mistakes with a new patch release.

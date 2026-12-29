# catchlight-auto-rig

`catchlight-auto-rig` is a deterministic, geometry-and-rules rigger evolved
against real character art and automated checks. Keep it general and
replaceable across three disciplines.

## Verification loop

- Reproduce every bug or visual failure with a minimal synthetic unit test in
  the affected pass before changing the rule.
- Run `cargo test -p catchlight-auto-rig` to verify unit tests, stage
  contracts (`tests/own_steps.rs`), byte-for-byte determinism, and layer
  mutation stress cases (`tests/invariants.rs`).
- When a local character corpus is present (for example
  `workspace/hair-strands/in`), run the evaluator before finishing any
  heuristic or mesh change:
  `cargo run --release -p catchlight-auto-rig --example rig-eval -- <corpus-dir> --determinism`
- Every heuristic change must leave the corpus free of new panics, non-finite
  geometry, determinism regressions, or unexpected triangle folds. For visual
  review scripts (pose sheets, blink sweeps, zoom crops), check
  `workspace/auto-rig-head-turn/README.md` if present.

## Generalization and pruning

- Solve a character failure by refining the underlying geometric rule or
  measurement rather than adding a character-specific branch.
- When editing `repair/` or replacing an older mechanism, check whether older
  passes or branches still earn their keep. Run
  `cargo run --release -p catchlight-auto-rig --example rig-eval -- <corpus-dir> --ablate`
  for pipeline `Step` impact, and ablate candidate `repair/` passes against
  raw exports when touching `repair/`. Delete any pass or branch whose removal
  leaves every character byte-identical or fails to improve any character.

## Stage boundaries

- Keep the four-stage pipeline sharp: `Character -> Rig -> motion::Motion -> Model`,
  with independent `cut::*` and `finish::*` functions and skippable `Step`
  variants (`--without`).
- Every new cut, motion, or finish stage must stay locally testable and
  swappable without hidden coupling to later `Model` layout; extend
  `tests/own_steps.rs` and `tests/invariants.rs` when adding a `Step` or
  public stage hook.

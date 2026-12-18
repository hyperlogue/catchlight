#!/usr/bin/env bash
set -euo pipefail

# On retry only the versions still absent are published. The editor app
# ships as release binaries and on npm, not here.
crates=(
  catchlight
  catchlight-core catchlight-extension-humanoid catchlight-extension-scene catchlight-extension-expressions catchlight-extension-animations catchlight-wgpu catchlight-bevy
  catchlight-project catchlight-project-file catchlight-diff catchlight-cli
  catchlight-auto-rig
  catchlight-editor-core catchlight-editor-protocol catchlight-editor-server catchlight-editor-cli
)
case "${1:-}" in
  dry-run) flags=(--dry-run) ;;
  publish)
    : "${CARGO_REGISTRY_TOKEN:?Expected a crates.io trusted publishing token}"
    flags=(--no-verify)
    ;;
  *) echo "Usage: $0 {dry-run|publish}" >&2; exit 2 ;;
esac

if [[ -n "$(git status --porcelain)" ]]; then
  echo "Commit or stash changes before publishing:" >&2; git status --short >&2; exit 1
fi

version=$(python3 scripts/release/check.py)
missing() {
  packages=()
  for crate in "${crates[@]}"; do
    status=$(curl --silent --show-error --retry 3 --max-time 30 \
      --output /dev/null --write-out '%{http_code}' --user-agent catchlight-release \
      "https://crates.io/api/v1/crates/$crate/$version")
    case "$status" in
      200) echo "Already published: $crate $version" ;;
      404) packages+=(-p "$crate") ;;
      *) echo "Cannot check $crate $version (HTTP $status)" >&2; exit 1 ;;
    esac
  done
}

# The crates.io index can lag an upload by minutes; cargo then gives up on the
# crates that depend on it, so wait longer and retry whatever is still absent.
export CARGO_PUBLISH_TIMEOUT=${CARGO_PUBLISH_TIMEOUT:-300}
for attempt in 1 2 3; do
  missing
  (( ${#packages[@]} )) || exit 0
  if cargo publish --registry crates-io --locked "${flags[@]}" "${packages[@]}"; then
    exit 0
  fi
  [[ $1 == publish && $attempt -lt 3 ]] || exit 1
  echo "Publishing stopped; retrying the crates still absent in 60s" >&2
  sleep 60
done

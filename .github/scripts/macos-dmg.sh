#!/usr/bin/env bash
# Build one target's macOS Editor app and its DMG on a macOS runner.
#
#   macos-dmg.sh build <binaries-dir> <target> <out-dir> [--sign]
#   macos-dmg.sh cleanup
#
# `<binaries-dir>/<target>/` holds the target's release binaries, and the DMG
# lands at `<out-dir>/catchlight-editor-<target>.dmg`. Each architecture gets
# its own DMG: a universal app would double every download. Without `--sign`
# the app is signed ad hoc and nothing is notarized. With it, the Developer ID
# identity and notary API key come from the environment: MACOS_CERT_P12 and
# APPLE_API_KEY_P8 (base64), MACOS_CERT_PASSWORD, APPLE_API_KEY_ID,
# APPLE_API_ISSUER_ID and APPLE_TEAM_ID. `cleanup` deletes the keychain and
# key files a signed build leaves.
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
secrets="${RUNNER_TEMP:?RUNNER_TEMP names the runner scratch directory}/catchlight-signing"
keychain="$secrets/signing.keychain-db"
app_name='Catchlight Editor'
binaries=(catchlight-editor catchlight-editor-cli)
# SHA-256 of https://www.apple.com/certificateauthority/DeveloperIDG2CA.cer
g2_sha256=f16cd3c54c7f83cea4bf1a3e6a0819c8aaa8e4a1528fd144715f350643d2df3a

cleanup() {
  if [[ -e $keychain ]]; then
    security delete-keychain "$keychain" || true
  fi
  rm -rf "$secrets"
}

# Sets `identity` to the SHA-1 of the team's Developer ID Application identity.
setup_keychain() {
  (umask 077 && mkdir -p "$secrets")
  local password
  password=$(head -c 32 /dev/urandom | base64)
  security create-keychain -p "$password" "$keychain"
  security set-keychain-settings -lut 21600 "$keychain"
  security unlock-keychain -p "$password" "$keychain"
  # printf is a builtin, so the secrets stay out of process arguments.
  (umask 077 && printf '%s' "$MACOS_CERT_P12" | base64 --decode > "$secrets/cert.p12")
  security import "$secrets/cert.p12" -k "$keychain" -f pkcs12 \
    -P "$MACOS_CERT_PASSWORD" -T /usr/bin/codesign
  rm -f "$secrets/cert.p12"
  curl -fsSL -o "$secrets/DeveloperIDG2CA.cer" \
    https://www.apple.com/certificateauthority/DeveloperIDG2CA.cer
  echo "$g2_sha256  $secrets/DeveloperIDG2CA.cer" | shasum -a 256 -c -
  # A .p12 exported from Keychain Access usually carries this intermediate.
  local imported
  if ! imported=$(security import "$secrets/DeveloperIDG2CA.cer" -k "$keychain" 2>&1); then
    if ! grep -qF 'already exists' <<<"$imported"; then
      echo "$imported" >&2
      exit 1
    fi
  fi
  local existing
  existing=$(security list-keychains -d user | tr -d '"' | xargs)
  # shellcheck disable=SC2086 # word-split the existing search list
  security list-keychains -d user -s "$keychain" $existing
  security set-key-partition-list -S apple-tool:,apple: -s -k "$password" "$keychain" > /dev/null
  security find-identity -v -p codesigning "$keychain"
  identity=$(security find-identity -v -p codesigning "$keychain" \
    | grep -F "Developer ID Application" | grep -F "($APPLE_TEAM_ID)" | awk 'NR == 1 { print $2 }')
  if [[ -z $identity ]]; then
    echo "no Developer ID Application identity for team $APPLE_TEAM_ID" >&2
    exit 1
  fi
}

notarize() {
  local dmg=$1 key="$secrets/AuthKey.p8" result="$secrets/notary.json"
  (umask 077 && printf '%s' "$APPLE_API_KEY_P8" | base64 --decode > "$key")
  local auth=(--key "$key" --key-id "$APPLE_API_KEY_ID" --issuer "$APPLE_API_ISSUER_ID")
  # The exit status is not trusted alone: the recorded status decides. Apple
  # took 44 minutes over the team's first submission.
  xcrun notarytool submit "$dmg" "${auth[@]}" --wait --timeout 2h \
    --output-format json > "$result" || true
  cat "$result"
  local id status
  id=$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1])).get("id", ""))' "$result" || true)
  status=$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1])).get("status", ""))' "$result" || true)
  if [[ $status != Accepted ]]; then
    echo "notarization ended with status '${status:-unknown}'" >&2
    if [[ -n $id ]]; then
      xcrun notarytool log "$id" "${auth[@]}" || true
    fi
    exit 1
  fi
  rm -f "$key"
  xcrun stapler staple "$dmg"
  xcrun stapler validate "$dmg"
}

build() {
  local bins=$1 target=$2 out=$3 sign=${4:-}
  local work binaries_dir stage app dmg mount arch
  case $target in
    aarch64-apple-darwin) arch=arm64 ;;
    x86_64-apple-darwin) arch=x86_64 ;;
    *) echo "not a macOS target: $target" >&2; exit 2 ;;
  esac
  identity=-
  work=$(mktemp -d)
  binaries_dir="$work/bin"
  stage="$work/stage"
  app="$stage/$app_name.app"
  mkdir -p "$binaries_dir" "$stage" "$out"
  dmg="$(cd "$out" && pwd)/catchlight-editor-$target.dmg"

  for name in "${binaries[@]}"; do
    cp "$bins/$target/$name" "$binaries_dir/$name"
    lipo "$binaries_dir/$name" -verify_arch "$arch"
    # download-artifact drops the exec bit.
    chmod 755 "$binaries_dir/$name"
  done
  python3 "$root/scripts/release/editor_app.py" bundle "$binaries_dir" "$stage"

  local codesign=(codesign --force)
  if [[ $sign == --sign ]]; then
    setup_keychain
    codesign+=(--options runtime --timestamp --keychain "$keychain")
  fi
  # Inside out, without --deep: the client, then the app, which signs its
  # main executable as part of the bundle.
  "${codesign[@]}" --sign "$identity" --identifier tech.hyperlogue.catchlight.editor.cli \
    "$app/Contents/MacOS/catchlight-editor-cli"
  "${codesign[@]}" --sign "$identity" "$app"
  codesign --verify --strict --verbose=2 "$app"
  codesign --display --verbose=2 "$app"

  # The signed binaries; Intel ones run under Rosetta on Apple silicon runners.
  python3 "$root/scripts/release/editor_app.py" smoke "$app/Contents/MacOS" --arch "$arch"

  ln -s /Applications "$stage/Applications"
  rm -f "$dmg"
  # hdiutil fails now and then on hosted runners with "Resource busy".
  local attempt
  for attempt in 1 2 3 4 5; do
    if hdiutil create -volname "$app_name" -srcfolder "$stage" -ov -format UDZO "$dmg"; then
      break
    fi
    if (( attempt == 5 )); then exit 1; fi
    sleep $((attempt * 5))
  done

  if [[ $sign == --sign ]]; then
    codesign --force --timestamp --keychain "$keychain" --sign "$identity" "$dmg"
    notarize "$dmg"
    spctl -a -t open --context context:primary-signature -v "$dmg"
  fi

  # Check the app as a user receives it: from the mounted DMG.
  mount="$work/mount"
  mkdir -p "$mount"
  hdiutil attach "$dmg" -nobrowse -readonly -noautoopen -mountpoint "$mount"
  local verified=0
  if codesign --verify --strict --verbose=2 "$mount/$app_name.app" &&
     { [[ $sign != --sign ]] || spctl -a -t exec -vv "$mount/$app_name.app"; }; then
    verified=1
  fi
  hdiutil detach "$mount" || hdiutil detach -force "$mount"
  if (( ! verified )); then
    echo "the app in $dmg failed verification" >&2
    exit 1
  fi
  ls -l "$dmg"
}

case ${1:-} in
  build)
    if [[ $# -lt 4 || $# -gt 5 || ( $# -eq 5 && $5 != --sign ) ]]; then
      sed -n '2,14p' "$0" >&2; exit 2
    fi
    build "$2" "$3" "$4" "${5:-}" ;;
  cleanup) cleanup ;;
  *) sed -n '2,14p' "$0" >&2; exit 2 ;;
esac

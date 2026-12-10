#!/bin/sh
# Install the Catchlight Editor (`catchlight-editor`) and its agents' client
# (`catchlight-editor-cli`) from the GitHub releases:
#
#   curl -fsSL https://github.com/hyperlogue/catchlight/releases/latest/download/install.sh | sh
#
# CATCHLIGHT_VERSION   a release tag such as v0.4.0 (default: the latest)
# CATCHLIGHT_INSTALL_DIR  where the binaries go (default: ~/.local/bin)
# CATCHLIGHT_DOWNLOAD_URL a mirror holding the release assets (overrides both)
#
# The archive (on macOS, the DMG) is checked against the release's SHA256SUMS before anything is
# installed. Everything runs from `main` at the last line, so a download cut
# short runs nothing.
set -eu

main() {
  repo=hyperlogue/catchlight
  case "$(uname -s)-$(uname -m)" in
    Linux-*)
      # The Linux builds link glibc.
      if ldd --version 2>&1 | grep -qi musl; then
        echo "no prebuilt catchlight-editor for musl" >&2
        exit 1
      fi
      ;;
  esac
  case "$(uname -s)-$(uname -m)" in
    Linux-x86_64) target=x86_64-unknown-linux-gnu ;;
    Linux-aarch64 | Linux-arm64) target=aarch64-unknown-linux-gnu ;;
    Darwin-arm64) target=aarch64-apple-darwin ;;
    Darwin-x86_64) target=x86_64-apple-darwin ;;
    *)
      echo "no prebuilt catchlight-editor for $(uname -s) $(uname -m)" >&2
      exit 1
      ;;
  esac

  version=${CATCHLIGHT_VERSION:-latest}
  if [ -n "${CATCHLIGHT_DOWNLOAD_URL:-}" ]; then
    base=$CATCHLIGHT_DOWNLOAD_URL
  elif [ "$version" = latest ]; then
    base="https://github.com/$repo/releases/latest/download"
  else
    base="https://github.com/$repo/releases/download/$version"
  fi
  dir=${CATCHLIGHT_INSTALL_DIR:-$HOME/.local/bin}
  # macOS releases the app only in its DMG; the binaries are copied out of it.
  case $target in
    *-apple-darwin) asset=catchlight-editor-$target.dmg ;;
    *) asset=catchlight-editor-$target.tar.gz ;;
  esac

  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT INT TERM
  fetch() {
    if command -v curl >/dev/null 2>&1; then
      curl --proto '=https,file' -fsSL "$1" -o "$2"
    else
      case "$1" in
        https://*) wget -qO "$2" "$1" ;;
        *) echo "refusing to download $1 over anything but https" >&2; exit 1 ;;
      esac
    fi
  }
  fetch "$base/$asset" "$tmp/$asset"
  fetch "$base/SHA256SUMS" "$tmp/SHA256SUMS"

  expected=$(awk -v asset="$asset" '$2 == asset || $2 == "*" asset { print $1 }' "$tmp/SHA256SUMS")
  if command -v sha256sum >/dev/null 2>&1; then
    actual=$(sha256sum "$tmp/$asset" | cut -d' ' -f1)
  else
    actual=$(shasum -a 256 "$tmp/$asset" | cut -d' ' -f1)
  fi
  if [ -z "$expected" ] || [ "$expected" != "$actual" ]; then
    echo "checksum mismatch for $asset; nothing was installed" >&2
    exit 1
  fi

  case $asset in
    *.dmg)
      hdiutil attach "$tmp/$asset" -nobrowse -readonly -noautoopen -mountpoint "$tmp/mount" >/dev/null
      trap 'hdiutil detach "$tmp/mount" >/dev/null 2>&1 || hdiutil detach -force "$tmp/mount" >/dev/null 2>&1; rm -rf "$tmp"' EXIT INT TERM
      bins="$tmp/mount/Catchlight Editor.app/Contents/MacOS"
      ;;
    *)
      tar -xzf "$tmp/$asset" -C "$tmp"
      bins="$tmp/catchlight-editor-$target"
      ;;
  esac
  mkdir -p "$dir"
  for name in catchlight-editor catchlight-editor-cli; do
    cp "$bins/$name" "$dir/$name.new"
    chmod 755 "$dir/$name.new"
    mv "$dir/$name.new" "$dir/$name"
    echo "installed $("$dir/$name" --version) to $dir"
  done
  case ":$PATH:" in
    *":$dir:"*) ;;
    *) echo "add $dir to your PATH to run catchlight-editor and catchlight-editor-cli" ;;
  esac
}

main "$@"

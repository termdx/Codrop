#!/bin/sh
# Download OpenTUI's prebuilt native library for a Rust target, verify it, and point
# OPENTUI_LIB_DIR at it. Building codrop with `--features tui` (the waifu picker) needs it.
#
# usage: scripts/fetch-opentui.sh [<rust-target>] [<dest-dir>]
#   <rust-target>  defaults to this machine's (rustc -vV)
#   <dest-dir>     defaults to $RUNNER_TEMP or $TMPDIR
#
# In GitHub Actions it appends OPENTUI_LIB_DIR to $GITHUB_ENV. Locally:
#   eval "$(scripts/fetch-opentui.sh)" && cargo build -p codrop --features tui
set -eu

# Must equal the exact `opentui = "=…"` pin in crates/daemon/Cargo.toml — the native library and
# the crate have to come from the same release. Bumping it means updating the checksums below
# (and third_party/opentui/ from the new zip).
PINNED=0.9.17

manifest="$(dirname "$0")/../crates/daemon/Cargo.toml"
version=$(sed -n 's/^opentui = { version = "=\([0-9.]*\)".*/\1/p' "$manifest")
if [ "$version" != "$PINNED" ]; then
    echo "fetch-opentui: crates/daemon/Cargo.toml pins opentui '$version' but this script knows $PINNED" >&2
    exit 1
fi

target=${1:-$(rustc -vV | sed -n 's/^host: //p')}
case "$target" in
    aarch64-apple-darwin)
        platform=darwin-arm64
        sha=aabc662a451a102f143e726516de762c59f76625b5ca0bff530b31e30c49c5d9 ;;
    x86_64-apple-darwin)
        platform=darwin-x64
        sha=27364fa2d8a8157d03e5e39ecf5878ccf4deb07769822431f9c2ed5178cd9e63 ;;
    x86_64-unknown-linux-gnu)
        platform=linux-x64
        sha=1b0b60821192abe843acba8559d453c62ddfbdf11680c2cbdf6d34290039fb19 ;;
    *)
        echo "fetch-opentui: no pinned OpenTUI build for target '$target'" >&2
        exit 1 ;;
esac

dest=${2:-${RUNNER_TEMP:-${TMPDIR:-/tmp}}}
dest="${dest%/}/opentui-native-v$version-$platform"
zip="$dest.zip"
url="https://github.com/anomalyco/opentui/releases/download/v$version/opentui-native-v$version-$platform.zip"

if [ ! -f "$dest/opentui.h" ]; then
    curl -fsSL --proto '=https' --tlsv1.2 -o "$zip" "$url"
    if command -v sha256sum >/dev/null 2>&1; then
        got=$(sha256sum "$zip" | cut -d' ' -f1)
    else
        got=$(shasum -a 256 "$zip" | cut -d' ' -f1)
    fi
    if [ "$got" != "$sha" ]; then
        echo "fetch-opentui: checksum mismatch for $url" >&2
        echo "  expected $sha" >&2
        echo "  got      $got" >&2
        rm -f "$zip"
        exit 1
    fi
    rm -rf "$dest"
    mkdir -p "$dest"
    unzip -q "$zip" -d "$dest"
    rm -f "$zip"
fi

if [ -n "${GITHUB_ENV:-}" ]; then
    echo "OPENTUI_LIB_DIR=$dest" >> "$GITHUB_ENV"
fi
echo "export OPENTUI_LIB_DIR='$dest'"

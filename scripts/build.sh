#!/usr/bin/env bash
# Build Slash Hint and put it into a folder, laid out as it is installed:
#
#   bash scripts/build.sh <folder>
#
#   bin/slash-hint                      the program
#   lib/slash-hint/slash-hint-window    the optional window
#   share/slash-hint/adapter.*          what the shells read
#   share/slash-hint/blesh              ble.sh, which bash needs for grey text
set -euo pipefail

src="$(cd "$(dirname "$0")/.." && pwd)"
to="$1"
built="${CARGO_TARGET_DIR:-$src/target}/release"

cargo build --release --quiet --locked --manifest-path "$src/Cargo.toml"
# A new file every time: one that is running cannot be written to.
install -Dm755 "$built/slash-hint" "$to/bin/slash-hint"
if pkg-config --exists gtk4 libadwaita-1 2>/dev/null; then
    cargo build --release --quiet --locked --manifest-path "$src/Cargo.toml" -p slash-hint-window
    install -Dm755 "$built/slash-hint-window" "$to/lib/slash-hint/slash-hint-window"
fi
for shell in fish zsh bash; do
    install -Dm644 "$src/shell/adapter.$shell" "$to/share/slash-hint/adapter.$shell"
done
rm -rf "$to/share/slash-hint/blesh"
tar xzf "$src/vendor/blesh.tar.gz" --no-same-owner -C "$to/share/slash-hint"

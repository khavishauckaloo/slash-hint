#!/usr/bin/env bash
# Build Xorez Hint and put it into a folder, laid out as it is installed:
#
#   bash scripts/build.sh <folder>
#
#   bin/xorez-hint                      the program
#   lib/xorez-hint/xorez-hint-window    the optional window
#   share/xorez-hint/adapter.*          what the shells read
#   share/xorez-hint/blesh              ble.sh, which bash needs for grey text
set -euo pipefail

src="$(cd "$(dirname "$0")/.." && pwd)"
to="$1"
built="${CARGO_TARGET_DIR:-$src/target}/release"

cargo build --release --quiet --locked --manifest-path "$src/Cargo.toml"
# A new file every time: one that is running cannot be written to.
install -Dm755 "$built/xorez-hint" "$to/bin/xorez-hint"
if pkg-config --exists gtk4 libadwaita-1 2>/dev/null; then
    cargo build --release --quiet --locked --manifest-path "$src/Cargo.toml" -p xorez-hint-window
    install -Dm755 "$built/xorez-hint-window" "$to/lib/xorez-hint/xorez-hint-window"
fi
for shell in fish zsh bash; do
    install -Dm644 "$src/shell/adapter.$shell" "$to/share/xorez-hint/adapter.$shell"
done
rm -rf "$to/share/xorez-hint/blesh"
tar xzf "$src/vendor/blesh.tar.gz" --no-same-owner -C "$to/share/xorez-hint"

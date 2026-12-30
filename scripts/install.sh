#!/usr/bin/env bash
# Build and install Slash Hint for your user only. No sudo, and no shell is changed
# without asking.
set -euo pipefail

src="$(cd "$(dirname "$0")/.." && pwd)"
app="${XDG_DATA_HOME:-$HOME/.local/share}/slash-hint"
bin="$HOME/.local/bin"
units="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"

. /etc/os-release 2>/dev/null || PRETTY_NAME=Linux
echo "Installing on ${PRETTY_NAME:-Linux}"

if [ -e /usr/share/slash-hint ]; then
    echo "The slash-hint package is already installed. Remove it first:"
    echo "  sudo apt remove slash-hint"
    exit 1
fi

# What it cannot be built without.
wanted="$(sed -n 's/^rust-version = "\(.*\)"$/\1/p' "$src/Cargo.toml" | head -1)"
rust="$(rustc --version 2>/dev/null | cut -d' ' -f2 || true)"
if ! command -v cargo >/dev/null || ! command -v cc >/dev/null ||
    [ "$(printf '%s\n' "$wanted" "$rust" | sort -V | head -1)" != "$wanted" ]; then
    echo "Building it needs a C compiler and Rust $wanted or newer${rust:+, and you have Rust $rust}."
    echo "On Ubuntu 26.04:  sudo apt install build-essential cargo"
    echo "Anywhere else:    https://rustup.rs"
    exit 1
fi
# What it can do without: only the window popup needs GTK.
if ! pkg-config --exists gtk4 libadwaita-1 2>/dev/null; then
    echo "The GTK headers are missing. The popup will be drawn in the terminal, which is the"
    echo "default anyway. For the window as well, install them first with:"
    case " ${ID:-} ${ID_LIKE:-} " in
        *" fedora "*) echo "  sudo dnf install gtk4-devel libadwaita-devel" ;;
        *" arch "*) echo "  sudo pacman -S gtk4 libadwaita" ;;
        *) echo "  sudo apt install libgtk-4-dev libadwaita-1-dev" ;;
    esac
fi

# Build next to the old version, then swap, so that open shells never see half of it.
echo "Building, which takes a few minutes the first time"
mkdir -p "$app" "$bin"
rm -rf "$app/new"
bash "$src/scripts/build.sh" "$app/new"
cp "$src/LICENSE" "$src/NOTICE" "$app/new/share/slash-hint/"
rm -rf "$app/app.old"
[ -e "$app/app" ] && mv "$app/app" "$app/app.old"
mv "$app/new" "$app/app"
rm -rf "$app/app.old"
ln -sfn "$app/app/bin/slash-hint" "$bin/slash-hint"

if command -v systemctl >/dev/null && systemctl --user show-environment >/dev/null 2>&1; then
    mkdir -p "$units"
    sed "s|@RUN@|$bin/slash-hint|" "$src/systemd/slash-hint.service" > "$units/slash-hint.service"
    systemctl --user daemon-reload
else
    echo "No systemd for your user here, so the daemon has to be started by hand: slash-hint start"
fi

# An older daemon would go on running the old code.
if "$bin/slash-hint" status >/dev/null 2>&1; then
    "$bin/slash-hint" restart
fi

echo "Installed $("$bin/slash-hint" --version)."
case ":$PATH:" in
    *":$bin:"*) ;;
    *) echo "Note: $bin is not in your PATH yet. Log out and in again." ;;
esac

if [ -t 0 ]; then
    "$bin/slash-hint" setup
    echo
    "$bin/slash-hint" doctor || true
else
    echo "Now choose your shells: slash-hint setup"
fi

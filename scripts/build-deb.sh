#!/usr/bin/env bash
# Build dist/slash-hint_<version>_<architecture>.deb
#
# It runs on the system it was built on and on newer ones, so releases are built on the
# oldest Ubuntu that is supported.
set -euo pipefail
umask 022

src="$(cd "$(dirname "$0")/.." && pwd)"
version="$(sed -n 's/^version = "\(.*\)"$/\1/p' "$src/Cargo.toml" | head -1)"
architecture="$(dpkg --print-architecture)"
if ! pkg-config --exists gtk4 libadwaita-1; then
    echo "The package has the window in it. Run: sudo apt install libgtk-4-dev libadwaita-1-dev"
    exit 1
fi
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
root="$work/root"

bash "$src/scripts/build.sh" "$root/usr"
mkdir -p "$root/usr/share/doc/slash-hint" "$root/usr/lib/systemd/user" "$root/DEBIAN" \
         "$work/debian" "$src/dist"
sed 's|@RUN@|/usr/bin/slash-hint|' "$src/systemd/slash-hint.service" \
    > "$root/usr/lib/systemd/user/slash-hint.service"
cat "$src/NOTICE" "$src/LICENSE" > "$root/usr/share/doc/slash-hint/copyright"
chmod -R u=rwX,go=rX "$root"

# The libraries it needs, with their versions. The window needs GTK, but only the window.
libraries() {
    (cd "$work" && dpkg-shlibdeps -O --ignore-missing-info "$1") |
        sed -n 's/^shlibs:Depends=//p'
}
echo "Source: slash-hint" > "$work/debian/control"
needs="$(libraries "$root/usr/bin/slash-hint")"

cat > "$root/DEBIAN/control" <<CONTROL
Package: slash-hint
Version: $version
Section: utils
Priority: optional
Architecture: $architecture
Depends: $needs
Recommends: fish | bash-completion
Suggests: libgtk-4-1, libadwaita-1-0, librsvg2-common
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Maintainer: Khavish Auckaloo <a.khavish.personal@gmail.com>
Homepage: https://github.com/khavishauckaloo/slash-hint
Description: command suggestions for the terminal you already use
 Slash Hint predicts the rest of a command while you type and lists the
 possibilities when you press Tab. It works in fish, zsh and bash, in any
 terminal, and keeps everything it learns on your computer.
 .
 After installing, run "slash-hint setup" to choose your shells.
CONTROL

cat > "$root/DEBIAN/postinst" <<'POSTINST'
#!/bin/sh
set -e
if [ "$1" = configure ]; then
    if [ -n "$2" ]; then
        # An update: daemons that are running start again with the new code.
        pkill -USR1 -f '^/usr/bin/slash-hint daemon' || true
        pkill -f '^/usr/lib/slash-hint/slash-hint-window' || true
    else
        echo 'Run "slash-hint setup" to choose which shells use Slash Hint.'
    fi
fi
POSTINST

cat > "$root/DEBIAN/prerm" <<'PRERM'
#!/bin/sh
set -e
if [ "$1" = remove ]; then
    pkill -f '^/usr/(bin/slash-hint daemon|lib/slash-hint/slash-hint-window)' || true
fi
PRERM
chmod 755 "$root/DEBIAN/postinst" "$root/DEBIAN/prerm"

out="$src/dist/slash-hint_${version}_${architecture}.deb"
dpkg-deb --root-owner-group --build "$root" "$out" >/dev/null
echo "$out"

#!/usr/bin/env bash
# Build dist/xorez-hint_<version>_<architecture>.deb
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
mkdir -p "$root/usr/share/doc/xorez-hint" "$root/usr/lib/systemd/user" "$root/DEBIAN" \
         "$work/debian" "$src/dist"
sed 's|@RUN@|/usr/bin/xorez-hint|' "$src/systemd/xorez-hint.service" \
    > "$root/usr/lib/systemd/user/xorez-hint.service"
cat "$src/NOTICE" "$src/LICENSE" > "$root/usr/share/doc/xorez-hint/copyright"
chmod -R u=rwX,go=rX "$root"

# The libraries it needs, with their versions. The window needs GTK, but only the window.
libraries() {
    (cd "$work" && dpkg-shlibdeps -O --ignore-missing-info "$1") |
        sed -n 's/^shlibs:Depends=//p'
}
echo "Source: xorez-hint" > "$work/debian/control"
needs="$(libraries "$root/usr/bin/xorez-hint")"

cat > "$root/DEBIAN/control" <<CONTROL
Package: xorez-hint
Replaces: slash-hint
Conflicts: slash-hint
Provides: slash-hint
Version: $version
Section: utils
Priority: optional
Architecture: $architecture
Depends: $needs
Recommends: fish | bash-completion
Suggests: libgtk-4-1, libadwaita-1-0, librsvg2-common
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Maintainer: Khavish Auckaloo <a.khavish.personal@gmail.com>
Homepage: https://github.com/khavishauckaloo/xorez-hint
Description: command suggestions for the terminal you already use
 Xorez Hint predicts the rest of a command while you type and lists the
 possibilities when you press Tab. It works in fish, zsh and bash, in any
 terminal, and keeps everything it learns on your computer.
 .
 After installing, run "xorez-hint setup" to choose your shells.
CONTROL

cat > "$root/DEBIAN/postinst" <<'POSTINST'
#!/bin/sh
set -e
if [ "$1" = configure ]; then
    if [ -n "$2" ]; then
        # An update: daemons that are running start again with the new code.
        pkill -USR1 -f '^/usr/bin/xorez-hint daemon' || true
        pkill -f '^/usr/lib/xorez-hint/xorez-hint-window' || true
    else
        echo 'Run "xorez-hint setup" to choose which shells use Xorez Hint.'
    fi
fi
POSTINST

cat > "$root/DEBIAN/prerm" <<'PRERM'
#!/bin/sh
set -e
if [ "$1" = remove ]; then
    pkill -f '^/usr/(bin/xorez-hint daemon|lib/xorez-hint/xorez-hint-window)' || true
fi
PRERM
chmod 755 "$root/DEBIAN/postinst" "$root/DEBIAN/prerm"

out="$src/dist/xorez-hint_${version}_${architecture}.deb"
dpkg-deb --root-owner-group --build "$root" "$out" >/dev/null
echo "$out"

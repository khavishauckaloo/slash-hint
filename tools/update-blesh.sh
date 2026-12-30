#!/usr/bin/env bash
# Build vendor/blesh.tar.gz from the source of ble.sh, which bash needs for grey text.
#
#   bash tools/update-blesh.sh [commit]
#
# The same commit gives the same files, apart from the build date inside. Needs git, make
# and gawk.
set -euo pipefail

src="$(cd "$(dirname "$0")/.." && pwd)"
commit="${1:-152942758f567e51fd17bdc7b3783d27b3c476aa}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

git clone --quiet https://github.com/akinomyoga/ble.sh "$work/source"
git -C "$work/source" checkout --quiet "$commit"
git -C "$work/source" submodule --quiet update --init
make -C "$work/source" install INSDIR="$work/blesh" INSDIR_DOC="$work/doc" >/dev/null

# Its own tests and the folders it only uses when it cannot write to your home folder.
rm -rf "$work"/blesh/{cache.d,run} "$work"/blesh/lib/{test-*,benchmark.ksh}
chmod -R u=rwX,go=rX "$work/blesh"
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime=@0 \
    -C "$work" -cf - blesh | gzip -9n > "$src/vendor/blesh.tar.gz"
cp "$work/source/LICENSE.md" "$src/vendor/blesh-LICENSE.md"
echo "vendor/blesh.tar.gz is ble.sh $(git -C "$work/source" describe --tags --always)"

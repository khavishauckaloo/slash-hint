#!/usr/bin/env bash
# Remove what install.sh installed and what "slash-hint setup" added to your shells.
# What was learned is kept, unless you add --purge.
set -euo pipefail

run="${XDG_DATA_HOME:-$HOME/.local/share}/slash-hint/app/bin/slash-hint"
if [ ! -x "$run" ]; then
    echo "Slash Hint is not installed for this user."
    exit 1
fi
exec "$run" uninstall --yes "$@"

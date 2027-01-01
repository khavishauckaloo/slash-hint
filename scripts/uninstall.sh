#!/usr/bin/env bash
# Remove what install.sh installed and what "xorez-hint setup" added to your shells.
# What was learned is kept, unless you add --purge.
set -euo pipefail

run="${XDG_DATA_HOME:-$HOME/.local/share}/xorez-hint/app/bin/xorez-hint"
if [ ! -x "$run" ]; then
    echo "Xorez Hint is not installed for this user."
    exit 1
fi
exec "$run" uninstall --yes "$@"

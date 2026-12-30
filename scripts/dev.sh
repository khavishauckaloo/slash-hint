#!/usr/bin/env bash
# Build and run from the source tree without installing, for example:
#
#   bash scripts/dev.sh doctor
set -euo pipefail

src="$(cd "$(dirname "$0")/.." && pwd)"
bash "$src/scripts/build.sh" "$src/target/dev"
exec "$src/target/dev/bin/slash-hint" "$@"

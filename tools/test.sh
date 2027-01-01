#!/usr/bin/env bash
# Run the tests with temporary home folders and daemons of their own.
#
#   bash tools/test.sh                all tests, in each shell you have
#   bash tools/test.sh <words>        only the tests with one of these words in the name
#   bash tools/test.sh --quick        without the real shells and the window
#   bash tools/test.sh --speed        how fast it is, measured with the finished program
#   bash tools/test.sh --coverage     also measure coverage, which must be 100%
set -euo pipefail
cd "$(dirname "$0")/.."
export LANG=C.UTF-8

screen=()
if command -v xvfb-run >/dev/null; then
    screen=(xvfb-run -a -s "-screen 0 1280x800x24")
fi

case "${1:-}" in
    --quick)
        cargo build
        cargo test --test tests -- --skip shells:: --skip window::
        exit ;;
    --speed)
        cargo build --release
        cargo test --release --test tests -- speed:: --nocapture --test-threads=1 | grep ' ms,'
        exit ;;
    --coverage)
        shift
        # Twice would make the coverage tool start itself for ever.
        if [ -z "${CARGO_LLVM_COV:-}" ]; then
            # shellcheck source=/dev/null
            source <(cargo llvm-cov show-env --sh)
        fi
        # Threads that count the same line at once would otherwise lose counts, and a
        # line that ran can then be reported as one that did not.
        export RUSTFLAGS="${RUSTFLAGS:-} -Cllvm-args=-instrprof-atomic-counter-update-all"
        cargo llvm-cov clean --workspace ;;
    -*)
        sed -n '2,8s/^# \{0,1\}//p' "$0"
        exit 2 ;;
esac

# The tests start the finished programs, the window too, so those are built first.
if pkg-config --exists gtk4 libadwaita-1 2>/dev/null; then
    cargo build --workspace
else
    echo "The GTK headers are missing, so the window is not tested. To add them:"
    echo "  sudo apt install libgtk-4-dev libadwaita-1-dev"
    cargo build
fi
if [ ${#screen[@]} -eq 0 ]; then
    echo "xvfb-run is missing, so the window is not tested. Run: sudo apt install xvfb xauth"
fi
# Several at a time: they mostly wait for each other's keys.
"${screen[@]}" cargo test --test tests -- --test-threads="${THREADS:-4}" "$@"

if [ -n "${CARGO_LLVM_COV:-}" ]; then
    cargo llvm-cov report --fail-uncovered-lines 0 --show-missing-lines
fi

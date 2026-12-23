#!/bin/bash
# The checks of CONVENTIONS.md. `--fast` leaves out the tests of the app.
set -euo pipefail
cd "$(dirname "$0")/.."

case "${1-}" in
  "" | --fast) ;;
  *) echo "usage: scripts/check.sh [--fast]" >&2; exit 2 ;;
esac

step() {
  echo "== $*"
  "$@"
}

step cargo fmt --check
step cargo clippy --locked --all-targets -- -D warnings
if [ "${1-}" = --fast ]; then
  step cargo test --locked --test policy
elif cargo nextest --version >/dev/null 2>&1; then
  step cargo nextest run --locked
else
  step cargo test --locked
fi

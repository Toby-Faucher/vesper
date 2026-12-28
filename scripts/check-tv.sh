#!/usr/bin/env bash
# The TV machine's program (tv/ is its own Cargo workspace): fmt, clippy -D warnings, tests. It uses the desktop app's static
# libvpx and patched crates. The machine itself has its own test, tv/nix/test.nix (docs/tv.md).
# Usage: scripts/check-tv.sh [fmt|clippy|test]...
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root/tv"
"$root/scripts/build-libvpx.sh"
cap() { if [ -n "${VESPER_NO_CAP:-}" ]; then "$@"; else "$root/scripts/capped.sh" "$@"; fi; }
steps=("$@")
[ ${#steps[@]} -eq 0 ] && steps=(fmt clippy test)
for s in "${steps[@]}"; do
  echo "== tv $s"
  case "$s" in
    fmt) cargo fmt --check ;;
    clippy) cap cargo clippy --all-targets --locked -- -D warnings ;;
    test) cap cargo test --locked ;;
    *) echo "unknown step: $s" >&2; exit 2 ;;
  esac
done
echo "TV CHECKS PASSED"

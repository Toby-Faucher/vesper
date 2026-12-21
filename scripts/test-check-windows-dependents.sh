#!/usr/bin/env bash
# Tests scripts/check-windows-dependents.sh on dumpbin-shaped text. Run: scripts/test-check-windows-dependents.sh
set -u
here=$(cd "$(dirname "$0")" && pwd)
fails=0
ok() { echo "ok   $1"; }
bad() { echo "FAIL $1"; fails=$((fails + 1)); }
# expect <pass|fail> <name> <dll>...: a dumpbin listing of those DLLs
expect() {
  want=$1 name=$2; shift 2
  listing=$'Dump of file Vesper.exe\r\n\r\nFile Type: EXECUTABLE IMAGE\r\n\r\n  Image has the following dependencies:\r\n\r\n'
  for d in "$@"; do listing+="    $d"$'\r\n'; done
  listing+=$'\r\n  Summary\r\n\r\n        1000 .data\r\n'
  out=$(printf '%s' "$listing" | "$here/check-windows-dependents.sh" 2>&1); rc=$?
  if { [ "$want" = fail ] && [ $rc = 1 ]; } || { [ "$want" = pass ] && [ $rc = 0 ]; }; then ok "$name"; else bad "$name (rc $rc: $out)"; fi
}
expect pass "system DLLs only" KERNEL32.dll USER32.dll d3d11.dll bcrypt.dll WINMM.dll
expect fail "the VC++ runtime" KERNEL32.dll VCRUNTIME140.dll
expect fail "the VC++ runtime, other case" KERNEL32.dll vcruntime140_1.dll
expect fail "msvcp" KERNEL32.dll MSVCP140.dll
expect fail "the universal C runtime" KERNEL32.dll api-ms-win-crt-runtime-l1-1-0.dll
expect fail "ucrtbase" KERNEL32.dll ucrtbase.dll
out=$(printf 'nothing here\n' | "$here/check-windows-dependents.sh" 2>&1); rc=$?
if [ $rc = 2 ]; then ok "no DLLs at all is an error"; else bad "no DLLs at all is an error (rc $rc: $out)"; fi
[ $fails = 0 ] && echo "all ok" || { echo "$fails failed"; exit 1; }

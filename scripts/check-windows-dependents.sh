#!/usr/bin/env bash
# Fails when a Windows exe asks for the Visual C++ runtime or the universal C runtime DLLs, which a clean Windows does
# not have (desktop/.cargo/config.toml links the C runtime in). Reads `dumpbin /dependents` output on stdin and
# prints the DLLs it found. Usage: dumpbin /dependents Vesper.exe | scripts/check-windows-dependents.sh
set -euo pipefail
out=$(cat)
dlls=$(printf '%s\n' "$out" | tr -d '\r' | grep -i -o '^ *[a-z0-9_.-]*\.dll' | tr -d ' ' | sort -u || true)
if [ -z "$dlls" ]; then
  echo "no DLLs found in the dumpbin output:" >&2
  printf '%s\n' "$out" >&2
  exit 2
fi
echo "the exe asks for:"
printf '%s\n' "$dlls" | sed 's/^/  /'
bad=$(printf '%s\n' "$dlls" | grep -i -E '^(vcruntime|msvcp|concrt|vcomp|vccorlib|ucrtbase)|^api-ms-win-crt-' || true)
if [ -n "$bad" ]; then
  echo "these are not on a clean Windows; link the C runtime in:" >&2
  printf '%s\n' "$bad" | sed 's/^/  /' >&2
  exit 1
fi

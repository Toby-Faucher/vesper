#!/usr/bin/env bash
# Fetch Twemoji (jdecked/twemoji, pinned) and put its pictures where the apps read them. Not committed: about 4000 files.
#   web/public/twemoji/<codepoints>.svg   the web app (served as /twemoji/..., copied into dist by Vite)
#   desktop/assets/twemoji/<codepoints>.png   72 px, bundled into the desktop app (with --desktop)
# Graphics: CC-BY 4.0 (LICENSE-GRAPHICS, copied next to them); code: MIT. See THIRD_PARTY.md.
set -euo pipefail
VERSION=17.0.3
SHA256=a0855654b633045ae2337537e77f1bb4361162f7fcd910e613eaab1d6d9c5fca
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WEB="$ROOT/web/public/twemoji"
DESK="$ROOT/desktop/assets/twemoji"
want_desktop=0
[ "${1:-}" = "--desktop" ] && want_desktop=1
if [ -f "$WEB/.version" ] && [ "$(cat "$WEB/.version")" = "$VERSION" ] && { [ "$want_desktop" = 0 ] || [ -f "$DESK/.version" ]; }; then
  echo "twemoji $VERSION already here"
  exit 0
fi
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
curl -fsSL --retry 5 --retry-all-errors -o "$TMP/tw.tgz" "https://github.com/jdecked/twemoji/archive/refs/tags/v$VERSION.tar.gz"
GOT=$(sha256sum "$TMP/tw.tgz" | cut -d' ' -f1)
echo "sha256 $GOT"
if [ "$GOT" != "$SHA256" ]; then
  echo "checksum mismatch (expected $SHA256)" >&2
  exit 1
fi
tar xzf "$TMP/tw.tgz" -C "$TMP" --strip-components=1 "twemoji-$VERSION/assets/svg" "twemoji-$VERSION/assets/72x72" "twemoji-$VERSION/LICENSE-GRAPHICS"
rm -rf "$WEB"
mkdir -p "$WEB"
cp "$TMP"/assets/svg/*.svg "$TMP/LICENSE-GRAPHICS" "$WEB/"
echo "$VERSION" > "$WEB/.version"
echo "web: $(find "$WEB" -name '*.svg' | wc -l) svg in $WEB"
if [ "$want_desktop" = 1 ]; then
  rm -rf "$DESK"
  mkdir -p "$DESK"
  cp "$TMP"/assets/72x72/*.png "$TMP/LICENSE-GRAPHICS" "$DESK/"
  echo "$VERSION" > "$DESK/.version"
  echo "desktop: $(find "$DESK" -name '*.png' | wc -l) png in $DESK"
fi

#!/usr/bin/env bash
# Builds libvpx as a static library for the desktop client's screen share encoder and decoder (vpx-rs), into
# desktop/.libvpx/ (lib/ and include/). desktop/.cargo/config.toml points the desktop build there, so run this once
# before the first desktop build. Static, so the Linux tarball and AppImage do not depend on a distro's libvpx soname.
# The decoder parses other people's video, so VERSION stays the newest release (ADR 0019); desktop/vp8's
# the_pinned_libvpx_is_linked test fails when the library linked is another.
#   Linux: from a pinned source tarball. Needs a C compiler, make, and nasm or yasm; without either it first builds a
#     pinned nasm into desktop/.libvpx/nasm (no root needed).
#   Windows (Git Bash): vcpkg's libvpx port at VERSION (an overlay of the port, with the same tarball checked by
#     SHA512), triplet x64-windows-static (a static library on the static C runtime, /MT, as desktop/.cargo/config.toml
#     asks rustc for: the exe needs no VC++ redistributable). Needs vcpkg
#     (VCPKG_INSTALLATION_ROOT or VCPKG_ROOT; the GitHub runners have it).
# Does nothing when desktop/.libvpx already holds this build. Usage: scripts/build-libvpx.sh
set -euo pipefail
VERSION=1.17.0
SHA256=1020f184046187baa2985dbde38e0691f49c44088bca7a1842b0236c6081dc0a
# The same tarball's SHA512, which vcpkg checks.
SHA512=be98d1b913575e538fefefe657c9944df85118fe2d0558361495a72c75ac6a2251048cb645fca49e60d6941c823a923f31d4ebc4de9b778008c267c42805b339
NASM_VERSION=2.16.03
NASM_SHA256=1412a1c760bbd05db026b6c0d1657affd6631cd0a63cddb6f73cc6d4aa616148
root=$(cd "$(dirname "$0")/.." && pwd)
out="$root/desktop/.libvpx"
want="libvpx $VERSION $(uname -s)"
# Windows builds before the overlay took vcpkg's own version (1.16.0), or linked the dynamic C runtime: build again.
case "$(uname -s)" in MINGW* | MSYS* | CYGWIN*) want="$want overlay static-crt" ;; esac
if [ "$(cat "$out/built" 2>/dev/null)" = "$want" ]; then
  echo "$want already in $out"
  exit 0
fi
rm -rf "$out"
mkdir -p "$out"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
jobs=$(nproc 2>/dev/null || echo 4)

case "$(uname -s)" in
  MINGW* | MSYS* | CYGWIN*)
    vcpkg_root=${VCPKG_INSTALLATION_ROOT:-${VCPKG_ROOT:?set VCPKG_ROOT to a vcpkg checkout}}
    vcpkg_root=$(cygpath -u "$vcpkg_root")
    # vcpkg's own port can lag the release (1.16.0 in November 2026, without 1.17.0's VP8 decoder fixes). An overlay
    # of it builds VERSION instead: the same portfile and patches (they apply to 1.17.0), another tag and SHA512.
    mkdir -p "$tmp/ports"
    cp -r "$vcpkg_root/ports/libvpx" "$tmp/ports/libvpx"
    sed -i -E "s/\"version\": *\"[^\"]*\"/\"version\": \"$VERSION\"/; s/\"port-version\": *[0-9]+/\"port-version\": 0/" \
      "$tmp/ports/libvpx/vcpkg.json"
    sed -i -E "s/^( *SHA512 ).*/\1$SHA512/" "$tmp/ports/libvpx/portfile.cmake"
    if ! grep -q "\"version\": \"$VERSION\"" "$tmp/ports/libvpx/vcpkg.json" ||
      ! grep -q "SHA512 $SHA512" "$tmp/ports/libvpx/portfile.cmake"; then
      echo "could not pin vcpkg's libvpx port to $VERSION" >&2
      exit 1
    fi
    echo "vcpkg libvpx port pinned to $VERSION"
    # A release-only triplet: static libvpx, static CRT (/MT), as rustc links (crt-static).
    mkdir -p "$tmp/triplets"
    cat > "$tmp/triplets/x64-windows-static-release.cmake" <<'EOF'
set(VCPKG_TARGET_ARCHITECTURE x64)
set(VCPKG_CRT_LINKAGE static)
set(VCPKG_LIBRARY_LINKAGE static)
set(VCPKG_BUILD_TYPE release)
EOF
    "$vcpkg_root/vcpkg" install libvpx:x64-windows-static-release \
      --overlay-triplets="$(cygpath -w "$tmp/triplets")" --overlay-ports="$(cygpath -w "$tmp/ports")" \
      --x-install-root="$(cygpath -w "$tmp/installed")"
    inst="$tmp/installed/x64-windows-static-release"
    mkdir -p "$out/lib"
    cp -r "$inst/include" "$out/include"
    # env-libvpx-sys links a static `libvpx.lib` on Windows; vcpkg names it vpx.lib (older ports vpxmd.lib).
    lib=$(ls "$inst"/lib/*vpx*.lib | head -1)
    cp "$lib" "$out/lib/libvpx.lib"
    ;;
  *)
    if ! command -v nasm > /dev/null && ! command -v yasm > /dev/null; then
      echo "== nasm $NASM_VERSION (no nasm or yasm installed)"
      curl -fsSL --retry 5 --retry-all-errors -o "$tmp/nasm.tar.xz" "https://www.nasm.us/pub/nasm/releasebuilds/$NASM_VERSION/nasm-$NASM_VERSION.tar.xz"
      echo "$NASM_SHA256  $tmp/nasm.tar.xz" | sha256sum -c -
      tar -C "$tmp" -xf "$tmp/nasm.tar.xz"
      # gnu17: nasm 2.16.03 predates C23's bool keyword, which GCC 15 and later default to.
      (cd "$tmp/nasm-$NASM_VERSION" && CFLAGS="-O2 -std=gnu17" ./configure --prefix="$out/nasm" > /dev/null &&
        make -j"$jobs" > /dev/null && make install > /dev/null)
      export PATH="$out/nasm/bin:$PATH"
    fi
    echo "== libvpx $VERSION"
    curl -fsSL --retry 5 --retry-all-errors -o "$tmp/libvpx.tar.gz" "https://github.com/webmproject/libvpx/archive/refs/tags/v$VERSION.tar.gz"
    echo "$SHA256  $tmp/libvpx.tar.gz" | sha256sum -c -
    tar -C "$tmp" -xzf "$tmp/libvpx.tar.gz"
    # VP9 stays in: vpx-rs names both codecs. Runtime CPU detection (the default) picks SIMD on the user's machine.
    (cd "$tmp/libvpx-$VERSION" && ./configure --prefix="$out" --enable-static --disable-shared --enable-pic \
      --disable-examples --disable-tools --disable-docs --disable-unit-tests > /dev/null &&
      make -j"$jobs" > /dev/null && make install > /dev/null)
    rm -rf "$out/lib/pkgconfig"
    ;;
esac
echo "$want" > "$out/built"
echo "libvpx $VERSION built into $out"

#!/usr/bin/env bash
# Signs the four desktop builds in <dir> with minisign and writes the updater's manifest beside them:
# vesper-desktop.json (version, release page, and per build its platform, URL, size, SHA-256 and signature) and its
# own signature vesper-desktop.json.minisig. Each signature is checked against the public keys the app is built with
# (package/minisign.pub and package/minisign-backup.pub), so a secret key that matches neither fails here and not on
# people's computers. desktop/src/update.rs reads them.
#
# Usage: desktop/scripts/release-manifest.sh <dir> <version> <secret key file>
# The release workflow runs it with the DESKTOP_MINISIGN_KEY secret, which holds the release key or the backup key
# (docs/release-keys.md). Needs minisign and jq.
set -euo pipefail

dir=$1
version=$2
key=$3
pkg="$(cd "$(dirname "$0")/.." && pwd)/package"
repo=${GITHUB_REPOSITORY:-Toby-Faucher/vesper}
base="https://github.com/$repo/releases/download/v$version"

# x.y.z, or a release candidate x.y.z-rc.N. The app never offers a candidate (update.rs reads only x.y.z), and GitHub's
# latest release skips a prerelease, so a candidate's files reach only people who download them by hand.
if ! [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-rc\.[0-9]+)?$ ]]; then
  echo "not a plain version: $version" >&2
  exit 1
fi

# The file's signature matches one of the keys the app trusts.
trusted() {
  minisign -V -q -p "$pkg/minisign.pub" -m "$1" 2>/dev/null || minisign -V -q -p "$pkg/minisign-backup.pub" -m "$1"
}

cd "$dir"
assets='[]'
for pair in \
  windows-x64=vesper-desktop-windows-x64.zip \
  windows-x64-setup=vesper-desktop-windows-x64-setup.exe \
  linux-x64=vesper-desktop-linux-x64.tar.gz \
  linux-x64-appimage=vesper-desktop-linux-x64.AppImage; do
  platform=${pair%%=*}
  name=${pair#*=}
  [ -f "$name" ] || { echo "missing $name" >&2; exit 1; }
  minisign -S -s "$key" -m "$name" -t "vesper-desktop $version $name" >/dev/null
  trusted "$name"
  assets=$(jq -c \
    --arg platform "$platform" --arg name "$name" --arg url "$base/$name" \
    --argjson size "$(wc -c < "$name")" --arg sha256 "$(sha256sum "$name" | cut -d' ' -f1)" \
    --rawfile signature "$name.minisig" \
    '. + [{platform: $platform, name: $name, url: $url, size: $size, sha256: $sha256, signature: $signature}]' \
    <<<"$assets")
done

jq -n --arg version "$version" --arg notes "https://github.com/$repo/releases/tag/v$version" --argjson assets "$assets" \
  '{version: $version, notes: $notes, assets: $assets}' > vesper-desktop.json
minisign -S -s "$key" -m vesper-desktop.json -t "vesper-desktop $version manifest" >/dev/null
trusted vesper-desktop.json
echo "signed $(jq '.assets | length' vesper-desktop.json) builds and vesper-desktop.json for v$version"

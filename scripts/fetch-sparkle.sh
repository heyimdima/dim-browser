#!/bin/sh
# Download the Sparkle updater framework (pinned version and checksum) into
# vendor/Sparkle. Run once; scripts/bundle.sh --release calls it if needed.
set -e
cd "$(dirname "$0")/.."
VERSION=2.11.0
SHA256=34940e60a4f8a0b1c3bcbb8a6ecc15a0708b55d0b667e9a3bfc732df354bb89e
DEST=vendor/Sparkle
[ -f "$DEST/.version" ] && [ "$(cat "$DEST/.version")" = "$VERSION" ] && exit 0
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
curl -fsSL -o "$TMP/sparkle.tar.xz" "https://github.com/sparkle-project/Sparkle/releases/download/$VERSION/Sparkle-$VERSION.tar.xz"
GOT=$(shasum -a 256 "$TMP/sparkle.tar.xz" | cut -d' ' -f1)
if [ "$GOT" != "$SHA256" ]; then
  echo "Sparkle $VERSION checksum mismatch: got $GOT"; exit 1
fi
rm -rf "$DEST"; mkdir -p "$DEST"
tar -xJf "$TMP/sparkle.tar.xz" -C "$DEST"
echo "$VERSION" > "$DEST/.version"
echo "Sparkle $VERSION in $DEST"

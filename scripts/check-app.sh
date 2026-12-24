#!/bin/bash
# A last look at a finished release: the app in the disk image, as people get
# it. Is it signed and notarized, does it start on Apple silicon and (through
# Rosetta) on Intel, load a page, paint ink, and have its updater? Some 15
# seconds; the thorough checks are scripts/test.sh.
#
#   scripts/check-app.sh [Dim.dmg]
#
# The app has the same identity as your own Dim, so its profile is a throwaway
# one that keeps nothing.
cd "$(dirname "$0")/.." || exit 1
DMG=${1:-target/dist/Dim.dmg}
CTL=target/universal/dimctl
WANT=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
TMP=$(mktemp -d "${TMPDIR:-/tmp}/dim-app.XXXXXX"); PID=; BAD=0
cleanup() {
  [ -n "$PID" ] && kill "$PID" 2>/dev/null && wait "$PID" 2>/dev/null
  hdiutil detach -quiet "$TMP/dmg" 2>/dev/null || hdiutil detach -quiet -force "$TMP/dmg" 2>/dev/null
  # (Not into the disk image, should it still be there.)
  rm -rf "$TMP/arm64" "$TMP/x86_64" "$TMP/page.html"; rmdir "$TMP/dmg" "$TMP" 2>/dev/null
}
trap cleanup EXIT
check() { if [ "$2" = "$3" ]; then echo "  ok    $1"; else BAD=1; printf '  FAIL  %s\n        expected: %s\n        actual:   %s\n' "$1" "$2" "$3"; fi; }
# get '<python expression>' <verb…>: with s = what Dim answers
get() { local what="$1"; shift; "$CTL" "$@" 2>/dev/null | python3 -c "import json,sys; s=json.load(sys.stdin); print($what)" 2>/dev/null; }

mkdir "$TMP/dmg"
hdiutil attach -quiet -nobrowse -readonly -mountpoint "$TMP/dmg" "$DMG" || { echo "  FAIL  $DMG does not open"; exit 1; }
APP="$TMP/dmg/Dim.app"
check "version" "$WANT" "$(plutil -extract CFBundleShortVersionString raw "$APP/Contents/Info.plist")"
check "the signature holds" yes "$(codesign --verify --deep --strict "$APP" 2>/dev/null && echo yes)"
check "macOS lets it run, as notarized" "source=Notarized Developer ID" "$(spctl -a -vv "$APP" 2>&1 | grep '^source=')"
check "the ticket is on the disk image" yes "$(xcrun stapler validate -q "$DMG" >/dev/null 2>&1 && echo yes)"

echo '<!doctype html><title>shipped</title><h1>Hello</h1>' > "$TMP/page.html"
# Sparkle keeps this one setting for every Dim on the Mac: leave it as it is.
AUTO=true; [ "$(defaults read com.dimbrowser.dim SUEnableAutomaticChecks 2>/dev/null)" = 0 ] && AUTO=false
# (In tests the updater is off unless asked for.)
export DIM_TEST=1 DIM_TEST_UPDATER=1 DIM_EPHEMERAL=1 DIM_TEST_PERMISSION=deny
ARCHS="arm64 x86_64"; [ "$(uname -m)" = x86_64 ] && ARCHS=x86_64
for arch in $ARCHS; do
  # Running the Intel half makes macOS 27 say that Dim "includes a component that
  # will not open in macOS 28". It means this run: people get the half for their Mac.
  if [ $arch = x86_64 ] && [ "$(uname -m)" = arm64 ] && [ "$(sw_vers -productVersion | cut -d. -f1)" -ge 28 ]; then
    echo "  SKIP  x86_64: this macOS has no Rosetta, so try the Intel half on an Intel Mac"; continue
  fi
  if ! arch "-$arch" /usr/bin/true 2>/dev/null; then
    BAD=1; echo "  FAIL  cannot try $arch: install Rosetta with softwareupdate --install-rosetta"; continue
  fi
  export DIM_DATA_DIR="$TMP/$arch" DIM_DOWNLOAD_DIR="$TMP/$arch/downloads"; mkdir -p "$DIM_DOWNLOAD_DIR"
  echo "{\"onboarded\":true,\"check_for_updates\":$AUTO}" > "$DIM_DATA_DIR/config.json"
  arch "-$arch" "$APP/Contents/MacOS/dim" > "$DIM_DATA_DIR/dim.log" 2>&1 & PID=$!
  n=200; until "$CTL" state >/dev/null 2>&1 || [ $n = 0 ] || ! kill -0 "$PID" 2>/dev/null; do sleep 0.1; n=$((n-1)); done
  if ! kill -0 "$PID" 2>/dev/null; then
    BAD=1; echo "  FAIL  $arch: does not start"; tail -5 "$DIM_DATA_DIR/dim.log"; PID=; continue
  fi
  check "$arch: starts, with its updater" True "$(get "s['ok'] and bool(s['updater'])" state)"
  "$CTL" open "file://$TMP/page.html" >/dev/null 2>&1
  n=100; until [ "$(get "s['value']" eval document.title)" = shipped ] || [ $n = 0 ]; do sleep 0.1; n=$((n-1)); done
  check "$arch: loads a page" shipped "$(get "s['value']" eval document.title)"
  WAS=$(get "s['id']" ink); "$CTL" ink open >/dev/null 2>&1; "$CTL" ink drop 400 300 >/dev/null 2>&1
  check "$arch: paints ink" "True True" "$(get "s['shown'], s['id'] != $WAS" ink close | tr -d '(),')"
  check "$arch: everything is in its place" "[]" "$(get "s['faults']" check)"
  [ $BAD = 1 ] && tail -5 "$DIM_DATA_DIR/dim.log"
  kill "$PID"; wait "$PID" 2>/dev/null; PID=
done
exit $BAD

#!/bin/sh
# Build the app bundle.
#
#   scripts/bundle.sh              target/Dim.app for local use (ad-hoc signed)
#   scripts/bundle.sh --release    target/dist/Dim.app + Dim.dmg (universal:
#                                  Apple silicon and Intel), signed with your Developer ID
#                            (hardened runtime), notarized and stapled.
#                            Needs the notary profile from:
#                              xcrun notarytool store-credentials dim-notary
#   scripts/bundle.sh --release --no-notarize    sign and package only
#
# A release bundles the Sparkle updater. While Apple notarizes it, every check
# runs on the program that ships (scripts/test.sh), and then the finished app
# is tried on both kinds of Mac (scripts/check-app.sh). Only if all is well is
# the signed update entry written to site/appcast.xml. Publish in this order:
#   1. create the GitHub release v<version> with target/dist/Dim.dmg
#   2. push site/appcast.xml to main (that is what installed copies read)
# Optional: --notes FILE  HTML shown in the update window.
set -e
cd "$(dirname "$0")/.."
RELEASE=; NOTARIZE=1; NOTES=
while [ $# -gt 0 ]; do
  case "$1" in
    --release) RELEASE=1 ;;
    --no-notarize) NOTARIZE= ;;
    --notes) NOTES="$2"; shift ;;
    *) echo "unknown option: $1"; exit 2 ;;
  esac
  shift
done
FEED="${DIM_FEED_URL:-https://dimbrowser.com/appcast.xml}"
# Public half of the update-signing key (the private half is in the
# releaser's keychain; see vendor/Sparkle/bin/generate_keys).
ED_KEY="UBy2J48q8VSaJpUklS1TeBM1k5GmqzKN0MYSI3ssYmg="
if [ -n "$RELEASE" ]; then
  # A release runs on Apple silicon and Intel Macs: build both and join them.
  rustup target add aarch64-apple-darwin x86_64-apple-darwin >/dev/null 2>&1 || true
  cargo build --release --target aarch64-apple-darwin
  cargo build --release --target x86_64-apple-darwin
  mkdir -p target/universal
  for b in dim dimctl; do
    lipo -create -output "target/universal/$b" "target/aarch64-apple-darwin/release/$b" "target/x86_64-apple-darwin/release/$b"
  done
  if [ -n "$NOTARIZE" ]; then
    # (Not the packed app: it would share its data with your own Dim.)
    mkdir -p target/test-logs
    E2E_DIR=target/universal scripts/test.sh > target/test-logs/all.log 2>&1 & TESTS=$!
  fi
  BIN=target/universal/dim
else
  cargo build --release
  BIN=target/release/dim
fi
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
# DIM_BUILD_VERSION labels a build with another version (updater testing).
VERSION="${DIM_BUILD_VERSION:-$VERSION}"
SPARKLE=
if [ -n "$RELEASE" ]; then
  scripts/fetch-sparkle.sh
  SPARKLE="  <key>SUFeedURL</key><string>$FEED</string>
  <key>SUPublicEDKey</key><string>$ED_KEY</string>
  <key>SUEnableAutomaticChecks</key><true/>"
fi
NAME="Dim"; DISPLAY="Dim"; ID=com.dimbrowser.dim
if [ -n "$RELEASE" ]; then OUT=target/dist; else OUT=target; fi
mkdir -p "$OUT"
APP="$OUT/$NAME.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/dim"
cp resources/mac/dim.icns "$APP/Contents/Resources/dim.icns"
# The licence of the typeface in the welcome tour.
cp resources/fonts/OFL-Hedvig-Letters-Serif.txt "$APP/Contents/Resources/"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Dim</string>
  <key>CFBundleDisplayName</key><string>$DISPLAY</string>
  <key>CFBundleIdentifier</key><string>$ID</string>
  <key>CFBundleExecutable</key><string>dim</string>
  <key>CFBundleIconFile</key><string>dim</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>15.4</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.productivity</string>
  <key>CFBundleURLTypes</key>
  <array><dict>
    <key>CFBundleURLName</key><string>Web site URL</string>
    <key>CFBundleTypeRole</key><string>Viewer</string>
    <key>CFBundleURLSchemes</key><array><string>http</string><string>https</string></array>
  </dict></array>
  <key>CFBundleDocumentTypes</key>
  <array><dict>
    <key>CFBundleTypeName</key><string>HTML document</string>
    <key>CFBundleTypeRole</key><string>Viewer</string>
    <key>LSItemContentTypes</key><array><string>public.html</string><string>public.xhtml</string></array>
  </dict></array>
$SPARKLE
  <key>NSHighResolutionCapable</key><true/>
  <key>NSAppTransportSecurity</key>
  <dict><key>NSAllowsArbitraryLoads</key><true/></dict>
  <key>NSCameraUsageDescription</key><string>A website wants to use your camera.</string>
  <key>NSMicrophoneUsageDescription</key><string>A website wants to use your microphone.</string>
  <key>NSLocationUsageDescription</key><string>A website wants to know your location.</string>
</dict>
</plist>
PLIST

if [ -z "$RELEASE" ]; then
  codesign --force --sign - "$APP" >/dev/null 2>&1
  du -sh "$APP" | cut -f1
  echo "$APP"
  exit 0
fi

IDENTITY=$(security find-identity -v -p codesigning | sed -n 's/.*"\(Developer ID Application: [^"]*\)".*/\1/p' | head -1)
[ -n "$IDENTITY" ] || { echo "No Developer ID Application certificate in the keychain."; exit 1; }
echo "signing as: ${IDENTITY%% (*}"
# The updater, signed inside-out with the same identity.
mkdir -p "$APP/Contents/Frameworks"
ditto vendor/Sparkle/Sparkle.framework "$APP/Contents/Frameworks/Sparkle.framework"
FW="$APP/Contents/Frameworks/Sparkle.framework"
sign() { codesign --force --options runtime --timestamp --sign "$IDENTITY" "$@"; }
sign "$FW/Versions/B/XPCServices/Installer.xpc"
sign --preserve-metadata=entitlements "$FW/Versions/B/XPCServices/Downloader.xpc"
sign "$FW/Versions/B/Autoupdate"
sign "$FW/Versions/B/Updater.app"
sign "$FW"
codesign --force --options runtime --timestamp --entitlements resources/mac/entitlements.plist --sign "$IDENTITY" "$APP"
codesign --verify --strict --verbose=2 "$APP"

DMG="$OUT/Dim.dmg"
STAGE="$OUT/dmg"
rm -rf "$STAGE" "$DMG"
mkdir -p "$STAGE"
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
hdiutil create -quiet -volname "Dim" -srcfolder "$STAGE" -format UDZO "$DMG"
rm -rf "$STAGE"
codesign --force --timestamp --sign "$IDENTITY" "$DMG"

if [ -n "$NOTARIZE" ]; then
  xcrun notarytool submit "$DMG" --keychain-profile dim-notary --wait
  xcrun stapler staple "$DMG"
  xcrun stapler staple "$APP"
  echo "checks on what ships:"
  if wait "$TESTS"; then cat target/test-logs/all.log; else cat target/test-logs/all.log; echo "NOT ready: checks failed, site/appcast.xml is unchanged"; exit 1; fi
  scripts/check-app.sh "$DMG" || { echo "NOT ready: the finished app failed, site/appcast.xml is unchanged"; exit 1; }
  # The update entry installed copies will read. Signed after stapling,
  # since stapling changes the file.
  SIG=$(vendor/Sparkle/bin/sign_update "$DMG")
  BODY="<p>Dim $VERSION</p>"
  [ -n "$NOTES" ] && BODY=$(cat "$NOTES")
  cat > site/appcast.xml <<XML
<?xml version="1.0" encoding="utf-8"?>
<rss version="2.0" xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
  <channel>
    <title>Dim</title>
    <link>https://dimbrowser.com/</link>
    <item>
      <title>Dim $VERSION</title>
      <pubDate>$(LC_ALL=C date -u "+%a, %d %b %Y %H:%M:%S +0000")</pubDate>
      <sparkle:version>$VERSION</sparkle:version>
      <sparkle:shortVersionString>$VERSION</sparkle:shortVersionString>
      <sparkle:minimumSystemVersion>15.4</sparkle:minimumSystemVersion>
      <description><![CDATA[$BODY]]></description>
      <enclosure url="https://github.com/heyimdima/dim-browser/releases/download/v$VERSION/Dim.dmg" $SIG type="application/octet-stream"/>
    </item>
  </channel>
</rss>
XML
  echo "wrote site/appcast.xml for $VERSION"
fi
du -sh "$DMG" | cut -f1
echo "$DMG"

#!/bin/sh
# Build the app bundle.
#
#   ./bundle.sh              "Dim WebKit.app" for local use (ad-hoc signed)
#   ./bundle.sh --release    Dim.app + Dim.dmg, signed with your Developer ID
#                            (hardened runtime), notarized and stapled.
#                            Needs the notary profile from:
#                              xcrun notarytool store-credentials dim-notary
#   ./bundle.sh --release --no-notarize    sign and package only
set -e
cd "$(dirname "$0")"
RELEASE=; NOTARIZE=1
for a in "$@"; do
  case "$a" in
    --release) RELEASE=1 ;;
    --no-notarize) NOTARIZE= ;;
    *) echo "unknown option: $a"; exit 2 ;;
  esac
done
cargo build --release
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
if [ -n "$RELEASE" ]; then
  OUT=target/dist; NAME="Dim"; DISPLAY="Dim"; ID=com.dimbrowser.dim
else
  OUT=target; NAME="Dim WebKit"; DISPLAY="Dim WebKit"; ID=com.dimbrowser.dim.webkit
fi
APP="$OUT/$NAME.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/dimw "$APP/Contents/MacOS/dimw"
cp ../resources/mac/dim.icns "$APP/Contents/Resources/dim.icns"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Dim</string>
  <key>CFBundleDisplayName</key><string>$DISPLAY</string>
  <key>CFBundleIdentifier</key><string>$ID</string>
  <key>CFBundleExecutable</key><string>dimw</string>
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
codesign --force --options runtime --timestamp --entitlements entitlements.plist --sign "$IDENTITY" "$APP"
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
fi
du -sh "$DMG" | cut -f1
echo "$DMG"

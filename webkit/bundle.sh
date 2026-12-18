#!/bin/sh
# Build "Dim WebKit.app" (the WebKit prototype) into webkit/target/.
set -e
cd "$(dirname "$0")"
cargo build --release
APP="target/Dim WebKit.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/dimw "$APP/Contents/MacOS/dimw"
cp ../resources/mac/dim.icns "$APP/Contents/Resources/dim.icns"
cat > "$APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Dim</string>
  <key>CFBundleDisplayName</key><string>Dim WebKit</string>
  <key>CFBundleIdentifier</key><string>com.dimbrowser.dim.webkit</string>
  <key>CFBundleExecutable</key><string>dimw</string>
  <key>CFBundleIconFile</key><string>dim</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.1.0</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSAppTransportSecurity</key>
  <dict><key>NSAllowsArbitraryLoads</key><true/></dict>
  <key>NSCameraUsageDescription</key><string>A website wants to use your camera.</string>
  <key>NSMicrophoneUsageDescription</key><string>A website wants to use your microphone.</string>
  <key>NSLocationUsageDescription</key><string>A website wants to know your location.</string>
</dict>
</plist>
PLIST
codesign --force --sign - "$APP" >/dev/null 2>&1
du -sh "$APP" | cut -f1
echo "$APP"

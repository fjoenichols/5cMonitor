#!/bin/sh
# Puts the Mac app and its licences in dist/5cMonitor-<version>-mac-arm64.zip, with a SHA-256 checksum
# beside it. Usage: scripts/package.sh <built program> <version, such as v0.1.0>
set -eu
program=$1
version=$2

app="dist/5cMonitor.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$program" "$app/Contents/MacOS/5cMonitor"
cp LICENSE THIRD-PARTY-NOTICES.txt "$app/Contents/Resources/"

icons=$(mktemp -d)/icon.iconset
mkdir "$icons"
for size in 16 32 128 256; do
  sips -s format png -z $size $size assets/icon.ico --out "$icons/icon_${size}x${size}.png" >/dev/null
done
cp "$icons/icon_32x32.png" "$icons/icon_16x16@2x.png"
cp "$icons/icon_256x256.png" "$icons/icon_128x128@2x.png"
iconutil -c icns "$icons" -o "$app/Contents/Resources/icon.icns"
rm -r "$(dirname "$icons")"

# LSUIElement keeps it out of the Dock. The web check may be pointed at plain http addresses, which
# macOS otherwise refuses.
cat > "$app/Contents/Info.plist" <<END
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>io.github.fjoenichols.5cMonitor</string>
  <key>CFBundleName</key><string>5cMonitor</string>
  <key>CFBundleExecutable</key><string>5cMonitor</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${version#v}</string>
  <key>CFBundleVersion</key><string>${version#v}</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>LSUIElement</key><true/>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSAppTransportSecurity</key><dict><key>NSAllowsArbitraryLoads</key><true/></dict>
  <key>NSLocalNetworkUsageDescription</key>
  <string>5cMonitor pings your router, so that it can tell whether the router or the internet is out of reach.</string>
</dict>
</plist>
END
plutil -lint -s "$app/Contents/Info.plist"

# Not Apple's Developer ID, but Apple silicon runs nothing without some signature.
codesign --force --sign - "$app"
codesign --verify --strict "$app"

zip="5cMonitor-$version-mac-arm64.zip"
cd dist
ditto -c -k --keepParent 5cMonitor.app "$zip"
shasum -a 256 "$zip" > "$zip.sha256"

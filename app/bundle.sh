#!/bin/sh
# Build wrat as a macOS app: app/target/bundle/Wrat.app
#
# A bundle is what gives wrat its own identity to macOS: its own microphone
# prompt, its own row under Accessibility, and no Dock icon (LSUIElement), so
# it lives in the menu bar. Unbundled, every permission belongs to whatever
# terminal started it.
#
#   ./bundle.sh            build
#   ./bundle.sh --install  build, then copy to ~/Applications (replaces the
#                          terminal launcher `wrat app install` put there)
set -eu
cd "$(dirname "$0")"

cargo build --release
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
APP=target/bundle/Wrat.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/wrat-app "$APP/Contents/MacOS/wrat-app"
"$APP/Contents/MacOS/wrat-app" --write-icon "$APP/Contents/Resources/AppIcon.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Wrat</string>
    <key>CFBundleDisplayName</key><string>Wrat</string>
    <key>CFBundleIdentifier</key><string>dev.wrat.desk</string>
    <key>CFBundleVersion</key><string>$VERSION</string>
    <key>CFBundleShortVersionString</key><string>$VERSION</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleExecutable</key><string>wrat-app</string>
    <key>CFBundleIconFile</key><string>AppIcon</string>
    <key>LSMinimumSystemVersion</key><string>12.0</string>
    <key>LSUIElement</key><true/>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSMicrophoneUsageDescription</key><string>wrat listens to your microphone only while you dictate, to turn what you say into text.</string>
    <key>NSAudioCaptureUsageDescription</key><string>wrat records what your Mac is playing when you ask it to transcribe system audio.</string>
</dict>
</plist>
PLIST

# Ad-hoc signature: enough for macOS to remember the permissions you grant
# between launches of this build. (A rebuild is a new identity; macOS will ask
# again. A Developer ID signature would make grants survive updates.)
codesign --force --sign - "$APP" >/dev/null 2>&1 || echo "note: could not sign the bundle; macOS may ask for permissions on every launch"

echo "built $APP ($(du -sh "$APP" | cut -f1))"
if [ "${1:-}" = "--install" ]; then
    mkdir -p "$HOME/Applications"
    rm -rf "$HOME/Applications/Wrat.app"
    cp -R "$APP" "$HOME/Applications/Wrat.app"
    echo "installed to ~/Applications/Wrat.app: open it from Spotlight"
fi

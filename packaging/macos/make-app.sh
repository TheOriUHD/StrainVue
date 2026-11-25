#!/bin/sh
# Build StrainVue.app (desktop app + `sv` CLI) into dist/.
# Usage: packaging/macos/make-app.sh   (run from the repository root)
set -eu
cargo build --release -p sv-app -p sv-cli
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
APP=dist/StrainVue.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/strainvue "$APP/Contents/MacOS/StrainVue"
cp target/release/sv "$APP/Contents/MacOS/sv"
mkdir -p "$APP/Contents/Resources/examples"
cp examples/*.svs.toml examples/*.step "$APP/Contents/Resources/examples/"
# Bundle gmsh next to the binaries if available (separate GPL program, see PLAN.md §2.2).
if command -v gmsh >/dev/null 2>&1; then
  echo "note: using system gmsh at runtime ($(command -v gmsh)); bundling it is a release-time step"
fi
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>StrainVue</string>
  <key>CFBundleDisplayName</key><string>StrainVue</string>
  <key>CFBundleIdentifier</key><string>org.strainvue.StrainVue</string>
  <key>CFBundleVersion</key><string>${VERSION}</string>
  <key>CFBundleShortVersionString</key><string>${VERSION}</string>
  <key>CFBundleExecutable</key><string>StrainVue</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeName</key><string>CAD part</string>
      <key>CFBundleTypeRole</key><string>Viewer</string>
      <key>CFBundleTypeExtensions</key><array><string>step</string><string>stp</string><string>stl</string><string>iges</string><string>igs</string><string>brep</string><string>msh</string><string>toml</string></array>
    </dict>
  </array>
</dict>
</plist>
PLIST
echo "built $APP"

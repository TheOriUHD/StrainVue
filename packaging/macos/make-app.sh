#!/bin/sh
# Build StrainVue.app: the desktop app, the `sv` CLI, Gmsh and the examples in one bundle
# that runs on a Mac with nothing else installed. Also writes a .dmg and a .zip.
# Usage (from the repository root):  packaging/macos/make-app.sh
#   OUT=<folder>   where to put StrainVue.app, the .dmg and the .zip (default: dist)
# Gmsh (GPL, see gmsh-LICENSE.txt in the bundle) is downloaded once into build/gmsh-macos.
set -eu
GMSH_VERSION=4.15.2
OUT=${OUT:-dist}
cargo build --release -p sv-app -p sv-cli
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
APP="$OUT/StrainVue.app"

# Gmsh for Apple silicon: the program and the library it loads from ../lib.
GMSH_DIR=build/gmsh-macos/gmsh-$GMSH_VERSION-MacOSARM-sdk
if [ ! -x "$GMSH_DIR/bin/gmsh" ]; then
  mkdir -p build/gmsh-macos
  curl -fsSL "https://gmsh.info/bin/macOS/gmsh-$GMSH_VERSION-MacOSARM-sdk.tgz" | tar xz -C build/gmsh-macos
fi

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources/examples" "$APP/Contents/Resources/gmsh/bin" "$APP/Contents/Resources/gmsh/lib"
cp target/release/strainvue "$APP/Contents/MacOS/StrainVue"
cp target/release/sv "$APP/Contents/MacOS/sv"
cp examples/*.svs.toml examples/*.step "$APP/Contents/Resources/examples/"
cp packaging/icons/StrainVue.icns "$APP/Contents/Resources/StrainVue.icns"
cp "$GMSH_DIR/bin/gmsh" "$APP/Contents/Resources/gmsh/bin/gmsh"
cp "$GMSH_DIR/lib/libgmsh.$GMSH_VERSION.dylib" "$APP/Contents/Resources/gmsh/lib/libgmsh.4.15.dylib"
cp "$GMSH_DIR/README.txt" "$APP/Contents/Resources/gmsh/README.txt"
curl -fsSL "https://gitlab.onelab.info/gmsh/gmsh/-/raw/gmsh_4_15_2/LICENSE.txt" -o "$APP/Contents/Resources/gmsh/LICENSE.txt" 2>/dev/null \
  || cp LICENSE "$APP/Contents/Resources/gmsh/LICENSE.txt"
cp LICENSE "$APP/Contents/Resources/LICENSE.txt"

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
  <key>CFBundleIconFile</key><string>StrainVue</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>UTExportedTypeDeclarations</key>
  <array>
    <dict>
      <key>UTTypeIdentifier</key><string>org.strainvue.project</string>
      <key>UTTypeDescription</key><string>StrainVue project</string>
      <key>UTTypeConformsTo</key><array><string>public.data</string><string>public.content</string></array>
      <key>UTTypeIconFile</key><string>StrainVue</string>
      <key>UTTypeTagSpecification</key>
      <dict><key>public.filename-extension</key><array><string>strainvue</string><string>strainview</string></array></dict>
    </dict>
  </array>
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeName</key><string>StrainVue project</string>
      <key>CFBundleTypeRole</key><string>Editor</string>
      <key>LSHandlerRank</key><string>Owner</string>
      <key>LSItemContentTypes</key><array><string>org.strainvue.project</string></array>
    </dict>
    <dict>
      <key>CFBundleTypeName</key><string>CAD part</string>
      <key>CFBundleTypeRole</key><string>Viewer</string>
      <key>CFBundleTypeExtensions</key><array><string>step</string><string>stp</string><string>stl</string><string>iges</string><string>igs</string><string>brep</string><string>msh</string><string>toml</string></array>
    </dict>
  </array>
</dict>
</plist>
PLIST

# Sign everything inside out (ad hoc: Apple silicon only runs signed code).
codesign --force --sign - "$APP/Contents/Resources/gmsh/lib/libgmsh.4.15.dylib"
codesign --force --sign - "$APP/Contents/Resources/gmsh/bin/gmsh"
codesign --force --sign - "$APP/Contents/MacOS/sv"
codesign --force --sign - "$APP"

# The downloads: a disk image (drag to Applications) and a zip.
DMG_DIR=$(mktemp -d)
cp -R "$APP" "$DMG_DIR/"
ln -s /Applications "$DMG_DIR/Applications"
rm -f "$OUT/StrainVue-$VERSION-macOS.dmg" "$OUT/StrainVue-$VERSION-macOS.zip"
hdiutil create -quiet -volname StrainVue -srcfolder "$DMG_DIR" -ov -format UDZO "$OUT/StrainVue-$VERSION-macOS.dmg"
rm -rf "$DMG_DIR"
ditto -c -k --keepParent "$APP" "$OUT/StrainVue-$VERSION-macOS.zip"

# Tell Launch Services about the new build (file types, icon) right away.
LSREG=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
[ -x "$LSREG" ] && "$LSREG" -f "$APP" || true
echo "built $APP, $OUT/StrainVue-$VERSION-macOS.dmg and .zip"

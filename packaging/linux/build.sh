#!/bin/sh
# Build a portable Linux tarball: dist/strainvue-<version>-linux-<arch>.tar.gz
# Contains `strainvue` (desktop app), `sv` (CLI), a .desktop entry and backends/.
# Gmsh is a separate GPL program: install it from your distribution (`gmsh`).
# STATUS: written for Linux but not yet run on a Linux machine.
set -eu
cargo build --release -p sv-app -p sv-cli
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
ARCH=$(uname -m)
DIR=dist/strainvue-$VERSION-linux-$ARCH
rm -rf "$DIR"
mkdir -p "$DIR/backends"
cp target/release/strainvue target/release/sv "$DIR/"
cp LICENSE README.md "$DIR/"
if command -v cmake >/dev/null 2>&1; then
  cmake -S backends -B build/backends -DCMAKE_BUILD_TYPE=Release >/dev/null
  cmake --build build/backends >/dev/null
  cp build/backends/libsv_backend_*.so "$DIR/backends/" 2>/dev/null || true
fi
cat > "$DIR/strainvue.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=StrainVue
Comment=Local structural simulation
Exec=strainvue %f
Categories=Engineering;Science;
MimeType=model/step;model/stl;application/sla;
DESKTOP
tar -C dist -czf "$DIR.tar.gz" "$(basename "$DIR")"
echo "built $DIR.tar.gz"

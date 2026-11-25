# Build a portable Windows zip: dist\strainvue-<version>-windows-x64.zip
# Contains strainvue.exe (desktop app), sv.exe (CLI) and backends\.
# Gmsh is a separate GPL program: install it from https://gmsh.info and put it on PATH
# (or next to sv.exe, or set STRAINVUE_GMSH).
# STATUS: written for Windows but not yet run on a Windows machine.
$ErrorActionPreference = "Stop"
cargo build --release -p sv-app -p sv-cli
$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.*)"').Matches[0].Groups[1].Value
$dir = "dist\strainvue-$version-windows-x64"
if (Test-Path $dir) { Remove-Item -Recurse -Force $dir }
New-Item -ItemType Directory -Force "$dir\backends" | Out-Null
Copy-Item target\release\strainvue.exe, target\release\sv.exe, LICENSE, README.md $dir
if (Get-Command cmake -ErrorAction SilentlyContinue) {
  cmake -S backends -B build\backends -DCMAKE_BUILD_TYPE=Release | Out-Null
  cmake --build build\backends --config Release | Out-Null
  Get-ChildItem build\backends -Recurse -Filter "sv_backend_*.dll" | Copy-Item -Destination "$dir\backends"
}
Compress-Archive -Force -Path $dir -DestinationPath "$dir.zip"
Write-Host "built $dir.zip"

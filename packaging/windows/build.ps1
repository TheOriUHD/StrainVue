# Build StrainVue for Windows on this machine, everything shipped with it:
#   dist\StrainVue-<version>-Setup.exe     installer (needs Inno Setup 6 or 7; skipped without it)
#   dist\StrainVue-<version>-portable.exe  one file, Gmsh built in
# Run from the repository root:  pwsh packaging\windows\build.ps1
$ErrorActionPreference = "Stop"
$GmshVersion = "4.15.2"
$root = (Get-Location).Path
$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.*)"').Matches[0].Groups[1].Value

# Gmsh: downloaded once into build\gmsh-windows.
$gdir = "build\gmsh-windows"
$gexe = "$gdir\gmsh-$GmshVersion-Windows64\gmsh.exe"
if (-not (Test-Path $gexe)) {
    New-Item -ItemType Directory -Force $gdir | Out-Null
    Invoke-WebRequest "https://gmsh.info/bin/Windows/gmsh-$GmshVersion-Windows64.zip" -OutFile "$gdir\gmsh.zip"
    Expand-Archive -Force "$gdir\gmsh.zip" -DestinationPath $gdir
}
$ggz = "$gdir\gmsh.exe.gz"
if (-not (Test-Path $ggz)) {
    python -c "import gzip,shutil,sys; shutil.copyfileobj(open(sys.argv[1],'rb'), gzip.open(sys.argv[2],'wb',9))" $gexe $ggz
}

# Installer build: gmsh.exe sits beside strainvue.exe.
cargo build --release -p sv-app -p sv-cli
if ($LASTEXITCODE -ne 0) { throw "build failed" }
New-Item -ItemType Directory -Force dist | Out-Null
$stage = "build\stage"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force "$stage\examples" | Out-Null
Copy-Item target\release\strainvue.exe, target\release\sv.exe, $gexe, README.md $stage
Copy-Item "$gdir\gmsh-$GmshVersion-Windows64\LICENSE.txt" "$stage\gmsh-LICENSE.txt"
Copy-Item LICENSE "$stage\LICENSE.txt"
Copy-Item examples\*.svs.toml, examples\bracket.step "$stage\examples"

# Smoke test: the staged sv.exe meshes the example with the staged Gmsh.
$env:STRAINVUE_CACHE = "off"
& "$stage\sv.exe" mesh examples\bracket.step
if ($LASTEXITCODE -ne 0) { throw "meshing with the shipped Gmsh failed" }

$iscc = @("7", "6") | ForEach-Object {
    "${env:ProgramFiles}\Inno Setup $_\ISCC.exe", "${env:ProgramFiles(x86)}\Inno Setup $_\ISCC.exe",
    "$env:LOCALAPPDATA\Programs\Inno Setup $_\ISCC.exe"
} | Where-Object { Test-Path $_ } | Select-Object -First 1
if ($iscc) {
    & $iscc /Q "/DVersion=$version" "/DStage=$root\$stage" "/DOut=$root\dist" "/DIcon=$root\packaging\icons\strainvue.ico" packaging\windows\strainvue.iss
    if ($LASTEXITCODE -ne 0) { throw "installer failed" }
} else {
    Write-Warning "Inno Setup not found: no installer built"
}

# Portable build: Gmsh and the examples built into one exe.
$env:STRAINVUE_EMBED_GMSH = "$root\$ggz"
cargo build --release -p sv-app -p sv-cli --target-dir target-portable
if ($LASTEXITCODE -ne 0) { throw "portable build failed" }
Remove-Item Env:STRAINVUE_EMBED_GMSH
Copy-Item target-portable\release\strainvue.exe "dist\StrainVue-$version-portable.exe"

# Smoke test: the portable CLI meshes with no Gmsh anywhere on the PATH.
$clean = "build\clean"
New-Item -ItemType Directory -Force $clean | Out-Null
Copy-Item target-portable\release\sv.exe "$clean\sv.exe"
$oldPath = $env:PATH
$env:PATH = "C:\Windows\system32;C:\Windows"
& "$clean\sv.exe" mesh examples\bracket.step
$ok = $LASTEXITCODE -eq 0
$env:PATH = $oldPath
if (-not $ok) { throw "portable meshing failed" }

Get-ChildItem dist | Format-Table Name, Length

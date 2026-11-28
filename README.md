<div align="center">

<img src="packaging/icons/icon-1024.png" width="148" alt="StrainVue icon">

# StrainVue

**Structural simulation for real parts, on your own machine.**<br>
Import a part, hold it, load it, and see whether it holds. Or watch it break.

[![Download](https://img.shields.io/badge/download-macOS%20%C2%B7%20Windows-3B7FE0?style=for-the-badge&logo=github)](https://github.com/TheOriUHD/StrainVue/releases)
[![Website](https://img.shields.io/badge/website-strainvue.theoriginuhd.de-24ECA6?style=for-the-badge)](https://strainvue.theoriginuhd.de)

[![License: GPL v3+](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)
![Platforms](https://img.shields.io/badge/platforms-macOS%20(Apple%20silicon)%20%7C%20Windows%20%7C%20Linux-lightgrey)
![Rust](https://img.shields.io/badge/rust-1.95%2B-orange?logo=rust)
![Elements](https://img.shields.io/badge/FEA-TET10%20%C2%B7%20AMG--PCG-F36315)
![GPU](https://img.shields.io/badge/GPU-Metal%20%7C%20Vulkan%20%7C%20DX12-61FC6C)
[![Verified](https://img.shields.io/badge/verified-NAFEMS%20%26%20analytical-39A2FC)](docs/VERIFICATION.md)

<img src="docs/media/breaking.gif" width="100%" alt="A live breaking test: the load on a 3D-printed wall holder rises until the printed layers separate">

<sub>A live breaking test on a 3D-printed wall holder. Every frame is a real solve: the load rises until the printed layers separate at 54.8 kg.</sub>

</div>

---

## Why StrainVue

Fusion 360 moved its simulation to the cloud, and most desktop FEA is expensive, Windows-only, or both. StrainVue is a **complete, local, fast** simulator for the parts you actually make: printed, machined, cast or moulded.

- **Real FEA, verified.** Quadratic tetrahedra (TET10), FP64 conjugate gradients with smoothed-aggregation AMG, a Zienkiewicz–Zhu error estimate and an equilibrium check on every solve. Checked against analytical solutions and NAFEMS benchmarks on every test run ([verification manual](docs/VERIFICATION.md)).
- **Answers in kilograms.** The breaking test raises your loads together, live, until something gives: the material yields or breaks, printed layers separate, or the part buckles. The view marks where, and a timeline scrubs through it.
- **Made for how parts are made.** FDM prints are weaker between layers, with real walls and a homogenised infill core. Pick the printer preset and the slicer settings you actually print with. Over 140 materials with sources, including filaments from Bambu Lab, Prusament, Polymaker and eSUN.
- **Fast on any machine.** Assembly and AMG setup run on every core, and the AMG cycle runs on any GPU through wgpu. A 50k-DOF part solves in about half a second, and the solver warms up in the background while you set up.
- **Nothing to install.** The downloads carry everything, the Gmsh mesher included. The Mac app is signed and notarised.

## See it

<table>
<tr>
<td width="50%"><img src="docs/media/deformation.gif" alt="The part's deflection, exaggerated and animated"></td>
<td width="50%"><img src="docs/media/measuring.gif" alt="Measuring: a hole's diameter, then the distance from its centre to a face"></td>
</tr>
<tr>
<td><b>Check</b>: one solve, a verdict in plain words, and the deformation exaggerated and animated.</td>
<td><b>Measure</b> like in CAD: pick holes, faces, edges and corners. A hole gives its diameter; two parallel faces give their distance.</td>
</tr>
<tr>
<td><img src="docs/media/setup.png" alt="Setup: supports and loads on the part"></td>
<td><img src="docs/media/material.png" alt="Material: process and material library"></td>
</tr>
<tr>
<td><b>Setup</b>: click a face or a hole to hold it (fixed, screw, resting on) or load it (weight in kg, force, pressure).</td>
<td><b>Material</b>: how it is made, then the family and grade, with stiffness, strength and density.</td>
</tr>
<tr>
<td><img src="docs/media/home.png" alt="The home screen with examples and recent projects"></td>
<td><img src="docs/media/splash.png" alt="The splash screen with a live demo breaking test"></td>
</tr>
<tr>
<td><b>Home</b>: start a project, import a part, or open an example from its preview.</td>
<td><b>Start-up</b>: the splash runs a real breaking test while the solver warms up.</td>
</tr>
</table>

## Download

Get the latest build from **[Releases](https://github.com/TheOriUHD/StrainVue/releases)**:

| | File | |
|---|---|---|
| **macOS** (Apple silicon) | `StrainVue-<version>-macOS.dmg` | Open it and drag StrainVue to Applications. Signed and notarised. |
| **Windows** | `StrainVue-<version>-Setup.exe` | Installer with a Start menu entry; `.strainvue` files open with a double-click. No admin rights needed. |
| **Windows** (portable) | `StrainVue-<version>-portable.exe` | One file that runs from anywhere, a USB stick included. |

Everything StrainVue needs ships inside: Gmsh for importing CAD, the examples, and on Windows the C runtime.

## Using it

The steps run down the left edge, one at a time:

| Step | Key | |
|---|---|---|
| **Place** | P | Turn the part the way it is used: lay a face flat with one click, or turn 90° about any axis. |
| **Material** | T | How it is made (3D print, resin, powder, machined, cast, moulded) and the material. For prints: printer, nozzle, layers, walls and infill. |
| **Setup** | S | Click faces on the part to hold them or load them. |
| **Measure** | M | Faces, edges, corners and holes: sizes, distances and angles. |
| **Check** | C · ⌘↩ | One solve: how much of the strength is used, and at how many times your loads it first gets damaged. |
| **Break** | B · ⇧⌘↩ | The breaking test: all loads rise together, live, until it breaks. |

The analysis (stress, vibration, buckling or thermal) is the switch in the top bar. A project is one `.strainvue` file holding the part, its placement, material, supports, loads and mesh, so it reopens instantly without the original CAD file. Help → Keyboard shortcuts (?) lists every shortcut, and undo and redo cover every change.

## Command line

The same engine, scriptable, for CI gates and batch studies. It ships as `sv` next to the app.

| Command | What it does |
|---|---|
| `sv solve study.svs.toml [--json] [--png img.png] [--device gpu] [--min-safety-factor 2]` | Runs a study and writes VTU results and `summary.json`. Exits with 1 if a check fails. |
| `sv test study.svs.toml` | The study's load test: the mass it holds before it fails, on three meshes. |
| `sv mesh part.step [--size 2] [--vtu mesh.vtu]` | Meshes a part and lists its CAD faces. |
| `sv orient study.svs.toml` | Ranks 13 FDM build directions by safety and overhang area. |
| `sv verify [--convergence]` | Runs the verification suite. |
| `sv bench --cells 160 --devices cpu,gpu` | Compares devices on a 1M-DOF cantilever. |
| `sv devices` · `sv materials` · `sv init` | Lists the hardware and the material library, or writes a commented example study. |

<details>
<summary><b>Study files</b> (TOML)</summary>

A study is a TOML file; a `.strainvue` project is the same TOML plus the part and its mesh. Every command takes either.

```toml
[study]
name = "printed bracket"
analysis = "static"          # static | modal | buckling | thermal

[geometry]
type = "file"                # or "box" / "tube" for generated shapes
path = "bracket.step"        # STEP, IGES, BREP, STL, 3MF or Gmsh .msh

[mesh]
size = 1.5                   # max element size in mm (0 = automatic)

[material]
name = "petg-hf"             # library id (sv materials), or youngs/poisson/yield/density

[process]
type = "fdm"                 # generic | fdm | sla | sls | cnc | casting | injection
build_direction = [0, 0, 1]
infill_density = 0.2
wall_thickness = 1.6

[[constraint]]
type = "bolt"                # fixed | frictionless | displacement | contact | bolt
where = { cylinder = { point = [0, 15, 40], direction = [1, 0, 0], radius = 4 } }
preload = 8000.0             # N, optional: an elastic, tightened bolt
grade = "8.8"

[[load]]
type = "weight"              # force (N) | weight (kg) | traction | pressure (MPa) | gravity
where = { cylinder = { point = [55, 15, 0], direction = [0, 0, 1], radius = 5 } }
mass = 7.5
direction = [0, 0, -1]
```

Selectors (`where`): `plane`, `box`, `cylinder`, `group` or `groups` (CAD faces `face:<id>`), and `all`. Units: mm, N, MPa, tonne/mm³ and s. The examples are in [`examples/`](examples).

</details>

<details>
<summary><b>What is in the results</b></summary>

`summary.json` holds:

- the maximum von Mises stress and displacement, with their locations
- the minimum safety factor and, for prints, the interlayer safety
- the load capacity factor
- the reactions per support and the equilibrium error
- the Zienkiewicz–Zhu error estimate
- solver statistics and timings
- warnings, such as a likely singularity, a coarse mesh or a CPU fallback

The VTU files open in ParaView.

</details>

## Building from source

```bash
cargo build --release
```

```bash
./target/release/sv verify
```

```bash
./target/release/strainvue
```

You need Rust 1.95 or newer. A source build finds Gmsh on the `PATH` or at `STRAINVUE_GMSH`: on macOS `brew install gmsh`, on Debian/Ubuntu `apt install gmsh`. Linux also needs the GTK 3 and xkbcommon development packages.

Release builds:

- **macOS:** `packaging/macos/make-app.sh` builds `StrainVue.app` with Gmsh inside, plus a `.dmg` and a `.zip`. Set `SIGN_ID` and `NOTARY_PROFILE` to sign and notarise.
- **Windows:** `packaging/windows/build.ps1` builds the installer (Inno Setup) and the portable exe.
- **README media:** `packaging/readme/make-media.sh <part.strainvue>` renders these animations with the app itself.

The UI is covered by end-to-end tests that click through the real app (`cargo test -p sv-app --test ui_flows`).

<details>
<summary><b>Workspace</b></summary>

| Crate | Purpose |
|---|---|
| `sv-mesh` | Mesh types, generators, TET10, Gmsh MSH reader, surface regions |
| `sv-fem` | Elements, parallel assembly, materials, boundary conditions, PCG, SA-AMG, error estimate, modal analysis |
| `sv-geom` | Drives Gmsh as a separate process (CAD/STL/3MF to TET10) |
| `sv-gpu` | Portable wgpu compute backend |
| `sv-plugin` | Runtime loader for native backends (C ABI) |
| `sv-core` | Studies, selectors, materials, processes, load test, projects |
| `sv-render` | wgpu renderer: contours, deformation, section caps, picking |
| `sv-verify` | Verification cases with references |
| `sv-cli` | The `sv` command |
| `sv-app` | The `strainvue` desktop app (egui) |

See [PLAN.md](PLAN.md) for the architecture, the research behind it and the roadmap.

</details>

## Limitations

Read these before trusting a number:

- **Linear elastic.** StrainVue does static, modal, linear buckling and steady thermal analysis. Contact is frictionless and against rigid supports only. Part-to-part contact, plasticity, transient thermal and fatigue are on the roadmap. "Breaks" scales first yield by UTS/yield, so ductile metals carry more than it says.
- **Ideal supports.** Sharp re-entrant corners and point-like supports give peak stresses that grow as the mesh is refined. StrainVue flags them and reports an error estimate, so judge strength away from such points.
- **Printed parts.** The infill model and the default layer-strength ratios are documented estimates. Use an element size at or below the wall thickness, and compare designs at the same mesh.
- **Hardware.** The GPU path has been measured on Apple silicon (Metal) only. The CUDA/HIP backend source has not yet been run on NVIDIA or AMD hardware.

## Licence

StrainVue is free software under the [GPL-3.0-or-later](LICENSE). © 2026 Philipp Henning Buß.

It uses [Gmsh](https://gmsh.info) (GPL-2.0-or-later) as a separate program, shipped with the downloads together with its licence.

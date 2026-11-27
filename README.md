# StrainVue

StrainVue is a **fully local structural simulator** for real parts. Import a STEP or STL file and pick a manufacturing process (FDM, SLA, SLS/MJF, CNC, casting, injection moulding) and a material. Apply loads, then get verified stress, displacement, safety factor and vibration results in seconds, with everything running on your own machine.

- **Real FEA:** quadratic tetrahedra (TET10) and FP64 conjugate gradients with smoothed-aggregation AMG. It also reports a Zienkiewicz–Zhu error estimate and checks equilibrium. It is checked against analytical solutions and NAFEMS benchmarks on every test run (see [docs/VERIFICATION.md](docs/VERIFICATION.md)).
- **Load Test mode:** open a part, pick where it is held (fixed faces or bolted holes) and where the load goes, and enter the mass it must hold.
  - The load ramps up live, in kilograms, until something fails: the material yields or breaks, printed layers separate, or the part buckles.
  - The view marks where it fails, and the verdict reports pass or fail with the margin.
  - Meanwhile the mesh is refined in the background, so the answer can be seen converging.
- **Analyses:** linear static, vibration (modal), linear buckling, and steady-state thermal with thermal stress.
- **Real bolts:**
  - A bolt load bears on the loaded side of the hole and presses the head and washer onto the face.
  - A bolted support holds the hole and the washer rings.
  - Holes are detected automatically, and the bolts are drawn in the viewport (solid, see-through or hidden).
- **Manufacturing-aware:**
  - FDM prints are modelled as weaker along the build direction, with solid walls and a homogenised infill core.
  - Results include a layer-separation (interlayer) safety factor.
  - `sv orient` searches for the strongest print orientation.
- **Uses the whole machine:**
  - Assembly and AMG setup run on every CPU core.
  - The AMG V-cycle runs on any GPU through wgpu (Metal, Vulkan, DX12), so it works on Apple, NVIDIA, AMD and Intel.
  - Native vendor backends (CUDA, HIP, …) plug in at runtime through a small C ABI.
- **Desktop app and CLI** with the same engine:
  - The desktop app has a model browser and inspector layout, unlimited orbit, a ground-grid environment (or free space), contours, an animated deformation, section cuts, probes, mode animation, a live load-scale slider and PNG/VTU export.
  - The CLI scripts every study and writes JSON for CI gates.
- **GPL-3.0-or-later**, cross-platform (macOS, Linux, Windows).

See [PLAN.md](PLAN.md) for the architecture, the research behind it and the roadmap status.

## Quick start

```bash
cargo build --release
```

```bash
./target/release/sv verify
```

```bash
./target/release/sv solve examples/bracket.svs.toml --png bracket.png
```

```bash
./target/release/strainvue examples/printed-bracket.svs.toml
```

### Using the desktop app

- **Projects.** The home screen starts a new project, imports a part (a new project around it) or opens a recent one. A project is one `.strainvue` file holding the part itself, its placement, the material, supports, loads, settings and the meshed part, so it reopens instantly and never depends on the original CAD file. On macOS, double-clicking a `.strainvue` file (or an older `.strainview` one) in Finder opens it in StrainVue. Save with ⌘S; exports are named after the project ("bracket - breaking test.png").
- **Menu bar:** File, Edit, View, Analysis and Help. Every command is in a menu with its shortcut; Help → Keyboard shortcuts (?) lists them all. Undo and redo (⌘Z / ⇧⌘Z) cover every setup change.
- **Run menu** (top right): Check (⌘Return) and the breaking test (⇧⌘Return), each saying what it still needs.
- **View:** perspective or orthographic projection (5), standard views (0 home, 1 front, 3 right, 7 top; with ⌘ the opposite side).
- **Prints like a slicer:** pick the printer preset (Bambu Lab, Prusa, Creality, Voron, …) and set nozzle, layer height, line width, wall loops, top and bottom layers, infill density and pattern. Walls are wall loops × line width, skins are layers × layer height. Over 140 materials, with filaments from Bambu Lab, Prusament, Polymaker, eSUN and other vendors. The section cut shows the walls and the infill pattern inside the part.
- **Steps** down the left edge, one at a time. Each step's panel ends with a button to the next one.
  - **Place** (P): turn the part the way it is used. Lay a face flat on the floor with one click, or turn 90° about any axis. Exact position holds typed offsets and angles. Re-align any time; supports and loads stay on their faces.
  - **Setup** (S): pick the analysis (stress by default; vibration, buckling and thermal from the list or the Analysis menu), the material and process, then click faces on the part. The properties panel on the right offers to hold them (Fixed, Screw for holes, Rests on) or load them (Weight in kg, Force, Pressure). Rarer kinds sit under More.
  - **Measure** (M): distances between two points, part size and mass, hole diameters and face areas.
  - **Check** (C, ⌘Return): one solve with a verdict. It shows how much of the strength is used, and at how many times your loads the first damage happens. Display options, "what if the loads change?" and solver details open below.
  - **Break** (B, ⇧⌘Return): the breaking test. All loads rise together, live, until the part breaks; a timeline along the bottom of the view scrubs through it.
- **Everyday first:** finer settings (mesh size, solver, exact direction, display options) sit in sections that open with a click. The everyday controls stay in view.
- The UI is covered by end-to-end tests that click the real app (`cargo test -p sv-app --test ui_flows`); set `STRAINVUE_SHOTS=<dir>` to save screenshots of each step.

### Requirements

- Rust 1.95 or newer (`rustup`).
  - On macOS with Homebrew: `export PATH=/opt/homebrew/opt/rustup/bin:$PATH`.
- **Gmsh** for importing STEP/IGES/BREP/STL. It runs as a separate program; it is not linked in.
  - macOS: `brew install gmsh`
  - Debian/Ubuntu: `apt install gmsh`
  - Windows: <https://gmsh.info>
  - Override the location with `STRAINVUE_GMSH`.
- Linux desktop builds need GTK 3 and xkbcommon development packages for file dialogs and windowing.

## Command line

| Command | What it does |
|---|---|
| `sv solve study.svs.toml [--json] [--png img.png] [--device gpu] [--min-safety-factor 2]` | Runs a static or modal study. Writes VTU results and `summary.json`. Exits with 1 if a check fails. |
| `sv mesh part.step [--size 2] [--vtu mesh.vtu]` | Meshes a part and lists its CAD faces (`face:<id>` groups). |
| `sv test study.svs.toml` | Runs the study's `[load_test]`: the mass it holds before it fails, on three meshes. |
| `sv orient study.svs.toml` | Ranks 13 FDM build directions by safety and overhang area. |
| `sv verify [--convergence] [--refine 2]` | Runs the verification suite. |
| `sv bench --cells 160 --devices cpu,gpu` | Compares devices on a 1M-DOF cantilever. |
| `sv devices` | Lists the CPU, GPUs, native backend plugins and the Gmsh worker. |
| `sv materials` | Lists the material library with sources (`--json` for full records). |
| `sv init example.svs.toml` | Writes a commented example study. |

The examples in `examples/` show:

| Study | What it shows |
|---|---|
| `bracket.svs.toml` | Aluminium L-bracket from STEP |
| `printed-bracket.svs.toml` | The same part FDM-printed in PETG |
| `bracket-modal.svs.toml` | Natural frequencies |
| `bracket-loadtest.svs.toml` | How many kg the bolted bracket holds (`sv test`, or Load Test in the app) |
| `bracket-thermal.svs.toml` | Heat path and thermal stress |
| `strut-buckling.svs.toml` | Euler buckling of a strut |
| `beam.svs.toml` | Generated cantilever with self-weight |

## Study files

A study is a TOML file. The desktop app saves projects (`.strainvue`): the same TOML plus the part file and its mesh in one file. Every command below takes either.

```toml
[study]
name = "printed bracket"
analysis = "static"          # static | modal | buckling | thermal

[geometry]
type = "file"                # or "box" / "tube" for generated shapes
path = "bracket.step"        # STEP, IGES, BREP, STL or Gmsh .msh

[placement]                  # optional: how the part sits (the app's Place tool)
rotation = [0.0, 0.0, 0.0, 1.0]  # unit quaternion x, y, z, w
offset = [0.0, 0.0, 0.0]     # mm, applied after the rotation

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
type = "fixed"               # fixed | frictionless | displacement (ux/uy/uz) | contact | bolt
where = { plane = { axis = "x", value = 0.0 } }

[[constraint]]
type = "contact"             # rests against a rigid support: pushes, never pulls (can lift off)
where = { plane = { axis = "z", value = 0.0 } }

[[constraint]]
type = "bolt"                # bolt through a hole into a rigid support
where = { cylinder = { point = [0, 15, 40], direction = [1, 0, 0], radius = 4 } }
preload = 8000.0             # N; optional: models an elastic, tightened bolt (else rigid)
grade = "8.8"                # 8.8 | 10.9 | 12.9: tension is checked against the proof load

[[load]]
type = "force"               # force (N) | weight (mass kg, direction) | traction (MPa) | pressure (MPa) | gravity (mm/s²)
where = { cylinder = { point = [55, 15, 0], direction = [0, 0, 1], radius = 5 } }
vector = [0, 0, -75]

[solver]
device = "auto"              # auto | cpu | gpu | gpu:<i> | gpu-resident | plugin:<name>[:<i>]
```

Selectors (`where`):

| Selector | Picks |
|---|---|
| `plane` | Faces lying in a coordinate plane |
| `box` | Faces inside a box |
| `cylinder` | Holes and shafts |
| `group` / `groups` | Named faces: CAD faces `face:<id>`, or auto-detected `region:<k>` patches of generated or STL meshes |
| `all` | The whole boundary |

Units are mm, N, MPa, tonne/mm³ and s.

## Outputs

`summary.json` contains:
- Maximum von Mises stress and maximum displacement, each with its location.
- Minimum strength safety factor and, for FDM, interlayer safety.
- Load capacity factor.
- Reactions per constraint and applied loads.
- Equilibrium error.
- Zienkiewicz–Zhu error estimate.
- Solver statistics, AMG levels and timings.
- Process zones and notes.
- Warnings, for example a likely singularity, a coarse mesh or a fallback to the CPU solver.

The VTU files open in ParaView.

## Workspace

| Crate | Purpose |
|---|---|
| `sv-mesh` | Mesh types, generators, TET10 promotion, Gmsh MSH reader, surface regions, distance queries |
| `sv-fem` | Elements, coloured parallel assembly, materials (isotropic and transversely isotropic), boundary conditions, PCG, SA-AMG, error estimate, modal analysis |
| `sv-geom` | Geometry worker that drives an external Gmsh process (CAD/STL to TET10) |
| `sv-gpu` | Portable wgpu compute backend (FP32 V-cycle, FP64 refinement) |
| `sv-plugin` | Runtime loader for native backends (`backends/include/strainvue_backend.h`) |
| `sv-core` | Study files, selectors, materials, manufacturing processes, orientation search, summaries |
| `sv-render` | wgpu renderer: contours, deformation, section caps, picking, PNG export |
| `sv-verify` | Verification cases with references |
| `sv-cli` | The `sv` command |
| `sv-app` | The `strainvue` desktop app (egui) |
| `backends/` | C ABI header, reference C backend, CUDA/HIP backend source (CMake) |

## Packaging

- macOS: `packaging/macos/make-app.sh` builds `StrainVue.app`.
- Linux: `packaging/linux/build.sh` builds a tarball.
- Windows: `packaging/windows/build.ps1` builds a zip.
- CI (`.github/workflows/ci.yml`) builds and tests on all three operating systems.

## Status and limitations

Read these before trusting a number:

- **Analysis types:** linear static (with frictionless compression-only contact against rigid supports and preloaded bolts), modal, linear buckling and steady thermal. Part-to-part contact, friction, plasticity, transient thermal, fatigue and explicit dynamics are on the roadmap in PLAN.md.
- **Load test assumptions:**
  - The material is linear elastic. The load is raised in real solved steps; contact and bolt preload are solved at every step.
  - "Breaks" scales first yield by UTS/yield; ductile metals really carry more.
  - Buckling ignores the part's own weight.
- **Supports:**
  - Supports are ideal.
  - Frictionless (sliding) supports are two-sided: they also stop the part lifting off. Use `contact` for a face that can lift off.
  - Contact is a penalty method (stiffness 20× the local nodal stiffness): penetration is a few percent of the local deformation. It is frictionless; with contact only, add a fixed face or a bolt so the part cannot slide.
  - A bolt without `preload` is rigid. With `preload` it is an axial spring (E·A_s/grip, ISO stress area of the largest coarse thread that fits the hole) with a light tangential restraint standing in for clamp friction; bearing in the hole and the clamped face are compression-only. Bolt bending is not modelled.
- **FDM model:**
  - The infill homogenisation (stiffness and strength × ρ^1.5) and the default Z/XY ratios are documented estimates.
  - Printed-part safety factors depend on how well the mesh resolves the walls. Use `mesh.size` at or below the wall thickness and compare designs at the same mesh.
- **Stress singularities:** sharp re-entrant corners and point-like supports give peak stresses that grow with mesh refinement. StrainVue flags peaks on constrained nodes and reports an error estimate; judge strength away from such points.
- **Hardware testing:**
  - The GPU path has been measured on Apple Silicon (Metal) only.
  - The CUDA/HIP native backend source has not yet been compiled or run on NVIDIA or AMD hardware.
  - The Linux and Windows packaging scripts and CI have not yet been run on those systems.

## Licence

GPL-3.0-or-later; see [LICENSE](LICENSE).

Gmsh (GPL-2.0-or-later) is used as a separate program. A linking exception for vendor GPU and math runtimes is planned before the first native GPU backend release (PLAN.md §2.2).

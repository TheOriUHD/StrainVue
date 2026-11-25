# StrainVue: Master Plan

**Status:** phases 0–4 and 6 implemented, 7–8 partly (see the status table). Research date: 2026-11-25.
**One line:** a fully local structural simulator for real engineering parts, in the spirit of Fusion 360 Simulation. It runs on any GPU vendor and any OS, with a desktop app and a scriptable CLI. It is built to use every core in the machine at once.

## Implementation status (2026-11-25)

| Phase | Status | Notes / deviations from the plan |
|---|---|---|
| 0. Spike | ✅ done | CPU TET10, cantilever within 1 % |
| 1. Engine core | ✅ done | SA-AMG PCG, ZZ error, study files, `sv solve`/`sv verify`, JSON summary. Verified: cantilever, Lamé, Kirsch, NAFEMS LE1 |
| 2. Geometry | ✅ done, simplified | Gmsh worker process (STEP/IGES/BREP/STL, deterministic meshes), MSH reader, CAD face groups, feature-angle regions for STL. Netgen, fTetWild and the C++ `sv-geom` library are not used yet: Gmsh covered the needs |
| 3. Viewport app | ✅ done | egui + wgpu app: picking, BCs, contours, deformation, section caps, probes, animation, PNG/VTU export, drag and drop |
| 4. GPU backends | ✅ partly | Portable wgpu backend (Metal/Vulkan/DX12) measured on Apple Metal only; plugin C ABI with a tested reference backend. CUDA/HIP source is written but not compiled or run (no NVIDIA/AMD hardware reachable). SYCL and Vulkan-specific backends are not started |
| 5. Live preview | ↺ replaced | The voxel/immersed preview tier is not built. The linear-static solves are already interactive (50k DOF in about 0.5 s), and the app has an exact live load-scale slider plus a "first failure" load factor |
| 6. Materials & processes | ✅ done | Transversely isotropic FDM, walls + infill, Tsai-Wu-type and interlayer criteria, sourced library, `sv orient`. Infill RVE tables are not done (ρ^1.5 estimate) |
| 7. More physics | ◐ partial | Modal, linear buckling, steady thermal with thermal stress, bolt loads and supports, and a guided load test (kg to failure, live ramp, mesh refinement) are done. Contact against rigid supports (frictionless, compression-only, active set) and bolt preload are in our own engine; the load test now ramps in real solved steps. Part-to-part contact, friction, plasticity, transient thermal and fatigue are not started |
| 8. Ship | ◐ partial | macOS .app script (works), Linux/Windows scripts and GitHub CI (written, not yet run), README, [verification manual](docs/VERIFICATION.md). Signing and notarisation are not done; the vendor-library licence exception text is not drafted |
| 9. v2 | ☐ not started | Explicit dynamics, topology optimisation, warp prediction, multi-GPU |

Confidence markers used below: **[V]** = verified against a source during research. **[E]** = our engineering estimate or design decision, still to be proven by benchmark. **[?]** = open item to check on real hardware or with a lawyer.

---

## 0. Reality check before anything else

1. **This Mac is not the 5090 box.** The dev machine is an Apple M4 Pro (12 CPU cores, 16-core GPU, 24 GB unified memory, about 273 GB/s). An RTX 5090 has to be a separate Windows/Linux PC. We develop on both, and CI must cover both.
2. **"20,000 cores" means GPU cores, not CPU cores.** The RTX 5090 has 21,760 CUDA cores [V]. A big desktop CPU has 16 to 96 cores. StrainVue uses all of them: the CPU does assembly, meshing and preconditioner setup while the GPU solves.
3. **Consumer GPUs are weak at FP64, and Apple GPUs have none.**
   - RTX 5090: FP64 is 1.64 TFLOPS, a 1:64 ratio to FP32 (104.8 TFLOPS) [V].
   - RX 9070 XT: about 1:32. Arc B580: about 1:8 [V, TechPowerUp].
   - Apple Metal has no `double` at all [V].
   - This is not fatal. Iterative FEM solvers are limited by memory bandwidth, not FLOPS. A 5090's FP64 sparse matrix-vector product needs only about 0.3 TFLOPS to saturate its 1.8 TB/s [E].
   - The answer is a **mixed-precision design**: an FP64 outer loop around an FP32 inner solve and preconditioner. Section 4.3 covers it.
4. **Nobody ships this today.** Fusion moved all simulation solving to the cloud in Sept 2022 [V]. Users report about 15 s local versus about 6 min in the cloud for the same model [S]. Ansys Discovery's live mode is Windows plus NVIDIA only [V]. We found no FEM product that covers NVIDIA, AMD, Intel and Apple GPUs from one codebase [V]. That gap is the product.

---

## 1. Product scope

### 1.1 Workflow (desktop and CLI share one engine)
1. **Import:** STEP, IGES or BREP (exact CAD), or STL, 3MF or OBJ (mesh).
2. **Pick a process:** FDM, SLA, SLS/MJF, CNC (wrought), casting, injection molding (unfilled or fiber-filled), sheet metal (later).
3. **Pick a material** from a curated, sourced database. Process-aware properties apply automatically, e.g. FDM Z-strength knock-down and infill homogenization.
4. **Set print parameters, FDM only:** layer direction, infill pattern and density, wall count.
5. **Constraints and loads:** select faces on the model, then apply fixed, pin, force, pressure, bearing load and the other types in §6.
6. **Mesh:** automatic, with quality report and local refinement.
7. **Solve:**
   - Live preview: 0.1–1 s, low fidelity, updates while dragging a load.
   - Accurate solve: quadratic tets, adaptive refinement until converged.
8. **Results:**
   - Contours (von Mises, principal, components, displacement, safety factor, Tsai-Wu, interlayer delamination index).
   - Deformed shape with exaggeration, animated load ramps and mode shapes.
   - Section cuts, iso-surfaces, probes, convergence plot, error map.
9. **Export:**
   - Images: PNG.
   - Video: MP4/WebM via native encoders.
   - Data: VTKHDF/VTU for ParaView, CSV, JSON summary, PDF report.

### 1.2 Analysis types, by phase
| Phase | Analyses |
|---|---|
| MVP | Linear static. Modal (natural frequencies and mode shapes). Steady thermal and thermal-stress. Linear buckling. |
| v1 | Nonlinear material (plasticity). Bonded and sliding contact. Bolt preload. Fatigue (S-N, Goodman, Miner). Print-orientation optimizer. |
| v2 | Explicit dynamics (drop test, impact). Frictional contact. Topology optimization (SIMP). FDM warp prediction (inherent strain, labelled qualitative). |

---

## 2. Architecture

```
            ┌───────────────────────────── strainvue (one Rust binary) ─────────────────────────────┐
            │  GUI (egui + wgpu viewport)        CLI (`sv ...`, headless, JSON/CSV/VTKHDF out)       │
            │        └───────────────┬───────────────────────┘                                      │
            │                  Study model (project file, materials, loads, BCs)                     │
            │                        │                                                              │
            │   Geometry service ── Mesher ── Assembly (rayon, all CPU cores) ── AMG setup (CPU)     │
            │   (OCCT+Netgen via          (TET10/HEX20/voxel)   element kernels    smoothed aggr.,   │
            │    C-ABI lib sv-geom)                              FP64              rigid-body modes   │
            │                        │                                                              │
            │                  Compute scheduler  ← device registry (probe/score each plugin)        │
            └────────────────────────┼──────────────────────────────────────────────────────────────┘
                                     │ C ABI (stable, versioned)
   ┌──────────┬──────────┬───────────┼──────────┬──────────┬──────────────┬─────────────┐
 sv-cuda   sv-hip     sv-sycl     sv-metal   sv-vulkan  sv-cpu-avx2   sv-cpu-avx512  sv-cpu-neon
 NVIDIA    AMD        Intel Arc   Apple      any other  x86          x86            ARM (Mac, Linux,
 cuDSS,    rocSPARSE  oneMKL      MSL kernels GPU (FP64 OpenMP/TBB   OpenMP/TBB     Windows-on-ARM)
 AMGX,     + own      sparse +    FP32 only  if present) + PARDISO   + PARDISO      + Accelerate (mac)
 cuSPARSE  kernels    own kernels             Slang
```

### 2.1 Key decisions
- **Plugin backends, modeled on llama.cpp/ggml [V].**
  - Each GPU or CPU backend is a separate shared library that `dlopen`s its vendor runtime lazily.
  - At startup the core probes each plugin. A plugin reports device name, memory, bandwidth class, FP64 class and whether memory is unified, then gets a score.
  - A missing driver just means probe returns 0. One installer works on every machine and never crashes over a missing CUDA install.
  - CPU plugins ship as ISA variants (AVX2, AVX-512, NEON, SVE), and the best one is picked at runtime.
- **The device interface stays deliberately small.** Every backend implements:
  - SpMV (CSR and 3×3 block BSR, FP32 and FP64)
  - Fused CG/PCG vector updates
  - Reductions with FP64 accumulation (float-float on FP32-only devices)
  - Chebyshev and L1-Jacobi smoothers
  - Restriction and prolongation
  - Element kernels for matrix-free and explicit work
  - Writing that set four times is feasible. Writing a full FEM library four times is not.
- **AMG setup on the CPU, AMG apply on the device.** This is the AMGCL model [V], and it gives identical AMG behavior on every vendor. Vendor-native fast paths (cuDSS, AMGX) are optional extras inside `sv-cuda`.
- **Language: Rust for the app, C++ inside the vendor plugins.**
  - Rust covers the app, CLI, UI, data model, assembly, AMG setup and scheduler. It gives safety, rayon for all cores, a cross-platform build and one static binary.
  - CUDA, HIP and SYCL are C++ toolchains, so those plugins are C++ behind a C ABI.
  - The Metal plugin is MSL with an Objective-C++ or Rust host.
  - Shared GPU kernels (Metal, Vulkan, D3D12) are authored in **Slang** where practical [V].
- **Native UI with egui + wgpu, not a webview** [V].
  - Linux WebKitGTK has no WebGPU, and Tauri documents NVIDIA rendering problems there.
  - macOS WKWebView WebGPU needs macOS 26 or later.
  - A native wgpu renderer runs on Metal, Vulkan and DX12, so all OSes get one GPU-accelerated viewport. Solver results stay in GPU buffers with zero copies.
  - We can add a nicer panel toolkit later without touching the viewport.
- **StrainVue is GPL open source (decided 2026-11-25).** See §2.2 for what that changes.

### 2.2 Licensing: GPL-3.0-or-later
- **Our code:** GPL-3.0-or-later. Contributions come in under a DCO sign-off. Note that without a CLA we can never dual-license commercially later; that is the price of a simple contribution process.
- **Vendor-library exception.** We add a GPLv3 §7 additional permission allowing our code to link proprietary GPU and math runtimes: the CUDA Toolkit libraries (cudart, cuSPARSE, cuSOLVER, cuDSS), oneMKL/PARDISO, and the oneAPI and ROCm runtimes. This follows the "GPL-3+ with CUDA exception" precedent [V].
  - cuDSS ships under its own NVIDIA licence, so whether its terms allow this needs checking [?].
  - Apple Accelerate and Metal are covered by GPL's system-library exception.
  - ROCm math libraries (MIT) and AMGX (BSD) need no exception.
- **Third-party GPL code doesn't carry our exception, so we use two processes:**
  - **`sv-geom` worker process (GPL-only, no proprietary code):** OCCT, Netgen, **Gmsh** (GPL-2.0-or-later, so it is usable under GPL-3) [V], **CGAL** (GPL-3+), **TetGen** (AGPL-3, which GPLv3 §13 allows combining with), and fTetWild. It does import, repair, segmentation and meshing, and talks to the app over shared-memory IPC.
  - **Main process:** our code plus the vendor-library exception, loading the GPU plugins.
  - **Side benefit:** a mesher crashing on bad geometry no longer takes the app down.
- **CalculiX is GPL-2.0-only** [V: upstream and Debian say GPL-2, with no "or later"]. That makes it incompatible with GPL-3 code in the same binary, so it is **bundled as a separate, unmodified `ccx` executable** and driven through input/output files. That is aggregation, which is allowed.
- **What going GPL unlocks:**
  - Gmsh (HXT parallel 3D mesher, high-order optimization) as a second mesher next to Netgen.
  - CGAL shape detection and segmentation for STL face picking, plus robust repair.
  - TetGen as a third meshing fallback.
  - **CalculiX as the early v1 engine** for plasticity, contact and bolt preload while our GPU-native versions mature.
  - Reuse of GPL code from Tweaker-3 (orientation) and PrePoMax (pre/post ideas).
  - The licence no longer rules out a GPL FFmpeg with x264, although codec patents still apply [V].
- **CI licence gate:** a tool such as `cargo-deny` checks every dependency's licence. Two rules are enforced:
  - No Apache-2.0-only or GPL-2.0-only code is linked into a GPL-3 process unless it is compatible. Apache-2.0 is fine with GPL-3; GPL-2.0-only is not.
  - Nothing proprietary goes into `sv-geom`.

---

## 3. Geometry and meshing pipeline

| Step | Tool | License |
|---|---|---|
| STEP/IGES/BREP read, tessellation, face IDs | **OpenCASCADE 8.0.0** (May 2026). C++17. STEP is thread-safe per reader instance. vcpkg port available [V]. | LGPL-2.1 + OCCT exception. Link dynamically. |
| Volume mesh from CAD | **Netgen 6.2.26xx**. Meshes the OCC shape directly, keeps face tags, curved TET10, local `maxh`, multithreaded [V]. | LGPL-2.1 |
| Dirty STL fallback | **fTetWild**. Meshed about 98.7% of the Thingi10k models in under 2 min [V]. Output is TET4, which we promote to TET10 and transfer face labels onto. | MPL-2.0 [? confirm LICENSE file] |
| Mesh repair and booleans | **Manifold** [? confirm Apache-2.0]. libigl's MPL core only; avoid `copyleft/`. | permissive |
| 3MF | **lib3mf** | BSD-2 |
| Adaptive remeshing | **MMG** (mmg3d), driven by our error estimator | LGPL [? confirm] |
| Second mesher, high-order optimization | **Gmsh 4.15** (HXT parallel Delaunay, `ElementOrder=2`, size fields) [V] | GPL-2.0+ (in `sv-geom`) |
| STL segmentation and shape detection | **CGAL** (Shape_detection, Polygon_mesh_processing) | GPL-3+ (in `sv-geom`) |
| Third fallback mesher | **TetGen 1.6** | AGPL-3 (in `sv-geom`) |
| Live-preview grid | Our own voxelizer, producing an immersed hex grid | ours |

All of the geometry and meshing tools above run inside the `sv-geom` worker process (§2.2).

- **Face selection on STL files.**
  - Dihedral-angle feature-edge flood fill at about 25°.
  - Then RANSAC plane, cylinder and sphere fits merge regions into CAD-like faces.
  - A brush or lasso tool handles organic meshes.
  - Fitted cylinders unlock pin and bearing loads on STLs.
- **Meshing runs on CPU threads; the GPU does the solving.** No production-grade open GPU tet mesher exists yet [V].

---

## 4. Solver engine

### 4.1 Two tiers, the pattern that makes Discovery feel live
1. **Live tier (Explore-style).**
   - Voxelize the part onto a uniform hex grid with an immersed boundary. This needs no meshing step [V].
   - Matrix-free FP32 kernels with geometric multigrid PCG, warm-started from the previous solution.
   - Results update while the user drags a load or changes a material.
   - Target 0.1–1 s per update at 1–10M voxels on a 5090 [E].
   - The same kernels power topology optimization later. Published FP32 matrix-free GMG topopt reaches 33.5M elements at 15 s per iteration on an RTX 3060 [V, arXiv 2611.12027].
   - Labelled "preview" in the UI.
2. **Accurate tier (Refine-style).**
   - Conforming quadratic tetrahedra (TET10). Linear tets lock in bending, so they are never the default.
   - FP64 outer solve, with ZZ error estimation and adaptive refinement.
   - This tier is the source of every number we report.

### 4.2 Linear solvers, chosen automatically per device and size
| Situation | Solver |
|---|---|
| NVIDIA, up to about 3–5M DOF (fits in 32 GB) | **cuDSS v1.0**: FP32 factors with FP64 iterative refinement, or opt-in FP64 emulation. Hybrid host/device memory for overflow. Supports sm_120 [V]. |
| Any GPU, large models | **PCG + smoothed-aggregation AMG** with 6 rigid-body near-nullspace modes. Hierarchy stored in FP32 on the device, FP64 outer Krylov. Optional AMGX 2.5 on NVIDIA (Blackwell-ready, BSD) [V]. |
| Very large, high order | Matrix-free partial assembly with p-/geometric multigrid. Published MFEM elasticity work reports 3.6–16.8× end-to-end gains [V]. |
| x86 CPU | **oneMKL PARDISO**, redistributable under ISSL [V]. |
| Apple Silicon CPU | **Accelerate Sparse** (Cholesky/LDLᵀ, multithreaded, FP64) [V]. |
| Fallback anywhere | Our own PCG-AMG on CPU (rayon); faer for dense kernels. |

### 4.3 Precision policy (the core of "works on any GPU")
- **Outer loop is FP64 everywhere:** residual, solution and dot products.
- **Inner loop is FP32:** preconditioner and inner solve.
- **On devices without FP64** (Apple, Intel Alchemist, Vulkan without `shaderFloat64`), the outer FP64 residual runs on the CPU. On Apple Silicon this is cheap because memory is unified.
- **Published results** show this recovers full FP64 accuracy for linear elasticity, with FP32 AMG levels costing only a few extra iterations [V; Göddeke et al., Tsai et al.].
- **Watchdog:** iterative refinement needs condition number × FP32 epsilon below 1, i.e. κ below about 10⁷. Thin shells and near-incompressible materials can break that. When the true FP64 residual stalls, escalate: FP64 preconditioner → CPU direct solver. The solve log records every escalation.

### 4.4 Using everything at once (scheduler)
- **Pipelining:**
  - CPU threads assemble and build the AMG hierarchy for step n+1 while the GPU solves step n.
  - Symbolic factorization and AMG structure are reused across Newton iterations and design changes.
- **Multiple load cases or modal shifts:** independent jobs. Batch them as block right-hand sides on one GPU, and spread them across all devices, including the CPU's direct solver.
- **Multi-GPU:** at first, split work by load cases. Domain decomposition of a single model (FETI-DP or additive Schwarz) comes later. An iGPU shares DRAM bandwidth with the CPU, so we don't count it as extra speed.
- **`sv bench`** measures each device on first run and stores a local cost model. The scheduler routes jobs by measured throughput, not marketing numbers.

### 4.5 Physics modules
- **Elements:** TET10 (default), TET4 (preview only), HEX8/HEX20 (voxel and swept), later shells and beams.
- **Materials:**
  - Isotropic linear elastic, transversely isotropic and orthotropic (FDM).
  - J2 plasticity with isotropic and kinematic hardening (v1).
  - Temperature-dependent properties.
- **Eigen:** shift-invert Lanczos / Krylov-Schur using the factorization, and LOBPCG + AMG for the lowest modes on GPU [V].
- **Buckling:** the generalized eigenproblem with geometric stiffness.
- **Explicit dynamics (v2):** central difference with lumped mass, FP32 on GPU. Published GPU explicit codes are 4–40× faster than CPU [V].
- **Fatigue:** post-processing (Basquin, Marin factors, Goodman/Gerber/Soderberg, Miner). Polymers are flagged as low confidence.

---

## 5. Materials and manufacturing processes
- **Database:** our own curated JSON/TOML, one file per material. Every value carries a source URL, the standard, and "typical" vs "minimum".
  - MatWeb and MMPDS cannot be bundled [V]. Public vendor datasheets and ASTM/AA nominal values can, with citations.
- **Fields:**
  - ρ.
  - E, or E1/E2/E3 for orthotropic.
  - ν, G.
  - Yield, UTS, elongation.
  - Compressive and shear strength.
  - CTE, k, cp, HDT.
  - S-N data.
  - Hardening curve.
  - Temperature tables.
  - Moisture state (nylons).
  - Per-process knock-downs.
- **FDM:**
  - Transversely isotropic with a shell/core split: walls and skins are orthotropic along the raster, infill is a homogenized core.
  - Vendor Z/XY strength ratios [V]: ABS 0.78, ASA 0.84, PETG-HF 0.68, PA6-CF **0.47**.
  - Conservative defaults: unfilled about 0.6, fiber-filled about 0.45, user-overridable.
  - Infill stiffness: lookup tables we compute ourselves with our solver on periodic RVEs, per pattern × density × material.
  - Interlayer delamination check: σ_zz and interlayer shear against Z strength.
- **SLA:** near-isotropic.
- **SLS/MJF PA12:** strength roughly isotropic, Z ductility reduced (HP: 18% XY vs 10% Z elongation) [V].
- **CNC:** wrought isotropic, temper-specific.
- **Casting:** cast-alloy properties (e.g. A356-T6), a user casting-quality factor, and a larger fatigue knock-down. Default factors are estimates [?].
- **Injection molding:** unfilled grades are isotropic. Filled grades get a flow/cross-flow orthotropic knock-down. Real fiber-orientation mapping is out of scope for v1.
- **Process extras (v1–v2):**
  - Print-orientation optimizer. Because we own the solver, it sweeps orientations and minimizes the peak Tsai-Wu or delamination index together with support area.
  - Overhang heat map.
  - CNC checks: tool accessibility ray-casting, minimum wall thickness, internal corner radius vs tool radius.
  - FDM warp (inherent strain, phase 3, labelled qualitative).
- **Failure criteria:**
  - Ductile: von Mises, Tresca. Safety factor = yield / σ_vM, matching Fusion's default [V].
  - Brittle: max principal; Mohr-Coulomb where tension and compression strengths differ.
  - FDM (in material axes): Tsai-Wu and Tsai-Hill.

---

## 6. Loads, constraints and contacts (parity with Fusion and SolidWorks)
- **MVP:**
  - Fixed. Pin (radial, axial, tangential toggles). Frictionless/symmetry. Prescribed displacement.
  - Force (total or per area). Pressure. Moment.
  - Bearing load (sinusoidal or parabolic).
  - Remote force and moment (RBE3-style coupling).
  - Gravity and linear acceleration. Centrifugal.
  - Temperature change.
- **v1:** bonded, separation and sliding contact (automatic detection by tolerance). Bolt connector with preload. Elastic support. Point mass. Hydrostatic pressure. Convection and heat flux.
- **v2:** frictional contact, springs and dampers, shrink fit.
- **Load cases and combinations:** each solved as a separate right-hand side, so they parallelize for free.

---

## 7. Visualization (native wgpu)
- **Rendering:**
  - Only boundary faces are uploaded. Displacement and scalar fields live in GPU storage buffers.
  - Deformation and animation are a shader uniform (`X + s·U`, with `s·sin ωt` for modes), with no re-upload.
  - Colormaps come from a LUT: turbo, viridis, or banded rainbow like Fusion.
- **Section and iso tools:**
  - Section cuts: clip planes with cap faces made by GPU tet slicing.
  - Iso-surfaces: GPU marching tetrahedra.
- **Interaction:**
  - Picking uses an element-ID buffer.
  - Probes interpolate with shape functions.
  - A min/max marker can flag likely singularities.
- **Live mode:** the preview solver writes straight into the render buffers, so a load drag animates the stress field at interactive rates.
- **Video:**
  - macOS: VideoToolbox. Windows: Media Foundation/NVENC. Linux: VA-API/NVENC through an LGPL hardware-only FFmpeg.
  - PNG-sequence fallback.
  - Never a GPL FFmpeg build [V].

---

## 8. CLI and automation
One binary, `sv`, with the same engine and deterministic output.

```bash
sv devices                                   # list backends, devices, FP64 class, bandwidth, score
sv bench                                     # measure devices, store cost model
sv mesh bracket.step --order 2 --size 2mm -o bracket.svmesh
sv solve study.svs --device auto --json out/summary.json --vtkhdf out/result.vtkhdf
sv solve bracket.step --material PETG-HF --process fdm --layer-dir +Z --infill gyroid:20% \
   --fix "face:12" --force "face:31=0,0,-250N" --analysis static --converge 2%
sv report out/result.vtkhdf --pdf out/report.pdf --png "view=iso,field=vonmises"
sv sweep study.svs --param force:100..1000:10 --csv out/sweep.csv   # parameter sweeps, all devices
sv orient part.stl --material PLA --loads study.svs                 # best print orientation
sv verify                                    # run the built-in NAFEMS / analytical verification suite
```

- **Study file (`.svs`):** human-readable TOML or JSON (geometry ref, materials, process, BCs, mesh settings, analyses). The GUI saves the same file, so anything clicked can be scripted.
- **JSON summary contents:**
  - Max von Mises with its location and element.
  - Max displacement.
  - Min safety factor.
  - Reaction-force sums (equilibrium check).
  - Mesh statistics.
  - Convergence history.
  - Estimated error.
  - Singularity flags.
  - Device and timing breakdown.
  - Solver escalations.
- **Exit codes** for CI gates, e.g. fail if the safety factor drops below 2. Also a Python wheel (`strainvue`) over the same C ABI (v1).

---

## 9. Verification: proving it simulates for real
- **Benchmarks in CI on every commit**, with published tolerances:
  - NAFEMS LE1 (target σyy = 92.7 MPa) [V].
  - NAFEMS LE10 (−5.38 MPa). Fine meshes in commercial codes land about 6–7% off, so the tolerance is documented [V].
  - LE11 (thermal) and the FV free-vibration set, with target values pulled from the NAFEMS publication [?].
- **Analytical cases:**
  - Cantilever (Euler-Bernoulli and Timoshenko).
  - Kirsch plate with hole (Kt = 3).
  - Lamé thick cylinder.
  - Euler buckling.
  - Patch tests.
  - Free-free modal: 6 rigid-body modes.
- **Cross-check oracle:** CalculiX run as an external process on the same meshes. Stress fields are compared node by node.
- **Backend consistency:** every backend (CUDA, HIP, SYCL, Metal, Vulkan, CPU) must match the CPU FP64 reference within tolerance on the full suite. This is what makes the multi-vendor claim trustworthy.
- **Error and convergence:**
  - Zienkiewicz–Zhu recovery gives per-element error maps and drives adaptivity [V].
  - Quantity-of-interest-vs-DOF plots with Richardson extrapolation.
  - **Singularity detection:** peak stress that keeps growing under refinement gets a warning ("sharp corner / point load: not a real number") and is excluded from KPIs.
- **Published verification manual**, like SolidWorks, Ansys and Altair publish [V].

---

## 10. Performance targets (to prove with `sv bench`; all [E])
| Case | RTX 5090 + 16-core CPU | M4 Pro |
|---|---|---|
| Live preview, 2M voxels, update after load drag | < 0.3 s | < 1.5 s |
| Linear static, 1M DOF TET10, mesh → result | < 5 s | < 20 s |
| Linear static, 10M DOF, PCG-AMG | < 30 s | memory-limited (about 3M DOF practical at 24 GB) |
| First 10 modes, 1M DOF | < 15 s | < 60 s |

Reference points:
- Bandwidth: 5090 about 1.8 TB/s vs M4 Pro 273 GB/s, roughly 6.5×.
- GPU AMG: published speedups of 6–11× over a 32-core CPU (hypre) [V].

---

## 11. Repository layout and build
```
strainvue/
  crates/sv-core      data model, study files, units, materials DB
  crates/sv-mesh      voxelizer, mesh structures, quality, STL segmentation
  crates/sv-fem       elements, assembly, BCs, AMG setup, Krylov, error estimators, post-processing
  crates/sv-sched     device registry, plugin loader (C ABI), cost model, job scheduler
  crates/sv-render    wgpu viewport, colormaps, cuts, iso, picking, video export
  crates/sv-app       egui desktop app
  crates/sv-cli       `sv` binary
  native/sv-geom      C++ worker process: OCCT, Netgen, Gmsh, CGAL, TetGen, fTetWild (shared-memory IPC)
  third_party/ccx     unmodified CalculiX (GPL-2.0-only), built and shipped as a separate executable
  LICENSE             GPL-3.0-or-later + vendor-library exception (LICENSE.EXCEPTION)
  backends/cuda hip sycl metal vulkan cpu    C ABI plugins (shared headers in backends/include)
  kernels/            Slang/MSL/CUDA kernel sources
  materials/          sourced material records
  verification/       NAFEMS + analytical cases, reference values, tolerances
```
- **Build:** Cargo for Rust, CMake + vcpkg for the native parts.
- **Toolchains per plugin:**
  - CUDA 12.8+ or 13.x with sm_120 SASS + PTX [V].
  - ROCm 10.x HIP SDK on Windows and Linux; RDNA3/RDNA4 supported [V].
  - oneAPI DPC++.
  - Xcode for Metal.
  - Vulkan SDK plus Slang.
- **CI matrix:** macOS ARM, Windows x64, Linux x64 (CPU and Vulkan on hosted runners). Self-hosted runners for CUDA (the 5090 box), ROCm and Intel Arc, if available.
- **Packaging:**
  - macOS: signed and notarized DMG.
  - Windows: signed MSI or MSIX.
  - Linux: AppImage plus .deb/.rpm.
  - CUDA runtime libraries are redistributed per the EULA's Attachment A [? verify for the shipped version]. The user installs GPU drivers.

---

## 12. Roadmap (each phase ends with a demo you can run)
| Phase | Deliverable | Exit criterion |
|---|---|---|
| **0. Spike (1–2 wk)** | Rust workspace, CPU TET10 linear static on a cantilever, VTU export, open it in ParaView | Cantilever within 1% of analytical |
| **1. Engine core** | Assembly on all cores, BCs, PCG + SA-AMG on CPU, ZZ error, JSON summary, `sv solve` and `sv verify` | LE1, Kirsch, Lamé and patch tests pass on CPU |
| **2. Geometry** | sv-geom (OCCT + Netgen), STEP import with face IDs, STL repair, segmentation, fTetWild fallback | 50 real-world STEP/STL parts mesh without user fixes |
| **3. Viewport app** | egui + wgpu: import, pick faces, BCs, solve, contours, deformation, cuts, probes, animation | A full workflow done without the CLI |
| **4. GPU backends** | Plugin ABI + `sv devices`/`sv bench`. **Metal first** (this Mac). Then Vulkan, which can be tested on the Mac via MoltenVK in FP32. Then CUDA with cuDSS + AMGX once the 5090 PC is reachable. Then HIP, then SYCL | Every backend passes the full verification suite and matches the CPU reference |
| **5. Live preview** | Voxel immersed GMG tier, live load dragging | Under 0.3 s per update on the 5090 |
| **6. Materials and processes** | Sourced database, FDM anisotropy + infill tables, Tsai-Wu, delamination, process presets | FDM coupon predictions vs datasheet Z/XY values |
| **7. More physics** | Modal, buckling, thermal and thermal-stress, fatigue in our engine. Contact, bolt preload and plasticity first through bundled CalculiX (file-driven), then ported to our GPU engine | NAFEMS FV and LE11 pass, plus contact benchmarks; our engine matches CalculiX on the contact set |
| **8. Ship** | Installers, signing, PDF reports, video export, verification manual, Python wheel | Clean install on all three OSes and all four GPU vendors |
| **9. v2** | Explicit drop test, topology optimization, orientation optimizer, warp prediction, multi-GPU | — |

---

## 13. Top risks and mitigations
- **FP32-only devices stall on ill-conditioned models.** Mitigation: residual watchdog, automatic escalation to CPU FP64, logged.
- **Too many backends to maintain.** Mitigation: a tiny device interface, shared Slang kernels, and the cross-backend verification suite as a gate. Vulkan stays tier 2.
- **Messy real-world geometry.** Mitigation: fTetWild fallback and a 50-part torture corpus in CI.
- **Users trust a wrong number.** Mitigation: singularity detection, error maps, mandatory convergence status in every result and report, and "preview" labelling on the live tier.
- **GPL licence mistakes.** For example: linking GPL-2.0-only CalculiX, letting proprietary libraries into `sv-geom`, or cuDSS terms that conflict with our exception. Mitigation: the two-process split, the CI licence gate, and an FSF or lawyer review of the §7 exception text before the first release.
- **Vendor-specific claims still unverified.** Each needs a check on real hardware:
  - Battlemage FP64.
  - ROCm library coverage on Windows.
  - cuBLAS Ozaki emulation on GeForce.

---

## 14. Decisions needed from you
1. ~~License model~~ **Decided: GPL-3.0-or-later**, with a vendor-library exception and a two-process split (§2.2).
2. ~~Hardware access~~ **Decided: Mac-only for now.** The 5090 is the user's main Windows gaming PC and isn't available yet. That means:
   - Phases 0–3 and the Metal backend are built and verified on the M4 Pro. CUDA work starts once the PC is reachable, e.g. through Windows OpenSSH or a self-hosted CI runner.
   - The CUDA, HIP and SYCL plugins are built against the same C ABI from day one. They compile in CI on hosted Linux/Windows runners, but nothing is verified on a real GPU until hardware is available.
   - **Requirement on a shared gaming PC:** StrainVue must coexist with games. It gets a VRAM budget (e.g. at most 70% of free VRAM, configurable), low-priority CUDA streams and process priority, an "yield GPU when a fullscreen app is running" option, and solves the user can pause or resume.
   - **Later (v1):** `sv worker`, a LAN-only remote-solve daemon. The Mac UI can then send heavy solves to the 5090 PC on the same network. It stays fully local: no cloud, and nothing leaves the user's network.
   - **Still open:** whether AMD Radeon or Intel Arc hardware can be borrowed for those backends.
3. ~~Language~~ **Decided: Rust + C++.**
   - Rust (egui + wgpu) for the app, CLI, data model, assembly, AMG setup and scheduler.
   - C++ for the CUDA, HIP and SYCL plugins and the `sv-geom` worker.
   - MSL/Slang for the Metal and Vulkan kernels.
   - Everything meets at a versioned C ABI.
4. ~~First demo target~~ **Decided (follows from item 2):** Phase 0–1 on this Mac with the CPU path, then Metal.
   - Toolchain to install before Phase 0: Rust via rustup, Xcode command-line tools (Metal compiler), and vcpkg for OCCT/Netgen. Homebrew and CMake are already present.

---

## Key sources
- **GPU specs:**
  - RTX 5090: https://www.techpowerup.com/gpu-specs/geforce-rtx-5090.c4216
  - RX 9070 XT: https://techpowerup.com/gpu-specs/details.c4229
  - Arc B580: https://techpowerup.com/gpu-specs/details.c4244
- **Apple FP64 and Accelerate:**
  - https://developer.apple.com/forums/thread/709663
  - https://developer.apple.com/documentation/accelerate/sparse-solvers-library
- **NVIDIA solvers:**
  - cuDSS: https://docs.nvidia.com/cuda/cudss/latest/release_notes.html
  - AMGX: https://github.com/NVIDIA/AMGX/releases
  - cuBLAS FP64 emulation: https://developer.nvidia.com/blog/unlocking-tensor-core-performance-with-floating-point-emulation-in-cublas/
- **Portable libraries and layers:**
  - Ginkgo: https://github.com/ginkgo-project/ginkgo
  - AMGCL: https://amgcl.readthedocs.io/en/latest/components/backends.html
  - hypre: https://hypre.readthedocs.io/en/latest/solvers-boomeramg.html
  - Slang: https://github.com/shader-slang/shader-slang.github.io/blob/main/features.md
  - wgpu features: https://docs.rs/wgpu-types/29.0.4/wgpu_types/struct.FeaturesWGPU.html
- **Vendor platforms:**
  - ROCm 10.2: https://rocm.docs.amd.com/en/docs-10.2.0/about/release-notes.html
  - oneMKL SYCL sparse: https://www.intel.com/content/www/us/en/docs/onemkl/developer-reference-dpcpp/2026-2/sparse-blas-sycl-functionality.html
- **Backend architecture template (llama.cpp):** https://raw.githubusercontent.com/ggml-org/llama.cpp/master/docs/build.md
- **Mixed-precision FEM:**
  - https://wwwold.mathematik.tu-dortmund.de/%7Egoeddeke/pubs/pdf/Goeddeke_2011_CRT.pdf
  - https://arxiv.org/pdf/2109.01232
- **Matrix-free FEM and topology optimization:**
  - MFEM elasticity: https://arxiv.org/html/2601.08374v2
  - TOF3D topology optimization: https://arxiv.org/abs/2611.12027
- **Geometry and meshing:**
  - OCCT 8.0: https://occt3d.com/dev/content/open-cascade-technology-800-release/index.html
  - Netgen: https://forum.ngsolve.org/t/license/1221
  - fTetWild: https://arxiv.org/abs/1908.03581
  - Gmsh license: https://spdx.org/licenses/Gmsh-exception.html
- **Viewport and UI platform:**
  - WebKitGTK WebGPU bug: https://bugs.webkit.org/show_bug.cgi?id=257694
  - Tauri Linux graphics: https://v2.tauri.app/develop/debug/linux-graphics/
- **Results format (VTKHDF):** https://www.kitware.com/vtkhdf-file-format-2025-status-update/
- **Verification benchmarks:**
  - NAFEMS LE1 (Fusion): https://help.autodesk.com/cloudhelp/ENU/Fusion-Simulate/files/GUID-D258911F-A85E-44C3-A510-74585BA992A2.htm
  - LE10 (Abaqus): https://abaqus-docs.mit.edu/2017/English/SIMACAEBMKRefMap/simabmk-c-le10.htm
- **Competitors:**
  - Fusion cloud move: https://www.autodesk.com/products/fusion-360/blog/heres-why-were-moving-all-simulation-solves-to-the-cloud/
  - Ansys Discovery: https://www.ansys.com/products/3d-design/ansys-discovery/capabilities
- **Materials:**
  - FDM data, Bambu PA6-CF: https://polyalkemi.no/wp-content/uploads/2024/01/Bambu_PA6-CF_Technical_Data_Sheet-v2.pdf
  - MatWeb terms: https://apm.matweb.com/reference/terms.aspx
- **Licensing and redistribution:**
  - FFmpeg: https://www.ffmpeg.org/legal.html
  - CUDA EULA: https://docs.nvidia.com/cuda/eula/index.html

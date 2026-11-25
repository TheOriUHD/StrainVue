# StrainVue verification manual

Each case below runs automatically. The analytical and NAFEMS cases run with `cargo test` and `sv verify`, so a change that breaks accuracy fails the build. The numbers here were measured on 2026-11-25 on an Apple M4 Pro (12 threads), StrainVue 0.0.1. The element is always TET10 (quadratic tetrahedron), solved in FP64.

Reproduce:

```bash
sv verify --convergence
```

```bash
sv verify --refine 2
```

```bash
cargo test --workspace --release
```

## 1. Analytical and benchmark cases (`sv verify`)

| Case | Quantity | Reference | Default mesh | Error | Refined ×2 | Error | Tolerance |
|---|---|---|---|---|---|---|---|
| Cantilever 100×10×10 mm, 100 N end shear | tip deflection | −0.19193 mm (Timoshenko, Cowper κ) | −0.19041 | 0.79 % | −0.19058 | 0.71 % | 1 % |
| | σxx, mid-span top fibre | 30.000 MPa (Mc/I) | 30.064 | 0.21 % | 30.016 | 0.05 % | 2 % |
| | reaction Fz | 100 N | 100.000 | 0 | 100.000 | 0 | 1e-6 |
| Lamé thick cylinder a=10, b=20 mm, p=100 MPa, plane strain | u_r at a | 0.009080 mm | | 0.016 % | | 0.003 % | 0.5 % |
| | σθ at a | 166.667 MPa | 166.850 | 0.11 % | 166.715 | 0.03 % | 2 % |
| | σθ at b | 66.667 MPa | 66.674 | 0.01 % | 66.669 | 0.003 % | 2 % |
| Kirsch: 200×200 mm plate, r=5 mm hole, 10 MPa | Kt at hole edge | 3.0 (infinite plate) | 3.041 | 1.36 % | 3.031 | 1.02 % | 3 % |
| | σyy at (a, 0) | −10 MPa | −10.13 | 1.3 % | −10.25 | 2.5 % | 8 % |
| **NAFEMS LE1** elliptic membrane | σyy at D | **92.7 MPa** | 92.32 | 0.41 % | 92.75 | 0.05 % | 1 % |

Notes:

- **Cantilever.** The tip deflection converges to about 0.7 % below Timoshenko theory, not to zero. The 3D model clamps the whole end face, which stops the Poisson contraction there and stiffens the bar slightly compared with beam theory. Mesh refinement study:

  | Cells | DOF | u_z (mm) | Error vs theory | ZZ estimate | Time |
  |---|---|---|---|---|---|
  | 10×1×1 | 567 | −0.18729 | 2.42 % | 7.0 % | 0.01 s |
  | 20×2×2 | 3,075 | −0.18983 | 1.10 % | 3.5 % | 0.08 s |
  | 40×4×4 | 19,683 | −0.19041 | 0.79 % | 1.8 % | 0.17 s |
  | 80×8×8 | 139,587 | −0.19058 | 0.71 % | 1.1 % | 0.76 s |

- **Kirsch.** 3.0 is the infinite thin-plate value. The model has a finite width (a/W = 0.05) and a finite thickness (t/a = 0.2, read at the mid-plane), and both raise the peak slightly. A converged value of about 3.03 is consistent with that.
- **NAFEMS LE1.** Three resolutions give 91.11, 92.32 and 92.75 MPa against the 92.7 MPa target (NAFEMS TNSB Rev. 3), converging monotonically.

## 2. Element and solver tests (`cargo test`)

| Test | What it proves |
|---|---|
| Patch test on a distorted mesh | A linear displacement field prescribed on the boundary is reproduced exactly inside (1e-10), with constant stress |
| Rigid-body test | Element stiffness times all six rigid-body motions gives zero force |
| Shape functions and quadrature | Partition of unity, Kronecker property, and exact element volume |
| Determinism | The stiffness matrix is bit-identical with 1 and 8 threads, thanks to element colouring with no atomics |
| SpGEMM, transpose, add | Sparse kernels match dense arithmetic |
| Mass matrix | The consistent TET10 mass sums to the element mass, and the total mass of a box is exact |
| Modal cantilever | f₁ is within 3 % of Euler–Bernoulli (835 Hz), and the square section has two equal bending modes |
| Transversely isotropic material | With equal properties it reduces to isotropic, for any axis; an axis along x is soft in x |
| FDM tensile bar | Stretch along and across the layers matches E_z and E_xy within 0.1 %. The safety factors equal the Z and XY strengths exactly, and the interlayer safety equals Z strength / stress |
| Failure criterion | For isotropic zones it is identical to von Mises / strength |
| Symmetry | A half model with a frictionless plane matches the full model |
| Equilibrium | Reactions balance the applied loads to better than 1e-8 on every study |

### Thermal, buckling and load test

| Test | Reference | Result |
|---|---|---|
| Slab conduction 100 → 20 °C | Linear profile, q = kΔT/L | Exact (1e-8) |
| Convection-cooled fin, 2 W input | Heat in = heat out | Balanced to 1e-6 W |
| Restrained steel bar heated 80 K | σxx = −EαΔT = −191.9 MPa | Within 1e-6, other components zero |
| Clamped-free column 200×10×10 (sv-fem and study) | Euler P_cr = π²EI/4L² | Within 3 %, equal modes for the square section |
| Strut 300×12×6 Al (example) | Euler factor 4.080 | 4.093 (0.3 %); modes 2 and 3 at 4× and 9× as expected |
| Bolt load on a plate hole | Resultant equals the applied force; head on the correct side | Exact |
| Hole detection on bracket.step | Ø8 and Ø10 holes | Both found |
| Load test, steel cantilever 100×10×10 | Beam theory first yield 62.9 kg (root stress M·c/I) | First yield just below that (the 3D clamp adds stress); break / yield = UTS / yield exactly; buckling irrelevant |
| Load test, bracket (`sv test`) | Earlier static solve: 1500 N, SF 1.175 → 179.7 kg | 179.7, 177.1 and 174.9 kg on 52k, 101k and 246k DOF |
| Live ramp vs direct answer, steel cantilever | Linear: the stepped ramp must land on the one-solve failure load | Within 0.1 %, monotonic steps, one first-failure and one break event |

### Contact and bolt preload

| Test | Reference | Result |
|---|---|---|
| Block on a frictionless floor, pressed at one end and pulled at the other | Equilibrium; the pulled end must lift off | Partial contact, pulled end lifts, net reaction 75 N to 1e-3 |
| Plate on the floor, pinned at one edge, pulled up at the other | Contact must only push | Under 20 % of the floor stays in contact; the floor force is never tensile |
| Preloaded bolt joint (M8 8.8, 10 kN) in a plate on the floor | Joint diagram: tension = preload at rest; below separation the bolt sees only part of the load; well past it, tension ≥ the load | 10 000 N at rest (1e-6). Floor carries the clamp force (1e-3). With 4 kN, tension is between 10 and 14 kN. With 30 kN the joint opens and tension is 30–39 kN. Equilibrium 1e-6 throughout |
| Bracket joint (`bracket-preload.svs.toml`) | M6 8.8 at 8 kN, wall contact | Tension 8.37 kN (69 % of proof), 29 % of the flange face in contact, equilibrium 9e-11, 11 s on 52k DOF |
| Bracket joint load test | Rigid-bolt model: 179.7 kg | 173.1 kg (52k DOF), 172.0 kg (101k DOF): the elastic joint carries slightly less |

### Desktop app (end-to-end UI tests)

`cargo test -p sv-app --test ui_flows` drives the real app (wgpu rendering included) with clicks on buttons and on the 3D part:

| Flow | Checked |
|---|---|
| Click the wall hole → Screw; click the base hole → Weight | A bolt support and a weight hanging on a bolt are created; direction buttons change the load at once |
| Solve with aluminium, then steel 4140 | Verdict shown; safety factors in the ratio of the yield strengths (655 / 276) |
| Breaking test | Live steps; first damage equals the solve's safety factor within 2 % |
| Force on a held face | Flagged as going straight into the support (no "unbreakable" result) |
| Advanced: printed PLA, force on the base, vibration | Layer lines and build plate drawn; finite safety factor; modes solved with their own colour range |

## 3. Accelerator consistency

Every accelerated path must reproduce the FP64 CPU solution:

| Path | Test | Max difference vs CPU |
|---|---|---|
| GPU (wgpu/Metal), V-cycle preconditioner | `gpu_matches_cpu_when_available`, `sv bench` | ≤ 3e-11 (relative, 20k to 1M DOF) |
| GPU resident (FP32 PCG + FP64 refinement) | same | ≤ 1e-7 (accepted floor 1e-8 relative residual) |
| Native plugin ABI (reference C backend) | `reference_backend_matches_cpu_vcycle` | V-cycle output within 1e-4 (FP32) |

## 4. Performance reference (M4 Pro, 12 CPU threads, 16-core GPU)

| Model | DOF | Device | Solve | End to end |
|---|---|---|---|---|
| Cantilever | 1.05 M | CPU, AMG | 2.98 s | 5.05 s |
| Cantilever | 1.05 M | GPU V-cycle (Metal) | 2.16 s | 4.31 s |
| Printed bracket (FDM, 2 zones) | 2.53 M | GPU V-cycle (Metal) | 7.98 s | 29.5 s wall (including meshing, AMG setup and post-processing; 10 GB RAM) |
| Bracket modal, 6 modes | 51 k | CPU, LOBPCG + AMG | 4.9 s | |

One earlier run of the 2.53M-DOF case took 424 s. It did not reproduce after Gmsh meshing was made deterministic; the cause is unconfirmed, possibly memory pressure from other processes.

## 5. Known limitations

- **Stress singularities.** Peak stresses at sharp re-entrant corners or point-like supports grow with mesh refinement. StrainVue warns when the peak sits on a constrained node and reports the ZZ error estimate.
- **FDM printed parts.**
  - Infill homogenisation (ρ^1.5) and the default Z/XY ratios are estimates.
  - Results depend on how the mesh resolves the wall/infill split. A mesh study of the printed bracket gave governing safety factors of 1.48, 1.15 and 1.31 at element sizes of 1.2, 0.8 and 0.6 mm.
  - Use printed-part results to compare designs and orientations at the same mesh, not as absolute allowables.
- **Not yet verified.** NAFEMS LE10, LE11 and the FV free-vibration set (target values to be taken from the NAFEMS publication), and the modal benchmarks beyond the cantilever.

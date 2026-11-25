# StrainVue

StrainVue is a fully local structural simulator. It runs on any GPU vendor and any OS, from both a desktop app and a CLI.
See [PLAN.md](PLAN.md) for the architecture and roadmap.

**Status: Phase 0.**
- CPU reference solver: linear elastic statics on quadratic tetrahedra (TET10), in FP64.
- Deterministic parallel assembly on all cores.
- Jacobi-preconditioned CG solver.
- VTU export for ParaView.
- `sv verify` checks results against beam theory.

## Build

Requires Rust 1.95+ (rustup). On macOS with Homebrew:

```bash
export PATH=/opt/homebrew/opt/rustup/bin:$PATH
```

```bash
cargo build --release
```

```bash
cargo test --workspace
```

## Use

```bash
./target/release/sv verify --convergence
```

```bash
./target/release/sv verify --json
```

```bash
./target/release/sv devices
```

`sv verify` writes three files to `out/`:
- `cantilever.vtu`: displacement, von Mises and the stress tensor at the nodes. Open it in ParaView.
- `cantilever.json`: the machine-readable report.
- `cantilever_convergence.json`: the mesh refinement study (only with `--convergence`).

Exit codes:
- `0`: all checks pass.
- `1`: a check failed or the solver did not converge.
- `2`: an error occurred.

## Layout

| Crate | Purpose |
|---|---|
| `sv-mesh` | Mesh types, structured box generator, TET4→TET10 promotion, boundary faces |
| `sv-fem` | TET10 element, coloured parallel assembly, Dirichlet/traction/pressure BCs, PCG, stress recovery, reactions |
| `sv-io` | VTU writer |
| `sv-verify` | Verification cases with analytical references |
| `sv-cli` | The `sv` binary |

## Licence

GPL-3.0-or-later. See [LICENSE](LICENSE). The vendor-library linking exception described in PLAN.md §2.2 will be added before the first GPU backend lands.

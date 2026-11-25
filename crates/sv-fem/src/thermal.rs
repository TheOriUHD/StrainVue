//! Steady-state heat conduction on TET10 meshes: −∇·(k∇T) = 0 with fixed
//! temperatures, heat flux and convection boundaries.
//!
//! Units follow the model: mm, W, K (or °C). Conductivity in W/(mm·K),
//! heat flux in W/mm², convection coefficient in W/(mm²·K).

use crate::amg::{Amg, AmgOptions};
use crate::assembly::{Coloring, Csr, NodeGraph, SharedMut};
use crate::bc::{Dirichlet, apply_dirichlet, tri6_shape};
use crate::solver::{PcgOptions, SolveStats, pcg};
use crate::tet10;
use rayon::prelude::*;
use sv_mesh::{BoundaryFace, Mesh, Point};

/// Scalar CSR pattern: one row per node.
fn scalar_pattern(graph: &NodeGraph) -> Csr {
    let n = graph.adj.len();
    let mut row_ptr = Vec::with_capacity(n + 1);
    row_ptr.push(0);
    for a in &graph.adj {
        row_ptr.push(row_ptr.last().unwrap() + a.len());
    }
    let cols: Vec<u32> = graph.adj.iter().flatten().copied().collect();
    Csr { nrows: n, ncols: n, vals: vec![0.0; cols.len()], row_ptr, cols }
}

/// Conductivity matrix ∫ k ∇Nᵀ∇N dV with per-element conductivity.
pub fn assemble_conductivity(mesh: &Mesh, k: &[f64], graph: &NodeGraph, coloring: &Coloring) -> Csr {
    let mut m = scalar_pattern(graph);
    let vals = SharedMut::new(&mut m.vals);
    let row_ptr = &m.row_ptr;
    coloring.for_each(|e| {
        let x = mesh.element_coords(e);
        let t = &mesh.tets[e];
        let mut ke = [[0.0; 10]; 10];
        for (p, w) in tet10::GAUSS4 {
            let (g, det) = tet10::gradients(&x, p);
            let f = k[e] * w * det;
            for a in 0..10 {
                for b in 0..10 {
                    ke[a][b] += f * (g[a][0] * g[b][0] + g[a][1] * g[b][1] + g[a][2] * g[b][2]);
                }
            }
        }
        for a in 0..10 {
            let ga = t[a] as usize;
            for b in 0..10 {
                let pos = graph.adj[ga].binary_search(&t[b]).expect("pattern");
                // SAFETY: elements of one colour share no nodes.
                unsafe { *vals.get(row_ptr[ga] + pos) += ke[a][b] };
            }
        }
    });
    m
}

/// 6-point triangle rule, exact to degree 4 (needed for N·N on TRI6).
const TRI6PT: [(f64, f64, f64); 6] = [
    (0.445948490915965, 0.445948490915965, 0.111690794839005),
    (0.108103018168070, 0.445948490915965, 0.111690794839005),
    (0.445948490915965, 0.108103018168070, 0.111690794839005),
    (0.091576213509771, 0.091576213509771, 0.054975871827661),
    (0.816847572980459, 0.091576213509771, 0.054975871827661),
    (0.091576213509771, 0.816847572980459, 0.054975871827661),
];

fn area_element(x: &[Point; 6], s: f64, t: f64) -> f64 {
    let l = [1.0 - s - t, s, t];
    let dl = [[-1.0, -1.0], [1.0, 0.0], [0.0, 1.0]];
    let mut d = [[0.0; 2]; 6];
    for i in 0..3 {
        for c in 0..2 {
            d[i][c] = (4.0 * l[i] - 1.0) * dl[i][c];
        }
    }
    for (k, (a, b)) in [(0, 1), (1, 2), (2, 0)].into_iter().enumerate() {
        for c in 0..2 {
            d[3 + k][c] = 4.0 * (l[b] * dl[a][c] + l[a] * dl[b][c]);
        }
    }
    let mut xs = [0.0; 3];
    let mut xt = [0.0; 3];
    for i in 0..6 {
        for a in 0..3 {
            xs[a] += d[i][0] * x[i][a];
            xt[a] += d[i][1] * x[i][a];
        }
    }
    let n = [xs[1] * xt[2] - xs[2] * xt[1], xs[2] * xt[0] - xs[0] * xt[2], xs[0] * xt[1] - xs[1] * xt[0]];
    (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt()
}

/// Thermal boundary condition on a set of faces.
#[derive(Clone, Debug)]
pub enum ThermalBc {
    /// Fixed temperature.
    Temperature { faces: Vec<BoundaryFace>, value: f64 },
    /// Total heat input in W, spread uniformly over the area (negative = removed).
    Heat { faces: Vec<BoundaryFace>, power: f64 },
    /// Convection to an ambient temperature, h in W/(mm²·K).
    Convection { faces: Vec<BoundaryFace>, h: f64, ambient: f64 },
}

pub struct ThermalSolution {
    /// Temperature per node.
    pub temperature: Vec<f64>,
    /// Heat flux vector −k∇T per node (W/mm²), averaged over adjacent elements.
    pub flux: Vec<[f64; 3]>,
    /// Net heat flowing into the part through each boundary condition (W).
    pub heat_flows: Vec<f64>,
    pub stats: SolveStats,
    pub solve_s: f64,
}

fn face_coords(mesh: &Mesh, f: &BoundaryFace) -> [Point; 6] {
    f.nodes.map(|n| mesh.nodes[n as usize])
}

pub fn solve_thermal(
    mesh: &Mesh,
    conductivity: &[f64],
    bcs: &[ThermalBc],
    opts: &PcgOptions,
    amg: &AmgOptions,
) -> ThermalSolution {
    let t0 = std::time::Instant::now();
    let n = mesh.nodes.len();
    let graph = NodeGraph::build(mesh);
    let coloring = Coloring::build(mesh);
    let mut k = assemble_conductivity(mesh, conductivity, &graph, &coloring);
    let mut rhs = vec![0.0; n];
    let mut fixed = Dirichlet::new(n);

    // Convection adds h·∫NᵢNⱼ to K and h·T∞·∫Nᵢ to the load; heat input adds q·∫Nᵢ.
    let add_k = |k: &mut Csr, i: usize, j: usize, v: f64| {
        let (s, e) = (k.row_ptr[i], k.row_ptr[i + 1]);
        let pos = k.cols[s..e].binary_search(&(j as u32)).expect("face nodes share an element");
        k.vals[s + pos] += v;
    };
    for bc in bcs {
        match bc {
            ThermalBc::Temperature { faces, value } => {
                for f in faces {
                    for &nd in &f.nodes {
                        fixed.value[nd as usize] = Some(*value);
                    }
                }
            }
            ThermalBc::Heat { faces, power } => {
                let area: f64 = faces.iter().map(|f| crate::bc::face_area(mesh, f)).sum();
                let q = power / area.max(f64::MIN_POSITIVE);
                for f in faces {
                    let x = face_coords(mesh, f);
                    for &(s, t, w) in &TRI6PT {
                        let da = w * area_element(&x, s, t);
                        let nn = tri6_shape(s, t);
                        for i in 0..6 {
                            rhs[f.nodes[i] as usize] += q * nn[i] * da;
                        }
                    }
                }
            }
            ThermalBc::Convection { faces, h, ambient } => {
                for f in faces {
                    let x = face_coords(mesh, f);
                    for &(s, t, w) in &TRI6PT {
                        let da = w * area_element(&x, s, t);
                        let nn = tri6_shape(s, t);
                        for i in 0..6 {
                            rhs[f.nodes[i] as usize] += h * ambient * nn[i] * da;
                            for j in 0..6 {
                                add_k(&mut k, f.nodes[i] as usize, f.nodes[j] as usize, h * nn[i] * nn[j] * da);
                            }
                        }
                    }
                }
            }
        }
    }
    let k_full = k.clone();
    let rhs_full = rhs.clone();
    apply_dirichlet(&mut k, &mut rhs, &fixed);
    let mut temp: Vec<f64> = fixed.value.iter().map(|v| v.unwrap_or(0.0)).collect();
    let fixed_rows: Vec<bool> = fixed.value.iter().map(Option::is_some).collect();
    let ns: Vec<[f64; 6]> =
        fixed_rows.iter().map(|&f| if f { [0.0; 6] } else { [1.0, 0.0, 0.0, 0.0, 0.0, 0.0] }).collect();
    let mut pre = Amg::new(k.clone(), ns, 1, amg);
    let stats = pcg(&k, &rhs, &mut temp, &mut pre, opts);

    // Heat flow through each BC: residual of the unconstrained system on its nodes.
    let mut r = vec![0.0; n];
    k_full.spmv(&temp, &mut r);
    let residual: Vec<f64> = r.iter().zip(&rhs_full).map(|(a, b)| a - b).collect();
    let heat_flows = bcs
        .iter()
        .map(|bc| match bc {
            ThermalBc::Temperature { faces, .. } => {
                let mut nodes: Vec<usize> = faces.iter().flat_map(|f| f.nodes.iter().map(|&v| v as usize)).collect();
                nodes.sort_unstable();
                nodes.dedup();
                // Heat entering the part through fixed-temperature faces.
                nodes.iter().map(|&i| residual[i]).sum()
            }
            ThermalBc::Heat { power, .. } => *power,
            ThermalBc::Convection { faces, h, ambient } => {
                let mut q = 0.0;
                for f in faces {
                    let x = face_coords(mesh, f);
                    for &(s, t, w) in &TRI6PT {
                        let da = w * area_element(&x, s, t);
                        let nn = tri6_shape(s, t);
                        let tp: f64 = (0..6).map(|i| nn[i] * temp[f.nodes[i] as usize]).sum();
                        q += h * (ambient - tp) * da;
                    }
                }
                q
            }
        })
        .collect();

    // Nodal flux.
    let mut sum = vec![[0.0; 3]; n];
    let mut count = vec![0u32; n];
    for (e, t) in mesh.tets.iter().enumerate() {
        let x = mesh.element_coords(e);
        for (a, &node) in t.iter().enumerate() {
            let (g, _) = tet10::gradients(&x, tet10::NODE_NATURAL[a]);
            let mut grad = [0.0; 3];
            for (b, &nb) in t.iter().enumerate() {
                for c in 0..3 {
                    grad[c] += g[b][c] * temp[nb as usize];
                }
            }
            for c in 0..3 {
                sum[node as usize][c] -= conductivity[e] * grad[c];
            }
            count[node as usize] += 1;
        }
    }
    let flux = sum.par_iter().zip(&count).map(|(s, &c)| s.map(|v| v / c.max(1) as f64)).collect();
    ThermalSolution { temperature: temp, flux, heat_flows, stats, solve_s: t0.elapsed().as_secs_f64() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn faces_at(mesh: &Mesh, axis: usize, v: f64) -> Vec<BoundaryFace> {
        mesh.boundary_faces()
            .into_iter()
            .filter(|f| f.nodes.iter().all(|&n| (mesh.nodes[n as usize][axis] - v).abs() < 1e-9))
            .collect()
    }

    #[test]
    fn slab_conduction_is_linear() {
        // Bar 100 mm, T = 100 at x = 0 and 20 at x = 100: linear profile, q = k ΔT / L.
        let mesh = sv_mesh::to_tet10(&sv_mesh::box_tet4([100.0, 10.0, 10.0], [10, 2, 2]));
        let k = 0.167; // aluminium, W/(mm K)
        let bcs = vec![
            ThermalBc::Temperature { faces: faces_at(&mesh, 0, 0.0), value: 100.0 },
            ThermalBc::Temperature { faces: faces_at(&mesh, 0, 100.0), value: 20.0 },
        ];
        let sol = solve_thermal(
            &mesh,
            &vec![k; mesh.tets.len()],
            &bcs,
            &PcgOptions { rel_tol: 1e-12, max_iter: 2000 },
            &Default::default(),
        );
        for (i, p) in mesh.nodes.iter().enumerate() {
            assert!((sol.temperature[i] - (100.0 - 0.8 * p[0])).abs() < 1e-8);
        }
        let q = k * 80.0 / 100.0 * 100.0; // W through 100 mm²
        assert!((sol.heat_flows[0] - q).abs() < 1e-6 * q, "{}", sol.heat_flows[0]);
        assert!((sol.heat_flows[0] + sol.heat_flows[1]).abs() < 1e-8);
    }

    #[test]
    fn fin_with_convection_balances_heat() {
        let mesh = sv_mesh::to_tet10(&sv_mesh::box_tet4([50.0, 10.0, 2.0], [20, 4, 2]));
        let all = mesh.boundary_faces();
        let hot = faces_at(&mesh, 0, 0.0);
        let cooled: Vec<_> = all.into_iter().filter(|f| !hot.contains(f)).collect();
        let bcs = vec![
            ThermalBc::Heat { faces: hot, power: 2.0 },
            ThermalBc::Convection { faces: cooled, h: 25e-6, ambient: 20.0 },
        ];
        let sol = solve_thermal(&mesh, &vec![0.167; mesh.tets.len()], &bcs, &Default::default(), &Default::default());
        // All heat put in leaves by convection.
        assert!((sol.heat_flows[0] + sol.heat_flows[1]).abs() < 1e-6, "{:?}", sol.heat_flows);
        assert!(sol.temperature.iter().all(|&t| t > 20.0));
    }
}

//! Mesh data structures and generators for StrainVue.
//!
//! The solver works on quadratic tetrahedra (TET10) using the VTK
//! `VTK_QUADRATIC_TETRA` node ordering: corners 0..4, then mid-edge nodes on
//! edges (0,1), (1,2), (2,0), (0,3), (1,3), (2,3).

use std::collections::HashMap;

pub mod msh;

pub type Point = [f64; 3];

/// Corner pairs of the six TET10 mid-edge nodes, in VTK order.
pub const TET10_EDGES: [(usize, usize); 6] = [(0, 1), (1, 2), (2, 0), (0, 3), (1, 3), (2, 3)];

/// Corner triples of the four faces of a positively oriented tetrahedron,
/// wound so that the right-hand normal points out of the element.
pub const TET_FACES: [[usize; 3]; 4] = [[0, 2, 1], [0, 1, 3], [1, 2, 3], [0, 3, 2]];

/// Local index (4..10) of the mid-edge node between corners `i` and `j`.
pub fn tet10_mid(i: usize, j: usize) -> usize {
    TET10_EDGES
        .iter()
        .position(|&(a, b)| (a == i && b == j) || (a == j && b == i))
        .map(|k| 4 + k)
        .unwrap_or_else(|| panic!("({i},{j}) is not a tetrahedron edge"))
}

/// Linear tetrahedral mesh.
#[derive(Clone, Debug, Default)]
pub struct Tet4Mesh {
    pub nodes: Vec<Point>,
    pub tets: Vec<[u32; 4]>,
}

/// Quadratic tetrahedral mesh (TET10).
#[derive(Clone, Debug, Default)]
pub struct Mesh {
    pub nodes: Vec<Point>,
    pub tets: Vec<[u32; 10]>,
    /// Named boundary surface groups (e.g. Gmsh physical surfaces or CAD faces).
    pub groups: Vec<FaceGroup>,
}

/// A named set of boundary faces, keyed by their sorted corner node triple.
#[derive(Clone, Debug, Default)]
pub struct FaceGroup {
    pub name: String,
    pub faces: std::collections::HashSet<[u32; 3]>,
}

impl BoundaryFace {
    /// Sorted corner triple, the key used by [`FaceGroup`].
    pub fn key(&self) -> [u32; 3] {
        let mut k = [self.nodes[0], self.nodes[1], self.nodes[2]];
        k.sort_unstable();
        k
    }
}

/// A boundary face of a TET10 mesh as a 6-node triangle (TRI6):
/// corners a, b, c (outward winding), then mid-edge nodes ab, bc, ca.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoundaryFace {
    pub elem: u32,
    pub local_face: u8,
    pub nodes: [u32; 6],
}

fn sub(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: Point, b: Point) -> Point {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Six times the signed volume of the tetrahedron (p0, p1, p2, p3).
pub fn tet_volume6(p0: Point, p1: Point, p2: Point, p3: Point) -> f64 {
    dot(cross(sub(p1, p0), sub(p2, p0)), sub(p3, p0))
}

/// Structured box `[0,size]` split into `n` cells per axis, each cell cut into
/// six tetrahedra around its main diagonal (Kuhn/Freudenthal split).
/// The split is conforming: neighbouring cells pick the same face diagonals.
pub fn box_tet4(size: Point, n: [usize; 3]) -> Tet4Mesh {
    let [nx, ny, nz] = n;
    assert!(nx > 0 && ny > 0 && nz > 0, "box needs at least one cell per axis");
    let idx = |i: usize, j: usize, k: usize| (i + (nx + 1) * (j + (ny + 1) * k)) as u32;

    let mut nodes = Vec::with_capacity((nx + 1) * (ny + 1) * (nz + 1));
    for k in 0..=nz {
        for j in 0..=ny {
            for i in 0..=nx {
                nodes.push([
                    size[0] * i as f64 / nx as f64,
                    size[1] * j as f64 / ny as f64,
                    size[2] * k as f64 / nz as f64,
                ]);
            }
        }
    }

    const PERMS: [[usize; 3]; 6] = [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]];
    let mut tets = Vec::with_capacity(6 * nx * ny * nz);
    for k in 0..nz {
        for j in 0..ny {
            for i in 0..nx {
                for perm in PERMS {
                    // Walk from the cell's low corner to its high corner one axis at a time.
                    let mut c = [i, j, k];
                    let mut tet = [idx(c[0], c[1], c[2]); 4];
                    for (step, &axis) in perm.iter().enumerate() {
                        c[axis] += 1;
                        tet[step + 1] = idx(c[0], c[1], c[2]);
                    }
                    let p = tet.map(|v| nodes[v as usize]);
                    if tet_volume6(p[0], p[1], p[2], p[3]) < 0.0 {
                        tet.swap(1, 2);
                    }
                    tets.push(tet);
                }
            }
        }
    }
    Tet4Mesh { nodes, tets }
}

/// Promote a linear tet mesh to TET10 by inserting one shared node per edge.
pub fn to_tet10(m: &Tet4Mesh) -> Mesh {
    let mut nodes = m.nodes.clone();
    let mut edge_node: HashMap<(u32, u32), u32> = HashMap::with_capacity(m.tets.len() * 2);
    let mut tets = Vec::with_capacity(m.tets.len());
    for t in &m.tets {
        let mut e = [0u32; 10];
        e[..4].copy_from_slice(t);
        for (k, &(a, b)) in TET10_EDGES.iter().enumerate() {
            let (na, nb) = (t[a], t[b]);
            let key = if na < nb { (na, nb) } else { (nb, na) };
            let id = match edge_node.get(&key) {
                Some(&id) => id,
                None => {
                    let (pa, pb) = (nodes[na as usize], nodes[nb as usize]);
                    nodes.push([(pa[0] + pb[0]) * 0.5, (pa[1] + pb[1]) * 0.5, (pa[2] + pb[2]) * 0.5]);
                    let id = (nodes.len() - 1) as u32;
                    edge_node.insert(key, id);
                    id
                }
            };
            e[4 + k] = id;
        }
        tets.push(e);
    }
    Mesh { nodes, tets, groups: Vec::new() }
}

/// TET10 mesh of the image of the unit cube under `map`, with `n` cells per
/// parametric axis (Kuhn split). Mid-edge nodes are mapped too, so curved
/// boundaries (arcs, ellipses) are represented isoparametrically.
///
/// `map` must be injective and orientation-consistent; elements are flipped
/// to positive orientation individually if the map reverses orientation.
pub fn mapped_tet10(n: [usize; 3], map: impl Fn([f64; 3]) -> Point) -> Mesh {
    let [nx, ny, nz] = n;
    assert!(nx > 0 && ny > 0 && nz > 0);
    // Every Kuhn TET10 node lies on the grid refined twice, and every point of that grid is used.
    let (fx, fy, fz) = (2 * nx + 1, 2 * ny + 1, 2 * nz + 1);
    let fidx = |i: usize, j: usize, k: usize| (i + fx * (j + fy * k)) as u32;
    let mut nodes = Vec::with_capacity(fx * fy * fz);
    for k in 0..fz {
        for j in 0..fy {
            for i in 0..fx {
                nodes.push(map([i as f64 / (fx - 1) as f64, j as f64 / (fy - 1) as f64, k as f64 / (fz - 1) as f64]));
            }
        }
    }
    const PERMS: [[usize; 3]; 6] = [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]];
    let mut tets = Vec::with_capacity(6 * nx * ny * nz);
    for k in 0..nz {
        for j in 0..ny {
            for i in 0..nx {
                for perm in PERMS {
                    let mut c = [2 * i, 2 * j, 2 * k];
                    let mut corners = [c; 4];
                    for (step, &axis) in perm.iter().enumerate() {
                        c[axis] += 2;
                        corners[step + 1] = c;
                    }
                    let p = corners.map(|q| nodes[fidx(q[0], q[1], q[2]) as usize]);
                    if tet_volume6(p[0], p[1], p[2], p[3]) < 0.0 {
                        corners.swap(1, 2);
                    }
                    let mut t = [0u32; 10];
                    for a in 0..4 {
                        t[a] = fidx(corners[a][0], corners[a][1], corners[a][2]);
                    }
                    for (e, &(a, b)) in TET10_EDGES.iter().enumerate() {
                        let m = [0, 1, 2].map(|d| (corners[a][d] + corners[b][d]) / 2);
                        t[4 + e] = fidx(m[0], m[1], m[2]);
                    }
                    tets.push(t);
                }
            }
        }
    }
    Mesh { nodes, tets, groups: Vec::new() }
}

impl Mesh {
    /// Element node coordinates.
    pub fn element_coords(&self, e: usize) -> [Point; 10] {
        self.tets[e].map(|n| self.nodes[n as usize])
    }

    /// Axis-aligned bounding box (min, max).
    pub fn bbox(&self) -> (Point, Point) {
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for p in &self.nodes {
            for a in 0..3 {
                lo[a] = lo[a].min(p[a]);
                hi[a] = hi[a].max(p[a]);
            }
        }
        (lo, hi)
    }

    /// Index of the node closest to `p`.
    pub fn nearest_node(&self, p: Point) -> usize {
        let d2 = |q: &Point| (0..3).map(|a| (q[a] - p[a]).powi(2)).sum::<f64>();
        (0..self.nodes.len())
            .min_by(|&a, &b| d2(&self.nodes[a]).total_cmp(&d2(&self.nodes[b])))
            .expect("mesh has no nodes")
    }

    /// Faces that belong to exactly one element, sorted by (element, face).
    pub fn boundary_faces(&self) -> Vec<BoundaryFace> {
        let mut seen: HashMap<[u32; 3], (u32, u8, u32)> = HashMap::with_capacity(self.tets.len() * 2);
        for (e, t) in self.tets.iter().enumerate() {
            for (f, corners) in TET_FACES.iter().enumerate() {
                let mut key = corners.map(|c| t[c]);
                key.sort_unstable();
                seen.entry(key).and_modify(|v| v.2 += 1).or_insert((e as u32, f as u8, 1));
            }
        }
        let mut faces: Vec<BoundaryFace> = seen
            .into_values()
            .filter(|&(_, _, count)| count == 1)
            .map(|(e, f, _)| {
                let t = &self.tets[e as usize];
                let [a, b, c] = TET_FACES[f as usize];
                BoundaryFace {
                    elem: e,
                    local_face: f,
                    nodes: [t[a], t[b], t[c], t[tet10_mid(a, b)], t[tet10_mid(b, c)], t[tet10_mid(c, a)]],
                }
            })
            .collect();
        faces.sort_unstable_by_key(|f| (f.elem, f.local_face));
        faces
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_counts_and_orientation() {
        let m4 = box_tet4([2.0, 1.0, 1.0], [4, 2, 2]);
        assert_eq!(m4.nodes.len(), 5 * 3 * 3);
        assert_eq!(m4.tets.len(), 6 * 16);
        let mut vol = 0.0;
        for t in &m4.tets {
            let p = t.map(|v| m4.nodes[v as usize]);
            let v6 = tet_volume6(p[0], p[1], p[2], p[3]);
            assert!(v6 > 0.0);
            vol += v6 / 6.0;
        }
        assert!((vol - 2.0).abs() < 1e-12);
    }

    #[test]
    fn tet10_nodes_land_on_doubled_grid() {
        // Every Kuhn edge midpoint is a point of the grid refined twice, so the
        // TET10 node count equals (2nx+1)(2ny+1)(2nz+1).
        let m = to_tet10(&box_tet4([1.0; 3], [3, 2, 2]));
        assert_eq!(m.nodes.len(), 7 * 5 * 5);
    }

    #[test]
    fn mapped_identity_matches_box() {
        let a = to_tet10(&box_tet4([2.0, 1.0, 1.0], [3, 2, 2]));
        let b = mapped_tet10([3, 2, 2], |p| [2.0 * p[0], p[1], p[2]]);
        assert_eq!(a.nodes.len(), b.nodes.len());
        assert_eq!(a.tets.len(), b.tets.len());
        // Same total volume and all positive.
        let vol = |m: &Mesh| {
            m.tets
                .iter()
                .map(|t| {
                    tet_volume6(
                        m.nodes[t[0] as usize],
                        m.nodes[t[1] as usize],
                        m.nodes[t[2] as usize],
                        m.nodes[t[3] as usize],
                    ) / 6.0
                })
                .sum::<f64>()
        };
        assert!((vol(&a) - 2.0).abs() < 1e-12 && (vol(&b) - 2.0).abs() < 1e-12);
        // Reversed map still yields positive elements.
        let c = mapped_tet10([2, 2, 2], |p| [-p[0], p[1], p[2]]);
        assert!(c.tets.iter().all(|t| tet_volume6(
            c.nodes[t[0] as usize],
            c.nodes[t[1] as usize],
            c.nodes[t[2] as usize],
            c.nodes[t[3] as usize]
        ) > 0.0));
    }

    #[test]
    fn boundary_is_closed_box_surface() {
        let m = to_tet10(&box_tet4([1.0; 3], [2, 2, 2]));
        let faces = m.boundary_faces();
        // Each of the 6 box sides: 2x2 cells, 2 triangles per cell.
        assert_eq!(faces.len(), 6 * 4 * 2);
        // Outward normals: the sum of area vectors over a closed surface is zero.
        let mut s = [0.0; 3];
        for f in &faces {
            let p = [0, 1, 2].map(|i| m.nodes[f.nodes[i] as usize]);
            let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
            // Outward: points away from the box centre.
            let c = [
                (p[0][0] + p[1][0] + p[2][0]) / 3.0 - 0.5,
                (p[0][1] + p[1][1] + p[2][1]) / 3.0 - 0.5,
                (p[0][2] + p[1][2] + p[2][2]) / 3.0 - 0.5,
            ];
            assert!(dot(n, c) > 0.0, "inward face {f:?}");
            for a in 0..3 {
                s[a] += n[a];
            }
        }
        assert!(s.iter().all(|v| v.abs() < 1e-12));
    }
}

/// Surface regions for picking and display: one region per CAD face group
/// (`face:<id>`) when the mesh has them, otherwise flood-filled patches split
/// at edges sharper than `feature_angle_deg`.
pub struct Regions {
    /// Region index per boundary face (same order as the input faces).
    pub of_face: Vec<u32>,
    pub names: Vec<String>,
}

fn face_normal(mesh: &Mesh, f: &BoundaryFace) -> Point {
    let p = [0, 1, 2].map(|i| mesh.nodes[f.nodes[i] as usize]);
    let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
    let l = dot(n, n).sqrt();
    if l > 0.0 { n.map(|v| v / l) } else { n }
}

impl Mesh {
    pub fn regions(&self, faces: &[BoundaryFace], feature_angle_deg: f64) -> Regions {
        let cad: Vec<&FaceGroup> = self.groups.iter().filter(|g| g.name.starts_with("face:")).collect();
        if !cad.is_empty() {
            let mut of_face = vec![u32::MAX; faces.len()];
            for (i, f) in faces.iter().enumerate() {
                let k = f.key();
                if let Some(r) = cad.iter().position(|g| g.faces.contains(&k)) {
                    of_face[i] = r as u32;
                }
            }
            let mut names: Vec<String> = cad.iter().map(|g| g.name.clone()).collect();
            // Faces not covered by any CAD group get their own region.
            if of_face.contains(&u32::MAX) {
                names.push("face:unassigned".into());
                let last = (names.len() - 1) as u32;
                of_face.iter_mut().filter(|r| **r == u32::MAX).for_each(|r| *r = last);
            }
            return Regions { of_face, names };
        }
        // Flood fill over edge-adjacent faces with similar normals.
        let cos_limit = feature_angle_deg.to_radians().cos();
        let normals: Vec<Point> = faces.iter().map(|f| face_normal(self, f)).collect();
        let mut by_edge: HashMap<(u32, u32), Vec<u32>> = HashMap::with_capacity(faces.len() * 2);
        for (i, f) in faces.iter().enumerate() {
            for (a, b) in [(0, 1), (1, 2), (2, 0)] {
                let (x, y) = (f.nodes[a], f.nodes[b]);
                by_edge.entry(if x < y { (x, y) } else { (y, x) }).or_default().push(i as u32);
            }
        }
        let mut of_face = vec![u32::MAX; faces.len()];
        let mut names = Vec::new();
        let mut stack = Vec::new();
        for seed in 0..faces.len() {
            if of_face[seed] != u32::MAX {
                continue;
            }
            let r = names.len() as u32;
            names.push(format!("region:{}", names.len() + 1));
            of_face[seed] = r;
            stack.push(seed as u32);
            while let Some(i) = stack.pop() {
                let f = &faces[i as usize];
                for (a, b) in [(0, 1), (1, 2), (2, 0)] {
                    let (x, y) = (f.nodes[a], f.nodes[b]);
                    for &j in &by_edge[&if x < y { (x, y) } else { (y, x) }] {
                        if of_face[j as usize] == u32::MAX && dot(normals[i as usize], normals[j as usize]) >= cos_limit
                        {
                            of_face[j as usize] = r;
                            stack.push(j);
                        }
                    }
                }
            }
        }
        Regions { of_face, names }
    }

    /// Add `region:<k>` face groups from feature-angle segmentation when the mesh has none.
    pub fn ensure_face_groups(&mut self, feature_angle_deg: f64) {
        if !self.groups.is_empty() {
            return;
        }
        let faces = self.boundary_faces();
        let regions = self.regions(&faces, feature_angle_deg);
        let mut groups: Vec<FaceGroup> =
            regions.names.iter().map(|n| FaceGroup { name: n.clone(), faces: Default::default() }).collect();
        for (f, &r) in faces.iter().zip(&regions.of_face) {
            groups[r as usize].faces.insert(f.key());
        }
        self.groups = groups;
    }
}

#[cfg(test)]
mod region_tests {
    use super::*;

    #[test]
    fn box_has_six_regions() {
        let mut m = to_tet10(&box_tet4([2.0, 1.0, 1.0], [4, 2, 2]));
        m.ensure_face_groups(30.0);
        assert_eq!(m.groups.len(), 6);
        assert_eq!(m.groups.iter().map(|g| g.faces.len()).sum::<usize>(), m.boundary_faces().len());
    }
}

impl Mesh {
    /// Approximate distance from each point to the boundary surface, using the
    /// boundary's corner and mid-edge nodes as samples (accurate to about half a
    /// boundary element size). Uses a uniform hash grid.
    pub fn distance_to_boundary(&self, points: &[Point]) -> Vec<f64> {
        let faces = self.boundary_faces();
        let mut samples: Vec<Point> = faces.iter().flat_map(|f| f.nodes.map(|n| self.nodes[n as usize])).collect();
        samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
        samples.dedup();
        if samples.is_empty() {
            return vec![f64::INFINITY; points.len()];
        }
        let (lo, hi) = self.bbox();
        let diag = ((0..3).map(|a| (hi[a] - lo[a]).powi(2)).sum::<f64>()).sqrt().max(1e-12);
        let cell = (diag / (samples.len() as f64).cbrt()).max(diag * 1e-4);
        let key = |p: &Point| [0, 1, 2].map(|a| ((p[a] - lo[a]) / cell).floor() as i64);
        let mut grid: HashMap<[i64; 3], Vec<u32>> = HashMap::new();
        for (i, s) in samples.iter().enumerate() {
            grid.entry(key(s)).or_default().push(i as u32);
        }
        let max_ring = ((diag / cell).ceil() as i64) + 1;
        points
            .iter()
            .map(|p| {
                let k = key(p);
                let mut best = f64::INFINITY;
                for ring in 0..=max_ring {
                    // Points in ring r are at least (r - 1) * cell away.
                    if best.is_finite() && (ring - 1) as f64 * cell > best {
                        break;
                    }
                    for dx in -ring..=ring {
                        for dy in -ring..=ring {
                            for dz in -ring..=ring {
                                if dx.abs().max(dy.abs()).max(dz.abs()) != ring {
                                    continue;
                                }
                                if let Some(ids) = grid.get(&[k[0] + dx, k[1] + dy, k[2] + dz]) {
                                    for &i in ids {
                                        let s = samples[i as usize];
                                        let d = ((p[0] - s[0]).powi(2) + (p[1] - s[1]).powi(2) + (p[2] - s[2]).powi(2))
                                            .sqrt();
                                        best = best.min(d);
                                    }
                                }
                            }
                        }
                    }
                }
                best
            })
            .collect()
    }

    pub fn element_centroids(&self) -> Vec<Point> {
        self.tets
            .iter()
            .map(|t| {
                let p = [0, 1, 2, 3].map(|i| self.nodes[t[i] as usize]);
                [0, 1, 2].map(|a| 0.25 * (p[0][a] + p[1][a] + p[2][a] + p[3][a]))
            })
            .collect()
    }
}

#[cfg(test)]
mod distance_tests {
    use super::*;

    #[test]
    fn distance_inside_box() {
        let m = to_tet10(&box_tet4([10.0, 4.0, 4.0], [10, 4, 4]));
        let d = m.distance_to_boundary(&[[5.0, 2.0, 2.0], [5.0, 0.5, 2.0], [0.0, 2.0, 2.0]]);
        assert!((d[0] - 2.0).abs() < 1e-9, "{}", d[0]);
        assert!((d[1] - 0.5).abs() < 1e-9);
        assert!(d[2].abs() < 1e-9);
    }
}

/// Closest point to `p` on triangle (a, b, c) (Ericson, Real-Time Collision Detection §5.1.5).
pub fn closest_point_on_triangle(p: Point, a: Point, b: Point, c: Point) -> Point {
    let along = |o: Point, d: Point, s: f64| [o[0] + s * d[0], o[1] + s * d[1], o[2] + s * d[2]];
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = sub(p, b);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return along(a, ab, d1 / (d1 - d3));
    }
    let cp = sub(p, c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return along(a, ac, d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        return along(b, sub(c, b), (d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let denom = 1.0 / (va + vb + vc);
    let (v, w) = (vb * denom, vc * denom);
    [a[0] + ab[0] * v + ac[0] * w, a[1] + ab[1] * v + ac[1] * w, a[2] + ab[2] * v + ac[2] * w]
}

/// Exact distance from each point to the nearest of `tris`, where only distances up to
/// `max_dist` matter: points farther than `max_dist` from every triangle get `f64::INFINITY`.
///
/// Uses a uniform hash grid: each triangle is entered in every cell that its bounding box,
/// grown by `max_dist`, overlaps, so a point only tests the triangles listed in its own cell.
/// The cell size is at least `max_dist` and half the median triangle extent, which bounds the
/// number of cells per triangle; the cost is about linear in points + triangles.
pub fn distance_to_triangles(points: &[Point], tris: &[[Point; 3]], max_dist: f64) -> Vec<f64> {
    if tris.is_empty() || max_dist.is_nan() || max_dist < 0.0 {
        return vec![f64::INFINITY; points.len()];
    }
    let lo_of = |t: &[Point; 3]| -> Point { [0, 1, 2].map(|a| t[0][a].min(t[1][a]).min(t[2][a])) };
    let hi_of = |t: &[Point; 3]| -> Point { [0, 1, 2].map(|a| t[0][a].max(t[1][a]).max(t[2][a])) };
    let mut ext: Vec<f64> = tris
        .iter()
        .map(|t| {
            let (l, h) = (lo_of(t), hi_of(t));
            (h[0] - l[0]).max(h[1] - l[1]).max(h[2] - l[2])
        })
        .collect();
    let mid = ext.len() / 2;
    let median = *ext.select_nth_unstable_by(mid, f64::total_cmp).1;
    let cell = max_dist.max(0.5 * median).max(1e-9);
    let key = |p: &Point| [0, 1, 2].map(|a| (p[a] / cell).floor() as i64);
    let mut grid: HashMap<[i64; 3], Vec<u32>> = HashMap::new();
    for (i, t) in tris.iter().enumerate() {
        let (l, h) = (lo_of(t), hi_of(t));
        let kl = key(&l.map(|v| v - max_dist));
        let kh = key(&h.map(|v| v + max_dist));
        for x in kl[0]..=kh[0] {
            for y in kl[1]..=kh[1] {
                for z in kl[2]..=kh[2] {
                    grid.entry([x, y, z]).or_default().push(i as u32);
                }
            }
        }
    }
    points
        .iter()
        .map(|p| {
            let mut best = f64::INFINITY;
            if let Some(ids) = grid.get(&key(p)) {
                for &i in ids {
                    let t = &tris[i as usize];
                    let d = sub(*p, closest_point_on_triangle(*p, t[0], t[1], t[2]));
                    best = best.min(dot(d, d));
                }
            }
            let best = best.sqrt();
            if best <= max_dist { best } else { f64::INFINITY }
        })
        .collect()
}

impl Mesh {
    /// Corner triangle of a boundary face and its outward unit normal.
    pub fn face_triangle(&self, f: &BoundaryFace) -> ([Point; 3], Point) {
        let t = [0, 1, 2].map(|i| self.nodes[f.nodes[i] as usize]);
        let n = cross(sub(t[1], t[0]), sub(t[2], t[0]));
        let l = dot(n, n).sqrt();
        (t, if l > 0.0 { n.map(|v| v / l) } else { [0.0; 3] })
    }
}

#[cfg(test)]
mod triangle_distance_tests {
    use super::*;

    #[test]
    fn exact_distance_to_selected_faces() {
        let m = to_tet10(&box_tet4([10.0, 4.0, 4.0], [5, 2, 2]));
        let faces = m.boundary_faces();
        // Only the top face (z = 4, normal +z).
        let tris: Vec<[Point; 3]> =
            faces.iter().map(|f| m.face_triangle(f)).filter(|(_, n)| n[2] > 0.9).map(|(t, _)| t).collect();
        assert_eq!(tris.len(), 5 * 2 * 2);
        let d = distance_to_triangles(&[[3.3, 1.7, 3.5], [3.3, 1.7, 1.0], [5.0, 2.0, 4.0]], &tris, 1.0);
        assert!((d[0] - 0.5).abs() < 1e-12, "{}", d[0]);
        assert!(d[1].is_infinite());
        assert!(d[2].abs() < 1e-12);
        // Outside the triangle: distance to an edge / the hypotenuse.
        let one = [[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]];
        let e = distance_to_triangles(&[[0.5, -1.0, 0.0], [2.0, 2.0, 0.0], [0.2, 0.2, 3.0]], &one, 10.0);
        assert!((e[0] - 1.0).abs() < 1e-12);
        assert!((e[1] - 4.5f64.sqrt()).abs() < 1e-12);
        assert!((e[2] - 3.0).abs() < 1e-12);
    }
}

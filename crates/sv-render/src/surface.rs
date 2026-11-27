//! CPU-side geometry for display: boundary surface, feature edges, section slices.

use sv_mesh::{BoundaryFace, Mesh, Point};

/// Renderable boundary surface of a TET10 mesh.
pub struct Surface {
    /// Mesh node index of each surface vertex.
    pub node: Vec<u32>,
    /// Undeformed positions (model coordinates).
    pub position: Vec<Point>,
    /// Triangle vertex indices (4 linear triangles per TRI6 face).
    pub triangles: Vec<[u32; 3]>,
    /// Region (CAD face / auto region) per triangle.
    pub triangle_region: Vec<u32>,
    /// Boundary face (index into `faces`) per triangle.
    pub triangle_face: Vec<u32>,
    /// Feature-edge line segments (vertex index pairs).
    pub edges: Vec<[u32; 2]>,
    pub faces: Vec<BoundaryFace>,
    pub region_names: Vec<String>,
    pub bbox: (Point, Point),
}

impl Surface {
    pub fn new(mesh: &Mesh, feature_angle_deg: f64) -> Surface {
        let faces = mesh.boundary_faces();
        let regions = mesh.regions(&faces, feature_angle_deg);
        let mut map = vec![u32::MAX; mesh.nodes.len()];
        let mut node = Vec::new();
        let mut position = Vec::new();
        let mut vid = |n: u32, node: &mut Vec<u32>, position: &mut Vec<Point>| {
            let m = &mut map[n as usize];
            if *m == u32::MAX {
                *m = node.len() as u32;
                node.push(n);
                position.push(mesh.nodes[n as usize]);
            }
            *m
        };
        let mut triangles = Vec::with_capacity(4 * faces.len());
        let mut triangle_region = Vec::with_capacity(4 * faces.len());
        let mut triangle_face = Vec::with_capacity(4 * faces.len());
        // Per corner edge: (mid vertex, first region, face count, crosses a region boundary).
        let mut edge_faces: std::collections::HashMap<(u32, u32), (u32, u32, u32, bool)> = Default::default();
        for (fi, f) in faces.iter().enumerate() {
            let v = f.nodes.map(|n| vid(n, &mut node, &mut position));
            let [a, b, c, ab, bc, ca] = v;
            for t in [[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]] {
                triangles.push(t);
                triangle_region.push(regions.of_face[fi]);
                triangle_face.push(fi as u32);
            }
            for (x, m, y) in [(a, ab, b), (b, bc, c), (c, ca, a)] {
                let key = if x < y { (x, y) } else { (y, x) };
                let r = regions.of_face[fi];
                edge_faces
                    .entry(key)
                    .and_modify(|e| {
                        e.2 += 1;
                        e.3 |= e.1 != r;
                    })
                    .or_insert((m, r, 1, false));
            }
        }
        let mut edges = Vec::new();
        let mut keys: Vec<_> = edge_faces.into_iter().collect();
        keys.sort_unstable_by_key(|e| e.0);
        for ((x, y), (m, _, count, boundary)) in keys {
            // Draw region boundaries and open (non-manifold) edges.
            if boundary || count == 1 {
                edges.push([x, m]);
                edges.push([m, y]);
            }
        }
        Surface {
            node,
            position,
            triangles,
            triangle_region,
            triangle_face,
            edges,
            faces,
            region_names: regions.names,
            bbox: mesh.bbox(),
        }
    }

    pub fn center(&self) -> Point {
        let (lo, hi) = self.bbox;
        [0, 1, 2].map(|a| 0.5 * (lo[a] + hi[a]))
    }

    pub fn radius(&self) -> f64 {
        let (lo, hi) = self.bbox;
        0.5 * ((0..3).map(|a| (hi[a] - lo[a]).powi(2)).sum::<f64>()).sqrt().max(1e-12)
    }

    /// Gather a per-node field onto surface vertices.
    pub fn gather<T: Copy>(&self, per_node: &[T]) -> Vec<T> {
        self.node.iter().map(|&n| per_node[n as usize]).collect()
    }

    /// Closest triangle hit by a ray: (triangle, distance, barycentric u, v).
    pub fn pick(&self, origin: [f64; 3], dir: [f64; 3]) -> Option<(usize, f64, f64, f64)> {
        let mut best: Option<(usize, f64, f64, f64)> = None;
        for (i, t) in self.triangles.iter().enumerate() {
            let [p0, p1, p2] = t.map(|v| self.position[v as usize]);
            if let Some((d, u, v)) = ray_triangle(origin, dir, p0, p1, p2)
                && best.is_none_or(|b| d < b.1)
            {
                best = Some((i, d, u, v));
            }
        }
        best
    }
}

fn ray_triangle(o: Point, d: Point, a: Point, b: Point, c: Point) -> Option<(f64, f64, f64)> {
    let sub = |x: Point, y: Point| [x[0] - y[0], x[1] - y[1], x[2] - y[2]];
    let cross = |x: Point, y: Point| [x[1] * y[2] - x[2] * y[1], x[2] * y[0] - x[0] * y[2], x[0] * y[1] - x[1] * y[0]];
    let dot = |x: Point, y: Point| x[0] * y[0] + x[1] * y[1] + x[2] * y[2];
    let (e1, e2) = (sub(b, a), sub(c, a));
    let p = cross(d, e2);
    let det = dot(e1, p);
    if det.abs() < 1e-18 {
        return None;
    }
    let inv = 1.0 / det;
    let s = sub(o, a);
    let u = dot(s, p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = cross(s, e1);
    let v = dot(d, q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = dot(e2, q) * inv;
    (t > 0.0).then_some((t, u, v))
}

/// Section cut through the volume: triangles where the plane n·x = d crosses
/// elements, with node fields linearly interpolated along tet corner edges.
#[derive(Default)]
pub struct Slice {
    pub position: Vec<Point>,
    pub displacement: Vec<[f32; 3]>,
    pub scalar: Vec<f32>,
    /// Per vertex: depth into the printed infill (mm, ≤ 0 inside the solid walls), when
    /// a core field was given; drives the infill drawing on the cap.
    pub core: Vec<f32>,
    pub triangles: Vec<[u32; 3]>,
}

pub fn slice(mesh: &Mesh, normal: Point, offset: f64, displacement: Option<&[f64]>, scalar: Option<&[f64]>) -> Slice {
    slice_with_core(mesh, normal, offset, displacement, scalar, None)
}

/// [`slice`], also carrying a per-node core field (see [`Slice::core`]).
pub fn slice_with_core(
    mesh: &Mesh,
    normal: Point,
    offset: f64,
    displacement: Option<&[f64]>,
    scalar: Option<&[f64]>,
    core: Option<&[f64]>,
) -> Slice {
    let mut out = Slice::default();
    let dist = |p: Point| normal[0] * p[0] + normal[1] * p[1] + normal[2] * p[2] - offset;
    const EDGES: [(usize, usize); 6] = [(0, 1), (1, 2), (2, 0), (0, 3), (1, 3), (2, 3)];
    for t in &mesh.tets {
        let c = [t[0], t[1], t[2], t[3]];
        let s = c.map(|n| dist(mesh.nodes[n as usize]));
        let above = s.iter().filter(|&&v| v > 0.0).count();
        if above == 0 || above == 4 {
            continue;
        }
        let mut pts: Vec<(Point, [f32; 3], f32, f32)> = Vec::with_capacity(4);
        for (a, b) in EDGES {
            if (s[a] > 0.0) != (s[b] > 0.0) {
                let w = s[a] / (s[a] - s[b]);
                let (na, nb) = (c[a] as usize, c[b] as usize);
                let lerp = |x: f64, y: f64| x + w * (y - x);
                let pa = mesh.nodes[na];
                let pb = mesh.nodes[nb];
                let p = [0, 1, 2].map(|i| lerp(pa[i], pb[i]));
                let u = displacement.map_or([0.0; 3], |u| [0, 1, 2].map(|i| lerp(u[3 * na + i], u[3 * nb + i]) as f32));
                let v = scalar.map_or(0.0, |v| lerp(v[na], v[nb]) as f32);
                let k = core.map_or(0.0, |v| lerp(v[na], v[nb]) as f32);
                pts.push((p, u, v, k));
            }
        }
        if pts.len() < 3 {
            continue;
        }
        // Order the 3-4 points around their centroid in the plane.
        let cen = [0, 1, 2].map(|i| pts.iter().map(|p| p.0[i]).sum::<f64>() / pts.len() as f64);
        let (e1, e2) = plane_basis(normal);
        pts.sort_by(|x, y| {
            let ang = |p: &Point| {
                let v = [p[0] - cen[0], p[1] - cen[1], p[2] - cen[2]];
                (v[0] * e2[0] + v[1] * e2[1] + v[2] * e2[2]).atan2(v[0] * e1[0] + v[1] * e1[1] + v[2] * e1[2])
            };
            ang(&x.0).total_cmp(&ang(&y.0))
        });
        let base = out.position.len() as u32;
        for (p, u, v, k) in &pts {
            out.position.push(*p);
            out.displacement.push(*u);
            out.scalar.push(*v);
            if core.is_some() {
                out.core.push(*k);
            }
        }
        for k in 1..pts.len() as u32 - 1 {
            out.triangles.push([base, base + k, base + k + 1]);
        }
    }
    out
}

fn plane_basis(n: Point) -> (Point, Point) {
    let a = if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let cross = |x: Point, y: Point| [x[1] * y[2] - x[2] * y[1], x[2] * y[0] - x[0] * y[2], x[0] * y[1] - x[1] * y[0]];
    let e1 = cross(n, a);
    let l = (e1[0] * e1[0] + e1[1] * e1[1] + e1[2] * e1[2]).sqrt();
    let e1 = e1.map(|v| v / l);
    (e1, cross(n, e1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sv_mesh::{box_tet4, to_tet10};

    #[test]
    fn surface_of_box() {
        let mut m = to_tet10(&box_tet4([2.0, 1.0, 1.0], [2, 1, 1]));
        m.ensure_face_groups(30.0);
        let s = Surface::new(&m, 30.0);
        assert_eq!(s.triangles.len(), 4 * s.faces.len());
        assert_eq!(s.region_names.len(), 6);
        // 12 box edges, each drawn as segments of the mid-edge-split boundary.
        assert!(!s.edges.is_empty());
        let hit = s.pick([1.0, 0.5, 5.0], [0.0, 0.0, -1.0]).unwrap();
        assert!((hit.1 - 4.0).abs() < 1e-12);
    }

    #[test]
    fn slice_area_matches_cross_section() {
        let m = to_tet10(&box_tet4([2.0, 1.0, 3.0], [3, 2, 4]));
        let s = slice(&m, [1.0, 0.0, 0.0], 0.77, None, None);
        let area: f64 = s
            .triangles
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| s.position[i as usize]);
                let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
                0.5 * (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt()
            })
            .sum();
        assert!((area - 3.0).abs() < 1e-9, "area {area}");
    }
}

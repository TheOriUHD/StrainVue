//! Bolted connections: hole fitting, bolt loads (bearing + washer pressure) and
//! bolted supports. Bolts are not modelled as solid parts (no contact): their
//! effect on the part is applied where a real bolt touches it.

use anyhow::{Result, bail};
use serde::Serialize;
use sv_fem::bc::add_traction_fn;
use sv_mesh::{BoundaryFace, Mesh, Point};

/// A cylindrical hole fitted to selected faces.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Hole {
    /// Point on the axis at the start (lowest axial coordinate) of the hole.
    pub start: Point,
    /// Unit axis; the hole runs from `start` to `start + length·axis`.
    pub axis: Point,
    pub radius: f64,
    pub length: f64,
}

fn sub(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: Point, b: Point) -> Point {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn norm(a: Point) -> Point {
    let l = dot(a, a).sqrt();
    a.map(|v| v / l)
}

fn face_normal_area(mesh: &Mesh, f: &BoundaryFace) -> (Point, f64, Point) {
    let p = [0, 1, 2].map(|i| mesh.nodes[f.nodes[i] as usize]);
    let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
    let a = 0.5 * dot(n, n).sqrt();
    let c = [0, 1, 2].map(|k| (p[0][k] + p[1][k] + p[2][k]) / 3.0);
    (norm(n), a, c)
}

/// Smallest-eigenvalue eigenvector of a symmetric 3×3 matrix (Jacobi rotations).
fn smallest_eigenvector(m: [[f64; 3]; 3]) -> Point {
    let mut a = m;
    let mut v = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for _ in 0..50 {
        for (p, q) in [(0, 1), (0, 2), (1, 2)] {
            if a[p][q].abs() < 1e-300 {
                continue;
            }
            let theta = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
            let t = theta.signum() / (theta.abs() + (theta * theta + 1.0).sqrt());
            let t = if theta == 0.0 { 1.0 } else { t };
            let c = 1.0 / (t * t + 1.0).sqrt();
            let s = t * c;
            for k in 0..3 {
                let (akp, akq) = (a[k][p], a[k][q]);
                a[k][p] = c * akp - s * akq;
                a[k][q] = s * akp + c * akq;
            }
            for k in 0..3 {
                let (apk, aqk) = (a[p][k], a[q][k]);
                a[p][k] = c * apk - s * aqk;
                a[q][k] = s * apk + c * aqk;
            }
            for row in v.iter_mut() {
                let (vp, vq) = (row[p], row[q]);
                row[p] = c * vp - s * vq;
                row[q] = s * vp + c * vq;
            }
        }
    }
    let i = (0..3).min_by(|&i, &j| a[i][i].total_cmp(&a[j][j])).unwrap();
    norm([v[0][i], v[1][i], v[2][i]])
}

/// Fit a cylinder to hole faces: axis ⟂ to all face normals, circle fit for the centre.
pub fn fit_hole(mesh: &Mesh, faces: &[BoundaryFace]) -> Result<Hole> {
    if faces.len() < 4 {
        bail!("select the cylindrical faces of a hole");
    }
    let mut m = [[0.0; 3]; 3];
    let mut pts = Vec::new();
    for f in faces {
        let (n, a, _) = face_normal_area(mesh, f);
        for i in 0..3 {
            for j in 0..3 {
                m[i][j] += a * n[i] * n[j];
            }
        }
        pts.extend(f.nodes.iter().map(|&k| mesh.nodes[k as usize]));
    }
    let mut axis = smallest_eigenvector(m);
    // Prefer positive axes for a stable orientation.
    let big = (0..3).max_by(|&i, &j| axis[i].abs().total_cmp(&axis[j].abs())).unwrap();
    if axis[big] < 0.0 {
        axis = axis.map(|v| -v);
    }
    // Planar basis and algebraic (Kåsa) circle fit.
    let helper = if axis[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let e1 = norm(cross(axis, helper));
    let e2 = cross(axis, e1);
    let (mut sxx, mut sxy, mut syy, mut sx, mut sy, mut sz, mut sxz, mut syz) =
        (0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    let n = pts.len() as f64;
    for p in &pts {
        let (x, y) = (dot(*p, e1), dot(*p, e2));
        let z = x * x + y * y;
        sxx += x * x;
        sxy += x * y;
        syy += y * y;
        sx += x;
        sy += y;
        sz += z;
        sxz += x * z;
        syz += y * z;
    }
    // Solve [sxx sxy sx; sxy syy sy; sx sy n] [a b c]ᵀ = [sxz syz sz]ᵀ; centre = (a/2, b/2).
    let mat = [[sxx, sxy, sx], [sxy, syy, sy], [sx, sy, n]];
    let rhs = [sxz, syz, sz];
    let det3 = |m: [[f64; 3]; 3]| {
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    };
    let d = det3(mat);
    if d.abs() < 1e-300 {
        bail!("the selected faces do not form a round hole");
    }
    let col = |k: usize| {
        let mut mm = mat;
        for r in 0..3 {
            mm[r][k] = rhs[r];
        }
        det3(mm) / d
    };
    let (a, b, c) = (col(0), col(1), col(2));
    let (cx, cy) = (a / 2.0, b / 2.0);
    let radius = (c + cx * cx + cy * cy).sqrt();
    let (lo, hi) =
        pts.iter().map(|p| dot(*p, axis)).fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), t| (l.min(t), h.max(t)));
    let start = [0, 1, 2].map(|k| cx * e1[k] + cy * e2[k] + lo * axis[k]);
    if !radius.is_finite() || radius <= 0.0 {
        bail!("the selected faces do not form a round hole");
    }
    Ok(Hole { start, axis, radius, length: hi - lo })
}

impl Hole {
    fn axial(&self, p: Point) -> f64 {
        dot(sub(p, self.start), self.axis)
    }
    fn radial(&self, p: Point) -> f64 {
        let v = sub(p, self.start);
        let t = dot(v, self.axis);
        let r = [v[0] - t * self.axis[0], v[1] - t * self.axis[1], v[2] - t * self.axis[2]];
        dot(r, r).sqrt()
    }

    /// Flat faces around the hole mouth at the start (`at_end = false`) or end, within the washer radius.
    pub fn washer_faces(&self, mesh: &Mesh, boundary: &[BoundaryFace], washer_diameter: f64) -> Vec<BoundaryFace> {
        let tol = 1e-3 * self.radius.max(self.length);
        let rw = 0.5 * washer_diameter;
        let mut out = Vec::new();
        for f in boundary {
            let (n, _, _) = face_normal_area(mesh, f);
            if dot(n, self.axis).abs() < 0.99 {
                continue;
            }
            let ok = f.nodes.iter().all(|&k| {
                let p = mesh.nodes[k as usize];
                let t = self.axial(p);
                let r = self.radial(p);
                ((t).abs() < tol || (t - self.length).abs() < tol) && r >= self.radius - tol && r <= rw + tol
            });
            if ok {
                out.push(*f);
            }
        }
        out
    }

    /// Washer faces at one mouth: `outward = −axis` side (start) or `+axis` (end).
    pub fn washer_faces_at(
        &self,
        mesh: &Mesh,
        boundary: &[BoundaryFace],
        washer_diameter: f64,
        at_end: bool,
    ) -> Vec<BoundaryFace> {
        let tol = 1e-3 * self.radius.max(self.length);
        let target = if at_end { self.length } else { 0.0 };
        self.washer_faces(mesh, boundary, washer_diameter)
            .into_iter()
            .filter(|f| f.nodes.iter().all(|&k| (self.axial(mesh.nodes[k as usize]) - target).abs() < tol))
            .collect()
    }
}

/// Default washer outer diameter: about twice the hole (ISO 7089 washers are ~1.9–2.1 d).
pub fn default_washer(hole: &Hole) -> f64 {
    4.0 * hole.radius
}

/// Which mouth the head (or nut) bears on for a force on the part, and the faces used.
pub struct BoltLoadParts {
    pub bearing: Vec<BoundaryFace>,
    pub washer: Vec<BoundaryFace>,
    /// Washer side: true when the head sits at the hole end (+axis side).
    pub head_at_end: bool,
}

/// Apply a force `force` (N, acting on the part through the bolt) to `rhs`:
/// the component across the axis as cosine bearing pressure on the hole wall,
/// the component along the axis as uniform pressure under the head/washer.
pub fn apply_bolt_load(
    mesh: &Mesh,
    boundary: &[BoundaryFace],
    hole_faces: &[BoundaryFace],
    hole: &Hole,
    washer_diameter: f64,
    force: Point,
    rhs: &mut [f64],
) -> Result<BoltLoadParts> {
    let fa = dot(force, hole.axis);
    let ft = [force[0] - fa * hole.axis[0], force[1] - fa * hole.axis[1], force[2] - fa * hole.axis[2]];
    let ft_mag = dot(ft, ft).sqrt();
    // Pulled towards +axis: the head hooks the start face (outward normal −axis), and vice versa.
    let head_at_end = fa < 0.0;
    let washer = hole.washer_faces_at(mesh, boundary, washer_diameter, head_at_end);
    if fa.abs() > 1e-12 * (fa.abs() + ft_mag) {
        if washer.is_empty() {
            bail!("no flat face around the hole mouth for the bolt head/washer to bear on");
        }
        crate::sv_fem_add_total(mesh, &washer, hole.axis.map(|a| a * fa), rhs);
    }
    if ft_mag > 0.0 {
        let d = ft.map(|v| v / ft_mag);
        // Unit-amplitude distribution, then scale so the resultant equals the transverse force.
        let weight = |n: Point| (-dot(n, d)).max(0.0);
        let mut unit = vec![0.0; rhs.len()];
        add_traction_fn(
            mesh,
            hole_faces,
            |_, n| {
                let w = weight(n);
                [-w * n[0], -w * n[1], -w * n[2]]
            },
            &mut unit,
        );
        let resultant: f64 = (0..3).map(|c| unit.iter().skip(c).step_by(3).sum::<f64>() * d[c]).sum();
        if resultant <= 0.0 {
            bail!("could not distribute the bolt bearing load on the hole");
        }
        let s = ft_mag / resultant;
        rhs.iter_mut().zip(&unit).for_each(|(r, u)| *r += s * u);
    }
    Ok(BoltLoadParts { bearing: hole_faces.to_vec(), washer, head_at_end })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn plate_with_hole() -> Mesh {
        // 40×40×5 plate with a Ø10 hole along z (quarter-symmetric mapped mesh welded into a full ring).
        let m = sv_mesh::mapped_tet10([6, 32, 2], |q| {
            let th = std::f64::consts::TAU * q[1];
            let inner = [5.0 * th.cos(), 5.0 * th.sin()];
            let s = th.cos().abs().max(th.sin().abs());
            let outer = [20.0 * th.cos() / s, 20.0 * th.sin() / s];
            [inner[0] + q[0] * (outer[0] - inner[0]), inner[1] + q[0] * (outer[1] - inner[1]), 5.0 * q[2]]
        });
        crate::weld(m)
    }

    #[test]
    fn fits_hole_and_balances_bolt_load() {
        let mesh = plate_with_hole();
        let boundary = mesh.boundary_faces();
        let hole_faces: Vec<_> = boundary
            .iter()
            .filter(|f| {
                f.nodes.iter().all(|&k| {
                    let p = mesh.nodes[k as usize];
                    ((p[0] * p[0] + p[1] * p[1]).sqrt() - 5.0).abs() < 1e-6
                })
            })
            .copied()
            .collect();
        let hole = fit_hole(&mesh, &hole_faces).unwrap();
        assert!((hole.radius - 5.0).abs() < 1e-3, "radius {}", hole.radius);
        assert!((hole.axis[2] - 1.0).abs() < 1e-9 && (hole.length - 5.0).abs() < 1e-9);
        assert!(hole.start[0].abs() < 1e-3 && hole.start[1].abs() < 1e-3);
        let mut rhs = vec![0.0; 3 * mesh.nodes.len()];
        let parts =
            apply_bolt_load(&mesh, &boundary, &hole_faces, &hole, 18.0, [300.0, 0.0, -500.0], &mut rhs).unwrap();
        let total: [f64; 3] = std::array::from_fn(|c| rhs.iter().skip(c).step_by(3).sum());
        assert!(
            (total[0] - 300.0).abs() < 1e-9 && total[1].abs() < 1e-9 && (total[2] + 500.0).abs() < 1e-9,
            "{total:?}"
        );
        // Pushing down (−z): the head bears on the top face (z = 5, hole end).
        assert!(parts.head_at_end && !parts.washer.is_empty());
    }
}

/// A round hole found in the part.
#[derive(Clone, Debug, Serialize)]
pub struct FoundHole {
    /// Face groups forming the hole wall (CAD faces or regions).
    pub groups: Vec<String>,
    pub hole: Hole,
    /// e.g. "Ø10.0 hole at (55, 15, 4)".
    pub label: String,
}

/// Find round through- or blind holes: concave cylindrical face groups covering (nearly)
/// the full circumference, merging groups that share an axis (CAD often splits a hole in two).
pub fn find_holes(mesh: &Mesh) -> Vec<FoundHole> {
    let boundary = mesh.boundary_faces();
    let mut cands: Vec<(Vec<String>, Vec<BoundaryFace>)> = Vec::new();
    for g in &mesh.groups {
        if g.name.starts_with("physical") {
            continue;
        }
        let faces: Vec<BoundaryFace> = boundary.iter().filter(|f| g.faces.contains(&f.key())).copied().collect();
        if faces.len() < 4 {
            continue;
        }
        let Ok(h) = fit_hole(mesh, &faces) else {
            continue;
        };
        // Cylindrical: all normals ⟂ axis, all points at the radius, normals pointing to the axis.
        let mut ok = true;
        let mut inward = 0usize;
        for f in &faces {
            let (n, _, c) = face_normal_area(mesh, f);
            if dot(n, h.axis).abs() > 0.15 {
                ok = false;
                break;
            }
            let v = sub(c, h.start);
            let t = dot(v, h.axis);
            let radial = [v[0] - t * h.axis[0], v[1] - t * h.axis[1], v[2] - t * h.axis[2]];
            if dot(radial, n) < 0.0 {
                inward += 1;
            }
            for &k in &f.nodes[..3] {
                if (h.radial(mesh.nodes[k as usize]) - h.radius).abs() > 0.03 * h.radius {
                    ok = false;
                }
            }
        }
        if ok && inward * 10 >= faces.len() * 9 && h.length > 0.0 {
            cands.push((vec![g.name.clone()], faces));
        }
    }
    // Merge co-axial candidates of equal radius.
    let mut merged: Vec<(Vec<String>, Vec<BoundaryFace>)> = Vec::new();
    for (names, faces) in cands {
        let h = fit_hole(mesh, &faces).unwrap();
        let mut joined = false;
        for (mn, mf) in merged.iter_mut() {
            let mh = fit_hole(mesh, mf).unwrap();
            let same_axis = dot(h.axis, mh.axis).abs() > 0.999;
            let off = sub(h.start, mh.start);
            let t = dot(off, mh.axis);
            let perp = [off[0] - t * mh.axis[0], off[1] - t * mh.axis[1], off[2] - t * mh.axis[2]];
            if same_axis && (h.radius - mh.radius).abs() < 0.02 * mh.radius && dot(perp, perp).sqrt() < 0.05 * mh.radius
            {
                mn.extend(names.clone());
                mf.extend(faces.iter().copied());
                joined = true;
                break;
            }
        }
        if !joined {
            merged.push((names, faces));
        }
    }
    let mut out: Vec<FoundHole> = merged
        .into_iter()
        .filter_map(|(groups, faces)| {
            let hole = fit_hole(mesh, &faces).ok()?;
            // Angular coverage around the axis.
            let h = if hole.axis[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
            let e1 = norm(cross(hole.axis, h));
            let e2 = cross(hole.axis, e1);
            let mut bins = [false; 36];
            for f in &faces {
                let (_, _, c) = face_normal_area(mesh, f);
                let v = sub(c, hole.start);
                let a = dot(v, e2).atan2(dot(v, e1));
                let b = (((a + std::f64::consts::PI) / std::f64::consts::TAU) * 36.0) as usize % 36;
                bins[b] = true;
            }
            if bins.iter().filter(|b| **b).count() < 30 {
                return None;
            }
            let mid = [0, 1, 2].map(|k| hole.start[k] + 0.5 * hole.length * hole.axis[k]);
            let label = format!("Ø{:.1} hole at ({:.0}, {:.0}, {:.0})", 2.0 * hole.radius, mid[0], mid[1], mid[2]);
            Some(FoundHole { groups, hole, label })
        })
        .collect();
    out.sort_by(|a, b| a.label.cmp(&b.label));
    out
}

#[cfg(test)]
mod find_tests {
    #[test]
    fn finds_bracket_holes() {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/bracket.step");
        if sv_geom::find_gmsh().is_none() || !p.exists() {
            return;
        }
        let mut m = crate::load_geometry(&p, 4.0).unwrap();
        m.ensure_face_groups(30.0);
        let holes = super::find_holes(&m);
        let mut d: Vec<f64> = holes.iter().map(|h| 2.0 * h.hole.radius).collect();
        d.sort_by(f64::total_cmp);
        assert_eq!(d.len(), 2, "{:?}", holes.iter().map(|h| &h.label).collect::<Vec<_>>());
        assert!((d[0] - 8.0).abs() < 0.2 && (d[1] - 10.0).abs() < 0.2, "{d:?}");
    }
}

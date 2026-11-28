//! Measuring like a CAD program: pick whole faces, edges, corners and holes, not free
//! points. A flat face is a plane, a round face is a cylinder (axis and radius), a
//! straight edge is a line, a round edge is a circle; the measurement between two picks
//! is the one a drawing would give (two parallel faces: the distance between the planes;
//! two holes: centre to centre), not a distance between two random click points.
//!
//! The geometry is recognised from the surface mesh: each CAD face (or feature region) is
//! fitted with a plane or a cylinder, and the borders between faces are chained into edges
//! and fitted with a line or a circle.

use std::collections::HashMap;
use sv_render::surface::Surface;

type P = [f64; 3];

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: P, b: P) -> P {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn mul(a: P, s: f64) -> P {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: P, b: P) -> P {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn norm(a: P) -> f64 {
    dot(a, a).sqrt()
}
fn unit(a: P) -> P {
    let l = norm(a);
    if l > 0.0 { mul(a, 1.0 / l) } else { a }
}
fn dist(a: P, b: P) -> f64 {
    norm(sub(a, b))
}

/// Eigen-decomposition of a symmetric 3×3 matrix (Jacobi): eigenvalues ascending, with
/// their unit eigenvectors.
fn eigen_sym(m: [[f64; 3]; 3]) -> [(f64, P); 3] {
    let mut a = m;
    let mut v = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for _ in 0..50 {
        let (mut p, mut q, mut big) = (0, 1, 0.0);
        for (i, j) in [(0, 1), (0, 2), (1, 2)] {
            if a[i][j].abs() > big {
                big = a[i][j].abs();
                p = i;
                q = j;
            }
        }
        if big < 1e-15 {
            break;
        }
        let theta = 0.5 * (a[q][q] - a[p][p]) / a[p][q];
        let t = theta.signum() / (theta.abs() + (theta * theta + 1.0).sqrt());
        let t = if theta == 0.0 { 1.0 } else { t };
        let c = 1.0 / (t * t + 1.0).sqrt();
        let s = t * c;
        let mut b = a;
        for k in 0..3 {
            b[k][p] = c * a[k][p] - s * a[k][q];
            b[k][q] = s * a[k][p] + c * a[k][q];
        }
        a = b;
        for k in 0..3 {
            b[p][k] = c * a[p][k] - s * a[q][k];
            b[q][k] = s * a[p][k] + c * a[q][k];
        }
        a = b;
        for row in &mut v {
            let (x, y) = (row[p], row[q]);
            row[p] = c * x - s * y;
            row[q] = s * x + c * y;
        }
    }
    let mut out = [0, 1, 2].map(|k| (a[k][k], unit([v[0][k], v[1][k], v[2][k]])));
    out.sort_by(|x, y| x.0.total_cmp(&y.0));
    out
}

/// Two unit vectors spanning the plane normal to `n`.
fn basis(n: P) -> (P, P) {
    let t = if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let u = unit(cross(n, t));
    (u, cross(n, u))
}

/// Least-squares circle through 2D points (Kåsa): (centre, radius, rms residual).
fn fit_circle(pts: &[[f64; 2]]) -> Option<([f64; 2], f64, f64)> {
    if pts.len() < 3 {
        return None;
    }
    // Centre the data for conditioning.
    let n = pts.len() as f64;
    let mx = pts.iter().map(|p| p[0]).sum::<f64>() / n;
    let my = pts.iter().map(|p| p[1]).sum::<f64>() / n;
    let (mut sxx, mut sxy, mut syy, mut sx, mut sy, mut sz, mut sxz, mut syz) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    for p in pts {
        let (x, y) = (p[0] - mx, p[1] - my);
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
    // Solve [sxx sxy sx; sxy syy sy; sx sy n] [D E F]ᵀ = −[sxz syz sz]ᵀ.
    let m = [[sxx, sxy, sx], [sxy, syy, sy], [sx, sy, n]];
    let r = [-sxz, -syz, -sz];
    let det = |m: [[f64; 3]; 3]| {
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    };
    let d0 = det(m);
    if d0.abs() < 1e-18 {
        return None;
    }
    let col = |k: usize| {
        let mut c = m;
        for i in 0..3 {
            c[i][k] = r[i];
        }
        det(c) / d0
    };
    let (dd, ee, ff) = (col(0), col(1), col(2));
    let c = [-dd / 2.0, -ee / 2.0];
    let rad2 = c[0] * c[0] + c[1] * c[1] - ff;
    if rad2 <= 0.0 {
        return None;
    }
    let rad = rad2.sqrt();
    let rms = (pts.iter().map(|p| ((p[0] - mx - c[0]).hypot(p[1] - my - c[1]) - rad).powi(2)).sum::<f64>() / n).sqrt();
    Some(([c[0] + mx, c[1] + my], rad, rms))
}

/// Angle (degrees) the points cover around a centre, from a 5° histogram.
fn sweep(pts: &[[f64; 2]], c: [f64; 2]) -> f64 {
    let mut bins = [false; 72];
    for p in pts {
        let a = (p[1] - c[1]).atan2(p[0] - c[0]).to_degrees().rem_euclid(360.0);
        bins[((a / 5.0) as usize).min(71)] = true;
    }
    bins.iter().filter(|b| **b).count() as f64 * 5.0
}

#[derive(Clone, Debug)]
pub(super) enum FaceKind {
    Plane { normal: P },
    /// Round face: axis through `center` (the middle of its length) along `axis`.
    Cylinder { axis: P, center: P, radius: f64, length: f64, hole: bool, sweep: f64 },
    Other,
}

#[derive(Clone, Debug)]
pub(super) struct Face {
    pub area: f64,
    pub centroid: P,
    pub kind: FaceKind,
    /// The face's mesh vertices (for minimum distances).
    pub points: Vec<P>,
}

#[derive(Clone, Debug)]
pub(super) enum EdgeKind {
    Line { a: P, b: P },
    Circle { center: P, normal: P, radius: f64, sweep: f64 },
    Curve,
}

#[derive(Clone, Debug)]
pub(super) struct Edge {
    pub points: Vec<P>,
    pub length: f64,
    pub kind: EdgeKind,
}

/// Faces, edges and corners of a part, recognised from its surface mesh.
#[derive(Default)]
pub(super) struct Geometry {
    pub faces: Vec<Face>,
    /// Face of each surface region (regions merged into one face share it).
    pub face_of: Vec<usize>,
    pub edges: Vec<Edge>,
    pub corners: Vec<P>,
}

/// What is picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pick {
    Face(usize),
    Edge(usize),
    Corner(usize),
}

impl Geometry {
    /// `merge`: groups of regions that are one face (CAD files split a hole's wall into
    /// two half cylinders; it is measured as one hole).
    pub fn new(s: &Surface, merge: &[Vec<u32>]) -> Geometry {
        let pos = &s.position;
        let (lo, hi) = s.bbox;
        let diag = norm(sub(hi, lo)).max(1e-9);
        let nreg = s.region_names.len();

        // Faces.
        let mut face_of: Vec<usize> = (0..nreg).collect();
        for g in merge {
            if let Some(&first) = g.first() {
                for &r in g {
                    if (r as usize) < nreg {
                        face_of[r as usize] = face_of[first as usize];
                    }
                }
            }
        }
        // Renumber densely.
        let mut ids: HashMap<usize, usize> = HashMap::new();
        for f in &mut face_of {
            let n = ids.len();
            *f = *ids.entry(*f).or_insert(n);
        }
        let mut tris: Vec<Vec<usize>> = vec![Vec::new(); ids.len()];
        for (t, &r) in s.triangle_region.iter().enumerate() {
            tris[face_of[r as usize]].push(t);
        }
        let mut faces = Vec::with_capacity(tris.len());
        for ts in &tris {
            faces.push(fit_face(ts, s, diag));
        }

        // Edges: sides of triangles whose two triangles lie on different faces, grouped by
        // the pair of faces and chained.
        let mut side: HashMap<(u32, u32), (u32, u32)> = HashMap::new();
        for (t, tri) in s.triangles.iter().enumerate() {
            let r = face_of[s.triangle_region[t] as usize] as u32;
            for (a, b) in [(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])] {
                let key = if a < b { (a, b) } else { (b, a) };
                side.entry(key).and_modify(|e| e.1 = r).or_insert((r, u32::MAX));
            }
        }
        let mut by_pair: HashMap<(u32, u32), Vec<(u32, u32)>> = HashMap::new();
        for (&(a, b), &(r1, r2)) in &side {
            if r2 != u32::MAX && r1 != r2 {
                let k = if r1 < r2 { (r1, r2) } else { (r2, r1) };
                by_pair.entry(k).or_default().push((a, b));
            }
        }
        let mut pairs: Vec<_> = by_pair.into_iter().collect();
        pairs.sort_by_key(|p| p.0);
        let mut edges = Vec::new();
        let mut ends: Vec<P> = Vec::new();
        for (_, segs) in pairs {
            for (chain, closed) in chains(&segs) {
                let points: Vec<P> = chain.iter().map(|&v| pos[v as usize]).collect();
                if points.len() < 2 {
                    continue;
                }
                if !closed {
                    ends.push(points[0]);
                    ends.push(*points.last().unwrap());
                }
                edges.push(fit_edge(points, closed, diag));
            }
        }
        // Corners: chain ends, merged where several edges meet.
        let mut corners: Vec<P> = Vec::new();
        for e in ends {
            if !corners.iter().any(|c| dist(*c, e) < 1e-6 * diag) {
                corners.push(e);
            }
        }
        Geometry { faces, face_of, edges, corners }
    }

    /// What a pick is, in words: "Hole Ø8.00", "Flat face", "Edge 30.00 mm".
    pub fn name(&self, p: Pick) -> String {
        match p {
            Pick::Face(i) => match &self.faces[i].kind {
                FaceKind::Plane { .. } => "Flat face".into(),
                FaceKind::Cylinder { radius, hole: true, sweep, .. } if *sweep > 300.0 => {
                    format!("Hole Ø{}", mm(2.0 * radius))
                }
                FaceKind::Cylinder { radius, hole, .. } => {
                    format!("{} R{}", if *hole { "Round (inside)" } else { "Round (outside)" }, mm(*radius))
                }
                FaceKind::Other => "Curved face".into(),
            },
            Pick::Edge(i) => match &self.edges[i].kind {
                EdgeKind::Line { .. } => format!("Straight edge {} mm", mm(self.edges[i].length)),
                EdgeKind::Circle { radius, sweep, .. } if *sweep > 350.0 => format!("Circular edge Ø{}", mm(2.0 * radius)),
                EdgeKind::Circle { radius, .. } => format!("Arc edge R{}", mm(*radius)),
                EdgeKind::Curve => format!("Edge {} mm", mm(self.edges[i].length)),
            },
            Pick::Corner(_) => "Corner".into(),
        }
    }

    /// What one pick measures on its own.
    pub fn single(&self, p: Pick) -> Vec<Row> {
        match p {
            Pick::Face(i) => {
                let f = &self.faces[i];
                let mut rows = Vec::new();
                match &f.kind {
                    FaceKind::Cylinder { radius, length, hole, sweep, axis, .. } => {
                        rows.push(Row::main("Diameter", format!("{} mm", mm(2.0 * radius))));
                        rows.push(Row::new("Radius", format!("{} mm", mm(*radius))));
                        rows.push(Row::new(if *hole { "Depth" } else { "Length" }, format!("{} mm", mm(*length))));
                        if *sweep < 350.0 {
                            rows.push(Row::new("Arc", format!("{:.0}°", sweep)));
                        }
                        rows.push(Row::new("Axis", fmt_dir(*axis)));
                    }
                    FaceKind::Plane { normal } => {
                        rows.push(Row::main("Area", format!("{} mm²", mm(f.area))));
                        rows.push(Row::new("Normal", fmt_dir(*normal)));
                    }
                    FaceKind::Other => rows.push(Row::main("Area", format!("{} mm²", mm(f.area)))),
                }
                if !matches!(f.kind, FaceKind::Plane { .. } | FaceKind::Other) {
                    rows.push(Row::new("Area", format!("{} mm²", mm(f.area))));
                }
                rows
            }
            Pick::Edge(i) => {
                let e = &self.edges[i];
                match &e.kind {
                    EdgeKind::Line { a, b } => vec![
                        Row::main("Length", format!("{} mm", mm(e.length))),
                        Row::new("Direction", fmt_dir(unit(sub(*b, *a)))),
                    ],
                    EdgeKind::Circle { radius, sweep, center, .. } => {
                        let mut r = vec![
                            Row::main("Diameter", format!("{} mm", mm(2.0 * radius))),
                            Row::new("Radius", format!("{} mm", mm(*radius))),
                        ];
                        if *sweep < 350.0 {
                            r.push(Row::new("Arc length", format!("{} mm", mm(e.length))));
                            r.push(Row::new("Arc", format!("{:.0}°", sweep)));
                        } else {
                            r.push(Row::new("Circumference", format!("{} mm", mm(e.length))));
                        }
                        r.push(Row::new("Centre", fmt_point(*center)));
                        r
                    }
                    EdgeKind::Curve => vec![Row::main("Length", format!("{} mm", mm(e.length)))],
                }
            }
            Pick::Corner(i) => vec![Row::main("Position", fmt_point(self.corners[i]))],
        }
    }

    fn prim(&self, p: Pick) -> Prim {
        match p {
            Pick::Corner(i) => Prim::Point(self.corners[i]),
            Pick::Face(i) => {
                let f = &self.faces[i];
                match f.kind {
                    FaceKind::Plane { normal } => Prim::Plane(f.centroid, normal),
                    FaceKind::Cylinder { axis, center, radius, .. } => Prim::Axis(center, axis, radius),
                    FaceKind::Other => Prim::Cloud,
                }
            }
            Pick::Edge(i) => {
                let e = &self.edges[i];
                match e.kind {
                    EdgeKind::Line { a, b } => Prim::Line(a, b),
                    EdgeKind::Circle { center, normal, radius, .. } => Prim::Axis(center, normal, radius),
                    EdgeKind::Curve => Prim::Cloud,
                }
            }
        }
    }

    fn points(&self, p: Pick) -> Vec<P> {
        match p {
            Pick::Corner(i) => vec![self.corners[i]],
            Pick::Face(i) => self.faces[i].points.clone(),
            Pick::Edge(i) => self.edges[i].points.clone(),
        }
    }

    /// The measurement between two picks, and the line to draw for it.
    pub fn pair(&self, a: Pick, b: Pick) -> (Vec<Row>, Option<(P, P)>) {
        let (pa, pb) = (self.prim(a), self.prim(b));
        let par = |u: P, v: P| dot(u, v).abs() > (0.25f64).to_radians().cos();
        let perp = |u: P, v: P| dot(u, v).abs() < (0.25f64).to_radians().sin();
        let angle = |u: P, v: P| dot(u, v).abs().clamp(0.0, 1.0).acos().to_degrees();
        let mut rows = Vec::new();
        let line;
        // The closest points of the two picks, as a fallback and as extra information.
        let closest = || closest_points(&self.points(a), &self.points(b));
        match (&pa, &pb) {
            (Prim::Point(p), Prim::Point(q)) => {
                rows.push(Row::main("Distance", format!("{} mm", mm(dist(*p, *q)))));
                rows.push(Row::new("ΔX ΔY ΔZ", fmt_delta(sub(*q, *p))));
                line = Some((*p, *q));
            }
            (Prim::Plane(c1, n1), Prim::Plane(c2, n2)) => {
                if par(*n1, *n2) {
                    let d = dot(sub(*c2, *c1), *n1);
                    rows.push(Row::main("Distance", format!("{} mm", mm(d.abs()))));
                    rows.push(Row::new("Faces", "parallel".into()));
                    // Drawn from the middle of the first face, square to both.
                    line = Some((*c1, add(*c1, mul(*n1, d))));
                } else {
                    rows.push(Row::main("Angle", format!("{:.2}°", angle(*n1, *n2))));
                    let (p, q, d) = closest();
                    rows.push(Row::new("Closest", format!("{} mm", mm(d))));
                    line = Some((p, q));
                }
            }
            (Prim::Plane(c, n), Prim::Point(p)) | (Prim::Point(p), Prim::Plane(c, n)) => {
                let d = dot(sub(*p, *c), *n);
                rows.push(Row::main("Distance", format!("{} mm", mm(d.abs()))));
                line = Some((*p, sub(*p, mul(*n, d))));
            }
            (Prim::Plane(c, n), Prim::Axis(o, ax, r)) | (Prim::Axis(o, ax, r), Prim::Plane(c, n)) => {
                let d = dot(sub(*o, *c), *n);
                if perp(*n, *ax) {
                    rows.push(Row::main("Centre to face", format!("{} mm", mm(d.abs()))));
                    rows.push(Row::new("Nearest side", format!("{} mm", mm((d.abs() - r).max(0.0)))));
                    rows.push(Row::new("Far side", format!("{} mm", mm(d.abs() + r))));
                } else {
                    rows.push(Row::main("Centre to face", format!("{} mm", mm(d.abs()))));
                    rows.push(Row::new("Axis angle", format!("{:.2}°", 90.0 - angle(*n, *ax))));
                }
                line = Some((*o, sub(*o, mul(*n, d))));
            }
            (Prim::Axis(o1, a1, r1), Prim::Axis(o2, a2, r2)) => {
                if par(*a1, *a2) {
                    let w = sub(*o2, *o1);
                    let off = sub(w, mul(*a1, dot(w, *a1)));
                    let d = norm(off);
                    rows.push(Row::main("Centre distance", format!("{} mm", mm(d))));
                    rows.push(Row::new("Between them", format!("{} mm", mm((d - r1 - r2).max(0.0)))));
                    rows.push(Row::new("Outside to outside", format!("{} mm", mm(d + r1 + r2))));
                    line = Some((*o1, add(*o1, off)));
                } else {
                    rows.push(Row::main("Centre distance", format!("{} mm", mm(dist(*o1, *o2)))));
                    rows.push(Row::new("Axis angle", format!("{:.2}°", angle(*a1, *a2))));
                    line = Some((*o1, *o2));
                }
            }
            (Prim::Axis(o, ax, r), Prim::Point(p)) | (Prim::Point(p), Prim::Axis(o, ax, r)) => {
                let w = sub(*p, *o);
                let foot = add(*o, mul(*ax, dot(w, *ax)));
                let d = dist(*p, foot);
                rows.push(Row::main("To centre", format!("{} mm", mm(d))));
                rows.push(Row::new("To surface", format!("{} mm", mm((d - r).abs()))));
                line = Some((foot, *p));
            }
            (Prim::Line(a1, b1), Prim::Line(a2, b2)) => {
                let (u, v) = (unit(sub(*b1, *a1)), unit(sub(*b2, *a2)));
                if par(u, v) {
                    let w = sub(*a2, *a1);
                    let off = sub(w, mul(u, dot(w, u)));
                    rows.push(Row::main("Distance", format!("{} mm", mm(norm(off)))));
                    rows.push(Row::new("Edges", "parallel".into()));
                    let mid = mul(add(*a1, *b1), 0.5);
                    line = Some((mid, add(mid, off)));
                } else {
                    rows.push(Row::main("Angle", format!("{:.2}°", angle(u, v))));
                    let (p, q, d) = closest();
                    rows.push(Row::new("Closest", format!("{} mm", mm(d))));
                    line = Some((p, q));
                }
            }
            (Prim::Line(a1, b1), Prim::Point(p)) | (Prim::Point(p), Prim::Line(a1, b1)) => {
                let u = unit(sub(*b1, *a1));
                let foot = add(*a1, mul(u, dot(sub(*p, *a1), u)));
                rows.push(Row::main("Distance", format!("{} mm", mm(dist(*p, foot)))));
                line = Some((foot, *p));
            }
            (Prim::Line(a1, b1), Prim::Plane(c, n)) | (Prim::Plane(c, n), Prim::Line(a1, b1)) => {
                let u = unit(sub(*b1, *a1));
                if perp(u, *n) {
                    let mid = mul(add(*a1, *b1), 0.5);
                    let d = dot(sub(mid, *c), *n);
                    rows.push(Row::main("Distance", format!("{} mm", mm(d.abs()))));
                    line = Some((mid, sub(mid, mul(*n, d))));
                } else {
                    rows.push(Row::main("Angle", format!("{:.2}°", 90.0 - angle(u, *n))));
                    let (p, q, d) = closest();
                    rows.push(Row::new("Closest", format!("{} mm", mm(d))));
                    line = Some((p, q));
                }
            }
            (Prim::Line(a1, b1), Prim::Axis(o, ax, r)) | (Prim::Axis(o, ax, r), Prim::Line(a1, b1)) => {
                let u = unit(sub(*b1, *a1));
                if par(u, *ax) {
                    let w = sub(*a1, *o);
                    let off = sub(w, mul(*ax, dot(w, *ax)));
                    rows.push(Row::main("To centre", format!("{} mm", mm(norm(off)))));
                    rows.push(Row::new("To surface", format!("{} mm", mm((norm(off) - r).abs()))));
                    line = Some((*o, add(*o, off)));
                } else {
                    let (p, q, d) = closest();
                    rows.push(Row::main("Closest", format!("{} mm", mm(d))));
                    rows.push(Row::new("Angle", format!("{:.2}°", angle(u, *ax))));
                    line = Some((p, q));
                }
            }
            _ => {
                let (p, q, d) = closest();
                rows.push(Row::main("Closest", format!("{} mm", mm(d))));
                line = Some((p, q));
            }
        }
        (rows, line)
    }
}

enum Prim {
    Point(P),
    Plane(P, P),
    /// Centre, unit axis, radius (round faces and circular edges).
    Axis(P, P, f64),
    Line(P, P),
    /// Anything else: measured by its closest points.
    Cloud,
}

/// One line of a measurement: label and value; `main` is the headline number.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Row {
    pub label: &'static str,
    pub value: String,
    pub main: bool,
}

impl Row {
    fn main(label: &'static str, value: String) -> Row {
        Row { label, value, main: true }
    }
    fn new(label: &'static str, value: String) -> Row {
        Row { label, value, main: false }
    }
}

/// Millimetres: two decimals, three below 1 mm.
pub(super) fn mm(v: f64) -> String {
    if v.abs() < 1.0 { format!("{v:.3}") } else { format!("{v:.2}") }
}

fn fmt_point(p: P) -> String {
    format!("{}, {}, {}", mm(p[0]), mm(p[1]), mm(p[2]))
}

fn fmt_delta(d: P) -> String {
    format!("{}, {}, {}", mm(d[0].abs()), mm(d[1].abs()), mm(d[2].abs()))
}

/// A direction: "+Z" when it is an axis, else three components.
fn fmt_dir(d: P) -> String {
    for (k, name) in ["X", "Y", "Z"].iter().enumerate() {
        if d[k].abs() > 0.99999 {
            return format!("{}{name}", if d[k] > 0.0 { "+" } else { "−" });
        }
    }
    format!("{:.3}, {:.3}, {:.3}", d[0], d[1], d[2])
}

/// The two closest points of two point sets (sampled for speed) and their distance.
fn closest_points(a: &[P], b: &[P]) -> (P, P, f64) {
    let thin = |v: &[P]| -> Vec<P> {
        let step = (v.len() / 3000).max(1);
        v.iter().step_by(step).copied().collect()
    };
    let (a, b) = (thin(a), thin(b));
    let mut best = (a.first().copied().unwrap_or_default(), b.first().copied().unwrap_or_default(), f64::INFINITY);
    for p in &a {
        for q in &b {
            let d = dist(*p, *q);
            if d < best.2 {
                best = (*p, *q, d);
            }
        }
    }
    best
}

/// Fit a plane or a cylinder to the triangles of one face.
fn fit_face(ts_idx: &[usize], s: &Surface, diag: f64) -> Face {
    let pos = &s.position;
    let ts = ts_idx;
    let mut area = 0.0;
    let mut centroid = [0.0; 3];
    let mut nsum = [0.0; 3];
    let mut cov = [[0.0; 3]; 3];
    let mut verts: Vec<u32> = Vec::new();
    for &t in ts {
        let [a, b, c] = s.triangles[t].map(|v| pos[v as usize]);
        let n2 = cross(sub(b, a), sub(c, a));
        let ar = 0.5 * norm(n2);
        if ar <= 0.0 {
            continue;
        }
        let n = unit(n2);
        area += ar;
        centroid = add(centroid, mul(add(add(a, b), c), ar / 3.0));
        nsum = add(nsum, mul(n, ar));
        for i in 0..3 {
            for j in 0..3 {
                cov[i][j] += ar * n[i] * n[j];
            }
        }
        verts.extend_from_slice(&s.triangles[t]);
    }
    verts.sort_unstable();
    verts.dedup();
    let points: Vec<P> = verts.iter().map(|&v| pos[v as usize]).collect();
    if area <= 0.0 {
        return Face { area: 0.0, centroid: points.first().copied().unwrap_or_default(), kind: FaceKind::Other, points };
    }
    centroid = mul(centroid, 1.0 / area);
    let tol = 2e-4 * diag + 1e-6;

    // Plane: every normal the same, every point on it.
    let mean = mul(nsum, 1.0 / area);
    if norm(mean) > 0.9995 {
        let n = unit(mean);
        if points.iter().all(|p| dot(sub(*p, centroid), n).abs() < tol.max(2e-3 * area.sqrt())) {
            return Face { area, centroid, kind: FaceKind::Plane { normal: n }, points };
        }
    }

    // Cylinder: every normal square to one axis, the points on a circle around it.
    let cov = cov.map(|r| r.map(|v| v / area));
    let eig = eigen_sym(cov);
    if eig[0].0 < 2e-3 && eig[1].0 > 1e-3 {
        let axis = eig[0].1;
        let (u, v) = basis(axis);
        let flat: Vec<[f64; 2]> = points.iter().map(|p| [dot(*p, u), dot(*p, v)]).collect();
        if let Some((c2, r, rms)) = fit_circle(&flat)
            && rms < 0.01 * r + tol
            && r < diag
        {
            let ts: Vec<f64> = points.iter().map(|p| dot(*p, axis)).collect();
            let (t0, t1) = ts.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &t| (a.min(t), b.max(t)));
            let center = add(add(mul(u, c2[0]), mul(v, c2[1])), mul(axis, 0.5 * (t0 + t1)));
            // A hole's normals point at the axis (out of the material, into the hole); a
            // shaft's point away from it. Vote over the triangles, weighted by area.
            let vote: f64 = tris_of(s, ts_idx)
                .map(|[a, b, c]| {
                    let n = cross(sub(b, a), sub(c, a));
                    let m = mul(add(add(a, b), c), 1.0 / 3.0);
                    let foot = add(center, mul(axis, dot(sub(m, center), axis)));
                    dot(n, sub(foot, m))
                })
                .sum();
            let hole = vote > 0.0;
            let sw = sweep(&flat, c2);
            return Face {
                area,
                centroid,
                kind: FaceKind::Cylinder { axis, center, radius: r, length: t1 - t0, hole, sweep: sw },
                points,
            };
        }
    }
    Face { area, centroid, kind: FaceKind::Other, points }
}

fn tris_of<'a>(s: &'a Surface, ts: &'a [usize]) -> impl Iterator<Item = [P; 3]> + 'a {
    ts.iter().map(move |&t| s.triangles[t].map(|v| s.position[v as usize]))
}

/// Chain undirected segments into polylines: (vertex chain, closed loop).
fn chains(segs: &[(u32, u32)]) -> Vec<(Vec<u32>, bool)> {
    let mut adj: HashMap<u32, Vec<u32>> = HashMap::new();
    for &(a, b) in segs {
        adj.entry(a).or_default().push(b);
        adj.entry(b).or_default().push(a);
    }
    let mut used: std::collections::HashSet<(u32, u32)> = Default::default();
    let key = |a: u32, b: u32| if a < b { (a, b) } else { (b, a) };
    let mut out = Vec::new();
    let mut starts: Vec<u32> = adj.iter().filter(|(_, n)| n.len() != 2).map(|(v, _)| *v).collect();
    starts.sort_unstable();
    let mut all: Vec<u32> = adj.keys().copied().collect();
    all.sort_unstable();
    for pass in 0..2 {
        let seeds = if pass == 0 { &starts } else { &all };
        for &s in seeds {
            while let Some(&next) = adj[&s].iter().find(|&&n| !used.contains(&key(s, n))) {
                let mut chain = vec![s];
                let (mut prev, mut cur) = (s, next);
                used.insert(key(prev, cur));
                chain.push(cur);
                // Walk on through vertices with exactly two sides.
                while adj[&cur].len() == 2 {
                    let Some(&n) = adj[&cur].iter().find(|&&n| n != prev && !used.contains(&key(cur, n))) else {
                        break;
                    };
                    used.insert(key(cur, n));
                    prev = cur;
                    cur = n;
                    chain.push(cur);
                    if cur == s {
                        break;
                    }
                }
                let closed = chain.len() > 2 && chain.first() == chain.last();
                out.push((chain, closed));
            }
        }
    }
    out
}

/// Fit a line or a circle to a chain of edge points.
fn fit_edge(points: Vec<P>, closed: bool, diag: f64) -> Edge {
    let length: f64 = points.windows(2).map(|w| dist(w[0], w[1])).sum();
    let tol = 2e-4 * diag + 1e-6;
    let (a, b) = (points[0], *points.last().unwrap());
    if !closed {
        let u = unit(sub(b, a));
        let off = points.iter().map(|p| norm(cross(sub(*p, a), u))).fold(0.0, f64::max);
        if off < tol.max(1e-3 * length) {
            return Edge { length: dist(a, b), kind: EdgeKind::Line { a, b }, points };
        }
    }
    // Circle: the points lie in a plane and on a circle in it.
    let n = points.len() as f64;
    let c = mul(points.iter().fold([0.0; 3], |s, p| add(s, *p)), 1.0 / n);
    let mut cov = [[0.0; 3]; 3];
    for p in &points {
        let d = sub(*p, c);
        for i in 0..3 {
            for j in 0..3 {
                cov[i][j] += d[i] * d[j];
            }
        }
    }
    let eig = eigen_sym(cov);
    let normal = eig[0].1;
    let planar = points.iter().all(|p| dot(sub(*p, c), normal).abs() < tol.max(2e-3 * length));
    if planar && points.len() >= 4 {
        let (u, v) = basis(normal);
        let flat: Vec<[f64; 2]> = points.iter().map(|p| [dot(*p, u), dot(*p, v)]).collect();
        if let Some((c2, r, rms)) = fit_circle(&flat)
            && rms < 0.01 * r + tol
            && r < diag
        {
            let h = dot(c, normal);
            let center = add(add(mul(u, c2[0]), mul(v, c2[1])), mul(normal, h));
            let sw = if closed { 360.0 } else { sweep(&flat, c2) };
            return Edge { length, kind: EdgeKind::Circle { center, normal, radius: r, sweep: sw }, points };
        }
    }
    Edge { length, kind: EdgeKind::Curve, points }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block() -> Geometry {
        // 40 × 20 × 10 block.
        let mesh = sv_mesh::mapped_tet10([8, 4, 2], |p| [40.0 * p[0], 20.0 * p[1], 10.0 * p[2]]);
        Geometry::new(&Surface::new(&mesh, 30.0), &[])
    }

    fn plane_facing(g: &Geometry, n: P) -> Pick {
        Pick::Face(
            g.faces.iter().position(|f| matches!(f.kind, FaceKind::Plane { normal } if dot(normal, n) > 0.99)).unwrap(),
        )
    }

    #[test]
    fn a_block_has_six_flat_faces_twelve_straight_edges_and_eight_corners() {
        let g = block();
        assert_eq!(g.faces.len(), 6);
        assert!(g.faces.iter().all(|f| matches!(f.kind, FaceKind::Plane { .. })));
        assert_eq!(g.edges.len(), 12, "{:?}", g.edges.iter().map(|e| e.length).collect::<Vec<_>>());
        assert!(g.edges.iter().all(|e| matches!(e.kind, EdgeKind::Line { .. })));
        assert_eq!(g.corners.len(), 8);
        let mut lens: Vec<f64> = g.edges.iter().map(|e| e.length).collect();
        lens.sort_by(f64::total_cmp);
        assert!((lens[0] - 10.0).abs() < 1e-9 && (lens[11] - 40.0).abs() < 1e-9);
    }

    #[test]
    fn opposite_faces_give_the_distance_between_the_planes() {
        let g = block();
        let (rows, line) = g.pair(plane_facing(&g, [1.0, 0.0, 0.0]), plane_facing(&g, [-1.0, 0.0, 0.0]));
        assert_eq!(rows[0].label, "Distance");
        assert_eq!(rows[0].value, "40.00 mm");
        let (p, q) = line.unwrap();
        assert!((dist(p, q) - 40.0).abs() < 1e-9);
        let (rows, _) = g.pair(plane_facing(&g, [0.0, 0.0, 1.0]), plane_facing(&g, [0.0, 0.0, -1.0]));
        assert_eq!(rows[0].value, "10.00 mm");
        // Neighbouring faces: an angle.
        let (rows, _) = g.pair(plane_facing(&g, [0.0, 0.0, 1.0]), plane_facing(&g, [1.0, 0.0, 0.0]));
        assert_eq!((rows[0].label, rows[0].value.as_str()), ("Angle", "90.00°"));
    }

    #[test]
    fn a_hole_is_a_cylinder_with_its_diameter_and_depth() {
        // A ring: outer radius 10, inner 4, 6 thick (a washer around a Ø8 hole).
        let mesh = sv_mesh::mapped_tet10([3, 48, 2], |p| {
            let r = 4.0 + 6.0 * p[0];
            let a = std::f64::consts::TAU * p[1];
            [r * a.cos(), r * a.sin(), 6.0 * p[2]]
        });
        let s = Surface::new(&mesh, 30.0);
        let g = Geometry::new(&s, &[]);
        let holes: Vec<&Face> = g.faces.iter().filter(|f| matches!(f.kind, FaceKind::Cylinder { hole: true, .. })).collect();
        let shafts: Vec<&Face> =
            g.faces.iter().filter(|f| matches!(f.kind, FaceKind::Cylinder { hole: false, .. })).collect();
        assert_eq!(holes.len(), 1, "{:?}", g.faces.iter().map(|f| &f.kind).collect::<Vec<_>>());
        assert_eq!(shafts.len(), 1);
        let FaceKind::Cylinder { radius, length, axis, .. } = holes[0].kind else { unreachable!() };
        // A polygon of 48 sides: the fitted radius sits between its inner and outer radius.
        assert!((radius - 4.0).abs() < 0.02, "{radius}");
        assert!((length - 6.0).abs() < 1e-9);
        assert!(axis[2].abs() > 0.999);
        let i = g.faces.iter().position(|f| std::ptr::eq(f, holes[0])).unwrap();
        assert_eq!(g.name(Pick::Face(i)), "Hole Ø8.00");
        assert_eq!(g.single(Pick::Face(i))[0].value, "8.00 mm");
        // The circular edges around the hole.
        assert!(
            g.edges.iter().any(|e| matches!(e.kind, EdgeKind::Circle { radius, sweep, .. } if (radius - 4.0).abs() < 0.02 && sweep > 350.0))
        );
    }

    #[test]
    fn two_parallel_holes_give_centre_distance_and_the_wall_between() {
        let a = Prim::Axis([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], 4.0);
        let b = Prim::Axis([30.0, 0.0, 5.0], [0.0, 0.0, 1.0], 3.0);
        let mut g = Geometry::default();
        for (p, r) in [(a, 4.0), (b, 3.0)] {
            let Prim::Axis(c, ax, _) = p else { unreachable!() };
            g.faces.push(Face {
                area: 1.0,
                centroid: c,
                kind: FaceKind::Cylinder { axis: ax, center: c, radius: r, length: 10.0, hole: true, sweep: 360.0 },
                points: vec![c],
            });
        }
        let (rows, _) = g.pair(Pick::Face(0), Pick::Face(1));
        assert_eq!(rows[0].value, "30.00 mm");
        assert_eq!(rows[1].value, "23.00 mm");
    }
}

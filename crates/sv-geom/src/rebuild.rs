//! Rebuild a clean, closed surface from a messy STL: overlapping or intersecting facets,
//! duplicate shells, small holes. Downloaded and printer-exported STLs are often like
//! that, and no volume mesher accepts them as they are.
//!
//! 1. Solid or not, on a fine grid: from each grid column, the surface's crossings along
//!    the column are counted with their direction (a winding count), along all three
//!    axes; a cell is solid when two of the three say so. Overlaps and nested shells
//!    count the same as one surface, and a small hole only affects its own columns.
//! 2. A closed surface through the grid (surface nets), and
//! 3. each of its points moved onto the nearest point of the original surface, so faces
//!    stay flat and the part keeps its exact size.
//!
//! The columns, the surface and the snapping all run on every core.

use crate::stl::Surface;
use rayon::prelude::*;
use std::collections::HashMap;

type P = [f32; 3];

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: P, b: P) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: P, b: P) -> P {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// The rebuilt surface. `spacing` is the grid step (mm): features thinner than about two
/// steps are lost, so it should be below the thinnest wall. `thin`: share of the grid
/// surface's triangles to keep (1 = all); thinning happens on the even grid surface,
/// before the snap, where it cannot fold faces onto each other.
pub fn rebuild(s: &Surface, spacing: f32, thin: f64) -> Surface {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for v in &s.vertices {
        for k in 0..3 {
            lo[k] = lo[k].min(v[k]);
            hi[k] = hi[k].max(v[k]);
        }
    }
    let h = spacing;
    // Two empty cells around the part, so the surface closes.
    let origin = lo.map(|x| x - 2.0 * h);
    let n = [0, 1, 2].map(|k| (((hi[k] - lo[k]) / h).ceil() as usize + 4).max(3));
    let at = |i: usize, j: usize, k: usize| (k * n[1] + j) * n[0] + i;
    let tris: Vec<[P; 3]> =
        s.indices.as_chunks::<3>().0.iter().map(|t| [0, 1, 2].map(|j| s.vertices[t[j] as usize])).collect();

    // 1. Solid votes along each axis.
    let mut votes = vec![0u8; n[0] * n[1] * n[2]];
    for a in 0..3 {
        let (u, v) = ((a + 1) % 3, (a + 2) % 3);
        // Triangles by the column rows (along u) they cover.
        let mut rows: Vec<Vec<u32>> = vec![Vec::new(); n[u]];
        for (ti, t) in tris.iter().enumerate() {
            let (mn, mx) = t.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), p| (a.min(p[u]), b.max(p[u])));
            let i0 = (((mn - origin[u]) / h - 0.5).ceil().max(0.0)) as usize;
            let i1 = ((((mx - origin[u]) / h) - 0.5).floor()).min(n[u] as f32 - 1.0);
            if i1 < 0.0 {
                continue;
            }
            for r in rows.iter_mut().take(i1 as usize + 1).skip(i0) {
                r.push(ti as u32);
            }
        }
        let solid: Vec<(usize, Vec<bool>)> = rows
            .par_iter()
            .enumerate()
            .map(|(iu, row)| {
                let cu = origin[u] + (iu as f32 + 0.5) * h;
                // Crossings per column (iv) of this row: (position along a, +1 entering / −1 leaving).
                let mut cols: Vec<Vec<(f32, i8)>> = vec![Vec::new(); n[v]];
                for &ti in row {
                    let t = &tris[ti as usize];
                    let p = t.map(|q| [q[u], q[v]]);
                    let (mn, mx) = p.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), q| (a.min(q[1]), b.max(q[1])));
                    let j0 = (((mn - origin[v]) / h - 0.5).ceil().max(0.0)) as usize;
                    let j1 = (((mx - origin[v]) / h) - 0.5).floor().min(n[v] as f32 - 1.0);
                    if j1 < 0.0 {
                        continue;
                    }
                    let nrm = cross(sub(t[1], t[0]), sub(t[2], t[0]));
                    if nrm[a].abs() < 1e-20 {
                        continue;
                    }
                    let enter: i8 = if nrm[a] < 0.0 { 1 } else { -1 };
                    let area = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]);
                    for (jv, col) in cols.iter_mut().enumerate().take(j1 as usize + 1).skip(j0) {
                        let cv = origin[v] + (jv as f32 + 0.5) * h;
                        let e = |a: [f32; 2], b: [f32; 2]| (b[0] - a[0]) * (cv - a[1]) - (b[1] - a[1]) * (cu - a[0]);
                        let (w0, w1, w2) = (e(p[1], p[2]), e(p[2], p[0]), e(p[0], p[1]));
                        let inside = if area > 0.0 {
                            w0 >= 0.0 && w1 >= 0.0 && w2 >= 0.0
                        } else {
                            w0 <= 0.0 && w1 <= 0.0 && w2 <= 0.0
                        };
                        if !inside {
                            continue;
                        }
                        let (b0, b1, b2) = (w0 / area, w1 / area, w2 / area);
                        let ta = b0 * t[0][a] + b1 * t[1][a] + b2 * t[2][a];
                        col.push((ta, enter));
                    }
                }
                let mut out = vec![false; n[v] * n[a]];
                for (jv, col) in cols.iter_mut().enumerate() {
                    col.sort_by(|x, y| x.0.total_cmp(&y.0));
                    let (mut w, mut c) = (0i32, 0usize);
                    for ka in 0..n[a] {
                        let ca = origin[a] + (ka as f32 + 0.5) * h;
                        while c < col.len() && col[c].0 < ca {
                            w += col[c].1 as i32;
                            c += 1;
                        }
                        out[jv * n[a] + ka] = w != 0;
                    }
                }
                (iu, out)
            })
            .collect();
        for (iu, out) in solid {
            for jv in 0..n[v] {
                for ka in 0..n[a] {
                    if out[jv * n[a] + ka] {
                        let mut idx = [0usize; 3];
                        idx[a] = ka;
                        idx[u] = iu;
                        idx[v] = jv;
                        votes[at(idx[0], idx[1], idx[2])] += 1;
                    }
                }
            }
        }
    }

    // A smooth field: −1 solid, +1 empty, averaged over each cell's neighbours.
    let raw: Vec<f32> = votes.iter().map(|&c| if c >= 2 { -1.0 } else { 1.0 }).collect();
    let field: Vec<f32> = (0..raw.len())
        .into_par_iter()
        .map(|id| {
            let i = id % n[0];
            let j = (id / n[0]) % n[1];
            let k = id / (n[0] * n[1]);
            if i == 0 || j == 0 || k == 0 || i + 1 == n[0] || j + 1 == n[1] || k + 1 == n[2] {
                return 1.0;
            }
            let mut sum = 0.0;
            for dk in 0..3 {
                for dj in 0..3 {
                    for di in 0..3 {
                        sum += raw[at(i + di - 1, j + dj - 1, k + dk - 1)];
                    }
                }
            }
            sum / 27.0
        })
        .collect();

    // 2. Surface nets: one point per grid cube the surface passes through.
    let cube = |i: usize, j: usize, k: usize| (k * (n[1] - 1) + j) * (n[0] - 1) + i;
    let pos = |i: usize, j: usize, k: usize| {
        [origin[0] + (i as f32 + 0.5) * h, origin[1] + (j as f32 + 0.5) * h, origin[2] + (k as f32 + 0.5) * h]
    };
    let cubes: Vec<(usize, P)> = (0..(n[0] - 1) * (n[1] - 1) * (n[2] - 1))
        .into_par_iter()
        .filter_map(|c| {
            let i = c % (n[0] - 1);
            let j = (c / (n[0] - 1)) % (n[1] - 1);
            let k = c / ((n[0] - 1) * (n[1] - 1));
            let corner = |d: usize| (i + (d & 1), j + ((d >> 1) & 1), k + ((d >> 2) & 1));
            let val = |d: usize| {
                let (a, b, cc) = corner(d);
                field[at(a, b, cc)]
            };
            let neg = (0..8).filter(|&d| val(d) < 0.0).count();
            if neg == 0 || neg == 8 {
                return None;
            }
            let mut acc = [0.0f32; 3];
            let mut m = 0.0;
            for (d0, d1) in [(0, 1), (2, 3), (4, 5), (6, 7), (0, 2), (1, 3), (4, 6), (5, 7), (0, 4), (1, 5), (2, 6), (3, 7)] {
                let (f0, f1) = (val(d0), val(d1));
                if (f0 < 0.0) != (f1 < 0.0) {
                    let t = f0 / (f0 - f1);
                    let (a0, b0, c0) = corner(d0);
                    let (a1, b1, c1) = corner(d1);
                    let p0 = pos(a0, b0, c0);
                    let p1 = pos(a1, b1, c1);
                    for q in 0..3 {
                        acc[q] += p0[q] + t * (p1[q] - p0[q]);
                    }
                    m += 1.0;
                }
            }
            Some((c, acc.map(|x| x / m)))
        })
        .collect();
    let mut vid: HashMap<usize, u32> = HashMap::with_capacity(cubes.len());
    let mut vertices: Vec<P> = Vec::with_capacity(cubes.len());
    for (c, p) in &cubes {
        vid.insert(*c, vertices.len() as u32);
        vertices.push(*p);
    }
    // A quad across every grid edge where the field changes sign, from the four cubes
    // around that edge, facing out of the solid.
    let mut indices: Vec<u32> = Vec::with_capacity(cubes.len() * 6);
    for k in 1..n[2] - 1 {
        for j in 1..n[1] - 1 {
            for i in 1..n[0] - 1 {
                let f0 = field[at(i, j, k)];
                for a in 0..3 {
                    let (ni, nj, nk) = match a {
                        0 => (i + 1, j, k),
                        1 => (i, j + 1, k),
                        _ => (i, j, k + 1),
                    };
                    if ni >= n[0] - 1 || nj >= n[1] - 1 || nk >= n[2] - 1 {
                        continue;
                    }
                    let f1 = field[at(ni, nj, nk)];
                    if (f0 < 0.0) == (f1 < 0.0) {
                        continue;
                    }
                    // The four cubes sharing edge (i,j,k)–(ni,nj,nk).
                    let q: [(usize, usize, usize); 4] = match a {
                        0 => [(i, j - 1, k - 1), (i, j, k - 1), (i, j, k), (i, j - 1, k)],
                        1 => [(i - 1, j, k - 1), (i - 1, j, k), (i, j, k), (i, j, k - 1)],
                        _ => [(i - 1, j - 1, k), (i, j - 1, k), (i, j, k), (i - 1, j, k)],
                    };
                    let ids: Option<Vec<u32>> = q.iter().map(|&(a, b, c)| vid.get(&cube(a, b, c)).copied()).collect();
                    let Some(ids) = ids else { continue };
                    let flip = f0 < 0.0;
                    let (a0, a1, a2, a3) = if flip { (ids[0], ids[1], ids[2], ids[3]) } else { (ids[0], ids[3], ids[2], ids[1]) };
                    indices.extend_from_slice(&[a0, a1, a2, a0, a2, a3]);
                }
            }
        }
    }

    // Thinned on the even grid surface, where collapsing edges cannot fold a face.
    if thin < 1.0 {
        let grid = Surface { vertices, indices };
        let target = ((grid.triangles() as f64 * thin) as usize).max(500);
        let t = crate::stl::simplify(&grid, target, 0.25 * h / grid.size().max(1e-9) as f32);
        vertices = t.vertices;
        indices = t.indices;
    }

    // 3. Onto the original surface: each point to its nearest original point, if close.
    let bin = 2.0 * h;
    let key = |p: P| p.map(|x| (x / bin).floor() as i32);
    let mut bins: HashMap<[i32; 3], Vec<u32>> = HashMap::new();
    for (ti, t) in tris.iter().enumerate() {
        let mut mn = [f32::INFINITY; 3];
        let mut mx = [f32::NEG_INFINITY; 3];
        for p in t {
            for q in 0..3 {
                mn[q] = mn[q].min(p[q]);
                mx[q] = mx[q].max(p[q]);
            }
        }
        let (k0, k1) = (key(mn), key(mx));
        for x in k0[0]..=k1[0] {
            for y in k0[1]..=k1[1] {
                for z in k0[2]..=k1[2] {
                    bins.entry([x, y, z]).or_default().push(ti as u32);
                }
            }
        }
    }
    let reach = 1.5 * h;
    let before = vertices.clone();
    vertices.par_iter_mut().for_each(|p| {
        let c = key(*p);
        let mut best = (f32::INFINITY, *p);
        for x in -1..=1 {
            for y in -1..=1 {
                for z in -1..=1 {
                    if let Some(list) = bins.get(&[c[0] + x, c[1] + y, c[2] + z]) {
                        for &ti in list {
                            let q = closest_on_triangle(*p, &tris[ti as usize]);
                            let d = dot(sub(q, *p), sub(q, *p));
                            if d < best.0 {
                                best = (d, q);
                            }
                        }
                    }
                }
            }
        }
        if best.0.sqrt() <= reach {
            *p = best.1;
        }
    });
    // A snap must not fold the surface: where a triangle would turn over or collapse,
    // its corners go back to where the grid put them.
    for _ in 0..4 {
        let mut undo = vec![false; vertices.len()];
        let mut any = false;
        for t in indices.as_chunks::<3>().0.iter() {
            let [a, b, c] = [0, 1, 2].map(|j| t[j] as usize);
            let n0 = cross(sub(before[b], before[a]), sub(before[c], before[a]));
            let n1 = cross(sub(vertices[b], vertices[a]), sub(vertices[c], vertices[a]));
            let a0 = dot(n0, n0).sqrt();
            let a1 = dot(n1, n1).sqrt();
            if dot(n0, n1) <= 0.3 * a0 * a1 || a1 < 0.05 * a0 {
                for v in [a, b, c] {
                    if vertices[v] != before[v] {
                        undo[v] = true;
                        any = true;
                    }
                }
            }
        }
        if !any {
            break;
        }
        for (v, u) in undo.iter().enumerate() {
            if *u {
                vertices[v] = before[v];
            }
        }
    }
    Surface { vertices, indices }
}

/// Closest point to `p` on triangle `t` (Ericson, Real-Time Collision Detection 5.1.5).
fn closest_on_triangle(p: P, t: &[P; 3]) -> P {
    let [a, b, c] = *t;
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
        let v = d1 / (d1 - d3);
        return [a[0] + v * ab[0], a[1] + v * ab[1], a[2] + v * ab[2]];
    }
    let cp = sub(p, c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return [a[0] + w * ac[0], a[1] + w * ac[1], a[2] + w * ac[2]];
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return [b[0] + w * (c[0] - b[0]), b[1] + w * (c[1] - b[1]), b[2] + w * (c[2] - b[2])];
    }
    let denom = 1.0 / (va + vb + vc);
    let (v, w) = (vb * denom, vc * denom);
    [a[0] + ab[0] * v + ac[0] * w, a[1] + ab[1] * v + ac[1] * w, a[2] + ab[2] * v + ac[2] * w]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube_with_a_duplicate_shell() -> Surface {
        // A 10 mm cube, written twice (an overlapping duplicate shell, like a bad export).
        let v: Vec<P> = (0..8).map(|i| [10.0 * (i & 1) as f32, 10.0 * ((i >> 1) & 1) as f32, 10.0 * ((i >> 2) & 1) as f32]).collect();
        let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        let mut indices = Vec::new();
        for _ in 0..2 {
            for q in quads {
                indices.extend_from_slice(&[q[0], q[1], q[2], q[0], q[2], q[3]]);
            }
        }
        Surface { vertices: v, indices }
    }

    #[test]
    fn a_doubled_cube_rebuilds_into_one_closed_cube_of_the_same_size() {
        let s = rebuild(&cube_with_a_duplicate_shell(), 0.5, 1.0);
        // Closed: every edge has exactly two triangles.
        let mut edges: HashMap<(u32, u32), i32> = HashMap::new();
        for t in s.indices.as_chunks::<3>().0.iter() {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                *edges.entry((a.min(b), a.max(b))).or_default() += 1;
            }
        }
        assert!(edges.values().all(|&c| c == 2), "closed surface");
        // Snapped onto the faces: the size is exact.
        assert!((s.size() - (300f64).sqrt()).abs() < 1e-3, "{}", s.size());
        // Faces stay flat: every point is on one of the cube's faces.
        for p in &s.vertices {
            let on = p.iter().any(|&x| x.abs() < 1e-3 || (x - 10.0).abs() < 1e-3);
            assert!(on, "{p:?}");
        }
    }
}

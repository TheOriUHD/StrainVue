//! STL surfaces: read (binary or ASCII), weld into a connected surface, and thin out
//! surfaces with far more triangles than the analysis needs.
//!
//! Printable STLs are often exported very finely (hundreds of thousands of triangles on
//! a simple part). The volume mesher has to reproduce every surface triangle, which is
//! slow and fails on long thin triangles; a surface thinned to the needed detail meshes
//! in seconds and keeps the shape to a small fraction of a millimetre.

use anyhow::{Context, Result, bail};
use std::collections::HashMap;
use std::path::Path;

pub struct Surface {
    pub vertices: Vec<[f32; 3]>,
    /// Three vertex indices per triangle.
    pub indices: Vec<u32>,
}

impl Surface {
    pub fn triangles(&self) -> usize {
        self.indices.len() / 3
    }

    /// Diagonal of the bounding box.
    pub fn size(&self) -> f64 {
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for v in &self.vertices {
            for k in 0..3 {
                lo[k] = lo[k].min(v[k]);
                hi[k] = hi[k].max(v[k]);
            }
        }
        (0..3).map(|k| ((hi[k] - lo[k]) as f64).powi(2)).sum::<f64>().sqrt()
    }
}

/// Read an STL file and weld coincident corners (within 1e-6 of the part size).
pub fn read(path: &Path) -> Result<Surface> {
    let data = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let tris = if is_binary(&data) { binary(&data)? } else { ascii(&data)? };
    if tris.is_empty() {
        bail!("{} has no triangles", path.display());
    }
    Ok(weld(&tris))
}

/// Join loose triangles into a connected surface: corners within 1e-6 of the part size
/// become one vertex, and triangles that collapse are dropped.
pub fn weld(tris: &[[[f32; 3]; 3]]) -> Surface {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for t in tris {
        for v in t {
            for k in 0..3 {
                lo[k] = lo[k].min(v[k]);
                hi[k] = hi[k].max(v[k]);
            }
        }
    }
    let diag = (0..3).map(|k| ((hi[k] - lo[k]) as f64).powi(2)).sum::<f64>().sqrt().max(1e-9);
    let q = 1e-6 * diag;
    let mut map: HashMap<[i64; 3], u32> = HashMap::with_capacity(tris.len() * 2);
    let mut vertices = Vec::with_capacity(tris.len() / 2 + 3);
    let mut indices = Vec::with_capacity(tris.len() * 3);
    for t in tris {
        let mut id = [0u32; 3];
        for (j, v) in t.iter().enumerate() {
            let key = v.map(|x| (x as f64 / q).round() as i64);
            id[j] = *map.entry(key).or_insert_with(|| {
                vertices.push(*v);
                (vertices.len() - 1) as u32
            });
        }
        // Drop triangles that collapsed to a line or a point.
        if id[0] != id[1] && id[1] != id[2] && id[0] != id[2] {
            indices.extend_from_slice(&id);
        }
    }
    Surface { vertices, indices }
}

fn is_binary(data: &[u8]) -> bool {
    if data.len() < 84 {
        return false;
    }
    let n = u32::from_le_bytes([data[80], data[81], data[82], data[83]]) as usize;
    // ASCII files start with "solid", but some binary exporters do too: trust the size.
    84 + 50 * n == data.len() || !data.starts_with(b"solid")
}

fn binary(data: &[u8]) -> Result<Vec<[[f32; 3]; 3]>> {
    let n = u32::from_le_bytes([data[80], data[81], data[82], data[83]]) as usize;
    if data.len() < 84 + 50 * n {
        bail!("STL file is cut short");
    }
    let f = |o: usize| f32::from_le_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]]);
    Ok((0..n)
        .map(|i| {
            let o = 84 + 50 * i + 12;
            [0, 1, 2].map(|v| [0, 1, 2].map(|k| f(o + 12 * v + 4 * k)))
        })
        .collect())
}

fn ascii(data: &[u8]) -> Result<Vec<[[f32; 3]; 3]>> {
    let text = std::str::from_utf8(data).context("STL file is neither binary nor text")?;
    let mut out = Vec::new();
    let mut cur: Vec<[f32; 3]> = Vec::with_capacity(3);
    for line in text.lines() {
        let mut it = line.split_whitespace();
        if it.next() == Some("vertex") {
            let v: Vec<f32> = it.take(3).filter_map(|s| s.parse().ok()).collect();
            if v.len() == 3 {
                cur.push([v[0], v[1], v[2]]);
            }
            if cur.len() == 3 {
                out.push([cur[0], cur[1], cur[2]]);
                cur.clear();
            }
        }
    }
    Ok(out)
}

/// Write a binary STL.
pub fn write(path: &Path, s: &Surface) -> Result<()> {
    let n = s.triangles();
    let mut out = Vec::with_capacity(84 + 50 * n);
    out.extend_from_slice(&[0u8; 80]);
    out.extend_from_slice(&(n as u32).to_le_bytes());
    for t in s.indices.as_chunks::<3>().0.iter() {
        let [a, b, c] = [0, 1, 2].map(|j| s.vertices[t[j] as usize]);
        let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let nrm = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        let l = (nrm[0] * nrm[0] + nrm[1] * nrm[1] + nrm[2] * nrm[2]).sqrt().max(1e-30);
        for x in nrm.iter().map(|x| x / l).chain(a).chain(b).chain(c) {
            out.extend_from_slice(&x.to_le_bytes());
        }
        out.extend_from_slice(&[0, 0]);
    }
    std::fs::write(path, out).with_context(|| format!("writing {}", path.display()))
}

/// Thin the surface to about `target` triangles, never moving it by more than
/// `max_error` (a fraction of the part size). Returns the thinned surface.
pub fn simplify(s: &Surface, target: usize, max_error: f32) -> Surface {
    if s.triangles() <= target {
        return Surface { vertices: s.vertices.clone(), indices: s.indices.clone() };
    }
    let idx = meshopt::simplify_decoder(&s.indices, &s.vertices, target * 3, max_error, meshopt::SimplifyOptions::None, None);
    // Keep only the vertices still used.
    let mut remap = vec![u32::MAX; s.vertices.len()];
    let mut vertices = Vec::new();
    let indices = idx
        .iter()
        .map(|&i| {
            let r = &mut remap[i as usize];
            if *r == u32::MAX {
                *r = vertices.len() as u32;
                vertices.push(s.vertices[i as usize]);
            }
            *r
        })
        .collect();
    Surface { vertices, indices }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A finely tessellated box (the sides split into many triangles) thins to a few,
    /// staying the same box.
    #[test]
    fn a_fine_box_thins_out_and_keeps_its_shape() {
        let n = 40;
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        // Six faces of the unit cube, each an n×n grid.
        for axis in 0..3 {
            for side in [0.0f32, 1.0] {
                let base = vertices.len() as u32;
                for i in 0..=n {
                    for j in 0..=n {
                        let (u, v) = (i as f32 / n as f32, j as f32 / n as f32);
                        let mut p = [0.0; 3];
                        p[axis] = side;
                        p[(axis + 1) % 3] = u;
                        p[(axis + 2) % 3] = v;
                        vertices.push(p);
                    }
                }
                for i in 0..n {
                    for j in 0..n {
                        let a = base + (i * (n + 1) + j) as u32;
                        let (b, c, d) = (a + 1, a + (n + 1) as u32, a + (n + 2) as u32);
                        if side == 0.0 {
                            indices.extend_from_slice(&[a, b, d, a, d, c]);
                        } else {
                            indices.extend_from_slice(&[a, d, b, a, c, d]);
                        }
                    }
                }
            }
        }
        // Weld through a file round trip, as for a real STL.
        let dir = std::env::temp_dir().join(format!("sv-stl-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("box.stl");
        write(&f, &Surface { vertices, indices }).unwrap();
        let s = read(&f).unwrap();
        assert_eq!(s.triangles(), 6 * 2 * n * n);
        assert_eq!(s.vertices.len(), 6 * (n - 1) * (n - 1) + 12 * (n - 1) + 8, "welded");
        let t = simplify(&s, 200, 1e-3);
        assert!(t.triangles() <= 200, "{}", t.triangles());
        assert!((t.size() - 3f64.sqrt()).abs() < 1e-6, "same extent");
        let _ = std::fs::remove_dir_all(dir);
    }
}

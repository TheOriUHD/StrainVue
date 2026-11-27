//! Gmsh MSH 4.1 (ASCII) reader.
//!
//! Reads TET10 (type 11) or TET4 (type 4, promoted to TET10) volume elements
//! and TRI3/TRI6 (types 2/9) boundary triangles. Every surface entity becomes
//! a face group `face:<tag>` (CAD face ids), and every physical surface becomes
//! a group with its physical name.

use crate::{FaceGroup, Mesh, Point, TET10_EDGES, Tet4Mesh, tet_volume6, to_tet10};
use std::collections::{HashMap, HashSet};
use std::fmt;

#[derive(Debug)]
pub struct MshError(pub String);

impl fmt::Display for MshError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MSH: {}", self.0)
    }
}
impl std::error::Error for MshError {}

fn err<T>(msg: impl Into<String>) -> Result<T, MshError> {
    Err(MshError(msg.into()))
}

struct Lines<'a> {
    it: std::iter::Peekable<std::str::Lines<'a>>,
    line: usize,
}

impl<'a> Lines<'a> {
    fn next(&mut self) -> Result<&'a str, MshError> {
        self.line += 1;
        self.it.next().map(str::trim).ok_or_else(|| MshError("unexpected end of file".into()))
    }
    fn nums<T: std::str::FromStr>(&mut self) -> Result<Vec<T>, MshError> {
        let l = self.next()?;
        let line = self.line;
        l.split_whitespace()
            .map(|t| t.parse::<T>().map_err(|_| MshError(format!("line {line}: cannot parse '{t}'"))))
            .collect()
    }
}

/// Parse MSH 4.1 ASCII text into a TET10 mesh with face groups.
pub fn parse(text: &str) -> Result<Mesh, MshError> {
    let mut l = Lines { it: text.lines().peekable(), line: 0 };
    let mut physical_names: HashMap<(i32, i32), String> = HashMap::new();
    let mut surface_physicals: HashMap<i32, Vec<i32>> = HashMap::new();
    let mut node_index: HashMap<u64, u32> = HashMap::new();
    let mut nodes: Vec<Point> = Vec::new();
    let mut tet10: Vec<Vec<u32>> = Vec::new();
    let mut tet4: Vec<[u32; 4]> = Vec::new();
    let mut tris: Vec<(i32, [u32; 3])> = Vec::new();
    let mut saw_format = false;

    while let Some(raw) = l.it.next() {
        l.line += 1;
        match raw.trim() {
            "$MeshFormat" => {
                let v = l.next()?;
                let mut parts = v.split_whitespace();
                let version = parts.next().unwrap_or("");
                let file_type = parts.next().unwrap_or("");
                if !version.starts_with('4') {
                    return err(format!("version {version} is not supported (need 4.1)"));
                }
                if file_type != "0" {
                    return err("binary MSH is not supported; save as ASCII (Mesh.Binary = 0)");
                }
                saw_format = true;
            }
            "$PhysicalNames" => {
                let n: usize = l.nums::<usize>()?[0];
                for _ in 0..n {
                    let s = l.next()?;
                    let mut parts = s.splitn(3, char::is_whitespace);
                    let dim: i32 = parts
                        .next()
                        .and_then(|t| t.parse().ok())
                        .ok_or_else(|| MshError("bad physical name".into()))?;
                    let tag: i32 = parts
                        .next()
                        .and_then(|t| t.parse().ok())
                        .ok_or_else(|| MshError("bad physical name".into()))?;
                    let name = parts.next().unwrap_or("").trim().trim_matches('"').to_string();
                    physical_names.insert((dim, tag), name);
                }
            }
            "$Entities" => {
                let c: Vec<usize> = l.nums()?;
                if c.len() < 4 {
                    return err("bad $Entities header");
                }
                for _ in 0..c[0] {
                    l.next()?;
                }
                for _ in 0..c[1] {
                    l.next()?;
                }
                for _ in 0..c[2] {
                    let v: Vec<f64> = l.nums()?;
                    // tag minX minY minZ maxX maxY maxZ numPhys phys... numBound bound...
                    let tag = v[0] as i32;
                    let np = v[7] as usize;
                    surface_physicals.insert(tag, v[8..8 + np].iter().map(|&p| p as i32).collect());
                }
                for _ in 0..c[3] {
                    l.next()?;
                }
            }
            "$Nodes" => {
                let h: Vec<u64> = l.nums()?;
                let (blocks, total) = (h[0] as usize, h[1] as usize);
                nodes.reserve(total);
                for _ in 0..blocks {
                    let b: Vec<i64> = l.nums()?;
                    let (parametric, count) = (b[2] != 0, b[3] as usize);
                    let mut tags = Vec::with_capacity(count);
                    for _ in 0..count {
                        tags.push(l.nums::<u64>()?[0]);
                    }
                    for tag in tags {
                        let c: Vec<f64> = l.nums()?;
                        if c.len() < 3 || (parametric && c.len() < 4) {
                            return err(format!("line {}: node coordinates missing", l.line));
                        }
                        node_index.insert(tag, nodes.len() as u32);
                        nodes.push([c[0], c[1], c[2]]);
                    }
                }
            }
            "$Elements" => {
                let h: Vec<u64> = l.nums()?;
                let blocks = h[0] as usize;
                let idx = |t: u64, line: usize| {
                    node_index.get(&t).copied().ok_or_else(|| MshError(format!("line {line}: unknown node {t}")))
                };
                for _ in 0..blocks {
                    let b: Vec<i64> = l.nums()?;
                    let (dim, entity, etype, count) = (b[0], b[1] as i32, b[2], b[3] as usize);
                    for _ in 0..count {
                        let v: Vec<u64> = l.nums()?;
                        let line = l.line;
                        let n: Result<Vec<u32>, _> = v[1..].iter().map(|&t| idx(t, line)).collect();
                        let n = n?;
                        match (dim, etype) {
                            (3, 11) if n.len() == 10 => tet10.push(n),
                            (3, 4) if n.len() == 4 => tet4.push([n[0], n[1], n[2], n[3]]),
                            (2, 2) | (2, 9) if n.len() >= 3 => tris.push((entity, [n[0], n[1], n[2]])),
                            (3, t) => {
                                return err(format!("volume element type {t} is not supported (need TET4 or TET10)"));
                            }
                            _ => {}
                        }
                    }
                }
            }
            s if s.starts_with('$') && !s.starts_with("$End") => {
                // Skip unknown sections.
                let end = format!("$End{}", &s[1..]);
                while l.next()? != end {}
            }
            _ => {}
        }
    }
    if !saw_format {
        return err("missing $MeshFormat; is this a Gmsh .msh file?");
    }
    if tet10.is_empty() && tet4.is_empty() {
        return err("file contains no tetrahedra (mesh the volume: gmsh -3)");
    }
    if !tet10.is_empty() && !tet4.is_empty() {
        return err("file mixes TET4 and TET10 elements");
    }

    let mut mesh = if !tet10.is_empty() {
        let tets = tet10.iter().map(|t| reorder_tet10(&nodes, t)).collect::<Result<Vec<_>, _>>()?;
        Mesh { nodes, tets, groups: Vec::new() }
    } else {
        for t in &mut tet4 {
            let p = t.map(|v| nodes[v as usize]);
            if tet_volume6(p[0], p[1], p[2], p[3]) < 0.0 {
                t.swap(1, 2);
            }
        }
        to_tet10(&Tet4Mesh { nodes, tets: tet4 })
    };
    let remap = compact(&mut mesh);

    // Face groups keyed by sorted corner triples (indices after compaction).
    let mut by_entity: HashMap<i32, HashSet<[u32; 3]>> = HashMap::new();
    for (entity, mut tri) in tris {
        tri.iter_mut().for_each(|n| *n = remap.get(*n as usize).copied().unwrap_or(u32::MAX));
        if tri.contains(&u32::MAX) {
            continue;
        }
        tri.sort_unstable();
        by_entity.entry(entity).or_default().insert(tri);
    }
    let mut entities: Vec<i32> = by_entity.keys().copied().collect();
    entities.sort_unstable();
    let mut physical: HashMap<i32, HashSet<[u32; 3]>> = HashMap::new();
    for e in &entities {
        mesh.groups.push(FaceGroup { name: format!("face:{e}"), faces: by_entity[e].clone() });
        for p in surface_physicals.get(e).into_iter().flatten() {
            physical.entry(*p).or_default().extend(by_entity[e].iter().copied());
        }
    }
    let mut ptags: Vec<i32> = physical.keys().copied().collect();
    ptags.sort_unstable();
    for p in ptags {
        let name = physical_names.get(&(2, p)).cloned().unwrap_or_else(|| format!("physical:{p}"));
        mesh.groups.push(FaceGroup { name, faces: physical.remove(&p).unwrap() });
    }
    Ok(mesh)
}

/// Gmsh TET10 mid-edge nodes 4..10 lie on these corner pairs (Gmsh's fixed node order).
const GMSH_TET10_EDGES: [(usize, usize); 6] = [(0, 1), (1, 2), (2, 0), (3, 0), (3, 2), (3, 1)];

/// Gmsh and VTK differ in TET10 mid-edge order: map each mid node through Gmsh's fixed
/// edge order (topology, not geometry: on a strongly curved element a mid node can sit
/// closer to another edge's midpoint, and matching by distance then scrambles the
/// element so it looks inverted). Corners are swapped first if needed so the element is
/// positively oriented.
fn reorder_tet10(nodes: &[Point], t: &[u32]) -> Result<[u32; 10], MshError> {
    if t.len() < 10 {
        return Err(MshError("degenerate TET10".into()));
    }
    // Which original corner each output corner is.
    let mut corner = [0usize, 1, 2, 3];
    let p = [t[0], t[1], t[2], t[3]].map(|v| nodes[v as usize]);
    if tet_volume6(p[0], p[1], p[2], p[3]) < 0.0 {
        corner.swap(1, 2);
    }
    let mut out = [0u32; 10];
    for k in 0..4 {
        out[k] = t[corner[k]];
    }
    for (k, &(a, b)) in TET10_EDGES.iter().enumerate() {
        let (ia, ib) = (corner[a], corner[b]);
        let g = GMSH_TET10_EDGES
            .iter()
            .position(|&(x, y)| (x == ia && y == ib) || (x == ib && y == ia))
            .ok_or_else(|| MshError("degenerate TET10".into()))?;
        out[4 + k] = t[4 + g];
    }
    Ok(out)
}

/// Drop nodes not referenced by any tetrahedron (e.g. geometry points).
/// Returns the old -> new index map (`u32::MAX` for dropped nodes).
fn compact(mesh: &mut Mesh) -> Vec<u32> {
    let mut map = vec![u32::MAX; mesh.nodes.len()];
    let mut nodes = Vec::with_capacity(mesh.nodes.len());
    for t in &mut mesh.tets {
        for n in t.iter_mut() {
            if map[*n as usize] == u32::MAX {
                map[*n as usize] = nodes.len() as u32;
                nodes.push(mesh.nodes[*n as usize]);
            }
            *n = map[*n as usize];
        }
    }
    mesh.nodes = nodes;
    map
}

/// Read a Gmsh MSH 4.1 ASCII file.
pub fn read(path: &std::path::Path) -> Result<Mesh, Box<dyn std::error::Error + Send + Sync>> {
    let text = std::fs::read_to_string(path)?;
    Ok(parse(&text)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    // One TET10 in Gmsh order (edges 4:01 5:12 6:20 7:30 8:32 9:31) plus one TRI6 face
    // on surface entity 7 with physical group "base".
    const ONE: &str = r#"$MeshFormat
4.1 0 8
$EndMeshFormat
$PhysicalNames
1
2 3 "base"
$EndPhysicalNames
$Entities
0 0 1 0
7 0 0 0 1 1 0 1 3 0
$EndEntities
$Nodes
1 10 1 10
3 1 0 10
1
2
3
4
5
6
7
8
9
10
0 0 0
1 0 0
0 1 0
0 0 1
0.5 0 0
0.5 0.5 0
0 0.5 0
0 0 0.5
0 0.5 0.5
0.5 0 0.5
$EndNodes
$Elements
2 2 1 2
2 7 9 1
2 1 3 2 7 6 5
3 1 11 1
1 1 2 3 4 5 6 7 8 9 10
$EndElements
"#;

    #[test]
    fn reads_tet10_and_groups() {
        let m = parse(ONE).unwrap();
        assert_eq!(m.tets.len(), 1);
        assert_eq!(m.nodes.len(), 10);
        let t = m.tets[0];
        // VTK edge 8 is (1,3): midpoint (0.5, 0, 0.5).
        assert_eq!(m.nodes[t[8] as usize], [0.5, 0.0, 0.5]);
        assert_eq!(m.nodes[t[9] as usize], [0.0, 0.5, 0.5]);
        let names: Vec<_> = m.groups.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["face:7", "base"]);
        let bf = m.boundary_faces();
        let base = &m.groups[1];
        assert_eq!(bf.iter().filter(|f| base.faces.contains(&f.key())).count(), 1);
    }

    #[test]
    fn curved_tet10_mid_nodes_follow_gmsh_order_not_distance() {
        // Unit tet in Gmsh order with the mid node of edge (0,1) bowed far out, towards
        // the midpoint of edge (0,3). Matching by distance assigned it to the wrong edge
        // and made valid curved elements look inverted.
        let mut nodes = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let gmsh_edges = [(0, 1), (1, 2), (2, 0), (3, 0), (3, 2), (3, 1)];
        for (a, b) in gmsh_edges {
            let (pa, pb): ([f64; 3], [f64; 3]) = (nodes[a], nodes[b]);
            nodes.push([0, 1, 2].map(|k| 0.5 * (pa[k] + pb[k])));
        }
        nodes[4] = [0.3, 0.0, 0.42]; // closer to mid(0,3) = (0, 0, 0.5) than to mid(0,1)
        let t: Vec<u32> = (0..10).collect();
        let out = reorder_tet10(&nodes, &t).unwrap();
        // VTK order: 4:(0,1) 5:(1,2) 6:(2,0) 7:(0,3) 8:(1,3) 9:(2,3).
        assert_eq!(out, [0, 1, 2, 3, 4, 5, 6, 7, 9, 8]);
    }
}

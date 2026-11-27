//! StrainVue project files (`.strainvue`): one file holding everything a project
//! needs — the study (material, supports, loads, placement, settings), the imported part
//! file itself, and the meshed part so a project opens without meshing again.
//!
//! Layout: a header line `STRAINVIEW 1`, then entries, each a line `<name>\t<length>`
//! followed by that many bytes and a newline. Entries:
//! - `project.toml`: the study (`.svs.toml` schema); its geometry points at the part entry.
//! - `part.<ext>`: the imported STEP / IGES / STL / BREP / MSH file, byte for byte.
//! - `mesh.bin`: the unplaced mesh with face groups, keyed to the part and mesh size.

use crate::study::{Geometry, Study};
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use sv_mesh::{FaceGroup, Mesh};

/// File extension of project files.
pub const EXTENSION: &str = "strainvue";
/// Extension used by earlier builds; such files still open.
pub const LEGACY_EXTENSION: &str = "strainview";
const MAGIC: &str = "STRAINVIEW 1";
const MESH_MAGIC: &[u8; 8] = b"SVMESH01";

/// An opened project.
pub struct Project {
    pub study: Study,
    /// Folder the study's relative paths resolve against (the unpacked part lives here).
    pub base: PathBuf,
    /// The unplaced mesh saved with the project, if it still matches the part and size.
    pub mesh: Option<Mesh>,
}

/// Project name from its path ("bracket.strainvue" → "bracket").
pub fn name_of(path: &Path) -> String {
    let n = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    n.strip_suffix(&format!(".{EXTENSION}"))
        .or_else(|| n.strip_suffix(&format!(".{LEGACY_EXTENSION}")))
        .or_else(|| n.strip_suffix(".svs.toml"))
        .or_else(|| n.strip_suffix(".toml"))
        .map(str::to_string)
        .unwrap_or_else(|| path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default())
}

pub fn is_project(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case(EXTENSION) || e.eq_ignore_ascii_case(LEGACY_EXTENSION))
}

/// Open a project file, or a plain `.svs.toml` study (whose paths resolve next to it).
pub fn open(path: &Path) -> Result<Project> {
    if !is_project(path) {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let study = Study::from_toml(&text).with_context(|| format!("parsing {}", path.display()))?;
        let base = path.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
        return Ok(Project { study, base, mesh: None });
    }
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let entries = unpack(&bytes).with_context(|| format!("{} is not a StrainVue project", path.display()))?;
    let toml = entries
        .iter()
        .find(|(n, _)| n == "project.toml")
        .map(|(_, b)| String::from_utf8_lossy(b).to_string())
        .context("project has no project.toml")?;
    let study = Study::from_toml(&toml).with_context(|| format!("parsing the study in {}", path.display()))?;
    let part = entries.iter().find(|(n, _)| n.starts_with("part."));
    // Unpack the part next to nothing else: a folder named after the contents, so two
    // projects never share one and reopening reuses it.
    let base = std::env::temp_dir().join("strainvue-projects").join(format!("{:016x}", fnv(&bytes)));
    std::fs::create_dir_all(&base).with_context(|| format!("creating {}", base.display()))?;
    if let Some((name, data)) = part {
        let target = base.join(name);
        if std::fs::read(&target).ok().as_deref() != Some(data.as_slice()) {
            std::fs::write(&target, data).with_context(|| format!("unpacking {}", target.display()))?;
        }
    }
    let mesh = match (part, entries.iter().find(|(n, _)| n == "mesh.bin")) {
        // A stored mesh with seams (from an older StrainVue's mesher fallback) is
        // dropped, so the part is meshed again.
        (Some((_, data)), Some((_, m))) => decode_mesh(m, mesh_key(data, study.mesh.size, study.mesh.merge_gap))
            .filter(|m| sv_geom::seam_nodes(m) == 0)
            .map(|mut m| {
                crate::straighten_inverted(&mut m);
                m
            }),
        _ => None,
    };
    Ok(Project { study, base, mesh })
}

/// Copy an imported part into a private working folder, so the project no longer depends
/// on the original file. Returns (folder, file name inside it) for `Geometry::File`.
pub fn stage_part(src: &Path) -> Result<(PathBuf, PathBuf)> {
    let data = std::fs::read(src).with_context(|| format!("reading {}", src.display()))?;
    let ext = src.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_else(|| "step".into());
    let base = std::env::temp_dir().join("strainvue-projects").join(format!("import-{:016x}", fnv(&data)));
    std::fs::create_dir_all(&base).with_context(|| format!("creating {}", base.display()))?;
    let name = PathBuf::from(format!("part.{ext}"));
    std::fs::write(base.join(&name), &data).with_context(|| format!("copying {}", src.display()))?;
    Ok((base, name))
}

/// Save a project. `base` is where the study's relative paths resolve; the part file is
/// read from there and stored inside. `mesh` (unplaced) is stored so reopening is instant.
pub fn save(path: &Path, study: &Study, base: &Path, mesh: Option<&Mesh>) -> Result<()> {
    let mut study = study.clone();
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut part_bytes = None;
    if let Geometry::File { path: part } = &study.geometry {
        let src = if part.is_absolute() { part.clone() } else { base.join(part) };
        let data = std::fs::read(&src).with_context(|| format!("reading the part {}", src.display()))?;
        let ext = src.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_else(|| "step".into());
        let name = format!("part.{ext}");
        study.geometry = Geometry::File { path: PathBuf::from(&name) };
        part_bytes = Some(data.clone());
        entries.push((name, data));
    }
    let toml = study.to_toml()?;
    entries.insert(0, ("project.toml".into(), toml.into_bytes()));
    if let (Some(m), Some(data)) = (mesh, &part_bytes) {
        entries.push(("mesh.bin".into(), encode_mesh(m, mesh_key(data, study.mesh.size, study.mesh.merge_gap))));
    }
    let mut out = format!("{MAGIC}\n").into_bytes();
    for (name, data) in &entries {
        out.extend_from_slice(format!("{name}\t{}\n", data.len()).as_bytes());
        out.extend_from_slice(data);
        out.push(b'\n');
    }
    // Write next to the target, then rename: a failed save never leaves half a project.
    let tmp = path.with_extension(format!("{EXTENSION}.saving"));
    std::fs::write(&tmp, &out).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("saving {}", path.display()))?;
    Ok(())
}

fn unpack(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>> {
    let mut rest = bytes;
    let line = |rest: &mut &[u8]| -> Option<String> {
        let i = rest.iter().position(|&b| b == b'\n')?;
        let l = String::from_utf8_lossy(&rest[..i]).to_string();
        *rest = &rest[i + 1..];
        Some(l)
    };
    if line(&mut rest).as_deref() != Some(MAGIC) {
        bail!("missing the {MAGIC} header");
    }
    let mut out = Vec::new();
    while !rest.is_empty() {
        let head = line(&mut rest).context("truncated entry header")?;
        let (name, len) = head.split_once('\t').context("bad entry header")?;
        let len: usize = len.parse().context("bad entry length")?;
        if rest.len() < len + 1 {
            bail!("entry {name} is truncated");
        }
        out.push((name.to_string(), rest[..len].to_vec()));
        rest = &rest[len + 1..];
    }
    Ok(out)
}

/// FNV-1a: stable across builds (std's hasher is not), so cache keys survive updates.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

pub(crate) fn mesh_key(part: &[u8], size: f64, merge_gap: f64) -> u64 {
    let merge = if merge_gap > 0.0 { merge_gap.to_bits().rotate_left(29) } else { 0 };
    fnv(part) ^ size.to_bits().rotate_left(17) ^ (crate::FEATURE_ANGLE_DEG.to_bits()) ^ merge
}

pub(crate) fn encode_mesh(m: &Mesh, key: u64) -> Vec<u8> {
    let mut b = Vec::with_capacity(16 + m.nodes.len() * 24 + m.tets.len() * 40);
    b.extend_from_slice(MESH_MAGIC);
    b.extend_from_slice(&key.to_le_bytes());
    let u32s = |b: &mut Vec<u8>, v: usize| b.extend_from_slice(&(v as u32).to_le_bytes());
    u32s(&mut b, m.nodes.len());
    for p in &m.nodes {
        for c in p {
            b.extend_from_slice(&c.to_le_bytes());
        }
    }
    u32s(&mut b, m.tets.len());
    for t in &m.tets {
        for n in t {
            b.extend_from_slice(&n.to_le_bytes());
        }
    }
    u32s(&mut b, m.groups.len());
    for g in &m.groups {
        u32s(&mut b, g.name.len());
        b.extend_from_slice(g.name.as_bytes());
        let mut faces: Vec<&[u32; 3]> = g.faces.iter().collect();
        faces.sort();
        u32s(&mut b, faces.len());
        for f in faces {
            for n in f {
                b.extend_from_slice(&n.to_le_bytes());
            }
        }
    }
    b
}

pub(crate) fn decode_mesh(b: &[u8], key: u64) -> Option<Mesh> {
    struct R<'a>(&'a [u8]);
    impl R<'_> {
        fn take(&mut self, n: usize) -> Option<&[u8]> {
            (self.0.len() >= n).then(|| {
                let (a, rest) = self.0.split_at(n);
                self.0 = rest;
                a
            })
        }
        fn u32(&mut self) -> Option<u32> {
            Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
        }
        fn f64(&mut self) -> Option<f64> {
            Some(f64::from_le_bytes(self.take(8)?.try_into().ok()?))
        }
    }
    let mut r = R(b);
    if r.take(8)? != MESH_MAGIC || u64::from_le_bytes(r.take(8)?.try_into().ok()?) != key {
        return None;
    }
    let n = r.u32()? as usize;
    let mut nodes = Vec::with_capacity(n);
    for _ in 0..n {
        nodes.push([r.f64()?, r.f64()?, r.f64()?]);
    }
    let n = r.u32()? as usize;
    let mut tets = Vec::with_capacity(n);
    for _ in 0..n {
        let mut t = [0u32; 10];
        for v in &mut t {
            *v = r.u32()?;
        }
        tets.push(t);
    }
    let n = r.u32()? as usize;
    let mut groups = Vec::with_capacity(n);
    for _ in 0..n {
        let l = r.u32()? as usize;
        let name = String::from_utf8(r.take(l)?.to_vec()).ok()?;
        let k = r.u32()? as usize;
        let mut faces = std::collections::HashSet::with_capacity(k);
        for _ in 0..k {
            faces.insert([r.u32()?, r.u32()?, r.u32()?]);
        }
        groups.push(FaceGroup { name, faces });
    }
    let max = nodes.len() as u32;
    tets.iter().all(|t| t.iter().all(|&v| v < max)).then_some(Mesh { nodes, tets, groups })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::study::Placement;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sv-project-test-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn new_and_legacy_extensions_are_projects() {
        for f in ["bracket.strainvue", "bracket.strainview", "bracket.StrainVue"] {
            assert!(is_project(Path::new(f)), "{f}");
            assert_eq!(name_of(Path::new(f)).to_ascii_lowercase(), "bracket");
        }
        assert!(!is_project(Path::new("bracket.step")));
    }

    #[test]
    fn project_round_trip_keeps_part_mesh_and_placement() {
        let dir = scratch("roundtrip");
        // A "part" file: any bytes will do for the container; meshing is not exercised.
        std::fs::write(dir.join("widget.stl"), b"solid w\nendsolid w\n").unwrap();
        let mut study = Study::from_toml(
            r#"
[geometry]
type = "file"
path = "widget.stl"
[material]
name = "al-6061-t6"
"#,
        )
        .unwrap();
        study.placement.turn(Placement::axis_angle([0.0, 0.0, 1.0], 90.0), [0.0; 3]);
        study.placement.offset = [1.0, 2.0, 3.0];
        let mesh = crate::build_unplaced_mesh(
            &Study::from_toml("[geometry]\ntype = \"box\"\nsize = [2.0, 1.0, 1.0]\ncells = [2, 1, 1]\n[material]\nname = \"al-6061-t6\"\n")
                .unwrap(),
            &dir,
        )
        .unwrap();
        let file = dir.join("My bracket.strainvue");
        save(&file, &study, &dir, Some(&mesh)).unwrap();
        // The part is inside: the original can go away.
        std::fs::remove_file(dir.join("widget.stl")).unwrap();
        let p = open(&file).unwrap();
        assert_eq!(name_of(&file), "My bracket");
        assert_eq!(p.study.placement, study.placement);
        let Geometry::File { path } = &p.study.geometry else { panic!("geometry") };
        assert_eq!(std::fs::read(p.base.join(path)).unwrap(), b"solid w\nendsolid w\n");
        let m = p.mesh.expect("mesh cached");
        assert_eq!(m.nodes, mesh.nodes);
        assert_eq!(m.tets, mesh.tets);
        assert_eq!(m.groups.len(), mesh.groups.len());
        // Saving again with another mesh size keys the stored mesh to that size.
        let mut s2 = p.study.clone();
        s2.mesh.size = 3.0;
        save(&file, &s2, &p.base, Some(&mesh)).unwrap();
        let mut bytes = std::fs::read(&file).unwrap();
        let p2 = open(&file).unwrap();
        assert!(p2.mesh.is_some());
        // Corrupt the mesh key: the mesh is dropped, the project still opens.
        let at = bytes.windows(8).position(|w| w == MESH_MAGIC).unwrap() + 8;
        bytes[at] ^= 0xFF;
        std::fs::write(&file, &bytes).unwrap();
        assert!(open(&file).unwrap().mesh.is_none());
    }

    #[test]
    fn placement_turns_and_lays_flat() {
        let mut pl = Placement::default();
        // Lay the +X face down: +X must end up pointing at -Z.
        pl.turn(Placement::between([1.0, 0.0, 0.0], [0.0, 0.0, -1.0]), [0.0; 3]);
        let v = pl.rotate([1.0, 0.0, 0.0]);
        assert!((v[2] + 1.0).abs() < 1e-12, "{v:?}");
        // Euler angles round-trip.
        let mut q = Placement::default();
        q.set_euler_deg([10.0, -20.0, 30.0]);
        let e = q.euler_deg();
        assert!((e[0] - 10.0).abs() < 1e-9 && (e[1] + 20.0).abs() < 1e-9 && (e[2] - 30.0).abs() < 1e-9, "{e:?}");
        // Turning about a pivot keeps the pivot fixed.
        let mut p = Placement { offset: [5.0, 0.0, 0.0], ..Default::default() };
        p.turn(Placement::axis_angle([0.0, 0.0, 1.0], 90.0), [5.0, 0.0, 0.0]);
        let c = p.apply([0.0; 3]);
        assert!((c[0] - 5.0).abs() < 1e-12 && c[1].abs() < 1e-12, "{c:?}");
    }
}

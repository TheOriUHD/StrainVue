//! On-disk cache of meshed CAD parts, so importing the same file at the same mesh size
//! again skips Gmsh. Entries are keyed by the file's bytes and the mesh settings, so an
//! edited part never picks up a stale mesh. The oldest entries go once the cache passes
//! [`LIMIT`]. `STRAINVUE_CACHE=off` disables it; `STRAINVUE_CACHE=<dir>` moves it.

use std::path::PathBuf;
use sv_mesh::Mesh;

/// Total size kept on disk.
const LIMIT: u64 = 512 * 1024 * 1024;
/// Bump when the meshing settings or the stored format change.
const VERSION: u64 = 3;

fn dir() -> Option<PathBuf> {
    match std::env::var_os("STRAINVUE_CACHE") {
        Some(v) if v == "off" => return None,
        Some(v) => return Some(PathBuf::from(v)),
        None => {}
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let base = if cfg!(target_os = "macos") {
        home?.join("Library/Caches/StrainVue")
    } else if cfg!(windows) {
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("StrainVue").join("cache")
    } else {
        std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| home.map(|h| h.join(".cache")))?
            .join("strainvue")
    };
    Some(base.join("meshes"))
}

fn key(file: &[u8], size: f64, merge: f64) -> u64 {
    crate::project::mesh_key(file, size, merge) ^ VERSION.rotate_left(41)
}

fn path(file: &[u8], size: f64, merge: f64) -> Option<PathBuf> {
    Some(dir()?.join(format!("{:016x}.mesh", key(file, size, merge))))
}

/// The cached mesh of this file at this size, if any.
pub fn get(file: &[u8], size: f64, merge: f64) -> Option<Mesh> {
    let p = path(file, size, merge)?;
    let bytes = std::fs::read(&p).ok()?;
    let mesh = crate::project::decode_mesh(&bytes, key(file, size, merge))?;
    // Mark as recently used (eviction drops the least recently used first).
    if let Ok(f) = std::fs::File::options().append(true).open(&p) {
        let _ = f.set_modified(std::time::SystemTime::now());
    }
    Some(mesh)
}

/// Store a mesh (best effort: a full disk or read-only cache only costs speed).
pub fn put(file: &[u8], size: f64, merge: f64, mesh: &Mesh) {
    let Some(p) = path(file, size, merge) else { return };
    let Some(d) = p.parent() else { return };
    if std::fs::create_dir_all(d).is_err() {
        return;
    }
    let tmp = p.with_extension(format!("tmp{}", std::process::id()));
    if std::fs::write(&tmp, crate::project::encode_mesh(mesh, key(file, size, merge))).is_ok() {
        let _ = std::fs::rename(&tmp, &p);
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
    evict(d);
}

fn evict(d: &std::path::Path) {
    let Ok(rd) = std::fs::read_dir(d) else { return };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = rd
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "mesh"))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort();
    for (_, len, p) in files {
        if total <= LIMIT {
            break;
        }
        if std::fs::remove_file(&p).is_ok() {
            total -= len;
        }
    }
}

/// Space the cache takes: (bytes, entries).
pub fn usage() -> (u64, usize) {
    let Some(d) = dir() else { return (0, 0) };
    let Ok(rd) = std::fs::read_dir(d) else { return (0, 0) };
    rd.filter_map(|e| e.ok()?.metadata().ok()).filter(|m| m.is_file()).fold((0, 0), |(b, n), m| (b + m.len(), n + 1))
}

/// Delete every cached mesh. Returns how many were removed.
pub fn clear() -> usize {
    let Some(d) = dir() else { return 0 };
    let Ok(rd) = std::fs::read_dir(d) else { return 0 };
    rd.filter_map(|e| e.ok()).filter(|e| std::fs::remove_file(e.path()).is_ok()).count()
}

//! Geometry worker: imports CAD (STEP/IGES/BREP) and STL and produces a
//! quadratic tetrahedral mesh, by driving an external `gmsh` process.
//!
//! Gmsh (GPL-2.0-or-later) runs as a separate program and exchanges data
//! through files, per PLAN.md §2.2. It is found via `$STRAINVUE_GMSH`, next
//! to the `sv` executable, or on `PATH`.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;

mod child;
pub mod rebuild;
pub mod stl;
pub mod threemf;
use sv_mesh::Mesh;

#[derive(Clone, Debug)]
pub struct MeshOptions {
    /// Maximum element size (model units). 0 = automatic (bounding box / 20).
    pub size: f64,
    /// Elements per 2π of curvature (refines fillets and holes).
    pub curvature_elements: u32,
    /// Feature angle (degrees) for splitting STL triangles into faces.
    pub stl_feature_angle: f64,
    /// Threads for Gmsh (0 = all cores).
    pub threads: usize,
    /// Fuse the file's separate solids into one, closing gaps up to this size (mm) where
    /// they sit against each other (an assembly exported as several bodies). 0 = off.
    pub merge_gap: f64,
}

impl Default for MeshOptions {
    fn default() -> Self {
        Self { size: 0.0, curvature_elements: 16, stl_feature_angle: 30.0, threads: 0, merge_gap: 0.0 }
    }
}

/// Locate the gmsh executable: STRAINVUE_GMSH, then the one shipped with StrainVue
/// (beside the program, in a `gmsh` folder beside it, or built into a portable build),
/// then the system's.
pub fn find_gmsh() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("STRAINVUE_GMSH") {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    let exe = if cfg!(windows) { "gmsh.exe" } else { "gmsh" };
    if let Ok(me) = std::env::current_exe()
        && let Some(dir) = me.parent()
    {
        for p in [dir.join(exe), dir.join("gmsh").join(exe), dir.join("../Resources/gmsh/bin").join(exe)] {
            if p.is_file() {
                return Some(p);
            }
        }
    }
    #[cfg(embedded_gmsh)]
    if let Some(p) = embedded::gmsh() {
        return Some(p);
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    if let Some(p) = std::env::split_paths(&path).map(|d| d.join(exe)).find(|p| p.is_file()) {
        return Some(p);
    }
    // Apps started from a desktop launcher often miss shell PATH entries.
    let common: &[&str] = if cfg!(target_os = "macos") {
        &["/opt/homebrew/bin/gmsh", "/usr/local/bin/gmsh", "/Applications/Gmsh.app/Contents/MacOS/gmsh"]
    } else if cfg!(windows) {
        &["C:\\Program Files\\gmsh\\gmsh.exe", "C:\\gmsh\\gmsh.exe"]
    } else {
        &["/usr/bin/gmsh", "/usr/local/bin/gmsh", "/snap/bin/gmsh"]
    };
    common.iter().map(PathBuf::from).find(|p| p.is_file())
}

/// Where StrainVue keeps files it unpacks for itself (per user, survives restarts).
pub fn cache_dir() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Caches"))
    } else {
        std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
    }?;
    Some(base.join("StrainVue"))
}

// flate2 unpacks the built-in gmsh of portable builds.
#[cfg(not(embedded_gmsh))]
use flate2 as _;

#[cfg(embedded_gmsh)]
mod embedded {
    use std::io::Write;
    use std::path::PathBuf;
    use std::sync::OnceLock;

    static GZ: &[u8] = include_bytes!(env!("SV_EMBED_GMSH"));

    /// The built-in gmsh, unpacked once into the cache folder.
    pub fn gmsh() -> Option<PathBuf> {
        static PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
        PATH.get_or_init(|| {
            let dir = super::cache_dir()?.join(format!("gmsh-{}-{}", env!("CARGO_PKG_VERSION"), GZ.len()));
            let exe = dir.join(if cfg!(windows) { "gmsh.exe" } else { "gmsh" });
            if exe.is_file() {
                return Some(exe);
            }
            std::fs::create_dir_all(&dir).ok()?;
            let tmp = dir.join(format!("unpacking-{}", std::process::id()));
            let mut out = std::fs::File::create(&tmp).ok()?;
            std::io::copy(&mut flate2::read::GzDecoder::new(GZ), &mut out).ok()?;
            out.flush().ok()?;
            drop(out);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).ok()?;
            }
            // Another StrainVue may have finished first; either copy is the same.
            if std::fs::rename(&tmp, &exe).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
            exe.is_file().then_some(exe)
        })
        .clone()
    }
}

/// Gmsh version string, if available.
pub fn gmsh_version() -> Option<String> {
    let out = Command::new(find_gmsh()?).arg("--version").output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string() + String::from_utf8_lossy(&out.stderr).trim();
    Some(s.trim().to_string())
}

fn is_cad(p: &Path) -> bool {
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    matches!(ext.as_str(), "step" | "stp" | "iges" | "igs" | "brep")
}

/// Fuse the solids of a CAD file into one, treating faces within `gap` as touching
/// (a fuzzy boolean union), and save the result as BREP.
fn fuse_script(input: &Path, output: &Path, gap: f64) -> String {
    format!(
        "General.Terminal = 1;\nGeneral.Verbosity = 2;\nSetFactory(\"OpenCASCADE\");\nMerge \"{i}\";\n\
         Geometry.ToleranceBoolean = {gap};\nsv_v() = Volume{{:}};\nIf (#sv_v() > 1)\n  \
         BooleanUnion{{ Volume{{sv_v(0)}}; Delete; }}{{ Volume{{sv_v({{1:#sv_v()-1}})}}; Delete; }}\nEndIf\n\
         Save \"{o}\";\n",
        i = escape(input),
        o = escape(output)
    )
}

fn escape(p: &Path) -> String {
    p.display().to_string().replace('\\', "/").replace('"', "\\\"")
}

/// Write the Gmsh script that imports `input` and meshes it to second-order tets.
fn script(input: &Path, output: &Path, opt: &MeshOptions, threads: usize) -> Result<String> {
    let ext = input.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let mut s = String::new();
    s.push_str("General.Terminal = 1;\nGeneral.Verbosity = 2;\n");
    match ext.as_str() {
        "step" | "stp" | "iges" | "igs" | "brep" => {
            s.push_str("SetFactory(\"OpenCASCADE\");\n");
            s.push_str(&format!("Merge \"{}\";\n", escape(input)));
            s.push_str("Geometry.OCCFixDegenerated = 1;\nGeometry.OCCFixSmallEdges = 1;\nGeometry.OCCFixSmallFaces = 1;\nGeometry.OCCSewFaces = 1;\n");
        }
        "stl" => {
            // Split the triangle soup into faces at sharp edges, then build a volume.
            s.push_str(&format!("Merge \"{}\";\n", escape(input)));
            s.push_str(&format!(
                "ClassifySurfaces{{{} * Pi / 180, 1, 1, Pi}};\nCreateGeometry;\nSurface Loop(1) = Surface{{:}};\nVolume(1) = {{1}};\n",
                opt.stl_feature_angle
            ));
        }
        _ => bail!("unsupported geometry type '.{ext}'"),
    }
    // Reproducible meshes: surface meshing in parallel is order-dependent, so keep it
    // single-threaded; the 3D HXT mesher uses all threads.
    s.push_str(&format!("General.NumThreads = {threads};\nMesh.MaxNumThreads1D = 1;\nMesh.MaxNumThreads2D = 1;\nMesh.MaxNumThreads3D = {threads};\n"));
    s.push_str("Mesh.Algorithm = 6;\nMesh.Algorithm3D = 10;\n"); // Frontal-Delaunay 2D, HXT parallel 3D
    s.push_str(&format!("Mesh.MeshSizeFromCurvature = {};\n", opt.curvature_elements));
    if opt.size > 0.0 {
        s.push_str(&format!("Mesh.MeshSizeMax = {};\n", opt.size));
    } else {
        // 1/20 of the bounding-box diagonal.
        s.push_str("Mesh.MeshSizeMax = Sqrt((General.MaxX-General.MinX)^2 + (General.MaxY-General.MinY)^2 + (General.MaxZ-General.MinZ)^2) / 20;\n");
    }
    s.push_str(
        "Mesh.MeshSizeMin = 0;\nMesh.ElementOrder = 2;\nMesh.SecondOrderLinear = 0;\nMesh.HighOrderOptimize = 1;\n",
    );
    s.push_str("Mesh.Optimize = 1;\nMesh.MshFileVersion = 4.1;\nMesh.Binary = 0;\nMesh.SaveAll = 1;\n");
    s.push_str("Mesh 3;\n");
    s.push_str(&format!("Save \"{}\";\n", escape(output)));
    Ok(s)
}

/// Mesh a CAD or STL file into a TET10 mesh. Surface groups `face:<id>` map to the
/// file's faces (B-rep faces for CAD; feature-split regions for STL).
pub fn mesh_file(input: &Path, opt: &MeshOptions) -> Result<Mesh> {
    let gmsh = find_gmsh().context(
        "Gmsh was not found. Install it (macOS: `brew install gmsh`, Linux: package `gmsh`, \
         Windows: gmsh.info) or set STRAINVUE_GMSH to the executable",
    )?;
    if !input.is_file() {
        bail!("{} does not exist", input.display());
    }
    let input = input.canonicalize()?;
    let work = std::env::temp_dir().join(format!("strainvue-geom-{}-{}", std::process::id(), unique()));
    std::fs::create_dir_all(&work)?;
    let is_stl = input.extension().is_some_and(|e| e.eq_ignore_ascii_case("stl") || e.eq_ignore_ascii_case("3mf"));
    let r = if is_stl {
        mesh_stl(&gmsh, &input, opt, &work)
    } else if opt.merge_gap > 0.0 && is_cad(&input) {
        mesh_merged(&gmsh, &input, opt, &work)
    } else {
        run_mesh(&gmsh, &input, opt, &work)
    };
    let _ = std::fs::remove_dir_all(&work);
    r
}

/// Merge separate bodies, then mesh. The bodies are fused in one Gmsh run and the fused
/// shape meshed in a fresh one (meshing in the same run fails on the sliver edges the
/// gaps leave). The fuse tolerance must cover the gaps but stay below the part's small
/// features, or it collapses them into slivers the mesher cannot handle; no single value
/// suits every part, so a few around the requested gap are tried, smallest-safe first.
fn mesh_merged(gmsh: &Path, input: &Path, opt: &MeshOptions, work: &Path) -> Result<Mesh> {
    let g = opt.merge_gap;
    let mut last = anyhow::anyhow!("no tolerance tried");
    for tol in [g, 0.8 * g, 1.25 * g, 0.6 * g, 1.6 * g] {
        let fused = work.join("fused.brep");
        let _ = std::fs::remove_file(&fused);
        let fuse_geo = work.join("fuse.geo");
        std::fs::write(&fuse_geo, fuse_script(input, &fused, tol))?;
        let r = child::run(gmsh, &[fuse_geo.as_os_str(), "-0".as_ref()]);
        if !r.as_ref().is_ok_and(|o| o.status.success()) || !fused.is_file() {
            last = anyhow::anyhow!("Gmsh could not fuse the bodies");
            continue;
        }
        match run_mesh(gmsh, &fused, &MeshOptions { merge_gap: 0.0, ..opt.clone() }, work) {
            Ok(m) => return Ok(m),
            Err(e) => last = e,
        }
    }
    Err(last.context("merging the bodies failed"))
}

/// 3D mesh algorithms tried in order: HXT (fast, parallel), then Frontal and Delaunay,
/// which are slower but succeed on shapes where HXT's boundary recovery gives up
/// ("A vertex lies in a segment" and similar PLC errors). Delaunay can leave seams of
/// duplicate nodes, so every result is checked with [`seam_nodes`].
/// When all fail at the requested size (too coarse for the part's small features, often
/// the case for the automatic size), HXT is retried with finer elements.
const ATTEMPTS: [(u32, f64); 6] = [(10, 1.0), (4, 1.0), (10, 0.6), (10, 0.4), (4, 0.4), (1, 1.0)];

/// Number of nodes that coincide with another node. A conforming mesh has none; any
/// seam means the volume is split along internal faces (it renders as dark shards and
/// the pieces do not hold together in the solve).
pub fn seam_nodes(mesh: &Mesh) -> usize {
    let (lo, hi) = mesh.bbox();
    let diag = (0..3).map(|a| (hi[a] - lo[a]).powi(2)).sum::<f64>().sqrt().max(1e-12);
    let q = 1e-7 * diag;
    let mut keys: Vec<[i64; 3]> = mesh.nodes.iter().map(|p| p.map(|x| (x / q).round() as i64)).collect();
    keys.sort_unstable();
    keys.windows(2).filter(|w| w[0] == w[1]).count()
}

/// Mesh `input` into a TET10 mesh, falling back to other 3D algorithms and then finer
/// sizes when one fails.
fn run_mesh(gmsh: &Path, input: &Path, opt: &MeshOptions, work: &Path) -> Result<Mesh> {
    let mut first = None;
    for (alg, scale) in ATTEMPTS {
        match run_mesh_with(gmsh, input, opt, work, alg, scale) {
            Ok(m) => return Ok(m),
            Err(e) => {
                if std::env::var_os("STRAINVUE_DEBUG").is_some() {
                    eprintln!("[sv-geom] 3D algorithm {alg} at {scale}x size failed: {e}");
                }
                first.get_or_insert(e);
            }
        }
    }
    Err(first.unwrap_or_else(|| anyhow::anyhow!("meshing failed")))
}

/// Whether a Gmsh log reports a failure that leaves the volume mesh missing or broken,
/// as opposed to a non-fatal one such as high-order optimisation missing its target
/// (those elements are straightened afterwards).
fn fatal_errors(log: &str) -> Vec<&str> {
    log.lines()
        .filter(|l| l.starts_with("Error"))
        .filter(|l| !(l.contains("critical value") || l.contains("Optimization failed")))
        .collect()
}

/// One Gmsh meshing run of `input` into a TET10 mesh with 3D algorithm `alg` and the
/// element size scaled by `scale`.
fn run_mesh_with(gmsh: &Path, input: &Path, opt: &MeshOptions, work: &Path, alg: u32, scale: f64) -> Result<Mesh> {
    let out = work.join("mesh.msh");
    let threads =
        if opt.threads == 0 { std::thread::available_parallelism().map_or(1, |n| n.get()) } else { opt.threads };
    let mut s = script(input, &out, opt, threads)?.replace("Mesh.Algorithm3D = 10;", &format!("Mesh.Algorithm3D = {alg};"));
    if scale != 1.0 {
        s = s.replace("Mesh 3;\n", &format!("Mesh.MeshSizeMax = Mesh.MeshSizeMax * {scale};\nMesh 3;\n"));
    }
    run_script(gmsh, &s, work)
}

/// Run a Gmsh script that saves `work/mesh.msh`, and read and check the mesh.
fn run_script(gmsh: &Path, script: &str, work: &Path) -> Result<Mesh> {
    let out = work.join("mesh.msh");
    let _ = std::fs::remove_file(&out);
    let geo = work.join("mesh.geo");
    std::fs::write(&geo, script)?;
    let output =
        child::run(gmsh, &[geo.as_os_str(), "-".as_ref()]).with_context(|| format!("running {}", gmsh.display()))?;
    let log = String::from_utf8_lossy(&output.stdout).to_string() + &String::from_utf8_lossy(&output.stderr);
    let fatal = fatal_errors(&log);
    // Gmsh exits non-zero on any logged error, including non-fatal ones, so judge by
    // the log and the saved mesh rather than the exit status alone.
    if !out.is_file() || !fatal.is_empty() || (!output.status.success() && log.lines().all(|l| !l.starts_with("Error"))) {
        let tail: Vec<&str> = if fatal.is_empty() {
            log.lines().rev().take(8).collect()
        } else {
            fatal.into_iter().take(8).collect()
        };
        bail!("meshing failed:\n{}", tail.join("\n"));
    }
    let mesh = sv_mesh::msh::read(&out).map_err(|e| anyhow::anyhow!("{e}"))?;
    if mesh.tets.is_empty() {
        bail!("meshing produced no volume elements; is the part a closed solid?");
    }
    let seams = seam_nodes(&mesh);
    if seams > 0 {
        bail!("meshing left {seams} duplicate nodes (the mesh is not one connected solid)");
    }
    Ok(mesh)
}

/// Surface triangles an STL is thinned to before meshing; plenty for analysis detail.
const STL_TRIANGLES: usize = 60_000;
/// How far thinning may move the surface, as a share of the part size (0.05 %: 0.1 mm on
/// a 200 mm part).
const STL_TOLERANCE: f32 = 5e-4;

/// An STL or 3MF part (both are triangle surfaces): thin the surface if it is far finer than needed, then fill the volume
/// straight from it (no re-meshing of the surface, which is slow and fails on the long
/// thin triangles STL exports are made of). Re-meshing the surface is the fallback.
fn mesh_stl(gmsh: &Path, input: &Path, opt: &MeshOptions, work: &Path) -> Result<Mesh> {
    let t = std::time::Instant::now();
    let debug = std::env::var_os("STRAINVUE_DEBUG").is_some();
    let is_3mf = input.extension().is_some_and(|e| e.eq_ignore_ascii_case("3mf"));
    let full = if is_3mf { threemf::read(input)? } else { stl::read(input)? };
    let thin = stl::simplify(&full, STL_TRIANGLES, STL_TOLERANCE);
    let surface = work.join("surface.stl");
    stl::write(&surface, &thin)?;
    if let Some(keep) = std::env::var_os("STRAINVUE_KEEP_SURFACE") {
        let _ = std::fs::copy(&surface, keep);
    }
    if debug {
        eprintln!(
            "[sv-geom] STL {} -> {} triangles in {:.2} s",
            full.triangles(),
            thin.triangles(),
            t.elapsed().as_secs_f64()
        );
    }
    let threads =
        if opt.threads == 0 { std::thread::available_parallelism().map_or(1, |n| n.get()) } else { opt.threads };
    let out = work.join("mesh.msh");
    let size = if opt.size > 0.0 {
        format!("{}", opt.size)
    } else {
        "Sqrt((General.MaxX-General.MinX)^2 + (General.MaxY-General.MinY)^2 + (General.MaxZ-General.MinZ)^2) / 20".into()
    };
    // The surface triangles become the mesh's boundary as they are; second-order nodes
    // stay on the straight edges (an STL has no curved surface to put them on).
    let direct = format!(
        "General.Terminal = 1;\nGeneral.Verbosity = 2;\nMerge \"{surf}\";\nSurface Loop(1) = Surface{{:}};\nVolume(1) = {{1}};\n\
         General.NumThreads = {threads};\nMesh.MaxNumThreads3D = {threads};\nMesh.Algorithm3D = 10;\n\
         Mesh.MeshSizeMax = {size};\nMesh.MeshSizeMin = 0;\nMesh.ElementOrder = 2;\nMesh.SecondOrderLinear = 1;\n\
         Mesh.HighOrderOptimize = 0;\nMesh.Optimize = 1;\nMesh.MshFileVersion = 4.1;\nMesh.Binary = 0;\nMesh.SaveAll = 1;\n\
         Mesh 3;\nSave \"{out}\";\n",
        surf = escape(&surface),
        out = escape(&out),
    );
    match run_script(gmsh, &direct, work) {
        Ok(mut m) => {
            // Faces to pick: split the surface at its sharp edges.
            m.groups.clear();
            m.ensure_face_groups(opt.stl_feature_angle);
            if debug {
                eprintln!("[sv-geom] STL meshed straight from its surface in {:.2} s", t.elapsed().as_secs_f64());
            }
            return Ok(m);
        }
        Err(e) => {
            if debug {
                eprintln!("[sv-geom] STL surface not usable as it is ({}); rebuilding it", e.to_string().lines().next().unwrap_or(""));
            }
        }
    }
    // Overlapping or intersecting facets: rebuild a clean surface on a grid finer than the
    // elements (and than thin walls), then mesh that.
    let (lo, hi) = bounds(&full);
    let extent = [0, 1, 2].map(|k| (hi[k] - lo[k]).max(1e-6));
    let diag = (extent.iter().map(|e| e * e).sum::<f32>()).sqrt();
    let mut h = if opt.size > 0.0 { (opt.size as f32 / 2.5).min(diag / 120.0) } else { diag / 220.0 };
    // At most about 40 million grid cells.
    while extent.iter().map(|e| e / h + 4.0).product::<f32>() > 4.0e7 {
        h *= 1.25;
    }
    // Meshed as rebuilt: thinning it folds its flat faces onto each other.
    let t1 = std::time::Instant::now();
    let clean = rebuild::rebuild(&full, h, 1.0);
    stl::write(&surface, &clean)?;
    if let Some(k) = std::env::var_os("STRAINVUE_KEEP_SURFACE") {
        let _ = std::fs::copy(&surface, k);
    }
    if debug {
        eprintln!(
            "[sv-geom] STL rebuilt on a {h:.2} mm grid: {} triangles in {:.2} s",
            clean.triangles(),
            t1.elapsed().as_secs_f64()
        );
    }
    let last_err = match run_script(gmsh, &direct, work) {
        Ok(mut m) => {
            m.groups.clear();
            m.ensure_face_groups(opt.stl_feature_angle);
            if debug {
                eprintln!("[sv-geom] STL meshed from the rebuilt surface, {:.2} s in all", t.elapsed().as_secs_f64());
            }
            return Ok(m);
        }
        Err(e) => Some(e),
    };
    // No slow fall-backs for an STL: they take minutes and rarely help.
    Err(last_err
        .unwrap_or_else(|| anyhow::anyhow!("meshing failed"))
        .context("this STL could not be meshed even after repairing its surface; try exporting it again, or as STEP"))
}

fn bounds(s: &stl::Surface) -> ([f32; 3], [f32; 3]) {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for v in &s.vertices {
        for k in 0..3 {
            lo[k] = lo[k].min(v[k]);
            hi[k] = hi[k].max(v[k]);
        }
    }
    (lo, hi)
}

fn unique() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())
}

#[cfg(test)]
mod tests {
    use super::fatal_errors;

    #[test]
    fn high_order_optimisation_misses_are_not_fatal_but_3d_failures_are() {
        let soft = "Info : done\nError   : Failed to reach critical value in pass 0 for measure(s): ScaledJac\n\
                    Error   : Optimization failed (some measures below critical value)\n";
        assert!(fatal_errors(soft).is_empty());
        let hard = "Error   : PLC Error:  A vertex lies in a segment.\nError   : HXT 3D mesh failed\n";
        assert_eq!(fatal_errors(hard).len(), 2);
    }
}

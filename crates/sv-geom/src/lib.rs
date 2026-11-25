//! Geometry worker: imports CAD (STEP/IGES/BREP) and STL and produces a
//! quadratic tetrahedral mesh, by driving an external `gmsh` process.
//!
//! Gmsh (GPL-2.0-or-later) runs as a separate program and exchanges data
//! through files, per PLAN.md §2.2. It is found via `$STRAINVUE_GMSH`, next
//! to the `sv` executable, or on `PATH`.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;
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
}

impl Default for MeshOptions {
    fn default() -> Self {
        Self { size: 0.0, curvature_elements: 16, stl_feature_angle: 30.0, threads: 0 }
    }
}

/// Locate the gmsh executable.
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
        let p = dir.join(exe);
        if p.is_file() {
            return Some(p);
        }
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

/// Gmsh version string, if available.
pub fn gmsh_version() -> Option<String> {
    let out = Command::new(find_gmsh()?).arg("--version").output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string() + String::from_utf8_lossy(&out.stderr).trim();
    Some(s.trim().to_string())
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
    let out = work.join("mesh.msh");
    let geo = work.join("mesh.geo");
    let threads =
        if opt.threads == 0 { std::thread::available_parallelism().map_or(1, |n| n.get()) } else { opt.threads };
    std::fs::write(&geo, script(&input, &out, opt, threads)?)?;

    let result = Command::new(&gmsh).arg(&geo).arg("-").output().with_context(|| format!("running {}", gmsh.display()));
    let cleanup = || {
        let _ = std::fs::remove_dir_all(&work);
    };
    let output = match result {
        Ok(o) => o,
        Err(e) => {
            cleanup();
            return Err(e);
        }
    };
    if !output.status.success() || !out.is_file() {
        let log = String::from_utf8_lossy(&output.stdout).to_string() + &String::from_utf8_lossy(&output.stderr);
        cleanup();
        let tail: Vec<&str> = log.lines().filter(|l| l.contains("Error") || l.contains("error")).take(8).collect();
        bail!(
            "meshing failed:\n{}",
            if tail.is_empty() { log.lines().rev().take(8).collect::<Vec<_>>().join("\n") } else { tail.join("\n") }
        );
    }
    let mesh = sv_mesh::msh::read(&out).map_err(|e| anyhow::anyhow!("{e}"));
    cleanup();
    let mesh = mesh?;
    if mesh.tets.is_empty() {
        bail!("meshing produced no volume elements; is the part a closed solid?");
    }
    Ok(mesh)
}

fn unique() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())
}

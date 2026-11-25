//! Loader for native StrainVue compute backends (see `backends/include/strainvue_backend.h`).
//!
//! Backends are shared libraries discovered at runtime, so a single StrainVue
//! build runs everywhere: a missing CUDA/ROCm/oneAPI runtime simply means the
//! corresponding plugin is absent or reports no devices.

use anyhow::{Context, Result, bail};
use rayon::prelude::*;
use serde::Serialize;
use std::ffi::{CStr, c_char, c_void};
use std::path::{Path, PathBuf};
use sv_fem::amg::Amg;
use sv_fem::assembly::Csr;

pub const ABI_VERSION: u32 = 1;

#[repr(C)]
struct SvCsr {
    nrows: u32,
    ncols: u32,
    nnz: u64,
    row_ptr: *const u64,
    cols: *const u32,
    vals: *const f32,
}

#[repr(C)]
struct SvLevel {
    a: SvCsr,
    inv_diag: *const f32,
    lambda_max: f64,
    p: SvCsr,
    r: SvCsr,
}

#[repr(C)]
struct SvHierarchy {
    num_levels: u32,
    levels: *const SvLevel,
    smoother_degree: u32,
    coarse_n: u32,
    coarse_inverse: *const f32,
}

#[repr(C)]
struct SvDeviceInfo {
    name: [c_char; 128],
    api: [c_char; 32],
    memory_bytes: u64,
    fp64: u32,
    unified_memory: u32,
    score: u32,
}

#[repr(C)]
struct SvBackend {
    abi_version: u32,
    name: *const c_char,
    device_count: extern "C" fn() -> u32,
    device_info: extern "C" fn(u32, *mut SvDeviceInfo) -> i32,
    vcycle_create: extern "C" fn(u32, *const SvHierarchy, *mut c_char, usize) -> *mut c_void,
    vcycle_apply: extern "C" fn(*mut c_void, *const f32, *mut f32) -> i32,
    vcycle_destroy: extern "C" fn(*mut c_void),
}

/// A device offered by a plugin.
#[derive(Clone, Debug, Serialize)]
pub struct PluginDevice {
    pub plugin: String,
    pub index: u32,
    pub name: String,
    pub api: String,
    pub memory_bytes: u64,
    pub fp64: u32,
    pub unified_memory: bool,
    pub score: u32,
}

pub struct Plugin {
    pub name: String,
    pub path: PathBuf,
    vt: &'static SvBackend,
    _lib: libloading::Library,
}

// The vtable is immutable static data inside the loaded library.
unsafe impl Send for Plugin {}
unsafe impl Sync for Plugin {}

fn cstr(buf: &[c_char]) -> String {
    let bytes: Vec<u8> = buf.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

impl Plugin {
    /// Load one backend library.
    pub fn load(path: &Path) -> Result<Plugin> {
        // SAFETY: loading a library runs its initialisers; backends are trusted local files.
        let lib = unsafe { libloading::Library::new(path) }.with_context(|| format!("loading {}", path.display()))?;
        let vt: &'static SvBackend = unsafe {
            let entry: libloading::Symbol<extern "C" fn() -> *const SvBackend> =
                lib.get(b"sv_backend_entry").with_context(|| format!("{} has no sv_backend_entry", path.display()))?;
            let p = entry();
            if p.is_null() {
                bail!("{}: sv_backend_entry returned NULL", path.display());
            }
            &*p
        };
        if vt.abi_version != ABI_VERSION {
            bail!("{}: backend ABI {} is not supported (need {ABI_VERSION})", path.display(), vt.abi_version);
        }
        let name = unsafe { CStr::from_ptr(vt.name) }.to_string_lossy().into_owned();
        Ok(Plugin { name, path: path.to_path_buf(), vt, _lib: lib })
    }

    pub fn devices(&self) -> Vec<PluginDevice> {
        (0..(self.vt.device_count)())
            .filter_map(|i| {
                let mut info = SvDeviceInfo {
                    name: [0; 128],
                    api: [0; 32],
                    memory_bytes: 0,
                    fp64: 0,
                    unified_memory: 0,
                    score: 0,
                };
                ((self.vt.device_info)(i, &mut info) == 0).then(|| PluginDevice {
                    plugin: self.name.clone(),
                    index: i,
                    name: cstr(&info.name),
                    api: cstr(&info.api),
                    memory_bytes: info.memory_bytes,
                    fp64: info.fp64,
                    unified_memory: info.unified_memory != 0,
                    score: info.score,
                })
            })
            .collect()
    }
}

/// Directories searched for backends: $STRAINVUE_BACKEND_PATH, then the executable's directory.
pub fn search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(p) = std::env::var_os("STRAINVUE_BACKEND_PATH") {
        dirs.extend(std::env::split_paths(&p));
    }
    if let Some(d) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        dirs.push(d.join("backends"));
        dirs.push(d);
    }
    dirs
}

fn is_backend_file(name: &str) -> bool {
    let (prefix, ext) = if cfg!(windows) {
        ("sv_backend_", ".dll")
    } else if cfg!(target_os = "macos") {
        ("libsv_backend_", ".dylib")
    } else {
        ("libsv_backend_", ".so")
    };
    name.starts_with(prefix) && name.ends_with(ext)
}

/// Load every backend found in [`search_dirs`]. Broken libraries are reported, not fatal.
pub fn discover() -> (Vec<Plugin>, Vec<String>) {
    let mut plugins = Vec::new();
    let mut errors = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for dir in search_dirs() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
        files.sort();
        for f in files {
            let Some(name) = f.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !is_backend_file(name) || !seen.insert(name.to_string()) {
                continue;
            }
            match Plugin::load(&f) {
                Ok(p) => plugins.push(p),
                Err(e) => errors.push(format!("{e:#}")),
            }
        }
    }
    (plugins, errors)
}

/// Owned FP32 copies of the hierarchy arrays (the plugin copies them in `vcycle_create`).
struct HostCsr {
    row_ptr: Vec<u64>,
    cols: Vec<u32>,
    vals: Vec<f32>,
    nrows: u32,
    ncols: u32,
}

impl HostCsr {
    fn new(m: &Csr) -> HostCsr {
        HostCsr {
            row_ptr: m.row_ptr.iter().map(|&v| v as u64).collect(),
            cols: m.cols.clone(),
            vals: m.vals.par_iter().map(|&v| v as f32).collect(),
            nrows: m.nrows as u32,
            ncols: m.ncols as u32,
        }
    }
    fn ffi(&self) -> SvCsr {
        SvCsr {
            nrows: self.nrows,
            ncols: self.ncols,
            nnz: self.vals.len() as u64,
            row_ptr: self.row_ptr.as_ptr(),
            cols: self.cols.as_ptr(),
            vals: self.vals.as_ptr(),
        }
    }
}

fn absent() -> SvCsr {
    SvCsr { nrows: 0, ncols: 0, nnz: 0, row_ptr: std::ptr::null(), cols: std::ptr::null(), vals: std::ptr::null() }
}

/// A V-cycle living on a plugin device, usable as a preconditioner for FP64 CG.
pub struct PluginVcycle<'a> {
    plugin: &'a Plugin,
    ctx: *mut c_void,
    n: usize,
    pub error: Option<String>,
}

impl<'a> PluginVcycle<'a> {
    pub fn new(plugin: &'a Plugin, device: u32, amg: &Amg) -> Result<PluginVcycle<'a>> {
        let levels = amg.levels();
        let a: Vec<HostCsr> = levels.iter().map(|l| HostCsr::new(l.a)).collect();
        let p: Vec<Option<HostCsr>> = levels.iter().map(|l| l.p.map(HostCsr::new)).collect();
        let r: Vec<Option<HostCsr>> = levels.iter().map(|l| l.r.map(HostCsr::new)).collect();
        let inv: Vec<Vec<f32>> = levels.iter().map(|l| l.inv_diag.iter().map(|&v| v as f32).collect()).collect();
        let ffi_levels: Vec<SvLevel> = (0..levels.len())
            .map(|k| SvLevel {
                a: a[k].ffi(),
                inv_diag: inv[k].as_ptr(),
                lambda_max: levels[k].lambda_max,
                p: p[k].as_ref().map_or_else(absent, HostCsr::ffi),
                r: r[k].as_ref().map_or_else(absent, HostCsr::ffi),
            })
            .collect();
        let (nc, cinv) = amg.coarse_inverse();
        let cinv: Vec<f32> = cinv.iter().map(|&v| v as f32).collect();
        let h = SvHierarchy {
            num_levels: ffi_levels.len() as u32,
            levels: ffi_levels.as_ptr(),
            smoother_degree: amg.smoother_degree() as u32,
            coarse_n: nc as u32,
            coarse_inverse: cinv.as_ptr(),
        };
        let mut err: [c_char; 512] = [0; 512];
        let ctx = (plugin.vt.vcycle_create)(device, &h, err.as_mut_ptr(), err.len());
        if ctx.is_null() {
            bail!("{} backend: {}", plugin.name, cstr(&err));
        }
        Ok(PluginVcycle { plugin, ctx, n: levels[0].a.nrows, error: None })
    }
}

impl Drop for PluginVcycle<'_> {
    fn drop(&mut self) {
        (self.plugin.vt.vcycle_destroy)(self.ctx);
    }
}

impl sv_fem::solver::Preconditioner for PluginVcycle<'_> {
    fn apply(&mut self, r: &[f64], z: &mut [f64]) {
        assert_eq!(r.len(), self.n);
        let scale = r.iter().fold(0.0f64, |m, v| m.max(v.abs())).max(f64::MIN_POSITIVE);
        let rf: Vec<f32> = r.par_iter().map(|v| (v / scale) as f32).collect();
        let mut zf = vec![0f32; self.n];
        if (self.plugin.vt.vcycle_apply)(self.ctx, rf.as_ptr(), zf.as_mut_ptr()) != 0 {
            self.error.get_or_insert_with(|| format!("{} backend: vcycle_apply failed", self.plugin.name));
            z.copy_from_slice(r);
            return;
        }
        z.par_iter_mut().zip(&zf).for_each(|(zi, v)| *zi = scale * *v as f64);
    }
    fn name(&self) -> &'static str {
        "plugin FP32 SA-AMG"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sv_fem::solver::Preconditioner;

    /// Compile the reference C backend with the system C compiler and check that its
    /// V-cycle matches StrainVue's own (FP64) V-cycle to FP32 accuracy.
    #[test]
    fn reference_backend_matches_cpu_vcycle() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let out = std::env::temp_dir().join(format!("sv-plugin-test-{}", std::process::id()));
        std::fs::create_dir_all(&out).unwrap();
        let lib = out.join(if cfg!(target_os = "macos") {
            "libsv_backend_reference.dylib"
        } else {
            "libsv_backend_reference.so"
        });
        if cfg!(windows) {
            eprintln!("skipping: test builds the plugin with cc");
            return;
        }
        let status = std::process::Command::new("cc")
            .args(["-O2", "-shared", "-fPIC", "-I"])
            .arg(root.join("backends/include"))
            .arg(root.join("backends/reference/sv_backend_reference.c"))
            .arg("-o")
            .arg(&lib)
            .status();
        if !matches!(status, Ok(s) if s.success()) {
            eprintln!("skipping: no C compiler");
            return;
        }
        let plugin = Plugin::load(&lib).unwrap();
        assert_eq!(plugin.name, "reference");
        assert_eq!(plugin.devices().len(), 1);

        let mesh = sv_mesh::to_tet10(&sv_mesh::box_tet4([10.0, 1.0, 1.0], [20, 2, 2]));
        let d = sv_fem::material::MaterialField::uniform(
            sv_fem::material::Elastic::Isotropic(sv_fem::material::Isotropic::new(1000.0, 0.3)),
            mesh.tets.len(),
        );
        let g = sv_fem::assembly::NodeGraph::build(&mesh);
        let c = sv_fem::assembly::Coloring::build(&mesh);
        let mut k = sv_fem::assembly::assemble_stiffness(&mesh, &d, &g, &c).unwrap();
        let mut rhs = vec![1.0; k.nrows];
        let mut bc = sv_fem::bc::Dirichlet::new(k.nrows);
        for (n, p) in mesh.nodes.iter().enumerate() {
            if p[0] == 0.0 {
                bc.fix_node(n, [0.0; 3]);
            }
        }
        sv_fem::bc::apply_dirichlet(&mut k, &mut rhs, &bc);
        let mut amg = sv_fem::amg::build_elasticity_amg(&k, &mesh.nodes, &Default::default());
        let r: Vec<f64> = (0..k.nrows).map(|i| ((i as f64) * 0.37).sin()).collect();
        let mut z_cpu = vec![0.0; k.nrows];
        amg.apply(&r, &mut z_cpu);
        let mut pv = PluginVcycle::new(&plugin, 0, &amg).unwrap();
        let mut z_plugin = vec![0.0; k.nrows];
        pv.apply(&r, &mut z_plugin);
        assert!(pv.error.is_none());
        let num: f64 = z_cpu.iter().zip(&z_plugin).map(|(a, b)| (a - b).powi(2)).sum::<f64>().sqrt();
        let den: f64 = z_cpu.iter().map(|a| a * a).sum::<f64>().sqrt();
        assert!(num / den < 1e-4, "relative difference {}", num / den);
        drop(pv);
        let _ = std::fs::remove_dir_all(&out);
    }
}

//! Portable GPU linear solver for StrainVue, built on wgpu compute shaders.
//! One code path runs on Apple (Metal), NVIDIA, AMD and Intel (Vulkan / DX12).
//!
//! Precision strategy (PLAN.md §4.3): consumer and Apple GPUs have weak or no
//! FP64, so the GPU runs an FP32 PCG preconditioned by the AMG hierarchy
//! (built on the CPU in FP64, uploaded in FP32), and the CPU wraps it in FP64
//! iterative refinement. The FP64 residual is recomputed on the CPU after
//! each inner solve, so the final answer meets the FP64 tolerance.

mod kernels;

use anyhow::{Context, Result, bail};
use bytemuck::{Pod, Zeroable};
use kernels::*;
use rayon::prelude::*;
use serde::Serialize;
use std::time::Instant;
use sv_fem::amg::{Amg, chebyshev_coefficients};
use sv_fem::assembly::Csr;
use sv_fem::solver::{SolveStats, dot};
use wgpu::util::DeviceExt;

/// A GPU visible to StrainVue.
#[derive(Clone, Debug, Serialize)]
pub struct DeviceInfo {
    pub index: usize,
    pub name: String,
    pub backend: String,
    pub kind: String,
    pub vendor: u32,
    /// Native FP64 shader support (Vulkan only in wgpu); the solver works in FP32 either way.
    pub shader_f64: bool,
    pub max_buffer_mb: u64,
}

fn instance() -> wgpu::Instance {
    wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env())
}

/// Enumerate compute-capable GPUs (all backends wgpu supports on this platform).
pub fn devices() -> Vec<DeviceInfo> {
    let inst = instance();
    let adapters = pollster::block_on(inst.enumerate_adapters(wgpu::Backends::all()));
    adapters
        .into_iter()
        .filter(|a| a.get_info().device_type != wgpu::DeviceType::Cpu)
        .enumerate()
        .map(|(index, a)| {
            let info = a.get_info();
            DeviceInfo {
                index,
                name: info.name.clone(),
                backend: format!("{:?}", info.backend),
                kind: format!("{:?}", info.device_type),
                vendor: info.vendor,
                shader_f64: a.features().contains(wgpu::Features::SHADER_F64),
                max_buffer_mb: a.limits().max_buffer_size / (1024 * 1024),
            }
        })
        .collect()
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Params {
    n: u32,
    mode: u32,
    a: f32,
    b: f32,
}

struct Cmd {
    pipeline: usize,
    bind_group: wgpu::BindGroup,
    groups: (u32, u32),
}

struct GpuCsr {
    row_ptr: wgpu::Buffer,
    cols: wgpu::Buffer,
    vals: wgpu::Buffer,
    nrows: u32,
    nnz_per_row: f64,
}

struct GpuLevel {
    a: GpuCsr,
    inv_diag: wgpu::Buffer,
    p: Option<GpuCsr>,
    r: Option<GpuCsr>,
    x: wgpu::Buffer,
    b: wgpu::Buffer,
    res: wgpu::Buffer,
    d: wgpu::Buffer,
    tmp: wgpu::Buffer,
    lambda_max: f64,
}

/// GPU-resident FP32 PCG with an AMG V-cycle preconditioner.
pub struct GpuSolver {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pub info: DeviceInfo,
    pipelines: Vec<wgpu::ComputePipeline>,
    n: usize,
    // Fine-level CG vectors.
    rhs: wgpu::Buffer,
    x: wgpu::Buffer,
    r: wgpu::Buffer,
    z: wgpu::Buffer,
    p: wgpu::Buffer,
    ap: wgpu::Buffer,
    scalars: wgpu::Buffer,
    readback_scalars: wgpu::Buffer,
    readback_x: wgpu::Buffer,
    init: Vec<Cmd>,
    iteration: Vec<Cmd>,
    /// z = V-cycle(r) only, for FP64 CG on the host.
    precond: Vec<Cmd>,
    /// Bytes uploaded to the device.
    pub device_bytes: u64,
    degree: usize,
    nc: usize,
    full: Option<FullParts>,
    /// The full GPU solve failed its precision check here: do not try again.
    full_unusable: bool,
    // Owned so the recorded bind groups' buffers live as long as the solver.
    _levels: Vec<GpuLevel>,
    _coarse_inv: Option<wgpu::Buffer>,
    _partial: Option<wgpu::Buffer>,
}

const P_SPMV: usize = 0;
const P_DOT_PARTIAL: usize = 1;
const P_DOT_FINAL: usize = 2;
const P_CG_XR: usize = 3;
const P_CG_BETA: usize = 4;
const P_CG_P: usize = 5;
const P_AXPBY_DIAG: usize = 6;
const P_AXPY: usize = 7;
const P_DENSE: usize = 8;
const P_SPMV_VEC: usize = 9;
const P_DF_SPMV: usize = 10;
const P_DF_XR: usize = 11;
const P_DF_BETA: usize = 12;

fn groups_for(n: u32) -> (u32, u32) {
    let g = n.div_ceil(WG).max(1);
    if g <= 65_535 { (g, 1) } else { (65_535, g.div_ceil(65_535)) }
}

impl GpuSolver {
    /// Open GPU `index` (from [`devices`]) and upload the AMG hierarchy.
    pub fn new(index: usize, amg: &Amg) -> Result<GpuSolver> {
        let inst = instance();
        let adapters: Vec<wgpu::Adapter> = pollster::block_on(inst.enumerate_adapters(wgpu::Backends::all()))
            .into_iter()
            .filter(|a| a.get_info().device_type != wgpu::DeviceType::Cpu)
            .collect();
        let adapter = adapters.into_iter().nth(index).with_context(|| format!("no GPU with index {index}"))?;
        let ai = adapter.get_info();
        let limits = adapter.limits();
        let info = DeviceInfo {
            index,
            name: ai.name.clone(),
            backend: format!("{:?}", ai.backend),
            kind: format!("{:?}", ai.device_type),
            vendor: ai.vendor,
            shader_f64: adapter.features().contains(wgpu::Features::SHADER_F64),
            max_buffer_mb: limits.max_buffer_size / (1024 * 1024),
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("strainvue compute"),
            required_limits: limits.clone(),
            ..Default::default()
        }))
        .context("creating GPU compute device")?;

        let plain = [SPMV, DOT_PARTIAL, DOT_FINAL, CG_XR, CG_BETA, CG_P, AXPBY_DIAG, AXPY, DENSE_MV, SPMV_VEC];
        let pipelines = plain
            .iter()
            .map(|b| source(b))
            .chain([DF_SPMV, DF_XR, DF_BETA].iter().map(|b| df_source(b)))
            .map(|src| {
                let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: None,
                    source: wgpu::ShaderSource::Wgsl(src.into()),
                });
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: None,
                    layout: None,
                    module: &module,
                    entry_point: Some("main"),
                    compilation_options: Default::default(),
                    cache: None,
                })
            })
            .collect();

        let max_binding = limits.max_storage_buffer_binding_size as u64;
        let mut bytes = 0u64;
        let mut check = |b: u64, what: &str| -> Result<()> {
            if b > max_binding {
                bail!("{what} needs {} MB but this GPU binds at most {} MB per buffer", b >> 20, max_binding >> 20);
            }
            bytes += b;
            Ok(())
        };
        let levels = amg.levels();
        for (k, l) in levels.iter().enumerate() {
            check(4 * l.a.nnz() as u64, &format!("level {k} matrix"))?;
        }

        let storage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC;
        let init_buf = |data: &[u8]| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: data, usage: storage })
        };
        let f32buf = |v: &[f64]| {
            let f: Vec<f32> = v.par_iter().map(|&x| x as f32).collect();
            init_buf(bytemuck::cast_slice(if f.is_empty() { &[0f32][..] } else { &f }))
        };
        let zeros = |n: usize| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: (4 * n.max(1)) as u64,
                usage: storage,
                mapped_at_creation: false,
            })
        };
        let upload_csr = |m: &Csr| GpuCsr {
            row_ptr: init_buf(bytemuck::cast_slice(&m.row_ptr.iter().map(|&v| v as u32).collect::<Vec<u32>>())),
            cols: init_buf(bytemuck::cast_slice(if m.cols.is_empty() { &[0u32][..] } else { &m.cols })),
            vals: f32buf(&m.vals),
            nrows: m.nrows as u32,
            nnz_per_row: m.nnz() as f64 / m.nrows.max(1) as f64,
        };
        for l in &levels {
            bytes += 8 * l.a.nnz() as u64 + l.p.map_or(0, |p| 16 * p.nnz() as u64);
        }
        let gl: Vec<GpuLevel> = levels
            .iter()
            .map(|l| {
                let n = l.a.nrows;
                GpuLevel {
                    a: upload_csr(l.a),
                    inv_diag: f32buf(l.inv_diag),
                    p: l.p.map(upload_csr),
                    r: l.r.map(upload_csr),
                    x: zeros(n),
                    b: zeros(n),
                    res: zeros(n),
                    d: zeros(n),
                    tmp: zeros(n),
                    lambda_max: l.lambda_max,
                }
            })
            .collect();
        let (nc, cinv) = amg.coarse_inverse();
        let coarse_inv = f32buf(&cinv);
        bytes += 4 * cinv.len() as u64;

        let n = levels[0].a.nrows;
        let rhs = zeros(n);
        let x = zeros(n);
        let r = zeros(n);
        let z = zeros(n);
        let p = zeros(n);
        let ap = zeros(n);
        let partial = zeros(DOT_GROUPS as usize);
        let scalars = zeros(S_COUNT);
        let readback = |size: u64| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let readback_scalars = readback((4 * S_COUNT) as u64);
        let readback_x = readback((4 * n) as u64);

        let mut solver = GpuSolver {
            device,
            queue,
            info,
            pipelines,
            n,
            rhs,
            x,
            r,
            z,
            p,
            ap,
            scalars,
            readback_scalars,
            readback_x,
            init: Vec::new(),
            iteration: Vec::new(),
            precond: Vec::new(),
            device_bytes: bytes,
            degree: amg.smoother_degree(),
            nc: 0,
            full: None,
            full_unusable: false,
            _levels: Vec::new(),
            _coarse_inv: None,
            _partial: None,
        };

        // ---- record programs ----
        let degree = amg.smoother_degree();
        let mut b = Builder { s: &solver, cmds: Vec::new() };
        // init: r = rhs, x = 0, z = M r, p = z, rz = r·z, rr = r·r
        b.axpy(1, 0.0, &solver.rhs, &solver.r, n);
        b.axpy(2, 0.0, &solver.r, &solver.x, n);
        b.vcycle(&gl, 0, &solver.r, &solver.z, degree, &coarse_inv, nc);
        b.axpy(1, 0.0, &solver.z, &solver.p, n);
        b.dot(&solver.r, &solver.z, S_RZ, n, &partial);
        b.dot(&solver.r, &solver.r, S_RR, n, &partial);
        let init = std::mem::take(&mut b.cmds);
        // one iteration
        b.spmv(&gl[0].a, 0, &solver.p, &solver.ap, &solver.p);
        b.dot(&solver.p, &solver.ap, S_PAP, n, &partial);
        b.bind(
            P_CG_XR,
            Params { n: n as u32, mode: 0, a: 0.0, b: 0.0 },
            &[&solver.scalars, &solver.p, &solver.ap, &solver.x, &solver.r],
            groups_for(n as u32),
        );
        b.dot(&solver.r, &solver.r, S_RR, n, &partial);
        b.vcycle(&gl, 0, &solver.r, &solver.z, degree, &coarse_inv, nc);
        b.dot(&solver.r, &solver.z, S_RZN, n, &partial);
        b.bind(P_CG_BETA, Params { n: 1, mode: 0, a: 0.0, b: 0.0 }, &[&solver.scalars], (1, 1));
        b.bind(
            P_CG_P,
            Params { n: n as u32, mode: 0, a: 0.0, b: 0.0 },
            &[&solver.scalars, &solver.z, &solver.p],
            groups_for(n as u32),
        );
        let iteration = std::mem::take(&mut b.cmds);
        b.vcycle(&gl, 0, &solver.r, &solver.z, degree, &coarse_inv, nc);
        let precond = std::mem::take(&mut b.cmds);
        drop(b);
        solver.precond = precond;
        solver.nc = nc;
        solver.init = init;
        solver.iteration = iteration;
        solver._levels = gl;
        solver._coarse_inv = Some(coarse_inv);
        solver._partial = Some(partial);
        Ok(solver)
    }

    fn run(&self, cmds: &[Cmd], repeat: usize) {
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            for _ in 0..repeat {
                for c in cmds {
                    pass.set_pipeline(&self.pipelines[c.pipeline]);
                    pass.set_bind_group(0, &c.bind_group, &[]);
                    pass.dispatch_workgroups(c.groups.0, c.groups.1, 1);
                }
            }
        }
        self.queue.submit([enc.finish()]);
    }

    fn read(&self, src: &wgpu::Buffer, dst: &wgpu::Buffer, n: usize) -> Result<Vec<f32>> {
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(src, 0, dst, 0, Some((4 * n) as u64));
        self.queue.submit([enc.finish()]);
        let slice = dst.slice(..(4 * n) as u64);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device.poll(wgpu::PollType::wait_indefinitely()).context("waiting for GPU")?;
        rx.recv()?.context("mapping GPU buffer")?;
        let out =
            bytemuck::cast_slice::<u8, f32>(&slice.get_mapped_range().map_err(|e| anyhow::anyhow!("{e:?}"))?).to_vec();
        dst.unmap();
        Ok(out)
    }

    /// Apply the FP32 AMG V-cycle on the GPU: z ≈ A⁻¹ r.
    pub fn apply_vcycle(&self, r: &[f32]) -> Result<Vec<f32>> {
        self.queue.write_buffer(&self.r, 0, bytemuck::cast_slice(r));
        self.run(&self.precond, 1);
        self.read(&self.z, &self.readback_x, self.n)
    }

    /// Approximately solve A d = b in FP32 on the GPU (b should be O(1)).
    /// Returns (d, iterations, relative residual of the FP32 recurrence).
    pub fn solve_f32(&self, b: &[f32], rel_tol: f32, max_iter: usize) -> Result<(Vec<f32>, usize, f32)> {
        assert_eq!(b.len(), self.n);
        self.queue.write_buffer(&self.rhs, 0, bytemuck::cast_slice(b));
        let bb: f32 = b.iter().map(|v| v * v).sum::<f32>().max(f32::MIN_POSITIVE);
        self.run(&self.init, 1);
        let mut it = 0;
        let check_every = 8;
        let mut rel;
        loop {
            let s = self.read(&self.scalars, &self.readback_scalars, S_COUNT)?;
            rel = (s[S_RR as usize].max(0.0) / bb).sqrt();
            if !rel.is_finite() {
                bail!("GPU solve diverged (non-finite residual)");
            }
            if rel < rel_tol || it >= max_iter {
                break;
            }
            let k = check_every.min(max_iter - it);
            self.run(&self.iteration, k);
            it += k;
        }
        Ok((self.read(&self.x, &self.readback_x, self.n)?, it, rel))
    }
}

/// The whole preconditioned CG on the GPU: the stiffness matrix, the solution and the
/// residual in double-float (FP64-grade), the search direction and the AMG V-cycle in
/// FP32. The CPU only reads the residual norm every few iterations, so the GPU works
/// without waiting and the CPU is free.
struct FullParts {
    x: wgpu::Buffer,
    r: wgpu::Buffer,
    ap: wgpu::Buffer,
    k_hi: wgpu::Buffer,
    k_lo: wgpu::Buffer,
    readback: wgpu::Buffer,
    init: Vec<Cmd>,
    iteration: Vec<Cmd>,
    _own: Vec<wgpu::Buffer>,
}

fn split_df(vals: &[f64]) -> (Vec<f32>, Vec<f32>) {
    let hi: Vec<f32> = vals.par_iter().map(|&v| v as f32).collect();
    let lo: Vec<f32> = vals.par_iter().zip(&hi).map(|(&v, &h)| (v - h as f64) as f32).collect();
    (hi, lo)
}

fn to_df(v: &[f64], scale: f64) -> Vec<f32> {
    let mut out = vec![0f32; 2 * v.len()];
    out.par_chunks_mut(2).zip(v).for_each(|(o, &x)| {
        let x = x / scale;
        let hi = x as f32;
        o[0] = hi;
        o[1] = (x - hi as f64) as f32;
    });
    out
}

impl GpuSolver {
    /// Get the full GPU solve ready for matrices shaped like the finest AMG level (`k`
    /// itself, or `k` with springs added on its diagonal blocks). Fails when this GPU's
    /// shader compiler does not keep double-float precision.
    pub fn prepare_full(&mut self, k: &Csr) -> Result<()> {
        let n = self.n;
        if self.full_unusable {
            bail!("the full GPU solve is not usable on this GPU");
        }
        let fine = &self._levels[0].a;
        if k.nrows != n || (fine.nnz_per_row * n as f64).round() as usize != k.nnz() {
            bail!("matrix does not match the GPU hierarchy");
        }
        let storage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC;
        let init_buf = |data: &[f32]| {
            self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: bytemuck::cast_slice(if data.is_empty() { &[0f32][..] } else { data }),
                usage: storage,
            })
        };
        let zeros = |bytes: usize| {
            self.device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: bytes.max(4) as u64,
                usage: storage,
                mapped_at_creation: false,
            })
        };
        let (hi, lo) = split_df(&k.vals);
        let k_hi = init_buf(&hi);
        let k_lo = init_buf(&lo);
        drop((hi, lo));
        let x = zeros(8 * n);
        let r = zeros(8 * n);
        let ap = zeros(8 * n);
        let ap32 = zeros(4 * n);
        let r_old = zeros(4 * n);
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (8 * n.max(1)) as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let partial = self._partial.as_ref().expect("built in new");
        let cinv = self._coarse_inv.as_ref().expect("built in new");
        let gl = &self._levels;
        let one = |n: u32| Params { n, mode: 0, a: 1.0, b: 0.0 };
        let mut b = Builder { s: self, cmds: Vec::new() };
        // init (r, r32 = self.r and x uploaded): z = M r; p = z; rz = r·z; rr = r·r
        b.vcycle(gl, 0, &self.r, &self.z, self.degree, cinv, self.nc);
        b.axpy(1, 0.0, &self.z, &self.p, n);
        b.dot(&self.r, &self.z, S_RZ, n, partial);
        b.dot(&self.r, &self.r, S_RR, n, partial);
        let init = std::mem::take(&mut b.cmds);
        // one iteration
        b.bind(
            P_DF_SPMV,
            one(n as u32),
            &[&fine.row_ptr, &fine.cols, &k_hi, &k_lo, &self.p, &ap, &ap32],
            groups_for((n as u32).div_ceil(32) * WG),
        );
        b.dot(&self.p, &ap32, S_PAP, n, partial);
        b.bind(P_DF_XR, one(n as u32), &[&self.scalars, &self.p, &ap, &x, &r, &self.r, &r_old], groups_for(n as u32));
        b.dot(&self.r, &self.r, S_RR, n, partial);
        b.vcycle(gl, 0, &self.r, &self.z, self.degree, cinv, self.nc);
        b.dot(&self.r, &self.z, S_RZN, n, partial);
        b.dot(&r_old, &self.z, S_RZO, n, partial);
        b.bind(P_DF_BETA, one(1), &[&self.scalars], (1, 1));
        b.bind(P_CG_P, Params { n: n as u32, mode: 0, a: 0.0, b: 0.0 }, &[&self.scalars, &self.z, &self.p], groups_for(n as u32));
        let iteration = std::mem::take(&mut b.cmds);
        drop(b);
        self.full = Some(FullParts { x, r, ap, k_hi, k_lo, readback, init, iteration, _own: vec![ap32, r_old] });
        // Some shader compilers (Metal's fast math) fold the double-float error terms away:
        // then this path is no more accurate than FP32, and the caller uses another.
        let v: Vec<f64> = (0..n).map(|i| ((i * 7919) % 1000) as f64 / 1000.0 - 0.5).collect();
        let err = self.check_spmv(k, &v)?;
        if err > 1e-11 {
            self.full = None;
            self.full_unusable = true;
            bail!("this GPU's shader compiler does not keep double-float precision (error {err:.1e})");
        }
        Ok(())
    }

    /// The full GPU solve is ready.
    pub fn has_full(&self) -> bool {
        self.full.is_some()
    }

    /// Put new matrix values (same pattern) on the GPU.
    pub fn set_full_matrix(&self, k: &Csr) -> Result<()> {
        let f = self.full.as_ref().context("full GPU solve not prepared")?;
        let (hi, lo) = split_df(&k.vals);
        self.queue.write_buffer(&f.k_hi, 0, bytemuck::cast_slice(&hi));
        self.queue.write_buffer(&f.k_lo, 0, bytemuck::cast_slice(&lo));
        Ok(())
    }

    /// k·v by the double-float SpMV against FP64 on the CPU: the largest error, relative
    /// to the largest entry.
    fn check_spmv(&self, k: &Csr, v: &[f64]) -> Result<f64> {
        let f = self.full.as_ref().context("full GPU solve not prepared")?;
        let vf: Vec<f32> = v.iter().map(|&x| x as f32).collect();
        self.queue.write_buffer(&self.p, 0, bytemuck::cast_slice(&vf));
        self.run(&f.iteration[..1], 1);
        let df = self.read(&f.ap, &f.readback, 2 * self.n)?;
        let vv: Vec<f64> = vf.iter().map(|&x| x as f64).collect();
        let mut want = vec![0.0; self.n];
        k.spmv(&vv, &mut want);
        let scale = want.iter().fold(0.0f64, |m, x| m.max(x.abs()));
        let worst = (0..self.n)
            .into_par_iter()
            .map(|i| (df[2 * i] as f64 + df[2 * i + 1] as f64 - want[i]).abs())
            .reduce(|| 0.0, f64::max);
        Ok(worst / scale.max(f64::MIN_POSITIVE))
    }

    /// Solve k x = b to `rel_tol` (‖b − k x‖ / ‖b‖, as the CPU solver) with the matrix on
    /// the GPU (`set_full_matrix`); `x` holds the initial guess. Progress is reported as
    /// `of`·residual against `goal` (the whole solve's, when this is one pass of several).
    /// Returns (iterations, relative residual of the GPU recurrence, stopped by the user).
    #[allow(clippy::too_many_arguments)]
    pub fn solve_full(
        &self,
        k: &Csr,
        b: &[f64],
        x: &mut [f64],
        rel_tol: f64,
        max_iter: usize,
        of: f64,
        goal: f64,
    ) -> Result<(usize, f64, bool)> {
        let f = self.full.as_ref().context("full GPU solve not prepared")?;
        let n = self.n;
        // Work on b scaled to O(1) so FP32 parts never go subnormal.
        let scale = b.iter().fold(0.0f64, |m, v| m.max(v.abs())).max(f64::MIN_POSITIVE);
        let b_norm = dot(b, b).sqrt() / scale;
        let mut r = vec![0.0; n];
        k.spmv(x, &mut r);
        r.par_iter_mut().zip(b).for_each(|(ri, bi)| *ri = bi - *ri);
        self.queue.write_buffer(&f.x, 0, bytemuck::cast_slice(&to_df(x, scale)));
        self.queue.write_buffer(&f.r, 0, bytemuck::cast_slice(&to_df(&r, scale)));
        let r32: Vec<f32> = r.par_iter().map(|v| (v / scale) as f32).collect();
        self.queue.write_buffer(&self.r, 0, bytemuck::cast_slice(&r32));
        drop((r, r32));
        self.run(&f.init, 1);
        let mut it = 0;
        let mut stopped = false;
        let mut rel;
        loop {
            let s = self.read(&self.scalars, &self.readback_scalars, S_COUNT)?;
            rel = (s[S_RR as usize].max(0.0) as f64).sqrt() / b_norm.max(f64::MIN_POSITIVE);
            if !rel.is_finite() {
                bail!("GPU solve diverged (non-finite residual)");
            }
            if rel < rel_tol || it >= max_iter {
                break;
            }
            if sv_fem::monitor::report(of * rel, goal, 0) {
                stopped = true;
                break;
            }
            // A few iterations per check-in: enough to keep the GPU busy, few enough to
            // stop soon after convergence.
            let batch = 10.min(max_iter - it);
            self.run(&f.iteration, batch);
            it += batch;
            sv_fem::monitor::report(of * rel, goal, batch);
        }
        let df = self.read(&f.x, &f.readback, 2 * n)?;
        x.par_iter_mut().zip(df.par_chunks(2)).for_each(|(xi, d)| *xi = scale * (d[0] as f64 + d[1] as f64));
        Ok((it, rel, stopped))
    }
}

struct Builder<'a> {
    s: &'a GpuSolver,
    cmds: Vec<Cmd>,
}

impl Builder<'_> {
    fn bind(&mut self, pipeline: usize, params: Params, buffers: &[&wgpu::Buffer], groups: (u32, u32)) {
        let device = &self.s.device;
        let ubuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::bytes_of(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let layout = self.s.pipelines[pipeline].get_bind_group_layout(0);
        let mut entries = vec![wgpu::BindGroupEntry { binding: 0, resource: ubuf.as_entire_binding() }];
        for (i, b) in buffers.iter().enumerate() {
            entries.push(wgpu::BindGroupEntry { binding: i as u32 + 1, resource: b.as_entire_binding() });
        }
        let bind_group =
            device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &layout, entries: &entries });
        self.cmds.push(Cmd { pipeline, bind_group, groups });
    }

    fn spmv(&mut self, m: &GpuCsr, mode: u32, x: &wgpu::Buffer, y: &wgpu::Buffer, w: &wgpu::Buffer) {
        // Rows of FEM operators carry tens of nonzeros: use the 8-lanes-per-row kernel.
        let vector = m.nnz_per_row >= 12.0 && std::env::var_os("STRAINVUE_SCALAR_SPMV").is_none();
        let (pipeline, groups) =
            if vector { (P_SPMV_VEC, groups_for(m.nrows.div_ceil(32) * WG)) } else { (P_SPMV, groups_for(m.nrows)) };
        self.bind(
            pipeline,
            Params { n: m.nrows, mode, a: 0.0, b: 0.0 },
            &[&m.row_ptr, &m.cols, &m.vals, x, y, w],
            groups,
        );
    }

    fn axpy(&mut self, mode: u32, a: f32, x: &wgpu::Buffer, y: &wgpu::Buffer, n: usize) {
        self.bind(P_AXPY, Params { n: n as u32, mode, a, b: 0.0 }, &[x, y], groups_for(n as u32));
    }

    fn dot(&mut self, u: &wgpu::Buffer, v: &wgpu::Buffer, slot: u32, n: usize, partial: &wgpu::Buffer) {
        self.bind(P_DOT_PARTIAL, Params { n: n as u32, mode: 0, a: 0.0, b: 0.0 }, &[u, v, partial], (DOT_GROUPS, 1));
        self.bind(
            P_DOT_FINAL,
            Params { n: DOT_GROUPS, mode: slot, a: 0.0, b: 0.0 },
            &[partial, &self.s.scalars],
            (1, 1),
        );
    }

    fn chebyshev(&mut self, l: &GpuLevel, b: &wgpu::Buffer, x: &wgpu::Buffer, degree: usize) {
        let n = l.a.nrows as usize;
        let (inv_theta, steps) = chebyshev_coefficients(l.lambda_max, degree);
        self.spmv(&l.a, 2, x, &l.res, b); // res = b − A x
        self.bind(
            P_AXPBY_DIAG,
            Params { n: n as u32, mode: 1, a: 0.0, b: inv_theta as f32 },
            &[&l.res, &l.inv_diag, &l.d],
            groups_for(n as u32),
        );
        for i in 0..degree {
            self.axpy(0, 1.0, &l.d, x, n); // x += d
            if i + 1 == degree {
                break;
            }
            self.spmv(&l.a, 0, &l.d, &l.tmp, &l.d); // tmp = A d
            self.axpy(0, -1.0, &l.tmp, &l.res, n); // res −= tmp
            let (c1, c2) = steps[i];
            self.bind(
                P_AXPBY_DIAG,
                Params { n: n as u32, mode: 0, a: c1 as f32, b: c2 as f32 },
                &[&l.res, &l.inv_diag, &l.d],
                groups_for(n as u32),
            );
        }
    }

    /// x ← V-cycle(b) on level k. `b`/`x` override the level's own buffers on level 0.
    #[allow(clippy::too_many_arguments)]
    fn vcycle(
        &mut self,
        levels: &[GpuLevel],
        k: usize,
        b: &wgpu::Buffer,
        x: &wgpu::Buffer,
        degree: usize,
        cinv: &wgpu::Buffer,
        nc: usize,
    ) {
        let l = &levels[k];
        let n = l.a.nrows as usize;
        if k + 1 == levels.len() {
            self.bind(P_DENSE, Params { n: nc as u32, mode: 0, a: 0.0, b: 0.0 }, &[cinv, b, x], groups_for(nc as u32));
            return;
        }
        self.axpy(2, 0.0, b, x, n); // x = 0
        self.chebyshev(l, b, x, degree);
        self.spmv(&l.a, 2, x, &l.res, b); // res = b − A x
        let lc = &levels[k + 1];
        self.spmv(l.r.as_ref().unwrap(), 0, &l.res, &lc.b, &l.res); // b_c = R res
        self.vcycle(levels, k + 1, &lc.b, &lc.x, degree, cinv, nc);
        self.spmv(l.p.as_ref().unwrap(), 1, &lc.x, x, &lc.x); // x += P x_c
        self.chebyshev(l, b, x, degree);
    }
}

/// Relative residual accepted when FP64 refinement stagnates (far below discretisation error).
pub const STAGNATION_OK: f64 = 1e-8;

/// GPU V-cycle as a preconditioner for FP64 CG on the host.
pub struct GpuPreconditioner<'a> {
    pub gpu: &'a GpuSolver,
    pub error: Option<anyhow::Error>,
}

impl sv_fem::solver::Preconditioner for GpuPreconditioner<'_> {
    fn apply(&mut self, r: &[f64], z: &mut [f64]) {
        // The V-cycle is linear: scale into FP32 range and back.
        let scale = r.iter().fold(0.0f64, |m, v| m.max(v.abs())).max(f64::MIN_POSITIVE);
        let rf: Vec<f32> = r.par_iter().map(|v| (v / scale) as f32).collect();
        match self.gpu.apply_vcycle(&rf) {
            Ok(zf) => z.par_iter_mut().zip(&zf).for_each(|(zi, v)| *zi = scale * *v as f64),
            Err(e) => {
                z.copy_from_slice(r);
                self.error.get_or_insert(e);
            }
        }
    }
    fn name(&self) -> &'static str {
        "GPU FP32 SA-AMG"
    }
}

/// Mixed-precision solve of A x = b: FP32 AMG-PCG on the GPU inside FP64 iterative
/// refinement on the CPU. `x` holds the initial guess (prescribed values).
pub fn solve_mixed(
    gpu: &GpuSolver,
    a: &Csr,
    b: &[f64],
    x: &mut [f64],
    rel_tol: f64,
    max_outer: usize,
) -> Result<SolveStats> {
    let n = a.nrows;
    let b_norm = dot(b, b).sqrt();
    let mut r = vec![0.0; n];
    let mut history = Vec::new();
    let mut inner_total = 0;
    let method = format!("FP64 refinement + GPU FP32 PCG/SA-AMG ({}, {})", gpu.info.name, gpu.info.backend);
    if b_norm == 0.0 {
        x.fill(0.0);
        return Ok(SolveStats { method, iterations: 0, rel_residual: 0.0, converged: true, history });
    }
    let mut rel = f64::INFINITY;
    for _ in 0..max_outer {
        a.spmv(x, &mut r);
        r.par_iter_mut().zip(b).for_each(|(ri, bi)| *ri = bi - *ri);
        rel = dot(&r, &r).sqrt() / b_norm;
        history.push(rel);
        // The true FP64 residual has a floor near κ·ε₆₄; accept stagnation below STAGNATION_OK.
        let stalled = history.len() >= 3 && rel > 0.5 * history[history.len() - 3];
        if rel < rel_tol || (stalled && rel < STAGNATION_OK) {
            return Ok(SolveStats { method, iterations: inner_total, rel_residual: rel, converged: true, history });
        }
        let scale = dot(&r, &r).sqrt();
        let rf: Vec<f32> = r.par_iter().map(|v| (v / scale) as f32).collect();
        // Each inner solve gains ~5 digits; FP32 cannot usefully go much further.
        // FP32 operator error (κ·ε₃₂) caps each correction's accuracy, so a loose inner tolerance is enough.
        let (d, it, inner_rel) = gpu.solve_f32(&rf, 1e-3, 2_000)?;
        inner_total += it;
        if std::env::var_os("STRAINVUE_DEBUG").is_some() {
            eprintln!("refinement: true rel {rel:.3e}, inner {it} it, fp32 rel {inner_rel:.3e}");
        }
        x.par_iter_mut().zip(&d).for_each(|(xi, di)| *xi += scale * *di as f64);
    }
    Ok(SolveStats { method, iterations: inner_total, rel_residual: rel, converged: rel < rel_tol, history })
}

/// How the GPU participates in the solve.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuMode {
    /// FP64 CG on the CPU, AMG V-cycle (the expensive part) on the GPU in FP32.
    Preconditioner,
    /// Whole FP32 PCG on the GPU inside FP64 iterative refinement.
    Resident,
}

/// The AMG preconditioner of a reusable static system (`sv_fem::system::StaticSystem`)
/// on a GPU: used by the breaking test and contact solves, which solve the same system
/// many times.
pub struct GpuAccelerator {
    index: usize,
    gpu: Option<GpuSolver>,
    name: String,
}

/// A GPU worth choosing automatically: a dedicated card, or Apple's (unified memory, fast).
/// Integrated PC graphics are slower than the CPU for this work.
pub fn worth_auto(d: &DeviceInfo) -> bool {
    d.kind == "DiscreteGpu" || d.backend == "Metal"
}

/// "GPU · <name> (<backend>)" for progress displays.
pub fn device_label(index: usize) -> String {
    devices()
        .into_iter()
        .find(|d| d.index == index)
        .map_or_else(|| format!("GPU {index}"), |d| format!("GPU · {} ({})", d.name, d.backend))
}

impl GpuAccelerator {
    pub fn new(index: usize) -> Self {
        Self { index, gpu: None, name: device_label(index) }
    }
}

impl sv_fem::system::Accelerator for GpuAccelerator {
    fn solve(&mut self, k: &Csr, rhs: &[f64], u: &mut [f64], opt: &sv_fem::solver::PcgOptions) -> Option<SolveStats> {
        let gpu = self.gpu.as_mut()?;
        let start = u.to_vec();
        match solve_on_gpu(gpu, k, rhs, u, opt) {
            Ok(s) => Some(s),
            Err(_) => {
                u.copy_from_slice(&start);
                None
            }
        }
    }
    fn load(&mut self, amg: &Amg) -> bool {
        self.gpu = GpuSolver::new(self.index, amg).ok();
        self.gpu.is_some()
    }
    fn apply(&mut self, r: &[f64], z: &mut [f64]) -> bool {
        let Some(gpu) = &self.gpu else { return false };
        let scale = r.iter().fold(0.0f64, |m, v| m.max(v.abs())).max(f64::MIN_POSITIVE);
        let rf: Vec<f32> = r.par_iter().map(|v| (v / scale) as f32).collect();
        match gpu.apply_vcycle(&rf) {
            Ok(zf) => {
                z.par_iter_mut().zip(&zf).for_each(|(zi, v)| *zi = scale * *v as f64);
                true
            }
            Err(_) => false,
        }
    }
    fn name(&self) -> String {
        self.name.clone()
    }
}

/// Solve k u = rhs with the whole CG on the GPU, then confirm the answer in FP64 on the
/// CPU; if it falls short of the tolerance (a GPU whose compiler loses the double-float
/// precision), finish with FP64 CG on the CPU preconditioned by the GPU V-cycle, starting
/// from the GPU's answer. `STRAINVUE_GPU_HOST_CG` skips the full GPU solve.
pub fn solve_on_gpu(
    gpu: &mut GpuSolver,
    k: &Csr,
    rhs: &[f64],
    u: &mut [f64],
    pcg: &sv_fem::solver::PcgOptions,
) -> Result<SolveStats> {
    let label = format!("{}, {}", gpu.info.name, gpu.info.backend);
    let debug = std::env::var_os("STRAINVUE_DEBUG").is_some();
    let mut gpu_iterations = 0;
    if std::env::var_os("STRAINVUE_GPU_HOST_CG").is_none() {
        let start = u.to_vec();
        let ready = if gpu.has_full() { gpu.set_full_matrix(k) } else { gpu.prepare_full(k) };
        match ready {
            Ok(()) => {
                // Iterative refinement: the GPU solves for a correction from zero, the
                // CPU adds it in FP64. Double-float carries ~1e-14, but the residual of a
                // stiffness matrix (condition ~1e8) can only follow its solution to ~1e-7;
                // the second pass's errors scale with its tiny correction instead.
                let b_norm = dot(rhs, rhs).sqrt();
                let mut r = vec![0.0; k.nrows];
                let mut d = vec![0.0; k.nrows];
                let mut stopped = false;
                let mut rel = f64::INFINITY;
                let mut converged = false;
                for pass in 0..4 {
                    k.spmv(u, &mut r);
                    r.par_iter_mut().zip(rhs).for_each(|(ri, bi)| *ri = bi - *ri);
                    let before = rel;
                    rel = if b_norm > 0.0 { dot(&r, &r).sqrt() / b_norm } else { 0.0 };
                    if debug {
                        eprintln!("[sv-gpu] pass {pass}: FP64 residual {rel:.2e} after {gpu_iterations} GPU iterations");
                    }
                    // The FP64 residual itself has a floor (rounding in b − K x); below
                    // STAGNATION_OK a pass that no longer gains has reached it.
                    converged = rel < pcg.rel_tol || (rel < STAGNATION_OK && rel > 0.5 * before);
                    if converged || stopped || !rel.is_finite() {
                        break;
                    }
                    // This pass only needs to gain what is left, with a margin; the floor
                    // is about 1e-7 of the correction, so asking for more is wasted.
                    let inner = (0.3 * pcg.rel_tol / rel).clamp(1e-7, 0.5);
                    d.fill(0.0);
                    let left = pcg.max_iter.saturating_sub(gpu_iterations).max(1);
                    match gpu.solve_full(k, &r, &mut d, inner, left, rel, pcg.rel_tol) {
                        Ok((it, _, st)) => {
                            gpu_iterations += it;
                            stopped = st;
                            u.par_iter_mut().zip(&d).for_each(|(ui, di)| *ui += di);
                        }
                        Err(e) => {
                            if debug {
                                eprintln!("[sv-gpu] full GPU CG failed ({e:#})");
                            }
                            break;
                        }
                    }
                }
                if converged || stopped {
                    return Ok(SolveStats {
                        method: format!("PCG on the GPU (double-float) + FP32 SA-AMG ({label})"),
                        iterations: gpu_iterations,
                        rel_residual: rel,
                        converged,
                        history: Vec::new(),
                    });
                }
                if !rel.is_finite() || rel > 1.0 {
                    u.copy_from_slice(&start);
                }
            }
            Err(e) => {
                if debug {
                    eprintln!("[sv-gpu] full GPU CG unavailable ({e:#}); CPU CG with the GPU V-cycle");
                }
            }
        }
    }
    let mut m = GpuPreconditioner { gpu: &*gpu, error: None };
    let mut s = sv_fem::solver::pcg_flexible(k, rhs, u, &mut m, pcg);
    if let Some(e) = m.error {
        return Err(e);
    }
    s.iterations += gpu_iterations;
    s.method = format!("PCG (FP64, CPU) + GPU FP32 SA-AMG ({label})");
    Ok(s)
}

/// Full GPU linear solve for [`sv_fem::solve_linear_static_with`].
pub fn gpu_linear_solve(
    device: usize,
    mode: GpuMode,
    k: &Csr,
    rhs: &[f64],
    u: &mut [f64],
    coords: &[[f64; 3]],
    opts: &sv_fem::SolverOptions,
) -> Result<sv_fem::LinearSolveReport> {
    let t = Instant::now();
    sv_fem::monitor::stage("Building the solver", None);
    let amg = sv_fem::amg::build_elasticity_amg(k, coords, &opts.amg);
    let mut gpu = GpuSolver::new(device, &amg)?;
    let preconditioner_s = t.elapsed().as_secs_f64();
    let t = Instant::now();
    sv_fem::monitor::stage("Solving", None);
    let stats = match mode {
        GpuMode::Resident => solve_mixed(&gpu, k, rhs, u, opts.pcg.rel_tol, 40)?,
        GpuMode::Preconditioner => solve_on_gpu(&mut gpu, k, rhs, u, &opts.pcg)?,
    };
    Ok(sv_fem::LinearSolveReport {
        stats,
        amg_levels: amg.info.clone(),
        preconditioner_s,
        solve_s: t.elapsed().as_secs_f64(),
    })
}

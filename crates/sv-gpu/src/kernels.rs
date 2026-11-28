//! WGSL compute kernels (FP32). Each kernel is a self-contained module.
//! Index layout: 256-thread workgroups, 2D dispatch for very long vectors.

pub const WG: u32 = 256;
/// Workgroups used for the first stage of dot products.
pub const DOT_GROUPS: u32 = 512;

const HEADER: &str = r#"
struct Params { n: u32, mode: u32, a: f32, b: f32 };
@group(0) @binding(0) var<uniform> P: Params;
fn gidx(gid: vec3<u32>, nwg: vec3<u32>) -> u32 { return gid.x + gid.y * nwg.x * 256u; }
"#;

pub fn source(body: &str) -> String {
    format!("{HEADER}\n{body}")
}

/// mode 0: y = A x; mode 1: y += A x; mode 2: y = w − A x.
pub const SPMV: &str = r#"
@group(0) @binding(1) var<storage, read> row_ptr: array<u32>;
@group(0) @binding(2) var<storage, read> cols: array<u32>;
@group(0) @binding(3) var<storage, read> vals: array<f32>;
@group(0) @binding(4) var<storage, read> x: array<f32>;
@group(0) @binding(5) var<storage, read_write> y: array<f32>;
@group(0) @binding(6) var<storage, read> w: array<f32>;
@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) gid: vec3<u32>, @builtin(num_workgroups) nwg: vec3<u32>) {
    let i = gidx(gid, nwg);
    if (i >= P.n) { return; }
    var acc = 0.0;
    for (var k = row_ptr[i]; k < row_ptr[i + 1u]; k = k + 1u) {
        acc = acc + vals[k] * x[cols[k]];
    }
    if (P.mode == 0u) { y[i] = acc; }
    else if (P.mode == 1u) { y[i] = y[i] + acc; }
    else { y[i] = w[i] - acc; }
}
"#;

/// Vector CSR SpMV: 8 threads cooperate on each row (32 rows per workgroup),
/// which coalesces loads for FEM rows with ~80 nonzeros. Modes as [`SPMV`].
pub const SPMV_VEC: &str = r#"
@group(0) @binding(1) var<storage, read> row_ptr: array<u32>;
@group(0) @binding(2) var<storage, read> cols: array<u32>;
@group(0) @binding(3) var<storage, read> vals: array<f32>;
@group(0) @binding(4) var<storage, read> x: array<f32>;
@group(0) @binding(5) var<storage, read_write> y: array<f32>;
@group(0) @binding(6) var<storage, read> w: array<f32>;
var<workgroup> sh: array<f32, 256>;
@compute @workgroup_size(256)
fn main(@builtin(local_invocation_id) lid: vec3<u32>, @builtin(workgroup_id) wid: vec3<u32>, @builtin(num_workgroups) nwg: vec3<u32>) {
    let lane = lid.x & 7u;
    let row = (wid.x + wid.y * nwg.x) * 32u + (lid.x >> 3u);
    var acc = 0.0;
    if (row < P.n) {
        for (var k = row_ptr[row] + lane; k < row_ptr[row + 1u]; k = k + 8u) {
            acc = acc + vals[k] * x[cols[k]];
        }
    }
    sh[lid.x] = acc;
    workgroupBarrier();
    if (lane < 4u) { sh[lid.x] = sh[lid.x] + sh[lid.x + 4u]; }
    workgroupBarrier();
    if (lane < 2u) { sh[lid.x] = sh[lid.x] + sh[lid.x + 2u]; }
    workgroupBarrier();
    if (lane == 0u && row < P.n) {
        let v = sh[lid.x] + sh[lid.x + 1u];
        if (P.mode == 0u) { y[row] = v; }
        else if (P.mode == 1u) { y[row] = y[row] + v; }
        else { y[row] = w[row] - v; }
    }
}
"#;

/// First stage of a dot product: one partial sum per workgroup.
pub const DOT_PARTIAL: &str = r#"
@group(0) @binding(1) var<storage, read> u: array<f32>;
@group(0) @binding(2) var<storage, read> v: array<f32>;
@group(0) @binding(3) var<storage, read_write> partial: array<f32>;
var<workgroup> sh: array<f32, 256>;
@compute @workgroup_size(256)
fn main(@builtin(local_invocation_id) lid: vec3<u32>, @builtin(workgroup_id) wid: vec3<u32>, @builtin(num_workgroups) nwg: vec3<u32>) {
    let stride = nwg.x * 256u;
    var acc = 0.0;
    for (var i = wid.x * 256u + lid.x; i < P.n; i = i + stride) {
        acc = acc + u[i] * v[i];
    }
    sh[lid.x] = acc;
    workgroupBarrier();
    for (var s = 128u; s > 0u; s = s >> 1u) {
        if (lid.x < s) { sh[lid.x] = sh[lid.x] + sh[lid.x + s]; }
        workgroupBarrier();
    }
    if (lid.x == 0u) { partial[wid.x] = sh[0]; }
}
"#;

/// Second stage: sum P.n partials into scalars[P.mode].
pub const DOT_FINAL: &str = r#"
@group(0) @binding(1) var<storage, read> partial: array<f32>;
@group(0) @binding(2) var<storage, read_write> scalars: array<f32>;
var<workgroup> sh: array<f32, 256>;
@compute @workgroup_size(256)
fn main(@builtin(local_invocation_id) lid: vec3<u32>) {
    var acc = 0.0;
    for (var i = lid.x; i < P.n; i = i + 256u) { acc = acc + partial[i]; }
    sh[lid.x] = acc;
    workgroupBarrier();
    for (var s = 128u; s > 0u; s = s >> 1u) {
        if (lid.x < s) { sh[lid.x] = sh[lid.x] + sh[lid.x + s]; }
        workgroupBarrier();
    }
    if (lid.x == 0u) { scalars[P.mode] = sh[0]; }
}
"#;

/// Scalar slots.
pub const S_RZ: u32 = 0;
pub const S_PAP: u32 = 1;
pub const S_RR: u32 = 2;
pub const S_RZN: u32 = 3;
#[allow(dead_code)] // used as literal index 4 in CG_BETA / CG_P
pub const S_BETA: u32 = 4;
pub const S_COUNT: usize = 8;

/// CG step: α = rz / pᵀAp; x += α p; r −= α Ap.
pub const CG_XR: &str = r#"
@group(0) @binding(1) var<storage, read> scalars: array<f32>;
@group(0) @binding(2) var<storage, read> p: array<f32>;
@group(0) @binding(3) var<storage, read> ap: array<f32>;
@group(0) @binding(4) var<storage, read_write> x: array<f32>;
@group(0) @binding(5) var<storage, read_write> r: array<f32>;
@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) gid: vec3<u32>, @builtin(num_workgroups) nwg: vec3<u32>) {
    let i = gidx(gid, nwg);
    if (i >= P.n) { return; }
    let alpha = scalars[0] / scalars[1];
    x[i] = x[i] + alpha * p[i];
    r[i] = r[i] - alpha * ap[i];
}
"#;

/// β = rz_new / rz; rz = rz_new.
pub const CG_BETA: &str = r#"
@group(0) @binding(1) var<storage, read_write> scalars: array<f32>;
@compute @workgroup_size(1)
fn main() {
    if (P.n == 0u) { return; } // also keeps binding 0 in the auto layout
    scalars[4] = scalars[3] / scalars[0]; // S_BETA = S_RZN / S_RZ
    scalars[0] = scalars[3];
}
"#;

/// p = z + β p.
pub const CG_P: &str = r#"
@group(0) @binding(1) var<storage, read> scalars: array<f32>;
@group(0) @binding(2) var<storage, read> z: array<f32>;
@group(0) @binding(3) var<storage, read_write> p: array<f32>;
@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) gid: vec3<u32>, @builtin(num_workgroups) nwg: vec3<u32>) {
    let i = gidx(gid, nwg);
    if (i >= P.n) { return; }
    p[i] = z[i] + scalars[4] * p[i];
}
"#;

/// y = a·y + b·w∘x   (w = inverse diagonal; Chebyshev direction update).
pub const AXPBY_DIAG: &str = r#"
@group(0) @binding(1) var<storage, read> x: array<f32>;
@group(0) @binding(2) var<storage, read> w: array<f32>;
@group(0) @binding(3) var<storage, read_write> y: array<f32>;
@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) gid: vec3<u32>, @builtin(num_workgroups) nwg: vec3<u32>) {
    let i = gidx(gid, nwg);
    if (i >= P.n) { return; }
    if (P.mode == 1u) { y[i] = P.b * w[i] * x[i]; } else { y[i] = P.a * y[i] + P.b * w[i] * x[i]; }
}
"#;

/// mode 0: y += a·x; mode 1: y = x; mode 2: y = a.
pub const AXPY: &str = r#"
@group(0) @binding(1) var<storage, read> x: array<f32>;
@group(0) @binding(2) var<storage, read_write> y: array<f32>;
@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) gid: vec3<u32>, @builtin(num_workgroups) nwg: vec3<u32>) {
    let i = gidx(gid, nwg);
    if (i >= P.n) { return; }
    if (P.mode == 0u) { y[i] = y[i] + P.a * x[i]; }
    else if (P.mode == 1u) { y[i] = x[i]; }
    else { y[i] = P.a; }
}
"#;

/// y = M x for a dense row-major n×n M (coarse-level solve).
pub const DENSE_MV: &str = r#"
@group(0) @binding(1) var<storage, read> m: array<f32>;
@group(0) @binding(2) var<storage, read> x: array<f32>;
@group(0) @binding(3) var<storage, read_write> y: array<f32>;
@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) gid: vec3<u32>, @builtin(num_workgroups) nwg: vec3<u32>) {
    let i = gidx(gid, nwg);
    if (i >= P.n) { return; }
    var acc = 0.0;
    let base = i * P.n;
    for (var j = 0u; j < P.n; j = j + 1u) { acc = acc + m[base + j] * x[j]; }
    y[i] = acc;
}
"#;

// ---------- double-float (two f32 per number, ~48-bit mantissa) ----------
//
// The full GPU solve keeps the stiffness matrix, the solution and the residual in
// double-float so the solution meets the same FP64 tolerance as the CPU. Every rounding
// error term is passed through `keep` (a multiply by 1.0 the compiler cannot see), so a
// shader compiler with fast math (Metal's default) cannot fold the error terms away.
// The kernels using these take P.a = 1.0.

const DF: &str = r#"
fn keep(x: f32) -> f32 { return x * P.a; }
fn two_sum(a: f32, b: f32) -> vec2<f32> {
    let s = keep(a + b);
    let bb = keep(s - a);
    let e = keep(a - keep(s - bb)) + keep(b - bb);
    return vec2<f32>(s, e);
}
fn quick_sum(a: f32, b: f32) -> vec2<f32> {
    let s = keep(a + b);
    return vec2<f32>(s, keep(b - keep(s - a)));
}
fn df_add(a: vec2<f32>, b: vec2<f32>) -> vec2<f32> {
    let s = two_sum(a.x, b.x);
    let t = two_sum(a.y, b.y);
    let u = quick_sum(s.x, s.y + t.x);
    return quick_sum(u.x, t.y + u.y);
}
fn split(a: f32) -> vec2<f32> {
    let c = keep(4097.0 * a);
    let hi = keep(c - keep(c - a));
    return vec2<f32>(hi, a - hi);
}
// Exact product of two f32 as a double-float (Dekker; needs no fused multiply-add).
fn two_prod(a: f32, b: f32) -> vec2<f32> {
    let p = keep(a * b);
    let sa = split(a);
    let sb = split(b);
    let e = keep(keep(keep(sa.x * sb.x - p) + sa.x * sb.y) + sa.y * sb.x) + sa.y * sb.y;
    return vec2<f32>(p, e);
}
// double-float times f32
fn df_mul(a: vec2<f32>, b: f32) -> vec2<f32> {
    let p = two_prod(a.x, b);
    return quick_sum(p.x, p.y + a.y * b);
}
"#;

pub fn df_source(body: &str) -> String {
    format!("{HEADER}\n{DF}\n{body}")
}

/// y = A x with A in double-float (hi, lo), x in f32, y in double-float; y32 = y rounded.
/// 8 lanes per row, as [`SPMV_VEC`].
pub const DF_SPMV: &str = r#"
@group(0) @binding(1) var<storage, read> row_ptr: array<u32>;
@group(0) @binding(2) var<storage, read> cols: array<u32>;
@group(0) @binding(3) var<storage, read> hi: array<f32>;
@group(0) @binding(4) var<storage, read> lo: array<f32>;
@group(0) @binding(5) var<storage, read> x: array<f32>;
@group(0) @binding(6) var<storage, read_write> y: array<vec2<f32>>;
@group(0) @binding(7) var<storage, read_write> y32: array<f32>;
var<workgroup> sh: array<vec2<f32>, 256>;
@compute @workgroup_size(256)
fn main(@builtin(local_invocation_id) lid: vec3<u32>, @builtin(workgroup_id) wid: vec3<u32>, @builtin(num_workgroups) nwg: vec3<u32>) {
    let lane = lid.x & 7u;
    let row = (wid.x + wid.y * nwg.x) * 32u + (lid.x >> 3u);
    var acc = vec2<f32>(0.0, 0.0);
    if (row < P.n) {
        for (var k = row_ptr[row] + lane; k < row_ptr[row + 1u]; k = k + 8u) {
            let xv = x[cols[k]];
            let p = two_prod(hi[k], xv);
            acc = df_add(acc, vec2<f32>(p.x, p.y + lo[k] * xv));
        }
    }
    sh[lid.x] = acc;
    workgroupBarrier();
    if (lane < 4u) { sh[lid.x] = df_add(sh[lid.x], sh[lid.x + 4u]); }
    workgroupBarrier();
    if (lane < 2u) { sh[lid.x] = df_add(sh[lid.x], sh[lid.x + 2u]); }
    workgroupBarrier();
    if (lane == 0u && row < P.n) {
        let v = df_add(sh[lid.x], sh[lid.x + 1u]);
        y[row] = v;
        y32[row] = v.x + v.y;
    }
}
"#;

/// CG step in double-float: α = rz / pᵀAp; x += α p; r_old = r32; r −= α Ap; r32 = r.
pub const DF_XR: &str = r#"
@group(0) @binding(1) var<storage, read> scalars: array<f32>;
@group(0) @binding(2) var<storage, read> p: array<f32>;
@group(0) @binding(3) var<storage, read> ap: array<vec2<f32>>;
@group(0) @binding(4) var<storage, read_write> x: array<vec2<f32>>;
@group(0) @binding(5) var<storage, read_write> r: array<vec2<f32>>;
@group(0) @binding(6) var<storage, read_write> r32: array<f32>;
@group(0) @binding(7) var<storage, read_write> r_old: array<f32>;
@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) gid: vec3<u32>, @builtin(num_workgroups) nwg: vec3<u32>) {
    let i = gidx(gid, nwg);
    if (i >= P.n) { return; }
    let pap = scalars[1];
    var alpha = 0.0;
    if (pap > 0.0) { alpha = scalars[0] / pap; }
    x[i] = df_add(x[i], two_prod(alpha, p[i]));
    let ri = df_add(r[i], -df_mul(ap[i], alpha));
    r[i] = ri;
    r_old[i] = r32[i];
    r32[i] = ri.x + ri.y;
}
"#;

/// Flexible (Polak–Ribière) β = max((rz_new − r_oldᵀz) / rz, 0); rz = rz_new.
pub const DF_BETA: &str = r#"
@group(0) @binding(1) var<storage, read_write> scalars: array<f32>;
@compute @workgroup_size(1)
fn main() {
    if (P.n == 0u) { return; }
    var beta = 0.0;
    if (scalars[0] > 0.0) { beta = max((scalars[3] - scalars[5]) / scalars[0], 0.0); }
    scalars[4] = beta;
    scalars[0] = scalars[3];
}
"#;
pub const S_RZO: u32 = 5;

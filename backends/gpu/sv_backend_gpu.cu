/*
 * StrainVue native GPU backend for NVIDIA (CUDA) and AMD (HIP/ROCm).
 * One source: compiled with nvcc it becomes libsv_backend_cuda, with hipcc
 * (-DSV_HIP) libsv_backend_hip. Implements the V-cycle of strainvue_backend.h
 * with custom kernels (vector CSR SpMV, 8 lanes per row), so it depends only
 * on the CUDA / HIP runtime.
 *
 * STATUS: written against the ABI and the WGSL reference kernels in
 * crates/sv-gpu, but NOT YET COMPILED OR RUN on NVIDIA/AMD hardware.
 * Validate with `cargo test -p sv-plugin` style comparisons before use.
 *
 * SPDX-License-Identifier: GPL-3.0-or-later (vendor-library exception, PLAN.md §2.2)
 */
#include "strainvue_backend.h"
#include <cstdio>
#include <cstring>
#include <vector>

#ifdef SV_HIP
#include <hip/hip_runtime.h>
#define gpuMalloc hipMalloc
#define gpuFree hipFree
#define gpuMemcpy hipMemcpy
#define gpuMemset hipMemset
#define gpuMemcpyHostToDevice hipMemcpyHostToDevice
#define gpuMemcpyDeviceToHost hipMemcpyDeviceToHost
#define gpuDeviceSynchronize hipDeviceSynchronize
#define gpuGetDeviceCount hipGetDeviceCount
#define gpuSetDevice hipSetDevice
#define gpuGetDeviceProperties hipGetDeviceProperties
#define gpuDeviceProp hipDeviceProp_t
#define gpuError_t hipError_t
#define gpuSuccess hipSuccess
#define gpuGetErrorString hipGetErrorString
#define gpuGetLastError hipGetLastError
#define SV_NAME "hip"
#define SV_API "HIP"
#else
#include <cuda_runtime.h>
#define gpuMalloc cudaMalloc
#define gpuFree cudaFree
#define gpuMemcpy cudaMemcpy
#define gpuMemset cudaMemset
#define gpuMemcpyHostToDevice cudaMemcpyHostToDevice
#define gpuMemcpyDeviceToHost cudaMemcpyDeviceToHost
#define gpuDeviceSynchronize cudaDeviceSynchronize
#define gpuGetDeviceCount cudaGetDeviceCount
#define gpuSetDevice cudaSetDevice
#define gpuGetDeviceProperties cudaGetDeviceProperties
#define gpuDeviceProp cudaDeviceProp
#define gpuError_t cudaError_t
#define gpuSuccess cudaSuccess
#define gpuGetErrorString cudaGetErrorString
#define gpuGetLastError cudaGetLastError
#define SV_NAME "cuda"
#define SV_API "CUDA"
#endif

namespace {

constexpr int WG = 256;

struct DevCsr {
    uint32_t nrows = 0, ncols = 0;
    uint64_t nnz = 0;
    uint64_t *row_ptr = nullptr;
    uint32_t *cols = nullptr;
    float *vals = nullptr;
};

struct Level {
    DevCsr a, p, r;
    float *inv_diag = nullptr, *x = nullptr, *b = nullptr, *res = nullptr, *d = nullptr, *tmp = nullptr;
    double lambda_max = 0.0;
};

struct Ctx {
    int device = 0;
    uint32_t degree = 0, coarse_n = 0, n = 0;
    std::vector<Level> levels;
    float *coarse_inverse = nullptr;
    float *r = nullptr, *z = nullptr;
};

// mode 0: y = A x, 1: y += A x, 2: y = w - A x
__global__ void spmv_vec(uint32_t nrows, const uint64_t *rp, const uint32_t *cols, const float *vals, const float *x, float *y, const float *w, int mode) {
    __shared__ float sh[WG];
    unsigned lane = threadIdx.x & 7u;
    uint64_t row = (uint64_t)blockIdx.x * (WG / 8) + (threadIdx.x >> 3);
    float acc = 0.0f;
    if (row < nrows)
        for (uint64_t k = rp[row] + lane; k < rp[row + 1]; k += 8) acc += vals[k] * x[cols[k]];
    sh[threadIdx.x] = acc;
    __syncthreads();
    if (lane < 4) sh[threadIdx.x] += sh[threadIdx.x + 4];
    __syncthreads();
    if (lane < 2) sh[threadIdx.x] += sh[threadIdx.x + 2];
    __syncthreads();
    if (lane == 0 && row < nrows) {
        float v = sh[threadIdx.x] + sh[threadIdx.x + 1];
        y[row] = mode == 0 ? v : mode == 1 ? y[row] + v : w[row] - v;
    }
}

// mode 0: y += a x; 1: y = x; 2: y = a
__global__ void axpy(uint32_t n, int mode, float a, const float *x, float *y) {
    uint64_t i = (uint64_t)blockIdx.x * WG + threadIdx.x;
    if (i >= n) return;
    y[i] = mode == 0 ? y[i] + a * x[i] : mode == 1 ? x[i] : a;
}

// mode 1: y = b w∘x; else y = a y + b w∘x
__global__ void axpby_diag(uint32_t n, int mode, float a, float b, const float *x, const float *w, float *y) {
    uint64_t i = (uint64_t)blockIdx.x * WG + threadIdx.x;
    if (i >= n) return;
    y[i] = mode == 1 ? b * w[i] * x[i] : a * y[i] + b * w[i] * x[i];
}

__global__ void dense_mv(uint32_t n, const float *m, const float *x, float *y) {
    uint64_t i = (uint64_t)blockIdx.x * WG + threadIdx.x;
    if (i >= n) return;
    float acc = 0.0f;
    for (uint32_t j = 0; j < n; j++) acc += m[(uint64_t)i * n + j] * x[j];
    y[i] = acc;
}

inline unsigned blocks(uint64_t n) { return (unsigned)((n + WG - 1) / WG); }

void spmv(const DevCsr &m, int mode, const float *x, float *y, const float *w) {
    unsigned nb = (unsigned)((m.nrows + (WG / 8) - 1) / (WG / 8));
    spmv_vec<<<nb, WG>>>(m.nrows, m.row_ptr, m.cols, m.vals, x, y, w ? w : x, mode);
}

void chebyshev(Level &l, uint32_t degree, const float *b, float *x) {
    double hi = l.lambda_max, lo = hi / 30.0, theta = 0.5 * (hi + lo), delta = 0.5 * (hi - lo);
    double sigma = theta / delta, rho = 1.0 / sigma;
    uint32_t n = l.a.nrows;
    spmv(l.a, 2, x, l.res, b);
    axpby_diag<<<blocks(n), WG>>>(n, 1, 0.0f, (float)(1.0 / theta), l.res, l.inv_diag, l.d);
    for (uint32_t s = 0; s < degree; s++) {
        axpy<<<blocks(n), WG>>>(n, 0, 1.0f, l.d, x);
        if (s + 1 == degree) break;
        spmv(l.a, 0, l.d, l.tmp, nullptr);
        axpy<<<blocks(n), WG>>>(n, 0, -1.0f, l.tmp, l.res);
        double rho_new = 1.0 / (2.0 * sigma - rho);
        axpby_diag<<<blocks(n), WG>>>(n, 0, (float)(rho_new * rho), (float)(2.0 * rho_new / delta), l.res, l.inv_diag, l.d);
        rho = rho_new;
    }
}

void vcycle(Ctx &c, size_t k, const float *b, float *x) {
    Level &l = c.levels[k];
    if (k + 1 == c.levels.size()) {
        dense_mv<<<blocks(c.coarse_n), WG>>>(c.coarse_n, c.coarse_inverse, b, x);
        return;
    }
    uint32_t n = l.a.nrows;
    axpy<<<blocks(n), WG>>>(n, 2, 0.0f, x, x);
    chebyshev(l, c.degree, b, x);
    spmv(l.a, 2, x, l.res, b);
    Level &lc = c.levels[k + 1];
    spmv(l.r, 0, l.res, lc.b, nullptr);
    vcycle(c, k + 1, lc.b, lc.x);
    spmv(l.p, 1, lc.x, x, nullptr);
    chebyshev(l, c.degree, b, x);
}

template <typename T> bool upload(T **dst, const T *src, uint64_t count) {
    if (count == 0) return true;
    if (gpuMalloc((void **)dst, count * sizeof(T)) != gpuSuccess) return false;
    return gpuMemcpy(*dst, src, count * sizeof(T), gpuMemcpyHostToDevice) == gpuSuccess;
}

bool upload_csr(DevCsr &d, const sv_csr &s) {
    d.nrows = s.nrows;
    d.ncols = s.ncols;
    d.nnz = s.nnz;
    if (s.nnz == 0) return true;
    return upload(&d.row_ptr, s.row_ptr, (uint64_t)s.nrows + 1) && upload(&d.cols, s.cols, s.nnz) && upload(&d.vals, s.vals, s.nnz);
}

bool zeros(float **p, uint64_t n) {
    if (gpuMalloc((void **)p, (n + 1) * sizeof(float)) != gpuSuccess) return false;
    return gpuMemset(*p, 0, (n + 1) * sizeof(float)) == gpuSuccess;
}

void free_csr(DevCsr &d) {
    gpuFree(d.row_ptr);
    gpuFree(d.cols);
    gpuFree(d.vals);
}

void destroy(Ctx *c) {
    if (!c) return;
    for (Level &l : c->levels) {
        free_csr(l.a);
        free_csr(l.p);
        free_csr(l.r);
        for (float *p : {l.inv_diag, l.x, l.b, l.res, l.d, l.tmp}) gpuFree(p);
    }
    gpuFree(c->coarse_inverse);
    gpuFree(c->r);
    gpuFree(c->z);
    delete c;
}

uint32_t device_count() {
    int n = 0;
    return gpuGetDeviceCount(&n) == gpuSuccess ? (uint32_t)n : 0u;
}

int device_info(uint32_t device, sv_device_info *out) {
    gpuDeviceProp p;
    if (gpuGetDeviceProperties(&p, (int)device) != gpuSuccess) return 1;
    std::memset(out, 0, sizeof *out);
    std::snprintf(out->name, sizeof out->name, "%s", p.name);
    std::snprintf(out->api, sizeof out->api, "%s %d.%d", SV_API, p.major, p.minor);
    out->memory_bytes = p.totalGlobalMem;
    out->fp64 = 1; /* consumer parts run FP64 at 1/32-1/64; the V-cycle is FP32 anyway */
    out->unified_memory = p.integrated ? 1u : 0u;
    out->score = p.integrated ? 50u : 100u;
    return 0;
}

void *vcycle_create(uint32_t device, const sv_hierarchy *h, char *error, size_t error_len) {
    auto fail = [&](const char *what, Ctx *c) -> void * {
        std::snprintf(error, error_len, "%s: %s", what, gpuGetErrorString(gpuGetLastError()));
        destroy(c);
        return nullptr;
    };
    if (gpuSetDevice((int)device) != gpuSuccess) return fail("selecting device", nullptr);
    Ctx *c = new Ctx();
    c->device = (int)device;
    c->degree = h->smoother_degree;
    c->coarse_n = h->coarse_n;
    c->n = h->levels[0].a.nrows;
    c->levels.resize(h->num_levels);
    for (uint32_t k = 0; k < h->num_levels; k++) {
        const sv_level &s = h->levels[k];
        Level &l = c->levels[k];
        uint32_t n = s.a.nrows;
        l.lambda_max = s.lambda_max;
        if (!upload_csr(l.a, s.a) || !upload_csr(l.p, s.p) || !upload_csr(l.r, s.r) || !upload(&l.inv_diag, s.inv_diag, n))
            return fail("uploading hierarchy", c);
        if (!zeros(&l.x, n) || !zeros(&l.b, n) || !zeros(&l.res, n) || !zeros(&l.d, n) || !zeros(&l.tmp, n))
            return fail("allocating work vectors", c);
    }
    if (!upload(&c->coarse_inverse, h->coarse_inverse, (uint64_t)h->coarse_n * h->coarse_n) || !zeros(&c->r, c->n) || !zeros(&c->z, c->n))
        return fail("uploading coarse solve", c);
    return c;
}

int vcycle_apply(void *p, const float *r, float *z) {
    Ctx *c = static_cast<Ctx *>(p);
    gpuSetDevice(c->device);
    if (gpuMemcpy(c->r, r, c->n * sizeof(float), gpuMemcpyHostToDevice) != gpuSuccess) return 1;
    vcycle(*c, 0, c->r, c->z);
    if (gpuGetLastError() != gpuSuccess) return 2;
    if (gpuMemcpy(z, c->z, c->n * sizeof(float), gpuMemcpyDeviceToHost) != gpuSuccess) return 3;
    return 0;
}

void vcycle_destroy(void *p) { destroy(static_cast<Ctx *>(p)); }

const sv_backend BACKEND = {SV_BACKEND_ABI_VERSION, SV_NAME, device_count, device_info, vcycle_create, vcycle_apply, vcycle_destroy};

} // namespace

extern "C" SV_BACKEND_EXPORT const sv_backend *sv_backend_entry(void) { return &BACKEND; }

/*
 * StrainVue native compute backend ABI, version 1.
 * SPDX-License-Identifier: GPL-3.0-or-later (with the StrainVue vendor-library
 * linking exception, see PLAN.md §2.2).
 *
 * A backend is a shared library (libsv_backend_<name>.so / .dylib, or
 * sv_backend_<name>.dll) placed next to the `sv` / `strainvue` executables or
 * in $STRAINVUE_BACKEND_PATH. It exports `sv_backend_entry`. StrainVue builds
 * the smoothed-aggregation AMG hierarchy on the CPU in FP64 and hands it to
 * the backend in FP32; the backend applies one V-cycle per call while the
 * host runs FP64 conjugate gradients (PLAN.md §4.3).
 *
 * V-cycle definition (must match StrainVue's CPU reference, sv-fem/src/amg.rs):
 *   vcycle(k, b) -> x:
 *     if k is the coarsest level: x = coarse_inverse * b
 *     else:
 *       x = 0; chebyshev(k, b, x)
 *       res = b - A_k x;  b_c = R_k res;  x_c = vcycle(k+1, b_c)
 *       x += P_k x_c;  chebyshev(k, b, x)
 *   chebyshev(k, b, x), degree d, λ = lambda_max of level k:
 *     lo = λ/30, θ = (λ+lo)/2, δ = (λ-lo)/2, σ = θ/δ, ρ = 1/σ
 *     res = b - A x;  dvec = inv_diag ∘ res / θ
 *     repeat i = 0..d-1:
 *       x += dvec; if i == d-1 stop
 *       res -= A dvec; ρ' = 1/(2σ - ρ)
 *       dvec = ρ'ρ dvec + (2ρ'/δ) inv_diag ∘ res;  ρ = ρ'
 *
 * All pointers passed to `vcycle_create` are valid only during the call: the
 * backend must copy what it needs (typically to device memory).
 */
#ifndef STRAINVUE_BACKEND_H
#define STRAINVUE_BACKEND_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define SV_BACKEND_ABI_VERSION 1u

#if defined(_WIN32)
#define SV_BACKEND_EXPORT __declspec(dllexport)
#else
#define SV_BACKEND_EXPORT __attribute__((visibility("default")))
#endif

/* Compressed sparse row matrix, FP32 values. nnz == 0 means "absent". */
typedef struct sv_csr {
    uint32_t nrows;
    uint32_t ncols;
    uint64_t nnz;
    const uint64_t *row_ptr; /* nrows + 1 entries */
    const uint32_t *cols;    /* nnz entries, sorted per row */
    const float *vals;       /* nnz entries */
} sv_csr;

typedef struct sv_level {
    sv_csr a;               /* level operator (symmetric positive definite) */
    const float *inv_diag;  /* a.nrows entries */
    double lambda_max;      /* upper bound of the spectrum of D^-1 A */
    sv_csr p;               /* prolongation from level k+1 (absent on the coarsest level) */
    sv_csr r;               /* restriction to level k+1 (= P^T) */
} sv_level;

typedef struct sv_hierarchy {
    uint32_t num_levels;
    const sv_level *levels;
    uint32_t smoother_degree;
    uint32_t coarse_n;           /* rows of the coarsest level */
    const float *coarse_inverse; /* coarse_n * coarse_n, row-major */
} sv_hierarchy;

typedef struct sv_device_info {
    char name[128];
    char api[32];             /* e.g. "CUDA 13.0", "HIP 7.2", "SYCL/Level Zero" */
    uint64_t memory_bytes;
    uint32_t fp64;            /* 0 none, 1 slow (consumer), 2 full rate */
    uint32_t unified_memory;  /* 1 if host and device share memory */
    uint32_t score;           /* 0 = unusable, higher = preferred */
} sv_device_info;

typedef struct sv_backend {
    uint32_t abi_version;     /* SV_BACKEND_ABI_VERSION */
    const char *name;         /* short id, e.g. "cuda" */
    uint32_t (*device_count)(void);
    /* Returns 0 on success. */
    int (*device_info)(uint32_t device, sv_device_info *out);
    /* Returns NULL on failure and writes a message to `error`. */
    void *(*vcycle_create)(uint32_t device, const sv_hierarchy *h, char *error, size_t error_len);
    /* z = V-cycle(r); both have levels[0].a.nrows entries. Returns 0 on success. */
    int (*vcycle_apply)(void *ctx, const float *r, float *z);
    void (*vcycle_destroy)(void *ctx);
} sv_backend;

/* Exported by every backend library. */
SV_BACKEND_EXPORT const sv_backend *sv_backend_entry(void);

#ifdef __cplusplus
}
#endif
#endif /* STRAINVUE_BACKEND_H */

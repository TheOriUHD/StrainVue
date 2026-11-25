/*
 * Reference StrainVue backend: a plain-C, single-threaded implementation of
 * the backend ABI. It validates the ABI and the loader, and is the starting
 * point for vendor backends (CUDA, HIP, SYCL): replace the loops below with
 * device kernels or library calls (cuSPARSE / rocSPARSE / oneMKL SpMV).
 * SPDX-License-Identifier: GPL-3.0-or-later
 *
 * Build: cc -O2 -shared -fPIC -I../include sv_backend_reference.c -o libsv_backend_reference.so
 */
#include "strainvue_backend.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    uint32_t nrows, ncols;
    uint64_t *row_ptr;
    uint32_t *cols;
    float *vals;
} csr;

typedef struct {
    csr a, p, r;
    float *inv_diag, *x, *b, *res, *d, *tmp;
    double lambda_max;
} level;

typedef struct {
    uint32_t num_levels, degree, coarse_n;
    level *levels;
    float *coarse_inverse;
} ctx;

static void *dup(const void *src, size_t bytes) {
    void *p = malloc(bytes ? bytes : 1);
    if (p && bytes) memcpy(p, src, bytes);
    return p;
}

static csr copy_csr(const sv_csr *m) {
    csr c = {m->nrows, m->ncols, NULL, NULL, NULL};
    if (m->nnz == 0) return c;
    c.row_ptr = dup(m->row_ptr, (m->nrows + 1) * sizeof(uint64_t));
    c.cols = dup(m->cols, m->nnz * sizeof(uint32_t));
    c.vals = dup(m->vals, m->nnz * sizeof(float));
    return c;
}

/* mode 0: y = A x, 1: y += A x, 2: y = w - A x */
static void spmv(const csr *m, int mode, const float *x, float *y, const float *w) {
    for (uint32_t i = 0; i < m->nrows; i++) {
        float acc = 0.0f;
        for (uint64_t k = m->row_ptr[i]; k < m->row_ptr[i + 1]; k++) acc += m->vals[k] * x[m->cols[k]];
        y[i] = mode == 0 ? acc : mode == 1 ? y[i] + acc : w[i] - acc;
    }
}

static void chebyshev(level *l, uint32_t degree, const float *b, float *x) {
    double hi = l->lambda_max, lo = hi / 30.0, theta = 0.5 * (hi + lo), delta = 0.5 * (hi - lo);
    double sigma = theta / delta, rho = 1.0 / sigma;
    uint32_t n = l->a.nrows;
    spmv(&l->a, 2, x, l->res, b);
    for (uint32_t i = 0; i < n; i++) l->d[i] = (float)(l->inv_diag[i] * l->res[i] / theta);
    for (uint32_t s = 0; s < degree; s++) {
        for (uint32_t i = 0; i < n; i++) x[i] += l->d[i];
        if (s + 1 == degree) break;
        spmv(&l->a, 0, l->d, l->tmp, NULL);
        for (uint32_t i = 0; i < n; i++) l->res[i] -= l->tmp[i];
        double rho_new = 1.0 / (2.0 * sigma - rho);
        float c1 = (float)(rho_new * rho), c2 = (float)(2.0 * rho_new / delta);
        for (uint32_t i = 0; i < n; i++) l->d[i] = c1 * l->d[i] + c2 * l->inv_diag[i] * l->res[i];
        rho = rho_new;
    }
}

static void vcycle(ctx *c, uint32_t k, const float *b, float *x) {
    level *l = &c->levels[k];
    if (k + 1 == c->num_levels) {
        uint32_t n = c->coarse_n;
        for (uint32_t i = 0; i < n; i++) {
            float acc = 0.0f;
            for (uint32_t j = 0; j < n; j++) acc += c->coarse_inverse[(size_t)i * n + j] * b[j];
            x[i] = acc;
        }
        return;
    }
    memset(x, 0, l->a.nrows * sizeof(float));
    chebyshev(l, c->degree, b, x);
    spmv(&l->a, 2, x, l->res, b);
    level *lc = &c->levels[k + 1];
    spmv(&l->r, 0, l->res, lc->b, NULL);
    vcycle(c, k + 1, lc->b, lc->x);
    spmv(&l->p, 1, lc->x, x, NULL);
    chebyshev(l, c->degree, b, x);
}

static uint32_t device_count(void) { return 1; }

static int device_info(uint32_t device, sv_device_info *out) {
    if (device != 0) return 1;
    memset(out, 0, sizeof *out);
    snprintf(out->name, sizeof out->name, "Reference CPU (single thread)");
    snprintf(out->api, sizeof out->api, "C99");
    out->fp64 = 2;
    out->unified_memory = 1;
    out->score = 1; /* never preferred over real accelerators */
    return 0;
}

static void *vcycle_create(uint32_t device, const sv_hierarchy *h, char *error, size_t error_len) {
    if (device != 0 || h->num_levels == 0) {
        snprintf(error, error_len, "invalid device or empty hierarchy");
        return NULL;
    }
    ctx *c = calloc(1, sizeof *c);
    c->num_levels = h->num_levels;
    c->degree = h->smoother_degree;
    c->coarse_n = h->coarse_n;
    c->coarse_inverse = dup(h->coarse_inverse, (size_t)h->coarse_n * h->coarse_n * sizeof(float));
    c->levels = calloc(h->num_levels, sizeof(level));
    for (uint32_t k = 0; k < h->num_levels; k++) {
        const sv_level *s = &h->levels[k];
        level *l = &c->levels[k];
        uint32_t n = s->a.nrows;
        l->a = copy_csr(&s->a);
        l->p = copy_csr(&s->p);
        l->r = copy_csr(&s->r);
        l->inv_diag = dup(s->inv_diag, n * sizeof(float));
        l->lambda_max = s->lambda_max;
        l->x = calloc(n + 1, sizeof(float));
        l->b = calloc(n + 1, sizeof(float));
        l->res = calloc(n + 1, sizeof(float));
        l->d = calloc(n + 1, sizeof(float));
        l->tmp = calloc(n + 1, sizeof(float));
    }
    return c;
}

static int vcycle_apply(void *p, const float *r, float *z) {
    vcycle((ctx *)p, 0, r, z);
    return 0;
}

static void free_csr(csr *m) {
    free(m->row_ptr);
    free(m->cols);
    free(m->vals);
}

static void vcycle_destroy(void *p) {
    ctx *c = p;
    if (!c) return;
    for (uint32_t k = 0; k < c->num_levels; k++) {
        level *l = &c->levels[k];
        free_csr(&l->a);
        free_csr(&l->p);
        free_csr(&l->r);
        free(l->inv_diag);
        free(l->x);
        free(l->b);
        free(l->res);
        free(l->d);
        free(l->tmp);
    }
    free(c->levels);
    free(c->coarse_inverse);
    free(c);
}

static const sv_backend BACKEND = {SV_BACKEND_ABI_VERSION, "reference", device_count, device_info, vcycle_create, vcycle_apply, vcycle_destroy};

SV_BACKEND_EXPORT const sv_backend *sv_backend_entry(void) { return &BACKEND; }

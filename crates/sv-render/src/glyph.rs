//! Simple procedural 3D geometry for scene annotations: bolts and load arrows.

/// A coloured triangle mesh in model coordinates.
#[derive(Clone, Debug, Default)]
pub struct Glyph {
    pub positions: Vec<[f64; 3]>,
    pub triangles: Vec<[u32; 3]>,
    /// Linear-ish display colour (RGB) and opacity.
    pub color: [f32; 4],
    /// Part of the bolt hardware (subject to the hardware display mode).
    pub hardware: bool,
}

fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn unit(a: [f64; 3]) -> [f64; 3] {
    let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt().max(1e-300);
    scale(a, 1.0 / l)
}

fn basis(axis: [f64; 3]) -> ([f64; 3], [f64; 3]) {
    let h = if axis[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let e1 = unit(cross(axis, h));
    (e1, cross(axis, e1))
}

impl Glyph {
    pub fn new(color: [f32; 4], hardware: bool) -> Self {
        Self { color, hardware, ..Default::default() }
    }

    /// Closed prism (n sides; n large = cylinder) from `base` along `axis` with `length`.
    /// `phase` rotates the polygon (radians). `r_bottom`/`r_top` allow a frustum or cone.
    #[allow(clippy::too_many_arguments)]
    pub fn prism(
        &mut self,
        base: [f64; 3],
        axis: [f64; 3],
        length: f64,
        r_bottom: f64,
        r_top: f64,
        n: usize,
        phase: f64,
    ) {
        let axis = unit(axis);
        let (e1, e2) = basis(axis);
        let ring = |r: f64, t: f64| -> Vec<[f64; 3]> {
            (0..n)
                .map(|i| {
                    let a = phase + std::f64::consts::TAU * i as f64 / n as f64;
                    add(add(base, scale(axis, t)), add(scale(e1, r * a.cos()), scale(e2, r * a.sin())))
                })
                .collect()
        };
        let o = self.positions.len() as u32;
        self.positions.extend(ring(r_bottom, 0.0));
        self.positions.extend(ring(r_top, length));
        let c0 = self.positions.len() as u32;
        self.positions.push(base);
        self.positions.push(add(base, scale(axis, length)));
        let n32 = n as u32;
        for i in 0..n32 {
            let j = (i + 1) % n32;
            self.triangles.push([o + i, o + j, o + n32 + j]);
            self.triangles.push([o + i, o + n32 + j, o + n32 + i]);
            if r_bottom > 0.0 {
                self.triangles.push([c0, o + j, o + i]);
            }
            if r_top > 0.0 {
                self.triangles.push([c0 + 1, o + n32 + i, o + n32 + j]);
            }
        }
    }

    /// External ISO metric thread (60° profile) from `base` along `axis`: major diameter
    /// `d`, `pitch`, over `length`, with a 45° chamfer at the far end.
    pub fn thread(&mut self, base: [f64; 3], axis: [f64; 3], length: f64, d: f64, pitch: f64) {
        let axis = unit(axis);
        let (e1, e2) = basis(axis);
        let depth = 0.6134 * pitch; // ISO 68-1 external thread depth
        let r_maj = 0.5 * d;
        let r_min = r_maj - depth;
        let n = 40usize; // around
        let per_pitch = 10.0;
        let rows = ((length / pitch) * per_pitch).ceil().max(2.0) as usize;
        let o = self.positions.len() as u32;
        for k in 0..=rows {
            let z = length * k as f64 / rows as f64;
            for i in 0..n {
                let a = std::f64::consts::TAU * i as f64 / n as f64;
                // Helix phase: the crest advances one pitch per turn.
                let ph = (z / pitch - a / std::f64::consts::TAU).rem_euclid(1.0);
                // Trapezoid-ish 60° profile: flat crest and root, straight flanks.
                let tri = (1.0 - (2.0 * ph - 1.0).abs()).clamp(0.0, 1.0);
                let prof = ((tri - 0.125) / 0.75).clamp(0.0, 1.0);
                let mut r = r_min + depth * prof;
                // Chamfered tip.
                r = r.min(r_min + (length - z)).max(r_min * 0.85);
                self.positions
                    .push(add(add(base, scale(axis, z)), add(scale(e1, r * a.cos()), scale(e2, r * a.sin()))));
            }
        }
        let n32 = n as u32;
        for k in 0..rows as u32 {
            for i in 0..n32 {
                let j = (i + 1) % n32;
                let (a0, a1) = (o + k * n32, o + (k + 1) * n32);
                self.triangles.push([a0 + i, a0 + j, a1 + j]);
                self.triangles.push([a0 + i, a1 + j, a1 + i]);
            }
        }
        // End cap at the tip.
        let c = self.positions.len() as u32;
        self.positions.push(add(base, scale(axis, length)));
        let last = o + rows as u32 * n32;
        for i in 0..n32 {
            self.triangles.push([c, last + i, last + (i + 1) % n32]);
        }
    }

    /// Hex prism with 30° chamfers on the selected ends (bolt heads and nuts).
    #[allow(clippy::too_many_arguments)]
    pub fn hex(
        &mut self,
        base: [f64; 3],
        axis: [f64; 3],
        height: f64,
        flats: f64,
        phase: f64,
        chamfer_start: bool,
        chamfer_end: bool,
    ) {
        let axis = unit(axis);
        let r = flats / 3f64.sqrt();
        let c = 0.1 * flats;
        let (z0, z1) = (if chamfer_start { c } else { 0.0 }, height - if chamfer_end { c } else { 0.0 });
        if chamfer_start {
            self.prism(base, axis, c, 0.86 * r, r, 6, phase);
        }
        self.prism(add(base, scale(axis, z0)), axis, z1 - z0, r, r, 6, phase);
        if chamfer_end {
            self.prism(add(base, scale(axis, z1)), axis, c, r, 0.86 * r, 6, phase);
        }
    }

    /// Annular disc (washer) of thickness `t` starting at `base` along `axis`.
    pub fn washer(&mut self, base: [f64; 3], axis: [f64; 3], r_in: f64, r_out: f64, t: f64) {
        let axis = unit(axis);
        let (e1, e2) = basis(axis);
        let n = 40u32;
        let o = self.positions.len() as u32;
        for k in 0..4 {
            let (r, z) = [(r_in, 0.0), (r_out, 0.0), (r_out, t), (r_in, t)][k];
            for i in 0..n {
                let a = std::f64::consts::TAU * i as f64 / n as f64;
                self.positions
                    .push(add(add(base, scale(axis, z)), add(scale(e1, r * a.cos()), scale(e2, r * a.sin()))));
            }
        }
        for k in 0..4u32 {
            let (r0, r1) = (k * n, ((k + 1) % 4) * n);
            for i in 0..n {
                let j = (i + 1) % n;
                self.triangles.push([o + r0 + i, o + r0 + j, o + r1 + j]);
                self.triangles.push([o + r0 + i, o + r1 + j, o + r1 + i]);
            }
        }
    }
}

/// Hex bolt with washer(s) and nut through a hole. `start` is the hole axis point at
/// the hole start, `axis` unit, `length` the hole length, `d` the bolt diameter.
/// The head sits at the end (`head_at_end`) or the start of the hole.
/// With `nut = false` the bolt threads into whatever is on the far side (a support), so
/// the shank continues past the hole instead of ending in a nut.
pub fn bolt(
    start: [f64; 3],
    axis: [f64; 3],
    length: f64,
    hole_radius: f64,
    washer_od: f64,
    head_at_end: bool,
    nut: bool,
) -> Vec<Glyph> {
    let axis = unit(axis);
    // Largest ISO coarse bolt that fits the clearance hole.
    let (d, pitch) = metric_for_hole(2.0 * hole_radius);
    let r = 0.5 * d;
    let head_h = 0.64 * d; // ISO 4017 k ≈ 0.64 d
    let flats = 1.6 * d; // ISO 4017 s ≈ 1.6 d
    let washer_t = 0.18 * d;
    let nut_h = 0.8 * d;
    // Direction pointing out of the part on the head side.
    let (head_base, out) =
        if head_at_end { (add(start, scale(axis, length)), axis) } else { (start, scale(axis, -1.0)) };
    let (nut_base, nut_out) =
        if head_at_end { (start, scale(axis, -1.0)) } else { (add(start, scale(axis, length)), axis) };
    let steel = [0.62, 0.64, 0.68, 1.0];
    let zinc = [0.74, 0.75, 0.72, 1.0];
    let mut shank = Glyph::new(steel, true);
    let protrude = if nut { washer_t + nut_h + 2.0 * pitch } else { 1.5 * d };
    let total = length + protrude + washer_t;
    // Thread from the tip: b = 2d + 6 (ISO 4014), the rest a plain shank under the head.
    let threaded = (2.0 * d + 6.0).min(total);
    let tip = add(nut_base, scale(nut_out, protrude));
    let inward = scale(nut_out, -1.0);
    // The thread runs from the head side towards the tip; build it from its start.
    let thread_start = add(tip, scale(inward, threaded));
    shank.thread(thread_start, nut_out, threaded, d, pitch);
    if total > threaded {
        shank.prism(thread_start, inward, total - threaded, r - 0.3 * pitch, r - 0.3 * pitch, 40, 0.0);
    }
    let mut head = Glyph::new(steel, true);
    head.hex(add(head_base, scale(out, washer_t)), out, head_h, flats, 0.0, false, true);
    let mut washers = Glyph::new(zinc, true);
    washers.washer(head_base, out, 0.55 * d, 0.5 * washer_od, washer_t);
    let mut parts = vec![shank, head];
    if nut {
        washers.washer(nut_base, nut_out, 0.55 * d, 0.5 * washer_od, washer_t);
        let mut n = Glyph::new(steel, true);
        n.hex(add(nut_base, scale(nut_out, washer_t)), nut_out, nut_h, flats, std::f64::consts::PI / 6.0, true, true);
        parts.push(n);
    }
    parts.push(washers);
    parts
}

/// ISO 261 coarse threads: (nominal diameter, pitch).
pub const METRIC_COARSE: [(f64, f64); 12] = [
    (2.0, 0.4),
    (2.5, 0.45),
    (3.0, 0.5),
    (4.0, 0.7),
    (5.0, 0.8),
    (6.0, 1.0),
    (8.0, 1.25),
    (10.0, 1.5),
    (12.0, 1.75),
    (16.0, 2.0),
    (20.0, 2.5),
    (24.0, 3.0),
];

/// Largest coarse bolt fitting a clearance hole of this diameter.
pub fn metric_for_hole(hole_d: f64) -> (f64, f64) {
    METRIC_COARSE.iter().copied().rfind(|m| m.0 <= hole_d * 0.98).unwrap_or((0.9 * hole_d, 0.15 * hole_d))
}

pub fn arrow(tip: [f64; 3], dir: [f64; 3], length: f64, color: [f32; 4]) -> Glyph {
    let dir = unit(dir);
    let head = 0.3 * length;
    let mut g = Glyph::new(color, false);
    let tail = add(tip, scale(dir, -length));
    g.prism(tail, dir, length - head, 0.04 * length, 0.04 * length, 16, 0.0);
    g.prism(add(tip, scale(dir, -head)), dir, head, 0.12 * length, 0.0, 20, 0.0);
    g
}

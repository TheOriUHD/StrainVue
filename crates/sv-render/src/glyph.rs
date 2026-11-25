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
    let d = 2.0 * hole_radius * 0.92; // shank slightly smaller than the hole
    let r = 0.5 * d;
    let head_h = 0.64 * d; // ISO 4017 k ≈ 0.64 d
    let flats = 1.6 * d; // ISO 4017 s ≈ 1.6 d
    let r_hex = flats / 3f64.sqrt(); // circumradius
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
    let protrude = if nut { washer_t + nut_h + 0.6 * d } else { 1.5 * d };
    shank.prism(
        add(nut_base, scale(nut_out, protrude)),
        scale(nut_out, -1.0),
        length + protrude + washer_t,
        r,
        r,
        32,
        0.0,
    );
    let mut head = Glyph::new(steel, true);
    head.prism(add(head_base, scale(out, washer_t)), out, head_h, r_hex, r_hex, 6, 0.0);
    let mut washers = Glyph::new(zinc, true);
    washers.washer(head_base, out, 0.55 * d, 0.5 * washer_od, washer_t);
    let mut parts = vec![shank, head];
    if nut {
        washers.washer(nut_base, nut_out, 0.55 * d, 0.5 * washer_od, washer_t);
        let mut n = Glyph::new(steel, true);
        n.prism(add(nut_base, scale(nut_out, washer_t)), nut_out, nut_h, r_hex, r_hex, 6, std::f64::consts::PI / 6.0);
        parts.push(n);
    }
    parts.push(washers);
    parts
}

/// Arrow from `tail` along `dir` with total `length`.
pub fn arrow(tip: [f64; 3], dir: [f64; 3], length: f64, color: [f32; 4]) -> Glyph {
    let dir = unit(dir);
    let head = 0.3 * length;
    let mut g = Glyph::new(color, false);
    let tail = add(tip, scale(dir, -length));
    g.prism(tail, dir, length - head, 0.04 * length, 0.04 * length, 16, 0.0);
    g.prism(add(tip, scale(dir, -head)), dir, head, 0.12 * length, 0.0, 20, 0.0);
    g
}

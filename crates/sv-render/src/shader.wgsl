// StrainVue surface shader: deformed shape, contour colouring, section clipping.

struct Uniforms {
    view_proj: mat4x4<f32>,
    // x: deformation scale
    deform: vec4<f32>,
    // x: min, y: max, z: mode (0 plain, 1 contour), w: bands (0 = smooth)
    range: vec4<f32>,
    // xyz: plane normal, w: offset (positions are relative to the model centre)
    clip: vec4<f32>,
    // x: clip enabled, y: is cap pass
    flags: vec4<f32>,
    light: vec4<f32>,
    base_color: vec4<f32>,
    edge_color: vec4<f32>,
    // Eye position (model-centred coordinates).
    eye: vec4<f32>,
    bg_top: vec4<f32>,
    bg_bottom: vec4<f32>,
    // x: grid fade radius
    grid: vec4<f32>,
    // xyz: print build direction, w: layer height (0 = no layer lines)
    layers: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: Uniforms;

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) scalar: f32,
    @location(2) highlight: f32,
};

@vertex
fn vs(@location(0) pos: vec3<f32>, @location(1) disp: vec3<f32>, @location(2) scalar: f32, @location(3) highlight: f32) -> VsOut {
    var o: VsOut;
    let p = pos + u.deform.x * disp;
    o.world = p;
    o.clip_pos = u.view_proj * vec4<f32>(p, 1.0);
    o.scalar = scalar;
    o.highlight = highlight;
    return o;
}

// Turbo colormap, polynomial fit (Mikhailov 2019, Apache-2.0).
fn turbo(x_in: f32) -> vec3<f32> {
    let x = clamp(x_in, 0.0, 1.0);
    let r4 = vec4<f32>(0.13572138, 4.61539260, -42.66032258, 132.13108234);
    let g4 = vec4<f32>(0.09140261, 2.19418839, 4.84296658, -14.18503333);
    let b4 = vec4<f32>(0.10667330, 12.64194608, -60.58204836, 110.36276771);
    let r2 = vec2<f32>(-152.94239396, 59.28637943);
    let g2 = vec2<f32>(4.27729857, 2.82956604);
    let b2 = vec2<f32>(-89.90310912, 27.34824973);
    let v4 = vec4<f32>(1.0, x, x * x, x * x * x);
    let v2 = v4.zw * v4.z;
    return clamp(vec3<f32>(dot(v4, r4) + dot(v2, r2), dot(v4, g4) + dot(v2, g2), dot(v4, b4) + dot(v2, b2)), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn clipped(p: vec3<f32>) -> bool {
    return u.flags.x > 0.5 && dot(u.clip.xyz, p) > u.clip.w;
}

@fragment
fn fs(in: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if (u.flags.y < 0.5 && clipped(in.world)) {
        discard;
    }
    var n = normalize(cross(dpdx(in.world), dpdy(in.world)));
    let v = normalize(u.eye.xyz - in.world);
    if (dot(n, v) < 0.0) { n = -n; }
    var base = u.base_color.rgb;
    if (u.range.z > 0.5) {
        var t = (in.scalar - u.range.x) / max(u.range.y - u.range.x, 1e-30);
        if (u.range.w > 0.5) {
            t = (floor(clamp(t, 0.0, 0.99999) * u.range.w) + 0.5) / u.range.w;
        }
        base = turbo(t);
    }
    // Highlight: 1 = selected / hovered (white lift), 2 = support (blue), 3 = load (amber), 4 = bolt contact (teal).
    // Categories are per vertex; only tint where the interpolated value is near a whole
    // category so borders between categories stay clean (no blended "in-between" colour).
    let hcat = round(in.highlight);
    if (hcat > 0.5 && abs(in.highlight - hcat) < 0.2) {
        // 1 = hovered / selected: a light lift towards white.
        var tint = vec3<f32>(0.95, 0.97, 1.0);
        var amount = 0.42;
        if (hcat > 1.5 && hcat < 2.5) { tint = vec3<f32>(0.25, 0.55, 0.95); amount = 0.55; }
        if (hcat > 2.5 && hcat < 3.5) { tint = vec3<f32>(0.95, 0.62, 0.22); amount = 0.45; }
        if (hcat > 3.5) { tint = vec3<f32>(0.25, 0.80, 0.75); amount = 0.55; }
        base = mix(base, tint, amount);
    }
    // 3D-print layer lines: a shallow groove every layer height along the build direction,
    // faded out where layers get closer than a few pixels (no moiré when zoomed out).
    var groove = 0.0;
    if (u.layers.w > 0.0 && u.range.z < 0.5) {
        let s0 = dot(in.world, u.layers.xyz) / u.layers.w + u.flags.z;
        // Zoomed out, draw every 2nd/4th/8th… layer so lines stay ~6 px apart; zoomed in,
        // every real layer.
        let n = exp2(max(ceil(log2(fwidth(s0) * 6.0)), 0.0));
        let s = s0 / n;
        let w = fwidth(s);
        let f = fract(s);
        let d = min(f, 1.0 - f);
        let visible = 1.0 - smoothstep(0.2, 0.45, w);
        let line = 1.0 - smoothstep(0.0, max(1.4 * w, 0.06), d);
        // Rounded bead profile between grooves, plus the dark groove itself.
        let bead = 0.5 - 0.5 * cos(6.2831853 * s);
        groove = visible * (0.45 * line + 0.08 * bead);
    }
    // Studio lighting: hemisphere ambient (sky above, floor below) + key light + soft specular.
    let l = normalize(u.light.xyz);
    let hemi = mix(0.30, 0.48, 0.5 + 0.5 * n.z);
    let diffuse = max(dot(n, l), 0.0) * 0.58;
    let h = normalize(l + v);
    let spec = pow(max(dot(n, h), 0.0), 48.0) * 0.18;
    var color = base * (hemi + diffuse) * (1.0 - groove) + vec3<f32>(spec);
    if (!front && u.flags.y < 0.5) {
        // Inside of the shell seen through a cut: darken.
        color = color * 0.45;
    }
    return vec4<f32>(color, 1.0);
}

@vertex
fn vs_edge(@location(0) pos: vec3<f32>, @location(1) disp: vec3<f32>) -> VsOut {
    var o: VsOut;
    let p = pos + u.deform.x * disp;
    o.world = p;
    var c = u.view_proj * vec4<f32>(p, 1.0);
    c.z = c.z - 2e-4 * c.w; // pull lines in front of their faces
    o.clip_pos = c;
    o.scalar = 0.0;
    o.highlight = 0.0;
    return o;
}

@fragment
fn fs_edge(in: VsOut) -> @location(0) vec4<f32> {
    if (clipped(in.world)) {
        discard;
    }
    return u.edge_color;
}

// ---- environment ----

struct BgOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) t: f32,
};

@vertex
fn vs_bg(@builtin(vertex_index) i: u32) -> BgOut {
    // One triangle covering the screen.
    let x = f32((i << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(i & 2u) * 2.0 - 1.0;
    var o: BgOut;
    o.pos = vec4<f32>(x, y, 1.0, 1.0);
    o.t = 0.5 * (y + 1.0);
    return o;
}

@fragment
fn fs_bg(in: BgOut) -> @location(0) vec4<f32> {
    return vec4<f32>(mix(u.bg_bottom.rgb, u.bg_top.rgb, in.t), 1.0);
}

struct GridOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_grid(@location(0) pos: vec3<f32>, @location(1) color: vec4<f32>) -> GridOut {
    var o: GridOut;
    o.pos = u.view_proj * vec4<f32>(pos, 1.0);
    o.world = pos;
    o.color = color;
    return o;
}

@fragment
fn fs_grid(in: GridOut) -> @location(0) vec4<f32> {
    let d = length(in.world.xy);
    let fade = 1.0 - smoothstep(0.35 * u.grid.x, u.grid.x, d);
    return vec4<f32>(in.color.rgb, in.color.a * fade);
}

// ---- annotations (bolts, arrows): flat-shaded, clipped by the section plane ----

@vertex
fn vs_glyph(@location(0) pos: vec3<f32>, @location(1) color: vec4<f32>) -> GridOut {
    var o: GridOut;
    o.pos = u.view_proj * vec4<f32>(pos, 1.0);
    o.world = pos;
    o.color = color;
    return o;
}

@fragment
fn fs_glyph(in: GridOut) -> @location(0) vec4<f32> {
    if (clipped(in.world)) {
        discard;
    }
    var n = normalize(cross(dpdx(in.world), dpdy(in.world)));
    let v = normalize(u.eye.xyz - in.world);
    if (dot(n, v) < 0.0) { n = -n; }
    let l = normalize(u.light.xyz);
    let hemi = mix(0.32, 0.50, 0.5 + 0.5 * n.z);
    let diffuse = max(dot(n, l), 0.0) * 0.55;
    let h = normalize(l + v);
    let spec = pow(max(dot(n, h), 0.0), 64.0) * 0.45;
    let alpha = min(in.color.a, u.grid.y);
    return vec4<f32>(in.color.rgb * (hemi + diffuse) + vec3<f32>(spec), alpha);
}

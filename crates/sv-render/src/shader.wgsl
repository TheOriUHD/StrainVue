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
    var base = u.base_color.rgb;
    if (u.range.z > 0.5) {
        var t = (in.scalar - u.range.x) / max(u.range.y - u.range.x, 1e-30);
        if (u.range.w > 0.5) {
            t = (floor(clamp(t, 0.0, 0.99999) * u.range.w) + 0.5) / u.range.w;
        }
        base = turbo(t);
    }
    base = mix(base, vec3<f32>(1.0, 0.55, 0.1), clamp(in.highlight, 0.0, 1.0) * 0.75);
    let diffuse = abs(dot(n, normalize(u.light.xyz)));
    var shade = 0.38 + 0.62 * diffuse;
    if (!front && u.flags.y < 0.5) {
        // Inside of the shell seen through a cut: darken.
        shade = shade * 0.45;
    }
    return vec4<f32>(base * shade, 1.0);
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

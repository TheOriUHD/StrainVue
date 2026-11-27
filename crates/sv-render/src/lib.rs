//! StrainVue renderer: draws result surfaces with wgpu (Metal, Vulkan, DX12, GL)
//! into an offscreen texture, used by the desktop app and for headless PNG
//! export from the CLI.

pub mod camera;
pub mod glyph;
pub mod surface;

use anyhow::{Context, Result};
use bytemuck::{Pod, Zeroable};
use camera::Camera;
use glam::{DMat4, DVec3};
use surface::{Slice, Surface};
use wgpu::util::DeviceExt;

pub const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const SAMPLES: u32 = 4;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    view_proj: [[f32; 4]; 4],
    deform: [f32; 4],
    range: [f32; 4],
    clip: [f32; 4],
    flags: [f32; 4],
    light: [f32; 4],
    base_color: [f32; 4],
    edge_color: [f32; 4],
    eye: [f32; 4],
    bg_top: [f32; 4],
    bg_bottom: [f32; 4],
    grid: [f32; 4],
    layers: [f32; 4],
    infill: [f32; 4],
    infill_axis: [f32; 4],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ColorMode {
    /// Uniform grey CAD look.
    Plain,
    /// Turbo contour of the scalar field between min and max; `bands` = 0 for smooth.
    Contour { min: f32, max: f32, bands: u32 },
}

#[derive(Clone, Copy, Debug)]
pub struct ViewParams {
    pub camera: Camera,
    pub deform_scale: f32,
    pub color: ColorMode,
    /// Section plane: keep the side where n·x ≤ offset.
    pub clip: Option<([f64; 3], f64)>,
    pub show_edges: bool,
    /// Background colour at the top (and bottom: same for a flat backdrop), linear RGB.
    pub background: [f64; 4],
    pub background_bottom: [f64; 4],
    /// Draw the ground grid under the part.
    pub show_grid: bool,
    /// Bolt hardware: shown solid, see-through, or hidden.
    pub hardware: HardwareMode,
    /// 3D-print layer lines: build direction (unit) and layer height (mm).
    pub layers: Option<([f64; 3], f64)>,
    /// Printed infill drawn on the section cap (where the cap's core value is > 0).
    pub infill: Option<Infill>,
}

/// Infill patterns the section view can draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InfillPattern {
    Grid = 1,
    Lines = 2,
    Triangles = 3,
    Cubic = 4,
    Gyroid = 5,
    Honeycomb = 6,
    Lightning = 7,
}

impl InfillPattern {
    /// From a slicer pattern name (PrusaSlicer / Orca / Bambu Studio spellings).
    pub fn from_name(name: &str) -> InfillPattern {
        let n = name.to_ascii_lowercase().replace(['-', '_', ' '], "");
        match n.as_str() {
            "grid" | "crosshatch" => InfillPattern::Grid,
            "rectilinear" | "lines" | "line" | "alignedrectilinear" | "zigzag" | "monotonic" => InfillPattern::Lines,
            "triangles" | "triangle" | "stars" | "tritriangles" => InfillPattern::Triangles,
            "cubic" | "adaptivecubic" | "supportcubic" | "quartercubic" => InfillPattern::Cubic,
            "honeycomb" | "3dhoneycomb" | "honeycomb3d" => InfillPattern::Honeycomb,
            "lightning" => InfillPattern::Lightning,
            _ => InfillPattern::Gyroid,
        }
    }
}

/// How to draw printed infill on a section cut.
#[derive(Clone, Copy, Debug)]
pub struct Infill {
    pub pattern: InfillPattern,
    /// Pattern repeat (mm).
    pub spacing: f64,
    /// Extrusion line width (mm).
    pub line_width: f64,
    /// Build direction (unit).
    pub axis: [f64; 3],
    /// Layer height (mm), for patterns that alternate per layer.
    pub layer_height: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum HardwareMode {
    #[default]
    Solid,
    Transparent,
    Hidden,
}

struct GpuMesh {
    pos: wgpu::Buffer,
    disp: wgpu::Buffer,
    scalar: wgpu::Buffer,
    highlight: wgpu::Buffer,
    index: wgpu::Buffer,
    count: u32,
    vertices: usize,
}

struct Target {
    size: (u32, u32),
    msaa: wgpu::TextureView,
    resolve: wgpu::Texture,
    resolve_view: wgpu::TextureView,
    depth: wgpu::TextureView,
}

pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface_pipeline: wgpu::RenderPipeline,
    edge_pipeline: wgpu::RenderPipeline,
    bg_pipeline: wgpu::RenderPipeline,
    grid_pipeline: wgpu::RenderPipeline,
    grid: Option<(wgpu::Buffer, u32)>,
    grid_extent: f32,
    glyph_opaque: wgpu::RenderPipeline,
    glyph_blend: wgpu::RenderPipeline,
    glyphs: Vec<(wgpu::Buffer, wgpu::Buffer, u32, bool, f32)>,
    uniform: wgpu::Buffer,
    cap_uniform: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    cap_bind_group: wgpu::BindGroup,
    surface: Option<GpuMesh>,
    edges: Option<(wgpu::Buffer, u32)>,
    cap: Option<GpuMesh>,
    target: Option<Target>,
    center: [f64; 3],
    radius: f64,
}

fn vertex_layouts() -> [wgpu::VertexBufferLayout<'static>; 4] {
    const POS: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![0 => Float32x3];
    const DISP: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![1 => Float32x3];
    const SCALAR: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![2 => Float32];
    const HIGHLIGHT: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![3 => Float32];
    let l = |stride: u64, attrs: &'static [wgpu::VertexAttribute]| wgpu::VertexBufferLayout {
        array_stride: stride,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: attrs,
    };
    [l(12, &POS), l(12, &DISP), l(4, &SCALAR), l(4, &HIGHLIGHT)]
}

impl Renderer {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue) -> Renderer {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("strainvue surface shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("uniforms"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("strainvue layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let layouts = vertex_layouts();
        let depth = wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: Default::default(),
            bias: Default::default(),
        };
        let layouts: Vec<Option<wgpu::VertexBufferLayout>> = layouts.into_iter().map(Some).collect();
        let pipeline = |label, vs, fs, buffers: &[Option<wgpu::VertexBufferLayout>], topology| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers,
                },
                primitive: wgpu::PrimitiveState { topology, cull_mode: None, ..Default::default() },
                depth_stencil: Some(depth.clone()),
                multisample: wgpu::MultisampleState { count: SAMPLES, ..Default::default() },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: COLOR_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let surface_pipeline = pipeline("surface", "vs", "fs", &layouts, wgpu::PrimitiveTopology::TriangleList);
        let edge_pipeline = pipeline("edges", "vs_edge", "fs_edge", &layouts[..2], wgpu::PrimitiveTopology::LineList);
        let blend_target = [Some(wgpu::ColorTargetState {
            format: COLOR_FORMAT,
            blend: Some(wgpu::BlendState::ALPHA_BLENDING),
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let opaque_target =
            [Some(wgpu::ColorTargetState { format: COLOR_FORMAT, blend: None, write_mask: wgpu::ColorWrites::ALL })];
        let env_pipeline = |label,
                            vs,
                            fs,
                            buffers: &[Option<wgpu::VertexBufferLayout>],
                            topology,
                            targets: &[Option<wgpu::ColorTargetState>],
                            depth_compare| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers,
                },
                primitive: wgpu::PrimitiveState { topology, cull_mode: None, ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(depth_compare),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState { count: SAMPLES, ..Default::default() },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets,
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        const GRID_ATTRS: [wgpu::VertexAttribute; 2] = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4];
        let grid_layout = [Some(wgpu::VertexBufferLayout {
            array_stride: 28,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &GRID_ATTRS,
        })];
        let bg_pipeline = env_pipeline(
            "background",
            "vs_bg",
            "fs_bg",
            &[],
            wgpu::PrimitiveTopology::TriangleList,
            &opaque_target,
            wgpu::CompareFunction::Always,
        );
        let grid_pipeline = env_pipeline(
            "grid",
            "vs_grid",
            "fs_grid",
            &grid_layout,
            wgpu::PrimitiveTopology::LineList,
            &blend_target,
            wgpu::CompareFunction::LessEqual,
        );
        let glyph_layout = grid_layout.clone();
        let glyph_pipeline = |label, write: bool, targets: &[Option<wgpu::ColorTargetState>]| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_glyph"),
                    compilation_options: Default::default(),
                    buffers: &glyph_layout,
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(write),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState { count: SAMPLES, ..Default::default() },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_glyph"),
                    compilation_options: Default::default(),
                    targets,
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let glyph_opaque = glyph_pipeline("glyphs", true, &opaque_target);
        let glyph_blend = glyph_pipeline("glyphs (see-through)", false, &blend_target);
        let mk_uniform = |label| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: std::mem::size_of::<Uniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let uniform = mk_uniform("uniforms");
        let cap_uniform = mk_uniform("cap uniforms");
        let mk_bg = |buf: &wgpu::Buffer| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &bgl,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() }],
            })
        };
        let bind_group = mk_bg(&uniform);
        let cap_bind_group = mk_bg(&cap_uniform);
        Renderer {
            surface_pipeline,
            edge_pipeline,
            bg_pipeline,
            grid_pipeline,
            grid: None,
            grid_extent: 1.0,
            glyph_opaque,
            glyph_blend,
            glyphs: Vec::new(),
            bind_group,
            cap_bind_group,
            uniform,
            cap_uniform,
            device,
            queue,
            surface: None,
            edges: None,
            cap: None,
            target: None,
            center: [0.0; 3],
            radius: 1.0,
        }
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    fn upload(&self, label: &str, positions: &[[f32; 3]], indices: &[u32]) -> GpuMesh {
        let n = positions.len();
        let buf = |data: &[u8], usage| {
            self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: data,
                usage: usage | wgpu::BufferUsages::COPY_DST,
            })
        };
        let zeros3 = vec![[0f32; 3]; n.max(1)];
        let zeros1 = vec![0f32; n.max(1)];
        let idx: &[u32] = if indices.is_empty() { &[0, 0, 0] } else { indices };
        GpuMesh {
            pos: buf(bytemuck::cast_slice(if n == 0 { &zeros3[..1] } else { positions }), wgpu::BufferUsages::VERTEX),
            disp: buf(bytemuck::cast_slice(&zeros3), wgpu::BufferUsages::VERTEX),
            scalar: buf(bytemuck::cast_slice(&zeros1), wgpu::BufferUsages::VERTEX),
            highlight: buf(bytemuck::cast_slice(&zeros1), wgpu::BufferUsages::VERTEX),
            index: buf(bytemuck::cast_slice(idx), wgpu::BufferUsages::INDEX),
            count: indices.len() as u32,
            vertices: n,
        }
    }

    fn local(&self, p: [f64; 3]) -> [f32; 3] {
        [(p[0] - self.center[0]) as f32, (p[1] - self.center[1]) as f32, (p[2] - self.center[2]) as f32]
    }

    /// Upload a new surface (clears fields, highlight and section cap).
    pub fn set_surface(&mut self, s: &Surface) {
        self.center = s.center();
        self.radius = s.radius();
        let pos: Vec<[f32; 3]> = s.position.iter().map(|&p| self.local(p)).collect();
        let idx: Vec<u32> = s.triangles.iter().flatten().copied().collect();
        self.surface = Some(self.upload("surface", &pos, &idx));
        let edges: Vec<u32> = s.edges.iter().flatten().copied().collect();
        self.edges = (!edges.is_empty()).then(|| {
            let b = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("edges"),
                contents: bytemuck::cast_slice(&edges),
                usage: wgpu::BufferUsages::INDEX,
            });
            (b, edges.len() as u32)
        });
        self.cap = None;
        self.build_grid(s);
    }

    /// Ground grid in the plane just below the part (world Z up), centred under it.
    fn build_grid(&mut self, s: &Surface) {
        let (lo, _) = s.bbox;
        let r = s.radius();
        let extent = 4.0 * r;
        // Nice spacing (1, 2, 5 × 10^k) giving about 40 cells across the grid.
        let raw = 2.0 * extent / 40.0;
        let mag = 10f64.powf(raw.log10().floor());
        let step = [1.0, 2.0, 5.0, 10.0].iter().map(|m| m * mag).find(|&v| v >= raw).unwrap_or(10.0 * mag);
        let c = self.center;
        let z = lo[2] - 1e-3 * r - c[2];
        let mut v: Vec<f32> = Vec::new();
        let mut line = |a: [f64; 2], b: [f64; 2], rgba: [f32; 4]| {
            for p in [a, b] {
                v.extend_from_slice(&[p[0] as f32, p[1] as f32, z as f32]);
                v.extend_from_slice(&rgba);
            }
        };
        // Align lines to the world grid so they do not swim as parts change.
        let first = |o: f64| ((o - extent) / step).ceil() as i64;
        let last = |o: f64| ((o + extent) / step).floor() as i64;
        let minor = [0.55, 0.58, 0.63, 0.22];
        let major = [0.62, 0.65, 0.70, 0.45];
        for i in first(c[0])..=last(c[0]) {
            let x = i as f64 * step - c[0];
            let col = if i % 5 == 0 { major } else { minor };
            if i == 0 {
                line([x, -extent], [x, extent], [0.33, 0.75, 0.38, 0.85]); // world Y axis (green)
            } else {
                line([x, -extent], [x, extent], col);
            }
        }
        for j in first(c[1])..=last(c[1]) {
            let y = j as f64 * step - c[1];
            let col = if j % 5 == 0 { major } else { minor };
            if j == 0 {
                line([-extent, y], [extent, y], [0.90, 0.32, 0.30, 0.85]); // world X axis (red)
            } else {
                line([-extent, y], [extent, y], col);
            }
        }
        let n = (v.len() / 7) as u32;
        let buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("grid"),
            contents: bytemuck::cast_slice(&v),
            usage: wgpu::BufferUsages::VERTEX,
        });
        self.grid = Some((buf, n));
        self.grid_extent = extent as f32;
    }

    /// Replace the annotation geometry (bolts, arrows).
    pub fn set_glyphs(&mut self, glyphs: &[glyph::Glyph]) {
        self.glyphs = glyphs
            .iter()
            .filter(|g| !g.triangles.is_empty())
            .map(|g| {
                let mut v: Vec<f32> = Vec::with_capacity(7 * g.positions.len());
                for &p in &g.positions {
                    let l = self.local(p);
                    v.extend_from_slice(&[l[0], l[1], l[2], g.color[0], g.color[1], g.color[2], g.color[3]]);
                }
                let idx: Vec<u32> = g.triangles.iter().flatten().copied().collect();
                let vb = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("glyph"),
                    contents: bytemuck::cast_slice(&v),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                let ib = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("glyph idx"),
                    contents: bytemuck::cast_slice(&idx),
                    usage: wgpu::BufferUsages::INDEX,
                });
                (vb, ib, idx.len() as u32, g.hardware, g.color[3])
            })
            .collect();
    }

    fn write(&self, buf: &wgpu::Buffer, data: &[u8]) {
        self.queue.write_buffer(buf, 0, data);
    }

    /// Per-surface-vertex displacement (model units), or `None` to clear.
    pub fn set_displacement(&mut self, d: Option<&[[f32; 3]]>) {
        if let Some(m) = &self.surface {
            let zeros = vec![[0f32; 3]; m.vertices];
            let d = d.unwrap_or(&zeros);
            assert_eq!(d.len(), m.vertices);
            self.write(&m.disp, bytemuck::cast_slice(d));
        }
    }

    pub fn set_scalar(&mut self, v: &[f32]) {
        if let Some(m) = &self.surface {
            assert_eq!(v.len(), m.vertices);
            self.write(&m.scalar, bytemuck::cast_slice(v));
        }
    }

    pub fn set_highlight(&mut self, v: &[f32]) {
        if let Some(m) = &self.surface {
            assert_eq!(v.len(), m.vertices);
            self.write(&m.highlight, bytemuck::cast_slice(v));
        }
    }

    /// Section cap geometry (from [`surface::slice`]), or `None`.
    pub fn set_cap(&mut self, slice: Option<&Slice>) {
        self.cap = slice.filter(|s| !s.triangles.is_empty()).map(|s| {
            let pos: Vec<[f32; 3]> = s.position.iter().map(|&p| self.local(p)).collect();
            let idx: Vec<u32> = s.triangles.iter().flatten().copied().collect();
            let m = self.upload("cap", &pos, &idx);
            self.write(&m.disp, bytemuck::cast_slice(&s.displacement));
            self.write(&m.scalar, bytemuck::cast_slice(&s.scalar));
            if s.core.len() == s.position.len() {
                self.write(&m.highlight, bytemuck::cast_slice(&s.core));
            }
            m
        });
    }

    pub fn radius(&self) -> f64 {
        self.radius
    }

    pub fn center(&self) -> [f64; 3] {
        self.center
    }

    fn ensure_target(&mut self, size: (u32, u32)) {
        if self.target.as_ref().is_some_and(|t| t.size == size) {
            return;
        }
        let extent = wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 };
        let tex = |label, format, samples, usage| {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: extent,
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let msaa = tex("msaa", COLOR_FORMAT, SAMPLES, wgpu::TextureUsages::RENDER_ATTACHMENT);
        let resolve = tex(
            "resolve",
            COLOR_FORMAT,
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );
        let depth = tex("depth", DEPTH_FORMAT, SAMPLES, wgpu::TextureUsages::RENDER_ATTACHMENT);
        self.target = Some(Target {
            size,
            msaa: msaa.create_view(&Default::default()),
            resolve_view: resolve.create_view(&Default::default()),
            resolve,
            depth: depth.create_view(&Default::default()),
        });
    }

    fn uniforms(&self, p: &ViewParams, aspect: f64, cap: bool) -> Uniforms {
        let c = DVec3::from(self.center);
        let vp: DMat4 = p.camera.proj(aspect, self.radius) * p.camera.view() * DMat4::from_translation(c);
        let (mode, min, max, bands) = match p.color {
            ColorMode::Plain => (0.0, 0.0, 1.0, 0.0),
            ColorMode::Contour { min, max, bands } => (1.0, min, max, bands as f32),
        };
        let (clip, on) = match p.clip {
            Some((n, d)) => {
                let off = d - (n[0] * c.x + n[1] * c.y + n[2] * c.z);
                ([n[0] as f32, n[1] as f32, n[2] as f32, off as f32], 1.0)
            }
            None => ([0.0; 4], 0.0),
        };
        // Key light above and to the left of the eye, in camera space.
        let light = (p.camera.back() + 0.45 * p.camera.up() - 0.35 * p.camera.right()).normalize();
        // Orthographic: every view ray is parallel, so light the part as if seen from far away.
        let eye =
            if p.camera.ortho { p.camera.target + 1e3 * p.camera.distance * p.camera.back() } else { p.camera.eye() }
                - c;
        let f = |v: [f64; 4]| [v[0] as f32, v[1] as f32, v[2] as f32, v[3] as f32];
        Uniforms {
            view_proj: vp.as_mat4().to_cols_array_2d(),
            deform: [p.deform_scale, 0.0, 0.0, 0.0],
            range: [min, max, mode, bands],
            clip,
            // z: layer phase, so lines sit at whole layers measured from the origin.
            flags: [
                on,
                if cap { 1.0 } else { 0.0 },
                p.layers.map_or(0.0, |(d, h)| ((d[0] * c.x + d[1] * c.y + d[2] * c.z) / h).fract() as f32),
                0.0,
            ],
            light: [light.x as f32, light.y as f32, light.z as f32, 0.0],
            base_color: [0.70, 0.72, 0.75, 1.0],
            edge_color: [0.10, 0.11, 0.13, 1.0],
            eye: [eye.x as f32, eye.y as f32, eye.z as f32, 1.0],
            bg_top: f(p.background),
            bg_bottom: f(p.background_bottom),
            grid: [self.grid_extent, if p.hardware == HardwareMode::Transparent { 0.28 } else { 1.0 }, 0.0, 0.0],
            layers: match p.layers {
                Some((d, h)) => [d[0] as f32, d[1] as f32, d[2] as f32, h as f32],
                None => [0.0; 4],
            },
            infill: p.infill.map_or([0.0; 4], |i| {
                [
                    i.pattern as u32 as f32,
                    i.spacing.max(0.05) as f32,
                    i.line_width as f32,
                    i.layer_height.max(0.01) as f32,
                ]
            }),
            infill_axis: p.infill.map_or([0.0, 0.0, 1.0, 0.0], |i| {
                let a = i.axis;
                // Pattern phase so it stays put on the part as the view is re-centred.
                let ph = a[0] * c.x + a[1] * c.y + a[2] * c.z;
                [a[0] as f32, a[1] as f32, a[2] as f32, ph as f32]
            }),
        }
    }

    /// Render into the offscreen target and return its (single-sample) view.
    pub fn render(&mut self, size: (u32, u32), p: &ViewParams) -> &wgpu::TextureView {
        let size = (size.0.max(1), size.1.max(1));
        self.ensure_target(size);
        let aspect = size.0 as f64 / size.1 as f64;
        self.write(&self.uniform, bytemuck::bytes_of(&self.uniforms(p, aspect, false)));
        self.write(&self.cap_uniform, bytemuck::bytes_of(&self.uniforms(p, aspect, true)));
        let t = self.target.as_ref().unwrap();
        let mut enc =
            self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("strainvue frame") });
        {
            let bg = p.background;
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("strainvue pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &t.msaa,
                    depth_slice: None,
                    resolve_target: Some(&t.resolve_view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r: bg[0], g: bg[1], b: bg[2], a: bg[3] }),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &t.depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Discard }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let draw = |pass: &mut wgpu::RenderPass, m: &GpuMesh| {
                pass.set_vertex_buffer(0, m.pos.slice(..));
                pass.set_vertex_buffer(1, m.disp.slice(..));
                pass.set_vertex_buffer(2, m.scalar.slice(..));
                pass.set_vertex_buffer(3, m.highlight.slice(..));
                pass.set_index_buffer(m.index.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..m.count, 0, 0..1);
            };
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_pipeline(&self.bg_pipeline);
            pass.draw(0..3, 0..1);
            if let Some(m) = &self.surface {
                pass.set_pipeline(&self.surface_pipeline);
                pass.set_bind_group(0, &self.bind_group, &[]);
                draw(&mut pass, m);
                if p.show_edges
                    && let Some((edges, n)) = &self.edges
                {
                    pass.set_pipeline(&self.edge_pipeline);
                    pass.set_vertex_buffer(0, m.pos.slice(..));
                    pass.set_vertex_buffer(1, m.disp.slice(..));
                    pass.set_index_buffer(edges.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..*n, 0, 0..1);
                }
            }
            if let (Some(c), Some(_)) = (&self.cap, p.clip) {
                pass.set_pipeline(&self.surface_pipeline);
                pass.set_bind_group(0, &self.cap_bind_group, &[]);
                draw(&mut pass, c);
            }
            // Annotations: opaque ones first, then see-through hardware.
            pass.set_bind_group(0, &self.bind_group, &[]);
            for transparent_pass in [false, true] {
                for (vb, ib, n, hardware, alpha) in &self.glyphs {
                    let see_through = *alpha < 1.0 || (*hardware && p.hardware == HardwareMode::Transparent);
                    if (*hardware && p.hardware == HardwareMode::Hidden) || see_through != transparent_pass {
                        continue;
                    }
                    pass.set_pipeline(if see_through { &self.glyph_blend } else { &self.glyph_opaque });
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..*n, 0, 0..1);
                }
            }
            // Grid last: depth-tested against the part, alpha-blended, no depth writes.
            if let (true, Some((buf, n))) = (p.show_grid, &self.grid) {
                pass.set_pipeline(&self.grid_pipeline);
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_vertex_buffer(0, buf.slice(..));
                pass.draw(0..*n, 0..1);
            }
        }
        self.queue.submit([enc.finish()]);
        &self.target.as_ref().unwrap().resolve_view
    }

    /// Read back the last rendered frame as tightly packed RGBA8 (sRGB).
    pub fn read_rgba(&self) -> Result<(u32, u32, Vec<u8>)> {
        let t = self.target.as_ref().context("nothing rendered yet")?;
        let (w, h) = t.size;
        let row = 4 * w;
        let padded = row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: (padded * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            t.resolve.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(h) },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.queue.submit([enc.finish()]);
        let slice = buf.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device.poll(wgpu::PollType::wait_indefinitely()).context("waiting for GPU")?;
        rx.recv().context("readback channel closed")?.context("mapping readback buffer")?;
        let data = slice.get_mapped_range().map_err(|e| anyhow::anyhow!("mapping readback buffer: {e:?}"))?;
        let mut out = Vec::with_capacity((row * h) as usize);
        for y in 0..h as usize {
            out.extend_from_slice(&data[y * padded as usize..y * padded as usize + row as usize]);
        }
        drop(data);
        buf.unmap();
        Ok((w, h, out))
    }
}

/// Create a GPU device without a window (for CLI image export).
pub fn headless_device() -> Result<(wgpu::Device, wgpu::Queue, String)> {
    pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                ..Default::default()
            })
            .await
            .context("no GPU adapter available for rendering")?;
        let info = adapter.get_info();
        let (device, queue) =
            adapter.request_device(&wgpu::DeviceDescriptor::default()).await.context("creating GPU device")?;
        Ok((device, queue, format!("{} ({:?})", info.name, info.backend)))
    })
}

/// Encode RGBA8 pixels as PNG.
pub fn write_png(path: &std::path::Path, w: u32, h: u32, rgba: &[u8]) -> Result<()> {
    let file =
        std::io::BufWriter::new(std::fs::File::create(path).with_context(|| format!("creating {}", path.display()))?);
    let mut enc = png::Encoder::new(file, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let mut writer = enc.write_header()?;
    writer.write_image_data(rgba)?;
    Ok(())
}

/// Options for a one-shot result image.
pub struct Snapshot<'a> {
    pub mesh: &'a sv_mesh::Mesh,
    /// Nodal displacement (3 per node).
    pub displacement: Option<&'a [f64]>,
    /// Nodal scalar to contour.
    pub scalar: Option<&'a [f64]>,
    /// Largest displayed displacement as a fraction of the model radius (0 = undeformed).
    pub deform_fraction: f64,
    pub bands: u32,
    pub size: (u32, u32),
    pub clip: Option<([f64; 3], f64)>,
}

/// Auto deformation scale: the largest displacement is drawn as `fraction` of `radius`.
pub fn auto_deform_scale(displacement: &[f64], radius: f64, fraction: f64) -> f32 {
    let umax = displacement.chunks(3).map(|u| (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt()).fold(0.0, f64::max);
    if umax > 0.0 { (fraction * radius / umax) as f32 } else { 0.0 }
}

impl Renderer {
    /// Render a snapshot with an iso view; returns RGBA pixels.
    pub fn snapshot(&mut self, s: &Snapshot) -> Result<(u32, u32, Vec<u8>)> {
        let surf = Surface::new(s.mesh, 30.0);
        self.set_surface(&surf);
        let mut scale = 0.0;
        if let Some(d) = s.displacement {
            let per: Vec<[f32; 3]> =
                surf.node.iter().map(|&n| [0, 1, 2].map(|c| d[3 * n as usize + c] as f32)).collect();
            self.set_displacement(Some(&per));
            scale = auto_deform_scale(d, surf.radius(), s.deform_fraction);
        }
        let color = match s.scalar {
            Some(v) => {
                self.set_scalar(&surf.gather(v).iter().map(|&x| x as f32).collect::<Vec<_>>());
                let (lo, hi) = v.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &x| (a.min(x), b.max(x)));
                ColorMode::Contour { min: lo as f32, max: hi as f32, bands: s.bands }
            }
            None => ColorMode::Plain,
        };
        if let Some((n, d)) = s.clip {
            self.set_cap(Some(&surface::slice(s.mesh, n, d, s.displacement, s.scalar)));
        }
        let params = ViewParams {
            camera: Camera::fit(surf.center(), surf.radius()),
            deform_scale: scale,
            color,
            clip: s.clip,
            show_edges: true,
            background: [1.0, 1.0, 1.0, 1.0],
            background_bottom: [1.0, 1.0, 1.0, 1.0],
            show_grid: false,
            hardware: HardwareMode::Solid,
            layers: None,
            infill: None,
        };
        self.render(s.size, &params);
        self.read_rgba()
    }
}

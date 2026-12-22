//! Lit frames (ADR 0010's lighting section, the first slice): a project
//! with [`Lighting`] draws its items into channels (albedo, normal and
//! height, surface (emission strength, gloss, shininess), and glass), lights
//! them with the scene's lights, glows (bloom), and tone-maps the result into
//! the output.
//!
//! The passes, per frame:
//! 1. **Art**: each item into the four multisampled channels, resolved. Relief
//!    comes from each shape's baked map ([`crate::relief`]), turned with the
//!    item; materials come per paint. With glass in the frame, the items
//!    before the first glass are drawn and lit first: the **backdrop**, which
//!    glass shows, bent by its normals and filtered by its colour.
//! 2. **Light**: ambient plus every light, diffuse and highlights, in linear
//!    light, scaled by the exposure. Emission shows through the dark.
//! 3. **Bloom**, if the project asks for it: light past the threshold,
//!    halved step by step and added back up.
//! 4. **Final**: light plus glow, tone-mapped (a knee that keeps hues and
//!    burns towards white far past it), encoded as sRGB, inside the stage.
//!
//! What's drawn outside the stage (the editor's pasteboard, the player's bars,
//! and the editor's marks) stays unlit; [`crate::Renderer`] draws it around
//! the final pass.

use crate::relief::Relief;
use backstage_core::{Color, LightItem, Lighting, MaterialId, Project, ViewMode};
use bytemuck::{Pod, Zeroable};
use glam::{Affine2, Mat2, Vec2};
use wgpu::util::DeviceExt;

const ALBEDO: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const NORMAL_HEIGHT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const SURFACE: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const GLASS: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const LIGHT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The art pass's targets, in location order.
/// WebGPU allows 32 bytes a sample across them, and each of these costs 8.
const CHANNELS: [wgpu::TextureFormat; 4] = [ALBEDO, NORMAL_HEIGHT, SURFACE, GLASS];
/// Bloom never runs more halvings than this.
const MAX_BLOOM_LEVELS: u32 = 8;

fn source(shader: &str) -> String {
    let paint = include_str!("lit/paint.wgsl");
    let body = match shader {
        "art" => include_str!("lit/art.wgsl"),
        "light" => include_str!("lit/light.wgsl"),
        "bloom" => include_str!("lit/bloom.wgsl"),
        _ => include_str!("lit/final.wgsl"),
    };
    format!("{paint}\n{body}")
}

/// Per-item instance data (`art.wgsl` locations 2..=9). Padding, if any,
/// must come last.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct LitInstance {
    pub m0: [f32; 2],
    pub m1: [f32; 2],
    pub m2: [f32; 2],
    pub n0: [f32; 2],
    pub n1: [f32; 2],
    pub multiply: [f32; 4],
    pub add: [f32; 4],
    /// Opacity, and local height units → stage units.
    pub opacity_height: [f32; 2],
}

pub(crate) const LIT_ATTRIBUTES: [wgpu::VertexAttribute; 8] = wgpu::vertex_attr_array![
    2 => Float32x2, 3 => Float32x2, 4 => Float32x2, 5 => Float32x2, 6 => Float32x2,
    7 => Float32x4, 8 => Float32x4, 9 => Float32x2
];

impl LitInstance {
    /// An item drawn at `m` (local → physical pixels), whose transform to
    /// the stage is `item`.
    pub fn new(m: Affine2, item: Affine2, multiply: [f32; 4], add: [f32; 4], opacity: f32) -> Self {
        let n = normal_matrix(item.matrix2);
        Self {
            m0: m.matrix2.x_axis.to_array(),
            m1: m.matrix2.y_axis.to_array(),
            m2: m.translation.to_array(),
            n0: n.x_axis.to_array(),
            n1: n.y_axis.to_array(),
            multiply,
            add,
            opacity_height: [opacity, item.matrix2.determinant().abs().sqrt()],
        }
    }
}

/// How a transform turns a normal's xy: the inverse transpose, normalized so
/// that a uniform scale leaves only its rotation and any mirroring. The shader
/// keeps each normal's tilt, so only direction matters here.
pub fn normal_matrix(m: Mat2) -> Mat2 {
    let det = m.determinant();
    if det.abs() < 1e-9 {
        return Mat2::IDENTITY;
    }
    m.inverse().transpose() * det.abs().sqrt()
}

/// How a paint answers light: emission, gloss, shininess, and glass's
/// refraction (-1 when it isn't glass). Matte without a material; the editor's outlines show their own
/// colour.
pub(crate) fn surfaces(
    project: &Project,
    material_of_path: impl Fn(usize) -> Option<MaterialId>,
    paint_paths: &[u32],
    outline: bool,
) -> Vec<[f32; 4]> {
    paint_paths
        .iter()
        .map(|&path| {
            if outline {
                return [1.0, 0.0, 1.0, -1.0];
            }
            match material_of_path(path as usize).and_then(|id| project.materials.get(&id)) {
                Some(m) => [m.emission, m.gloss, m.shininess, m.glass.map_or(-1.0, |g| g.refraction)],
                None => [0.0, 0.0, 1.0, -1.0],
            }
        })
        .collect()
}

/// sRGB as authored → linear light.
pub fn to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn linear(color: Color) -> [f32; 3] {
    [to_linear(color.r), to_linear(color.g), to_linear(color.b)]
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GpuLight {
    position: [f32; 2],
    height: f32,
    radius: f32,
    color: [f32; 4],
}

impl GpuLight {
    fn of(light: &LightItem) -> Self {
        let [r, g, b] = linear(light.color).map(|c| c * light.intensity.max(0.0));
        Self {
            position: light.position.to_array(),
            height: light.height,
            radius: light.radius.max(1e-3),
            color: [r, g, b, 0.0],
        }
    }

    /// The editor's preview light (DE-50) at stage point `at`, for a stage
    /// `stage` units across: white, low enough to rake across relief, and
    /// reaching about half the stage.
    fn preview(at: Vec2, stage: Vec2) -> Self {
        let p = preview_light(stage);
        Self {
            position: at.to_array(),
            height: p.height,
            radius: p.radius,
            color: [p.intensity, p.intensity, p.intensity, 0.0],
        }
    }
}

/// The preview light's measures for a stage `stage` units across (DE-50):
/// it hangs an eighth of the stage's shorter side up, so it rakes across
/// relief, and dims to half at half the stage's diagonal.
pub fn preview_light(stage: Vec2) -> backstage_core::Light {
    backstage_core::Light::new(Color::WHITE, 1.0, (stage.length() / 2.0).max(1.0), stage.min_element() / 8.0)
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LightingUniform {
    inverse0: [f32; 2],
    inverse1: [f32; 2],
    inverse2: [f32; 2],
    count: u32,
    exposure: f32,
    ambient: [f32; 4],
    /// [`view_code`]: what the pass writes.
    view: u32,
    _pad: [u32; 3],
}

/// `light.wgsl`'s code for a view mode: 0 lights the frame; the others show
/// a channel as it is.
fn view_code(mode: ViewMode) -> u32 {
    match mode {
        ViewMode::Lit | ViewMode::Unlit => 0,
        ViewMode::Height => 1,
        ViewMode::Normals => 2,
        ViewMode::Materials => 3,
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ReliefUniform {
    origin: [f32; 2],
    inverse_size: [f32; 2],
}

/// How many halvings bloom takes to spread `radius` physical pixels, for a
/// target `size`: each one doubles its reach, and the smallest level keeps
/// at least a couple of pixels.
pub fn bloom_levels(radius: f32, size: (u32, u32)) -> u32 {
    let wanted = radius.max(2.0).log2().ceil() as u32;
    let room = (size.0.min(size.1).max(1) as f32).log2().floor() as u32;
    wanted.clamp(1, MAX_BLOOM_LEVELS).min(room.saturating_sub(1).max(1))
}

/// A shape's baked relief on the GPU. It doesn't depend on the mesh, so it
/// outlives one that's rebuilt finer.
pub(crate) struct ReliefMap {
    view: wgpu::TextureView,
    placed: ReliefUniform,
}

/// A mesh's bind group for the art pass.
pub(crate) struct LitMesh {
    pub bind_group: wgpu::BindGroup,
    /// Some paint is glass: the frame's backdrop ends before it.
    pub glass: bool,
}

/// Everything sized to the output.
struct Targets {
    size: (u32, u32),
    bloom_levels: u32,
    /// Each channel's multisampled view and resolved view.
    channels: Vec<(wgpu::TextureView, wgpu::TextureView)>,
    light: wgpu::TextureView,
    light_bind: wgpu::BindGroup,
    /// The light of what's drawn before the first glass, which glass shows,
    /// and the bind group that lights it (with no backdrop of its own).
    backdrop: wgpu::TextureView,
    backdrop_bind: wgpu::BindGroup,
    /// Halvings of the light: level 1 is half size.
    bloom: Vec<wgpu::TextureView>,
    /// The prefilter's source is the light; each later step's, the level
    /// before. `bloom_down[i]` writes `bloom[i]`.
    bloom_down: Vec<wgpu::BindGroup>,
    /// `bloom_up[i]` reads `bloom[i + 1]` and adds onto `bloom[i]`.
    bloom_up: Vec<wgpu::BindGroup>,
    final_bind: wgpu::BindGroup,
}

pub(crate) struct Lit {
    art_pipeline: wgpu::RenderPipeline,
    light_pipeline: wgpu::RenderPipeline,
    prefilter_pipeline: wgpu::RenderPipeline,
    down_pipeline: wgpu::RenderPipeline,
    up_pipeline: wgpu::RenderPipeline,
    final_pipeline: wgpu::RenderPipeline,
    mesh_layout: wgpu::BindGroupLayout,
    light_layout: wgpu::BindGroupLayout,
    bloom_layout: wgpu::BindGroupLayout,
    final_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    lighting: wgpu::Buffer,
    lights: Option<(u64, wgpu::Buffer)>,
    bloom_params: wgpu::Buffer,
    final_params: wgpu::Buffer,
    /// A flat relief map, and black for no bloom.
    flat: wgpu::TextureView,
    black: wgpu::TextureView,
    instances: Option<(u64, wgpu::Buffer)>,
    targets: Option<Targets>,
}

fn storage_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn uniform_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

fn uniform_buffer(device: &wgpu::Device, label: &str, size: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn layout(
    device: &wgpu::Device,
    label: &str,
    entries: &[wgpu::BindGroupLayoutEntry],
) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(label), entries })
}

/// A fullscreen pipeline drawing `entry` into one target.
fn fullscreen(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    entry: &str,
    layout: &wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
    blend: Option<wgpu::BlendState>,
    samples: u32,
) -> wgpu::RenderPipeline {
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(entry),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(entry),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState { count: samples, ..Default::default() },
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn shader(device: &wgpu::Device, name: &str) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(name),
        source: wgpu::ShaderSource::Wgsl(source(name).into()),
    })
}

fn texture(
    device: &wgpu::Device,
    label: &str,
    size: (u32, u32),
    format: wgpu::TextureFormat,
    samples: u32,
) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: size.0.max(1), height: size.1.max(1), depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: if samples > 1 {
                wgpu::TextureUsages::RENDER_ATTACHMENT
            } else {
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING
            },
            view_formats: &[],
        })
        .create_view(&Default::default())
}

/// A 1×1 texture holding `texel`, as `Rgba16Float`.
fn single_texel(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    texel: [f32; 4],
) -> wgpu::TextureView {
    let bytes: Vec<u8> = texel.iter().flat_map(|&v| crate::relief::half_bits(v).to_le_bytes()).collect();
    upload(device, queue, label, (1, 1), &bytes)
}

fn upload(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    size: (u32, u32),
    bytes: &[u8],
) -> wgpu::TextureView {
    device
        .create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            bytes,
        )
        .create_view(&Default::default())
}

fn write_growing(
    slot: &mut Option<(u64, wgpu::Buffer)>,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    usage: wgpu::BufferUsages,
    bytes: &[u8],
) {
    let len = (bytes.len() as u64).max(64);
    if slot.as_ref().is_none_or(|(size, _)| *size < len) {
        let size = len.next_power_of_two();
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size,
            usage: usage | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        *slot = Some((size, buffer));
    }
    if !bytes.is_empty() {
        queue.write_buffer(&slot.as_ref().unwrap().1, 0, bytes);
    }
}

/// One frame's lighting, from the project's settings and the scene's lights.
pub(crate) struct LitFrame<'a> {
    pub lighting: Lighting,
    pub lights: &'a [LightItem],
    /// Stage → physical pixels.
    pub view: Affine2,
    /// What the frame shows (DE-51).
    pub mode: ViewMode,
    /// The editor's preview light, at a stage point (DE-50).
    pub preview: Option<Vec2>,
    /// The stage's size, in stage units.
    pub stage: Vec2,
    pub instances: &'a [LitInstance],
}

impl Lit {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        globals_layout: &wgpu::BindGroupLayout,
        output: wgpu::TextureFormat,
        samples: u32,
    ) -> Self {
        let fragment = wgpu::ShaderStages::FRAGMENT;
        let mesh_layout = layout(
            device,
            "lit mesh",
            &[
                storage_entry(0, fragment),
                storage_entry(1, fragment),
                texture_entry(2),
                sampler_entry(3),
                uniform_entry(4),
            ],
        );
        let light_layout = layout(
            device,
            "lighting",
            &[
                uniform_entry(0),
                storage_entry(1, fragment),
                texture_entry(2),
                texture_entry(3),
                texture_entry(4),
                texture_entry(5),
                texture_entry(6),
                sampler_entry(7),
            ],
        );
        let bloom_layout = layout(device, "bloom", &[texture_entry(0), sampler_entry(1), uniform_entry(2)]);
        let final_layout = layout(
            device,
            "lit final",
            &[texture_entry(0), texture_entry(1), sampler_entry(2), uniform_entry(3)],
        );

        let art = shader(device, "art");
        let art_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("lit art"),
            bind_group_layouts: &[Some(globals_layout), Some(&mesh_layout)],
            immediate_size: 0,
        });
        let targets: Vec<_> = CHANNELS
            .iter()
            .map(|&format| {
                Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })
            })
            .collect();
        let art_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("lit art"),
            layout: Some(&art_layout),
            vertex: wgpu::VertexState {
                module: &art,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[
                    Some(wgpu::VertexBufferLayout {
                        array_stride: size_of::<crate::tessellate::Vertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Uint32],
                    }),
                    Some(wgpu::VertexBufferLayout {
                        array_stride: size_of::<LitInstance>() as u64,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &LIT_ATTRIBUTES,
                    }),
                ],
            },
            // Tessellated winding isn't guaranteed; never cull.
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState { count: samples, ..Default::default() },
            fragment: Some(wgpu::FragmentState {
                module: &art,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &targets,
            }),
            multiview_mask: None,
            cache: None,
        });

        let light = shader(device, "light");
        let light_pipeline = fullscreen(device, &light, "fs_main", &light_layout, LIGHT, None, 1);
        let bloom = shader(device, "bloom");
        let prefilter_pipeline = fullscreen(device, &bloom, "fs_prefilter", &bloom_layout, LIGHT, None, 1);
        let down_pipeline = fullscreen(device, &bloom, "fs_down", &bloom_layout, LIGHT, None, 1);
        let add = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::REPLACE,
        };
        let up_pipeline = fullscreen(device, &bloom, "fs_up", &bloom_layout, LIGHT, Some(add), 1);
        let finish = shader(device, "final");
        let final_pipeline = fullscreen(device, &finish, "fs_main", &final_layout, output, None, samples);

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("lit"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            art_pipeline,
            light_pipeline,
            prefilter_pipeline,
            down_pipeline,
            up_pipeline,
            final_pipeline,
            mesh_layout,
            light_layout,
            bloom_layout,
            final_layout,
            sampler,
            lighting: uniform_buffer(device, "lighting", size_of::<LightingUniform>()),
            lights: None,
            bloom_params: uniform_buffer(device, "bloom params", 16),
            final_params: uniform_buffer(device, "final params", 16),
            flat: single_texel(device, queue, "flat relief", [0.0, 0.0, 0.0, 1.0]),
            black: single_texel(device, queue, "no bloom", [0.0, 0.0, 0.0, 1.0]),
            instances: None,
            targets: None,
        }
    }

    /// Uploads a baked relief.
    pub fn relief(device: &wgpu::Device, queue: &wgpu::Queue, r: &Relief) -> ReliefMap {
        let extent = Vec2::new(r.size.0 as f32, r.size.1 as f32) * r.texel;
        ReliefMap {
            view: upload(device, queue, "relief", r.size, &r.half_bytes()),
            placed: ReliefUniform { origin: r.origin.to_array(), inverse_size: extent.recip().to_array() },
        }
    }

    /// The art pass's bind group for a mesh: its paints, their surfaces,
    /// and its relief (flat with none).
    pub fn mesh(
        &self,
        device: &wgpu::Device,
        paints: &wgpu::Buffer,
        surfaces: &[[f32; 4]],
        relief: Option<&ReliefMap>,
    ) -> LitMesh {
        let glass = surfaces.iter().any(|s| s[3] >= 0.0);
        let surfaces = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("surfaces"),
            contents: bytemuck::cast_slice(surfaces),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let (map, uniform) = match relief {
            Some(r) => (r.view.clone(), r.placed),
            None => (self.flat.clone(), ReliefUniform { origin: [0.0; 2], inverse_size: [1.0; 2] }),
        };
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("relief placement"),
            contents: bytemuck::bytes_of(&uniform),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lit mesh"),
            layout: &self.mesh_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: paints.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: surfaces.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&map) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                wgpu::BindGroupEntry { binding: 4, resource: uniform.as_entire_binding() },
            ],
        });
        LitMesh { bind_group, glass }
    }

    fn targets(&mut self, device: &wgpu::Device, size: (u32, u32), bloom_levels: u32, samples: u32) {
        if self.targets.as_ref().is_some_and(|t| t.size == size && t.bloom_levels == bloom_levels) {
            return;
        }
        let channels: Vec<_> = CHANNELS
            .iter()
            .map(|&format| {
                (
                    texture(device, "lit channel (multisampled)", size, format, samples),
                    texture(device, "lit channel", size, format, 1),
                )
            })
            .collect();
        let light = texture(device, "light", size, LIGHT, 1);
        let backdrop = texture(device, "backdrop", size, LIGHT, 1);
        let lighting_group = |behind: &wgpu::TextureView| {
            let lights = self.lights.as_ref().unwrap().1.as_entire_binding();
            let mut entries = vec![
                wgpu::BindGroupEntry { binding: 0, resource: self.lighting.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: lights },
            ];
            for (i, (_, resolved)) in channels.iter().enumerate() {
                entries.push(wgpu::BindGroupEntry {
                    binding: 2 + i as u32,
                    resource: wgpu::BindingResource::TextureView(resolved),
                });
            }
            entries.push(wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::TextureView(behind),
            });
            entries.push(wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::Sampler(&self.sampler),
            });
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("lighting"),
                layout: &self.light_layout,
                entries: &entries,
            })
        };
        let light_bind = lighting_group(&backdrop);
        let backdrop_bind = lighting_group(&self.black);

        let bloom_group = |source: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("bloom"),
                layout: &self.bloom_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(source) },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                    wgpu::BindGroupEntry { binding: 2, resource: self.bloom_params.as_entire_binding() },
                ],
            })
        };
        let bloom: Vec<_> = (1..=bloom_levels)
            .map(|level| {
                texture(device, "bloom", ((size.0 >> level).max(1), (size.1 >> level).max(1)), LIGHT, 1)
            })
            .collect();
        let mut bloom_down = Vec::new();
        let mut bloom_up = Vec::new();
        if bloom_levels > 0 {
            bloom_down.push(bloom_group(&light));
            for level in 1..bloom.len() {
                bloom_down.push(bloom_group(&bloom[level - 1]));
                bloom_up.push(bloom_group(&bloom[level]));
            }
        }
        let glow = bloom.first().unwrap_or(&self.black);
        let final_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lit final"),
            layout: &self.final_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&light) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(glow) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                wgpu::BindGroupEntry { binding: 3, resource: self.final_params.as_entire_binding() },
            ],
        });
        self.targets = Some(Targets {
            size,
            bloom_levels,
            channels,
            light,
            light_bind,
            backdrop,
            backdrop_bind,
            bloom,
            bloom_down,
            bloom_up,
            final_bind,
        });
    }

    /// The art, light, and bloom passes. Draws are each a mesh's vertices,
    /// indices, index count, and art bind group, with its instance.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare<'m>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        globals: &wgpu::BindGroup,
        size: (u32, u32),
        samples: u32,
        frame: &LitFrame,
        draws: impl Iterator<Item = (&'m crate::GpuMesh, u32)>,
        background: Color,
    ) {
        // Lights first: the lighting bind group holds their buffer, so a
        // bigger one means new targets.
        let preview = frame.preview.map(|at| GpuLight::preview(at, frame.stage));
        let lights: Vec<GpuLight> = frame.lights.iter().map(GpuLight::of).chain(preview).collect();
        let old_lights = self.lights.as_ref().map(|(s, _)| *s);
        write_growing(
            &mut self.lights,
            device,
            queue,
            "lights",
            wgpu::BufferUsages::STORAGE,
            bytemuck::cast_slice(&lights),
        );
        if self.lights.as_ref().map(|(s, _)| *s) != old_lights {
            self.targets = None;
        }
        // Channel views show values as they are: no glow, no tone map.
        let shows_light = view_code(frame.mode) == 0;
        let bloom = frame.lighting.bloom.filter(|b| shows_light && b.strength > 0.0);
        let fit = frame.view.matrix2.x_axis.length();
        let levels = bloom.map_or(0, |b| bloom_levels(b.radius * fit, size));
        self.targets(device, size, levels, samples);

        let inverse = frame.view.inverse();
        let [r, g, b] = linear(frame.lighting.ambient);
        let uniform = LightingUniform {
            inverse0: inverse.matrix2.x_axis.to_array(),
            inverse1: inverse.matrix2.y_axis.to_array(),
            inverse2: inverse.translation.to_array(),
            count: lights.len() as u32,
            exposure: frame.lighting.exposure,
            ambient: [r, g, b, 0.0],
            view: view_code(frame.mode),
            _pad: [0; 3],
        };
        queue.write_buffer(&self.lighting, 0, bytemuck::bytes_of(&uniform));
        let threshold = bloom.map_or(1.0, |b| b.threshold);
        queue.write_buffer(&self.bloom_params, 0, bytemuck::cast_slice(&[threshold, 0.0, 0.0, 0.0]));
        let strength = bloom.map_or(0.0, |b| b.strength);
        let as_is = if shows_light { 0.0 } else { 1.0 };
        queue.write_buffer(&self.final_params, 0, bytemuck::cast_slice(&[strength, as_is, 0.0, 0.0]));
        write_growing(
            &mut self.instances,
            device,
            queue,
            "lit instances",
            wgpu::BufferUsages::VERTEX,
            bytemuck::cast_slice(frame.instances),
        );

        let targets = self.targets.as_ref().unwrap();
        let clears = [
            wgpu::Color { r: background.r as f64, g: background.g as f64, b: background.b as f64, a: 1.0 },
            wgpu::Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 },
            wgpu::Color::TRANSPARENT,
            wgpu::Color::TRANSPARENT,
        ];
        let draws: Vec<_> =
            draws.filter_map(|(mesh, instance)| Some((mesh, mesh.lit.as_ref()?, instance))).collect();
        // Glass shows what's drawn before the first glass: the backdrop.
        let split = draws.iter().position(|(_, lit, _)| lit.glass);
        let instances = self.instances.as_ref().map(|(_, b)| b);
        let art_pass =
            |encoder: &mut wgpu::CommandEncoder, draws: &[(&crate::GpuMesh, &LitMesh, u32)], first: bool| {
                let attachments: Vec<_> = targets
                    .channels
                    .iter()
                    .zip(clears)
                    .map(|((multisampled, resolved), clear)| {
                        Some(wgpu::RenderPassColorAttachment {
                            view: multisampled,
                            depth_slice: None,
                            resolve_target: Some(resolved),
                            ops: wgpu::Operations {
                                load: if first { wgpu::LoadOp::Clear(clear) } else { wgpu::LoadOp::Load },
                                // Kept when the rest is drawn on after the backdrop.
                                store: if first && split.is_some() {
                                    wgpu::StoreOp::Store
                                } else {
                                    wgpu::StoreOp::Discard
                                },
                            },
                        })
                    })
                    .collect();
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("lit art"),
                    color_attachments: &attachments,
                    ..Default::default()
                });
                pass.set_pipeline(&self.art_pipeline);
                pass.set_bind_group(0, globals, &[]);
                if let Some(buffer) = instances.filter(|_| !draws.is_empty()) {
                    pass.set_vertex_buffer(1, buffer.slice(..));
                    for (mesh, lit, instance) in draws {
                        pass.set_bind_group(1, &lit.bind_group, &[]);
                        pass.set_vertex_buffer(0, mesh.vertices.slice(..));
                        pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(0..mesh.index_count, 0, *instance..*instance + 1);
                    }
                }
            };
        let fullscreen_pass = |encoder: &mut wgpu::CommandEncoder,
                               label: &str,
                               target: &wgpu::TextureView,
                               load: wgpu::LoadOp<wgpu::Color>,
                               pipeline: &wgpu::RenderPipeline,
                               bind: &wgpu::BindGroup| {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
                })],
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bind, &[]);
            pass.draw(0..3, 0..1);
        };
        let clear = wgpu::LoadOp::Clear(wgpu::Color::BLACK);
        match split {
            Some(at) => {
                art_pass(encoder, &draws[..at], true);
                let backdrop = &targets.backdrop_bind;
                fullscreen_pass(
                    encoder,
                    "backdrop",
                    &targets.backdrop,
                    clear,
                    &self.light_pipeline,
                    backdrop,
                );
                art_pass(encoder, &draws[at..], false);
            }
            None => art_pass(encoder, &draws, true),
        }
        fullscreen_pass(
            encoder,
            "lighting",
            &targets.light,
            clear,
            &self.light_pipeline,
            &targets.light_bind,
        );
        for (level, bind) in targets.bloom_down.iter().enumerate() {
            let pipeline = if level == 0 { &self.prefilter_pipeline } else { &self.down_pipeline };
            fullscreen_pass(encoder, "bloom down", &targets.bloom[level], clear, pipeline, bind);
        }
        for (level, bind) in targets.bloom_up.iter().enumerate().rev() {
            fullscreen_pass(
                encoder,
                "bloom up",
                &targets.bloom[level],
                wgpu::LoadOp::Load,
                &self.up_pipeline,
                bind,
            );
        }
    }

    /// The final pass, into a pass the caller has open on the output: the
    /// light and glow, tone-mapped, inside `stage` (physical pixels: its
    /// top-left corner and size).
    pub fn finish(&self, pass: &mut wgpu::RenderPass, stage: (Vec2, Vec2), output: (u32, u32)) {
        let Some(targets) = self.targets.as_ref() else { return };
        let lo = stage.0.max(Vec2::ZERO).floor();
        let hi = (stage.0 + stage.1).min(Vec2::new(output.0 as f32, output.1 as f32)).ceil();
        if hi.x <= lo.x || hi.y <= lo.y {
            return;
        }
        pass.set_scissor_rect(lo.x as u32, lo.y as u32, (hi.x - lo.x) as u32, (hi.y - lo.y) as u32);
        pass.set_pipeline(&self.final_pipeline);
        pass.set_bind_group(0, &targets.final_bind, &[]);
        pass.draw(0..3, 0..1);
        pass.set_scissor_rect(0, 0, output.0, output.1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lit_attributes_match_the_struct_layout() {
        let offsets: Vec<u64> = LIT_ATTRIBUTES.iter().map(|a| a.offset).collect();
        let s = LitInstance::zeroed();
        let base = &s as *const _ as usize;
        let field = |p: *const f32| (p as usize - base) as u64;
        let expected = [
            field(s.m0.as_ptr()),
            field(s.m1.as_ptr()),
            field(s.m2.as_ptr()),
            field(s.n0.as_ptr()),
            field(s.n1.as_ptr()),
            field(s.multiply.as_ptr()),
            field(s.add.as_ptr()),
            field(s.opacity_height.as_ptr()),
        ];
        assert_eq!(offsets, expected);
        assert_eq!(size_of::<LitInstance>() as u64, expected[7] + 8, "no padding");
    }

    #[test]
    fn normals_turn_and_mirror_with_the_art_but_ignore_uniform_scale() {
        let turn = normal_matrix(Mat2::from_angle(std::f32::consts::FRAC_PI_2) * 3.0);
        assert!((turn * Vec2::X - Vec2::Y).length() < 1e-5, "a quarter turn");
        let mirror = normal_matrix(Mat2::from_diagonal(Vec2::new(-2.0, 2.0)));
        assert!((mirror * Vec2::X - Vec2::NEG_X).length() < 1e-5);
        assert_eq!(normal_matrix(Mat2::ZERO), Mat2::IDENTITY, "a collapsed item doesn't blow up");
    }

    #[test]
    fn heights_scale_with_the_item() {
        let item = Affine2::from_scale(Vec2::splat(2.0));
        let instance = LitInstance::new(item, item, [1.0; 4], [0.0; 4], 0.5);
        assert_eq!(instance.opacity_height, [0.5, 2.0]);
    }

    #[test]
    fn bloom_reaches_its_radius_within_the_target() {
        assert_eq!(bloom_levels(24.0, (550, 400)), 5, "2^5 = 32 ≥ 24");
        assert_eq!(bloom_levels(0.0, (550, 400)), 1, "at least one");
        assert_eq!(bloom_levels(10_000.0, (550, 400)), 7, "the smallest level keeps a few pixels");
        assert_eq!(bloom_levels(64.0, (4, 4)), 1);
    }

    #[test]
    fn materials_come_from_the_paths_and_outlines_show_their_colour() {
        use backstage_core::{Material, Paint, Shape, StyledPath};
        let mut project = backstage_core::sample::bounce();
        let glow = MaterialId::from_raw(1);
        project.materials.insert(glow, Material { gloss: 0.5, ..Material::emissive("glow", 3.0) });
        let fill = Some(Paint::Solid(Color::WHITE));
        let mut shape = Shape::rect(Vec2::ZERO, Vec2::ONE, fill.clone(), None);
        shape.paths.push(StyledPath::new(vec![], fill, None).with_material(glow));
        let of_shape = |i: usize| shape.paths[i].material;
        assert_eq!(
            surfaces(&project, of_shape, &[0, 1], false),
            [[0.0, 0.0, 1.0, -1.0], [3.0, 0.5, Material::DEFAULT_SHININESS, -1.0]]
        );
        assert_eq!(surfaces(&project, of_shape, &[0], true), [[1.0, 0.0, 1.0, -1.0]]);
        // Glass carries its refraction, even a flat pane's 0.
        let pane = backstage_core::MaterialId::from_raw(2);
        project.materials.insert(pane, Material::glass("pane", 0.0, 1.0, 40.0));
        assert_eq!(surfaces(&project, |_| Some(pane), &[0], false), [[0.0, 1.0, 40.0, 0.0]]);
    }
}

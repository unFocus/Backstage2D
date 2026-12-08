//! The three passes of ADR 0010's lighting section: art into named channels,
//! lighting, and a final remap. Self-contained: nothing here feeds back into
//! `backstage_render`'s `Renderer`.

use crate::art::{ArtShape, Item};
use crate::height;
use crate::timing::Timer;
use backstage_render::tessellate::{GpuPaint, Vertex, tessellate};
use bytemuck::{Pod, Zeroable};
use glam::{Affine2, Mat2, Vec2};
use std::time::{Duration, Instant};
use wgpu::util::DeviceExt;

pub const SAMPLES: u32 = 4;
const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const NORMAL_HEIGHT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const EMISSION: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const UV: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
const LIT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The art pass's targets, in location order.
const CHANNELS: [wgpu::TextureFormat; 4] = [COLOR, NORMAL_HEIGHT, EMISSION, UV];

/// Bytes per pixel the targets use: each channel, its multisampled copy, and
/// the lit image.
pub fn target_bytes_per_pixel() -> u64 {
    let channels: u64 = CHANNELS.iter().map(|f| f.block_copy_size(None).unwrap() as u64).sum();
    channels * (SAMPLES as u64 + 1) + LIT.block_copy_size(None).unwrap() as u64
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Light {
    /// Stage x, y, and its height above the plane.
    pub position: [f32; 3],
    /// Where it has dimmed to half. Zero turns it off.
    pub radius: f32,
    /// Linear.
    pub color: [f32; 3],
}

#[cfg(test)]
impl Light {
    pub const OFF: Light = Light { position: [0.0; 3], radius: 0.0, color: [0.0; 3] };
}

/// What the final pass shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewMode {
    #[default]
    Lit,
    Albedo,
    Normals,
    /// Albedo, normal map, and lit, left to right.
    SideBySide,
}

impl ViewMode {
    pub fn next(self) -> Self {
        match self {
            ViewMode::Lit => ViewMode::Albedo,
            ViewMode::Albedo => ViewMode::Normals,
            ViewMode::Normals => ViewMode::SideBySide,
            ViewMode::SideBySide => ViewMode::Lit,
        }
    }

    /// The size each panel takes of an output this size.
    pub fn panel(self, output: (u32, u32)) -> (u32, u32) {
        match self {
            ViewMode::SideBySide => ((output.0 / 3).max(1), output.1),
            _ => output,
        }
    }

    fn index(self) -> f32 {
        match self {
            ViewMode::Lit => 0.0,
            ViewMode::Albedo => 1.0,
            ViewMode::Normals => 2.0,
            ViewMode::SideBySide => 3.0,
        }
    }
}

/// Everything one frame draws.
pub struct LitFrame<'a> {
    pub items: &'a [Item],
    /// Stage → physical pixels.
    pub view: Affine2,
    /// The stage's size: art outside it is clipped.
    pub stage: Vec2,
    /// Linear.
    pub ambient: [f32; 3],
    pub lights: [Light; 2],
    /// 0 is human colour, 1 is bee vision.
    pub bee: f32,
    /// Skip lighting: flat colours, for comparison.
    pub unlit: bool,
    pub mode: ViewMode,
}

/// `art.wgsl` locations 2..=7. Padding, if any, must come last.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Instance {
    m0: [f32; 2],
    m1: [f32; 2],
    m2: [f32; 2],
    n0: [f32; 2],
    n1: [f32; 2],
    params: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    view0: [f32; 2],
    view1: [f32; 2],
    view2: [f32; 2],
    viewport: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ReliefUniform {
    origin: [f32; 2],
    inverse_size: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GpuLight {
    position: [f32; 3],
    radius: f32,
    color: [f32; 3],
    _pad: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Lighting {
    inverse0: [f32; 2],
    inverse1: [f32; 2],
    inverse2: [f32; 2],
    unlit: f32,
    _pad: f32,
    ambient: [f32; 4],
    lights: [GpuLight; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Remap {
    bee: f32,
    mode: f32,
    panel_width: f32,
    _pad: f32,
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

struct GpuShape {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    index_count: u32,
    relief: wgpu::BindGroup,
    emission: f32,
    uv: f32,
    uv_only: bool,
    marker: bool,
}

struct Targets {
    size: (u32, u32),
    /// Each channel's multisampled view and resolved view.
    channels: Vec<(wgpu::TextureView, wgpu::TextureView)>,
    lit: wgpu::TextureView,
    light_bind: wgpu::BindGroup,
    final_bind: wgpu::BindGroup,
}

pub struct LitRenderer {
    art_pipeline: wgpu::RenderPipeline,
    uv_pipeline: wgpu::RenderPipeline,
    marker_pipeline: wgpu::RenderPipeline,
    light_pipeline: wgpu::RenderPipeline,
    final_pipeline: wgpu::RenderPipeline,
    globals: wgpu::Buffer,
    globals_bind: wgpu::BindGroup,
    lighting: wgpu::Buffer,
    remap: wgpu::Buffer,
    relief_layout: wgpu::BindGroupLayout,
    light_layout: wgpu::BindGroupLayout,
    final_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    instances: Option<(u64, wgpu::Buffer)>,
    shapes: Vec<GpuShape>,
    targets: Option<Targets>,
    /// The relief maps' size on the GPU.
    relief_bytes: u64,
    timer: Option<Timer>,
}

fn uniform_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn texture_entry(binding: u32, filterable: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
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

/// A fullscreen pipeline with one target.
fn fullscreen(
    device: &wgpu::Device,
    label: &str,
    source: &str,
    layout: &wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

impl LitRenderer {
    pub fn new(device: &wgpu::Device, output: wgpu::TextureFormat) -> Self {
        let globals = uniform_buffer(device, "globals", size_of::<Globals>());
        let lighting = uniform_buffer(device, "lighting", size_of::<Lighting>());
        let remap = uniform_buffer(device, "remap", size_of::<Remap>());
        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals"),
            entries: &[uniform_entry(0, wgpu::ShaderStages::VERTEX)],
        });
        let globals_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &globals_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: globals.as_entire_binding() }],
        });
        let relief_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("relief"),
            entries: &[
                texture_entry(0, true),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                uniform_entry(2, wgpu::ShaderStages::FRAGMENT),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let light_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("lighting"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::FRAGMENT),
                texture_entry(1, false),
                texture_entry(2, false),
                texture_entry(3, false),
                texture_entry(4, false),
            ],
        });
        let final_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("final"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::FRAGMENT),
                texture_entry(1, false),
                texture_entry(2, false),
                texture_entry(3, false),
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("relief"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("art"),
            source: wgpu::ShaderSource::Wgsl(include_str!("art.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("art"),
            bind_group_layouts: &[Some(&globals_layout), Some(&relief_layout)],
            immediate_size: 0,
        });
        let attributes = wgpu::vertex_attr_array![
            2 => Float32x2, 3 => Float32x2, 4 => Float32x2, 5 => Float32x2, 6 => Float32x2, 7 => Float32x3
        ];
        let art_pipeline = |label, masks: [wgpu::ColorWrites; 4]| {
            let targets = CHANNELS.iter().zip(masks).map(|(format, write_mask)| {
                Some(wgpu::ColorTargetState {
                    format: *format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask,
                })
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[
                        Some(wgpu::VertexBufferLayout {
                            array_stride: size_of::<Vertex>() as u64,
                            step_mode: wgpu::VertexStepMode::Vertex,
                            attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Uint32],
                        }),
                        Some(wgpu::VertexBufferLayout {
                            array_stride: size_of::<Instance>() as u64,
                            step_mode: wgpu::VertexStepMode::Instance,
                            attributes: &attributes,
                        }),
                    ],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState { count: SAMPLES, ..Default::default() },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &targets.collect::<Vec<_>>(),
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let all = wgpu::ColorWrites::ALL;
        let none = wgpu::ColorWrites::empty();
        Self {
            art_pipeline: art_pipeline("art", [all, all, all, all]),
            // A channel layer: the same draw, reaching only its channel.
            uv_pipeline: art_pipeline("uv layer", [none, none, none, wgpu::ColorWrites::RED]),
            marker_pipeline: art_pipeline("marker", [all, none, all, none]),
            light_pipeline: fullscreen(device, "lighting", include_str!("light.wgsl"), &light_layout, LIT),
            final_pipeline: fullscreen(device, "final", include_str!("final.wgsl"), &final_layout, output),
            globals,
            globals_bind,
            lighting,
            remap,
            relief_layout,
            light_layout,
            final_layout,
            sampler,
            instances: None,
            shapes: Vec::new(),
            targets: None,
            relief_bytes: 0,
            timer: None,
        }
    }

    /// Times each pass from now on, if the device has timestamp queries.
    /// Returns whether it does.
    pub fn enable_timing(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) -> bool {
        self.timer = Timer::new(device, queue);
        self.timer.is_some()
    }

    /// Call after submitting a frame `render` encoded.
    pub fn submitted(&mut self) {
        if let Some(timer) = &mut self.timer {
            timer.submitted();
        }
    }

    /// Milliseconds per pass (`timing::PASSES`) from a recent frame, once its
    /// readback has finished. Polls the device without waiting.
    pub fn pass_times(&mut self, device: &wgpu::Device) -> Option<[f32; 3]> {
        let timer = self.timer.as_mut()?;
        let _ = device.poll(wgpu::PollType::Poll);
        timer.collect()
    }

    /// Bytes the targets and the relief maps take on the GPU.
    pub fn memory(&self) -> (u64, u64) {
        let targets =
            self.targets.as_ref().map_or(0, |t| target_bytes_per_pixel() * t.size.0 as u64 * t.size.1 as u64);
        (targets, self.relief_bytes)
    }

    /// Tessellates `shapes` and bakes their relief. Returns how long the
    /// baking took (the part a real derived base would have to pay for).
    pub fn set_shapes(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        shapes: &[ArtShape],
        bevel: f32,
    ) -> Duration {
        let mut baking = Duration::ZERO;
        self.shapes.clear();
        self.relief_bytes = 0;
        for art in shapes {
            let started = Instant::now();
            let baked = match &art.prepared {
                Some(_) => None,
                None if art.relief => Some(height::bake(&art.shape, bevel)),
                None => Some(height::Relief::flat()),
            };
            baking += started.elapsed();
            let relief = art.prepared.as_ref().or(baked.as_ref()).unwrap();
            // RGBA16F.
            self.relief_bytes += relief.size.0 as u64 * relief.size.1 as u64 * 8;
            self.shapes.push(self.upload(device, queue, art, relief));
        }
        baking
    }

    fn upload(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        art: &ArtShape,
        relief: &height::Relief,
    ) -> GpuShape {
        let mesh = tessellate(&art.shape);
        // A storage binding can't be empty, even for a shape with no paints.
        let paints = if mesh.paints.is_empty() { vec![GpuPaint::zeroed()] } else { mesh.paints };
        let paints = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("paints"),
            contents: bytemuck::cast_slice(&paints),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let extent = wgpu::Extent3d { width: relief.size.0, height: relief.size.1, depth_or_array_layers: 1 };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("relief"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let halves: Vec<u16> = relief.texels.iter().flatten().map(|&c| height::half_bits(c)).collect();
        queue.write_texture(
            texture.as_image_copy(),
            bytemuck::cast_slice(&halves),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(relief.size.0 * 8),
                rows_per_image: None,
            },
            extent,
        );
        let map_size = Vec2::new(relief.size.0 as f32, relief.size.1 as f32) * relief.texel;
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("relief"),
            contents: bytemuck::bytes_of(&ReliefUniform {
                origin: relief.origin.to_array(),
                inverse_size: map_size.recip().to_array(),
            }),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let view = texture.create_view(&Default::default());
        let relief = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("relief"),
            layout: &self.relief_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                wgpu::BindGroupEntry { binding: 2, resource: uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: paints.as_entire_binding() },
            ],
        });
        GpuShape {
            vertices: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("vertices"),
                contents: bytemuck::cast_slice(&mesh.vertices),
                usage: wgpu::BufferUsages::VERTEX,
            }),
            indices: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("indices"),
                contents: bytemuck::cast_slice(&mesh.indices),
                usage: wgpu::BufferUsages::INDEX,
            }),
            index_count: mesh.indices.len() as u32,
            relief,
            emission: art.emission,
            uv: art.uv,
            uv_only: art.uv_only,
            marker: art.marker,
        }
    }

    fn make_targets(&self, device: &wgpu::Device, size: (u32, u32)) -> Targets {
        let texture = |label, format, sample_count, usage| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let readable = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let channels: Vec<_> = CHANNELS
            .iter()
            .map(|&format| {
                (
                    texture("channel, multisampled", format, SAMPLES, wgpu::TextureUsages::RENDER_ATTACHMENT),
                    texture("channel", format, 1, readable),
                )
            })
            .collect();
        let lit = texture("lit", LIT, 1, readable);
        fn view(binding: u32, view: &wgpu::TextureView) -> wgpu::BindGroupEntry<'_> {
            wgpu::BindGroupEntry { binding, resource: wgpu::BindingResource::TextureView(view) }
        }
        let light_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lighting"),
            layout: &self.light_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.lighting.as_entire_binding() },
                view(1, &channels[0].1),
                view(2, &channels[1].1),
                view(3, &channels[2].1),
                view(4, &channels[3].1),
            ],
        });
        let final_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("final"),
            layout: &self.final_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.remap.as_entire_binding() },
                view(1, &lit),
                view(2, &channels[0].1),
                view(3, &channels[1].1),
            ],
        });
        Targets { size, channels, lit, light_bind, final_bind }
    }

    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        output_size: (u32, u32),
        frame: &LitFrame,
    ) {
        // Side by side shows the same channels three times, so each is only
        // a panel's size.
        let size = frame.mode.panel(output_size);
        if self.targets.as_ref().is_none_or(|t| t.size != size) {
            self.targets = Some(self.make_targets(device, size));
        }
        self.write_uniforms(queue, size, frame);
        self.write_instances(device, queue, frame);
        let targets = self.targets.as_ref().unwrap();

        {
            let attachments: Vec<_> = targets
                .channels
                .iter()
                .map(|(multisampled, resolved)| {
                    Some(wgpu::RenderPassColorAttachment {
                        view: multisampled,
                        depth_slice: None,
                        resolve_target: Some(resolved),
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Discard,
                        },
                    })
                })
                .collect();
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("art"),
                color_attachments: &attachments,
                timestamp_writes: self.timer.as_ref().map(|t| t.writes(0)),
                ..Default::default()
            });
            pass.set_bind_group(0, &self.globals_bind, &[]);
            let viewport = Vec2::new(size.0 as f32, size.1 as f32);
            let min = frame.view.transform_point2(Vec2::ZERO).clamp(Vec2::ZERO, viewport).round();
            let max = frame.view.transform_point2(frame.stage).clamp(Vec2::ZERO, viewport).round();
            pass.set_scissor_rect(min.x as u32, min.y as u32, (max.x - min.x) as u32, (max.y - min.y) as u32);
            if let Some((_, instances)) = &self.instances {
                pass.set_vertex_buffer(1, instances.slice(..));
                for (i, item) in frame.items.iter().enumerate() {
                    let shape = &self.shapes[item.shape];
                    if shape.index_count == 0 {
                        continue;
                    }
                    pass.set_pipeline(if shape.uv_only {
                        &self.uv_pipeline
                    } else if shape.marker {
                        &self.marker_pipeline
                    } else {
                        &self.art_pipeline
                    });
                    pass.set_bind_group(1, &shape.relief, &[]);
                    pass.set_vertex_buffer(0, shape.vertices.slice(..));
                    pass.set_index_buffer(shape.indices.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..shape.index_count, 0, i as u32..i as u32 + 1);
                }
            }
        }
        let writes = |i| self.timer.as_ref().map(|t| t.writes(i));
        fullscreen_pass(
            encoder,
            "lighting",
            &targets.lit,
            &self.light_pipeline,
            &targets.light_bind,
            writes(1),
        );
        fullscreen_pass(encoder, "final", output, &self.final_pipeline, &targets.final_bind, writes(2));
        if let Some(timer) = &mut self.timer {
            timer.resolve(encoder);
        }
    }

    fn write_uniforms(&self, queue: &wgpu::Queue, size: (u32, u32), frame: &LitFrame) {
        let view = frame.view;
        queue.write_buffer(
            &self.globals,
            0,
            bytemuck::bytes_of(&Globals {
                view0: view.matrix2.x_axis.to_array(),
                view1: view.matrix2.y_axis.to_array(),
                view2: view.translation.to_array(),
                viewport: [size.0 as f32, size.1 as f32],
            }),
        );
        let inverse = view.inverse();
        let [r, g, b] = frame.ambient;
        queue.write_buffer(
            &self.lighting,
            0,
            bytemuck::bytes_of(&Lighting {
                inverse0: inverse.matrix2.x_axis.to_array(),
                inverse1: inverse.matrix2.y_axis.to_array(),
                inverse2: inverse.translation.to_array(),
                unlit: if frame.unlit { 1.0 } else { 0.0 },
                _pad: 0.0,
                ambient: [r, g, b, 0.0],
                lights: frame.lights.map(|l| GpuLight {
                    position: l.position,
                    radius: l.radius,
                    color: l.color,
                    _pad: 0.0,
                }),
            }),
        );
        let remap = Remap { bee: frame.bee, mode: frame.mode.index(), panel_width: size.0 as f32, _pad: 0.0 };
        queue.write_buffer(&self.remap, 0, bytemuck::bytes_of(&remap));
    }

    fn write_instances(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, frame: &LitFrame) {
        // The view is a uniform scale and a shift, so heights only need the
        // item's own scale to be in stage units.
        let instances: Vec<Instance> = frame
            .items
            .iter()
            .map(|item| {
                let shape = &self.shapes[item.shape];
                let m = item.transform;
                let n = normal_matrix(m.matrix2);
                Instance {
                    m0: m.matrix2.x_axis.to_array(),
                    m1: m.matrix2.y_axis.to_array(),
                    m2: m.translation.to_array(),
                    n0: n.x_axis.to_array(),
                    n1: n.y_axis.to_array(),
                    params: [m.matrix2.determinant().abs().sqrt(), shape.emission, shape.uv],
                }
            })
            .collect();
        let bytes: &[u8] = bytemuck::cast_slice(&instances);
        if bytes.is_empty() {
            return;
        }
        if self.instances.as_ref().is_none_or(|(capacity, _)| *capacity < bytes.len() as u64) {
            let capacity = (bytes.len() as u64).next_power_of_two();
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("instances"),
                size: capacity,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.instances = Some((capacity, buffer));
        }
        queue.write_buffer(&self.instances.as_ref().unwrap().1, 0, bytes);
    }
}

fn fullscreen_pass(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    target: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    bind: &wgpu::BindGroup,
    timestamp_writes: Option<wgpu::RenderPassTimestampWrites>,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        timestamp_writes,
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind, &[]);
    pass.draw(0..3, 0..1);
}

/// Renders offscreen, and hands back tightly packed RGBA8 rows. Used for
/// `--shot` and the tests.
pub fn render_offscreen(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &mut LitRenderer,
    size: (u32, u32),
    frame: &LitFrame,
) -> Result<Vec<u8>, backstage_render::Error> {
    let texture = offscreen_texture(device, size);
    let view = texture.create_view(&Default::default());
    let mut encoder = device.create_command_encoder(&Default::default());
    renderer.render(device, queue, &mut encoder, &view, size, frame);
    queue.submit([encoder.finish()]);
    read_texture(device, queue, &texture, size)
}

/// A texture to render into and read back, as `render_offscreen` does.
pub fn offscreen_texture(device: &wgpu::Device, size: (u32, u32)) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("offscreen"),
        size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: backstage_render::OFFSCREEN_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

/// An `offscreen_texture`'s pixels, as tightly packed RGBA8 rows, once the
/// work already submitted has finished.
pub fn read_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    size: (u32, u32),
) -> Result<Vec<u8>, backstage_render::Error> {
    let extent = wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 };
    let stride = (size.0 * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: stride as u64 * size.1 as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: None,
            },
        },
        extent,
    );
    queue.submit([encoder.finish()]);

    let (tx, rx) = std::sync::mpsc::channel();
    readback.map_async(wgpu::MapMode::Read, .., move |r| {
        let _ = tx.send(r);
    });
    device.poll(wgpu::PollType::wait_indefinitely())?;
    rx.recv()??;
    let mut pixels = Vec::with_capacity((size.0 * size.1 * 4) as usize);
    {
        let mapped = readback.get_mapped_range(..)?;
        for row in mapped.chunks(stride as usize) {
            pixels.extend_from_slice(&row[..size.0 as usize * 4]);
        }
    }
    readback.unmap();
    Ok(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::ArtShape;
    use backstage_core::{Color, GradientStop, Paint, Shape};
    use backstage_render::{FALLBACK_ENV, HeadlessGpu};

    const SIZE: (u32, u32) = (200, 100);

    fn fill(r: u8, g: u8, b: u8) -> Option<Paint> {
        Some(Paint::Solid(Color::rgb8(r, g, b)))
    }

    fn disc(radius: f32, fill: Option<Paint>) -> Shape {
        Shape::ellipse(Vec2::ZERO, Vec2::splat(radius), fill, None)
    }

    /// A light far to the left and only just above the plane: distance barely
    /// differs across a shape, so its slopes decide which side is lit.
    fn raking_light() -> Light {
        Light { position: [-2000.0, 50.0, 200.0], radius: 100_000.0, color: [1.0, 1.0, 1.0] }
    }

    struct Rig {
        gpu: HeadlessGpu,
        renderer: LitRenderer,
    }

    impl Rig {
        fn new(shapes: &[ArtShape]) -> Self {
            // SAFETY: set before any threads of ours read the environment,
            // and always to the same value.
            unsafe { std::env::set_var(FALLBACK_ENV, "1") };
            let gpu = pollster::block_on(HeadlessGpu::new("lit test")).expect("software adapter");
            let mut renderer = LitRenderer::new(&gpu.device, backstage_render::OFFSCREEN_FORMAT);
            renderer.set_shapes(&gpu.device, &gpu.queue, shapes, 16.0);
            Self { gpu, renderer }
        }

        fn draw(&mut self, frame: &LitFrame) -> Image {
            let pixels = render_offscreen(&self.gpu.device, &self.gpu.queue, &mut self.renderer, SIZE, frame);
            Image(pixels.unwrap())
        }
    }

    struct Image(Vec<u8>);

    impl Image {
        fn at(&self, x: u32, y: u32) -> [u8; 4] {
            let i = ((y * SIZE.0 + x) * 4) as usize;
            self.0[i..i + 4].try_into().unwrap()
        }

        fn sum(&self, x: u32, y: u32) -> u32 {
            let p = self.at(x, y);
            p[0] as u32 + p[1] as u32 + p[2] as u32
        }
    }

    fn frame<'a>(items: &'a [Item], ambient: f32, light: Light) -> LitFrame<'a> {
        LitFrame {
            items,
            view: Affine2::IDENTITY,
            stage: Vec2::new(SIZE.0 as f32, SIZE.1 as f32),
            mode: ViewMode::Lit,
            ambient: [ambient; 3],
            lights: [light, Light::OFF],
            bee: 0.0,
            unlit: false,
        }
    }

    fn at(x: f32, y: f32) -> Affine2 {
        Affine2::from_translation(Vec2::new(x, y))
    }

    #[test]
    fn a_light_brightens_the_side_facing_it_even_on_turned_and_mirrored_shapes() {
        let grey = ArtShape::plain(disc(40.0, fill(200, 200, 200)));
        let mut rig = Rig::new(&[grey]);
        let quarter_turn = std::f32::consts::FRAC_PI_2;
        for (name, transform) in [
            ("plain", at(100.0, 50.0)),
            ("turned", at(100.0, 50.0) * Affine2::from_angle(quarter_turn)),
            ("mirrored", at(100.0, 50.0) * Affine2::from_scale(Vec2::new(-1.0, 1.0))),
            ("scaled", at(100.0, 50.0) * Affine2::from_scale(Vec2::splat(0.75))),
        ] {
            let items = [Item { shape: 0, transform }];
            let image = rig.draw(&frame(&items, 0.0, raking_light()));
            // Just inside the rim on each side.
            let reach = if name == "scaled" { 24 } else { 32 };
            let (near, far) = (image.sum(100 - reach, 50), image.sum(100 + reach, 50));
            assert!(near > far + 100, "{name}: the left is {near}, the right is {far}");
        }
    }

    #[test]
    fn emission_ignores_the_darkness() {
        let plain = ArtShape::plain(disc(20.0, fill(255, 180, 80)));
        let glowing = ArtShape { emission: 1.0, ..ArtShape::plain(disc(20.0, fill(255, 180, 80))) };
        let mut rig = Rig::new(&[plain, glowing]);
        let items =
            [Item { shape: 0, transform: at(50.0, 50.0) }, Item { shape: 1, transform: at(150.0, 50.0) }];
        let image = rig.draw(&frame(&items, 0.0, Light::OFF));
        assert_eq!(image.at(50, 50), [0, 0, 0, 255], "no light, no emission");
        let [r, g, _, _] = image.at(150, 50);
        assert!(r > 240 && g > 160, "{:?}", image.at(150, 50));
    }

    #[test]
    fn dim_light_on_a_glowing_surface_keeps_its_hue() {
        let glowing = ArtShape { emission: 1.0, ..ArtShape::plain(disc(30.0, fill(255, 128, 0))) };
        let mut rig = Rig::new(&[glowing]);
        let items = [Item { shape: 0, transform: at(100.0, 50.0) }];
        let dark = rig.draw(&frame(&items, 0.0, Light::OFF));
        let dim = rig.draw(&frame(&items, 0.5, Light::OFF));
        // A sum would raise green while red stays clipped, turning orange yellow.
        assert_eq!(dim.at(100, 50), dark.at(100, 50));
    }

    #[test]
    fn unlit_shows_the_authored_colour() {
        let mut rig = Rig::new(&[ArtShape::plain(disc(30.0, fill(40, 120, 200)))]);
        let items = [Item { shape: 0, transform: at(100.0, 50.0) }];
        let image = rig.draw(&LitFrame { unlit: true, ..frame(&items, 0.0, Light::OFF) });
        let [r, g, b, _] = image.at(100, 50);
        assert!(r.abs_diff(40) <= 1 && g.abs_diff(120) <= 1 && b.abs_diff(200) <= 1, "{r} {g} {b}");
    }

    #[test]
    fn bee_vision_drops_red_and_shows_the_nectar_guide() {
        let petal = ArtShape::plain(disc(40.0, fill(220, 30, 30)));
        let guide = ArtShape { uv: 1.0, uv_only: true, ..ArtShape::plain(disc(10.0, fill(255, 255, 255))) };
        let mut rig = Rig::new(&[petal, guide]);
        let items =
            [Item { shape: 0, transform: at(100.0, 50.0) }, Item { shape: 1, transform: at(100.0, 50.0) }];
        let human = rig.draw(&frame(&items, 1.0, Light::OFF));
        // A UV-only layer changes nothing human eyes can see.
        assert_eq!(human.at(100, 50), human.at(115, 50), "the guide is invisible");
        assert!(human.at(115, 50)[0] > 200, "{:?}", human.at(115, 50));

        let bee = rig.draw(&LitFrame { bee: 1.0, ..frame(&items, 1.0, Light::OFF) });
        let petal_in_bee = bee.at(115, 50);
        assert!(petal_in_bee[0] < 10, "red is dark to a bee: {petal_in_bee:?}");
        assert!(bee.at(100, 50)[0] > 240, "the guide shows: {:?}", bee.at(100, 50));

        let half = rig.draw(&LitFrame { bee: 0.5, ..frame(&items, 1.0, Light::OFF) });
        let (from, to) = (bee.at(115, 50)[0], human.at(115, 50)[0]);
        assert!(half.at(115, 50)[0] > from && half.at(115, 50)[0] < to, "the modes blend");
    }

    #[test]
    fn a_later_opaque_shape_covers_the_uv_channel_beneath_it() {
        let glowing_in_uv = ArtShape { uv: 1.0, ..ArtShape::plain(disc(40.0, fill(0, 0, 0))) };
        let cover = ArtShape::plain(disc(15.0, fill(0, 0, 0)));
        let mut rig = Rig::new(&[glowing_in_uv, cover]);
        let items =
            [Item { shape: 0, transform: at(100.0, 50.0) }, Item { shape: 1, transform: at(100.0, 50.0) }];
        let bee = rig.draw(&LitFrame { bee: 1.0, ..frame(&items, 1.0, Light::OFF) });
        assert!(bee.at(125, 50)[0] > 240, "{:?}", bee.at(125, 50));
        assert!(bee.at(100, 50)[0] < 10, "{:?}", bee.at(100, 50));
    }

    #[test]
    fn gradient_fills_vary_as_authored() {
        let across = Paint::LinearGradient {
            start: Vec2::new(-40.0, 0.0),
            end: Vec2::new(40.0, 0.0),
            stops: vec![
                GradientStop { offset: 0.0, color: Color::BLACK },
                GradientStop { offset: 1.0, color: Color::WHITE },
            ],
        };
        let mut rig = Rig::new(&[ArtShape::plain(disc(40.0, Some(across)))]);
        let items = [Item { shape: 0, transform: at(100.0, 50.0) }];
        let image = rig.draw(&LitFrame { unlit: true, ..frame(&items, 0.0, Light::OFF) });
        let [dark, middle, light] = [70, 100, 130].map(|x| image.at(x, 50)[0]);
        assert!(dark < middle && middle < light, "{dark} {middle} {light}");
    }

    #[test]
    fn the_normal_view_shows_flat_as_the_standard_blue_with_green_up() {
        let mut rig = Rig::new(&[ArtShape::plain(disc(40.0, fill(255, 255, 255)))]);
        let items = [Item { shape: 0, transform: at(100.0, 50.0) }];
        let image = rig.draw(&LitFrame { mode: ViewMode::Normals, ..frame(&items, 1.0, Light::OFF) });
        let [r, g, b, _] = image.at(100, 50);
        assert!(r.abs_diff(128) <= 1 && g.abs_diff(128) <= 1 && b >= 254, "the flat top: {r} {g} {b}");
        assert!(image.at(68, 50)[0] < 110, "the left slope faces left: {:?}", image.at(68, 50));
        assert!(image.at(132, 50)[0] > 146, "the right slope faces right: {:?}", image.at(132, 50));
        // y is down on the stage, but green points up in a normal map.
        assert!(image.at(100, 18)[1] > 146, "the top slope faces up: {:?}", image.at(100, 18));
        assert!(image.at(100, 82)[1] < 110, "the bottom slope faces down: {:?}", image.at(100, 82));
    }

    #[test]
    fn side_by_side_shows_albedo_normals_and_lit_in_order() {
        let mut rig = Rig::new(&[ArtShape::plain(disc(40.0, fill(200, 40, 40)))]);
        let items = [Item { shape: 0, transform: at(100.0, 50.0) }];
        let view = LitFrame { mode: ViewMode::SideBySide, ..frame(&items, 0.0, Light::OFF) };
        let pixels = render_offscreen(&rig.gpu.device, &rig.gpu.queue, &mut rig.renderer, (600, 100), &view);
        let pixels = pixels.unwrap();
        let at = |x: usize| -> [u8; 3] {
            let i = (50 * 600 + x) * 4;
            [pixels[i], pixels[i + 1], pixels[i + 2]]
        };
        assert_eq!(at(100), [200, 40, 40], "albedo on the left");
        let [_, _, blue] = at(300);
        assert!(blue >= 254, "the normal map in the middle: {:?}", at(300));
        assert_eq!(at(500), [0, 0, 0], "lit on the right, with no light");
    }

    #[test]
    fn a_marker_leaves_the_normals_under_it_alone() {
        let surface = ArtShape::plain(disc(40.0, fill(255, 255, 255)));
        let marker = ArtShape {
            relief: false,
            marker: true,
            emission: 1.0,
            ..ArtShape::plain(disc(8.0, fill(255, 160, 40)))
        };
        let mut rig = Rig::new(&[surface, marker]);
        let items =
            [Item { shape: 0, transform: at(100.0, 50.0) }, Item { shape: 1, transform: at(68.0, 50.0) }];
        let normals = rig.draw(&LitFrame { mode: ViewMode::Normals, ..frame(&items, 0.0, Light::OFF) });
        assert!(normals.at(68, 50)[0] < 110, "the slope shows through: {:?}", normals.at(68, 50));
        let lit = rig.draw(&frame(&items, 0.0, Light::OFF));
        assert!(lit.at(68, 50)[0] > 240, "and the marker glows: {:?}", lit.at(68, 50));
    }

    /// A device with timestamp queries when the adapter supports them, which
    /// `HeadlessGpu` doesn't request.
    fn timed_device() -> (wgpu::Device, wgpu::Queue, wgpu::AdapterInfo) {
        // SAFETY: as in `Rig::new`.
        unsafe { std::env::set_var(FALLBACK_ENV, "1") };
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&backstage_render::adapter_options(None)))
            .expect("adapter");
        let info = adapter.get_info();
        let descriptor = wgpu::DeviceDescriptor {
            required_features: adapter.features() & wgpu::Features::TIMESTAMP_QUERY,
            ..Default::default()
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&descriptor)).expect("device");
        (device, queue, info)
    }

    #[test]
    fn timing_reports_each_pass_and_memory_counts_targets_and_maps() {
        let (device, queue, info) = timed_device();
        let mut renderer = LitRenderer::new(&device, backstage_render::OFFSCREEN_FORMAT);
        renderer.set_shapes(&device, &queue, &[ArtShape::plain(disc(40.0, fill(200, 200, 200)))], 16.0);
        let has_timestamps = device.features().contains(wgpu::Features::TIMESTAMP_QUERY);
        assert_eq!(renderer.enable_timing(&device, &queue), has_timestamps);
        let items = [Item { shape: 0, transform: at(100.0, 50.0) }];
        let mut times = None;
        for _ in 0..3 {
            render_offscreen(&device, &queue, &mut renderer, SIZE, &frame(&items, 0.2, raking_light()))
                .unwrap();
            renderer.submitted();
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            times = renderer.pass_times(&device).or(times);
        }
        // On Apple Silicon Metal TBDR, wgpu's same-command-buffer `resolve_query_set`
        // reads the final pass's `endOfFragmentSampleIndex` from the previous frame
        // (`end < begin`), so `pass_millis` returns `None`.
        if has_timestamps && info.backend != wgpu::Backend::Metal {
            let times = times.expect("a readback finished");
            assert!(times.iter().all(|ms| ms.is_finite() && *ms >= 0.0), "{times:?}");
            assert!(times[0] > 0.0, "the art pass takes time: {times:?}");
        } else if let Some(times) = times {
            assert!(times.iter().all(|ms| ms.is_finite() && *ms >= 0.0), "{times:?}");
        }

        let (targets, maps) = renderer.memory();
        assert_eq!(targets, target_bytes_per_pixel() * SIZE.0 as u64 * SIZE.1 as u64);
        assert!(maps > 0, "the disc's relief map is counted");
    }

    #[test]
    fn a_prepared_relief_replaces_the_bake() {
        let tilted = height::Relief {
            size: (1, 1),
            origin: Vec2::ZERO,
            texel: 1.0,
            texels: vec![[0.6, 0.0, 0.0, 1.0]],
        };
        let art = ArtShape { prepared: Some(tilted), ..ArtShape::plain(disc(40.0, fill(255, 255, 255))) };
        let mut rig = Rig::new(&[art]);
        let items = [Item { shape: 0, transform: at(100.0, 50.0) }];
        let image = rig.draw(&LitFrame { mode: ViewMode::Normals, ..frame(&items, 1.0, Light::OFF) });
        let [r, g, _, _] = image.at(100, 50);
        assert!(r.abs_diff(204) <= 1 && g.abs_diff(128) <= 1, "its tilt, even on a flat top: {r} {g}");
    }

    #[test]
    fn art_outside_the_stage_is_clipped() {
        let mut rig = Rig::new(&[ArtShape::plain(disc(40.0, fill(255, 255, 255)))]);
        let items = [Item { shape: 0, transform: at(100.0, 50.0) }];
        let clipped = LitFrame { stage: Vec2::new(100.0, 100.0), ..frame(&items, 1.0, Light::OFF) };
        let image = rig.draw(&clipped);
        assert!(image.sum(90, 50) > 700, "inside: {:?}", image.at(90, 50));
        assert_eq!(image.sum(110, 50), 0, "past the stage's edge");
    }

    #[test]
    fn normals_mirror_turn_and_ignore_uniform_scale() {
        let close = |a: Vec2, b: Vec2| (a - b).length() < 1e-5;
        let mirror = normal_matrix(Mat2::from_diagonal(Vec2::new(-1.0, 1.0)));
        assert!(close(mirror * Vec2::X, Vec2::NEG_X));
        let turned = normal_matrix(Mat2::from_angle(std::f32::consts::FRAC_PI_2));
        assert!(close(turned * Vec2::X, Vec2::Y));
        let scaled = normal_matrix(Mat2::from_diagonal(Vec2::splat(3.0)));
        assert!(close(scaled * Vec2::X, Vec2::X));
        assert_eq!(normal_matrix(Mat2::ZERO), Mat2::IDENTITY, "scaled to nothing");
    }
}

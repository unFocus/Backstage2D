//! Backstage2D renderer: draws an evaluated [`Scene`] with wgpu.
//!
//! Shapes are tessellated with lyon once and cached; each item is drawn with
//! its world transform, opacity, and color transform. Gradients are evaluated
//! per fragment. Colors are authored sRGB and blended in sRGB space (like
//! Flash and CSS). Output is 4× MSAA, resolved into a caller-provided
//! `wgpu::TextureView`. See `docs/rendering.md`.

#![forbid(unsafe_code)]

#[cfg(feature = "golden")]
pub mod golden;
pub mod lit;
mod offscreen;
pub mod pick;
pub mod relief;
pub mod tessellate;
pub mod text;

#[cfg(not(target_arch = "wasm32"))]
pub use offscreen::{Error, HeadlessGpu, OFFSCREEN_FORMAT, OffscreenTarget, backends};
pub use offscreen::{FALLBACK_ENV, adapter_options};

use backstage_core::{AssetFiles, AssetId, Color, DrawContent, MaterialId, Project, Scene, Shape, ViewMode};
use bytemuck::{Pod, Zeroable};
use glam::{Affine2, Vec2};
use std::collections::{HashMap, HashSet};
use wgpu::util::DeviceExt;

/// Background around the stage in the editor.
pub const PASTEBOARD: wgpu::Color = wgpu::Color { r: 0.23, g: 0.23, b: 0.25, a: 1.0 };
/// Bars around the stage in the player.
pub const LETTERBOX: wgpu::Color = wgpu::Color::BLACK;
/// The edited composition's origin (registration point) mark.
pub const ORIGIN_MARKER: [f32; 4] = [0.15, 0.15, 0.18, 0.9];
/// Selection boxes on the editor's stage.
pub const SELECTION: [f32; 4] = [0x2f as f32 / 255.0, 0x7d as f32 / 255.0, 1.0, 1.0];
/// The box around what a click would pick.
pub const HOVER: [f32; 4] = [0x2f as f32 / 255.0, 0x7d as f32 / 255.0, 1.0, 0.5];
/// Grid lines on the editor's stage.
pub const GRID: [f32; 4] = [0.45, 0.55, 0.7, 0.35];
/// Grid lines closer than this on screen, in logical pixels, are thinned.
const GRID_MIN_GAP: f32 = 8.0;
/// Inside the marquee.
pub const MARQUEE: [f32; 4] = [0x2f as f32 / 255.0, 0x7d as f32 / 255.0, 1.0, 0.15];
/// Multisample count for anti-aliasing.
pub const SAMPLE_COUNT: u32 = 4;
/// Gap between the stage and the viewport edge, in logical pixels.
pub const STAGE_MARGIN: f32 = 24.0;

/// Everything needed to draw one frame.
pub struct Frame<'a> {
    pub project: &'a Project,
    /// The project's asset files (fonts, bitmaps).
    pub assets: &'a AssetFiles,
    pub scene: &'a Scene<'a>,
    /// Physical pixels per logical pixel.
    pub scale: f32,
    pub presentation: Presentation,
    /// Where the stage sits, when the editor has zoomed or panned it
    /// ([`Framing::around`]). `None`: where `presentation` puts it
    /// ([`frame_stage`]).
    pub framing: Option<Framing>,
    /// The editor's outline view: for each scene item (by index), draw it
    /// as thin outlines in this colour instead. Empty for the player.
    pub outlines: &'a [Option<Color>],
    /// The editor's mark for the edited composition's origin, in stage
    /// coordinates, when it isn't the stage's top-left corner.
    pub origin_marker: Option<Vec2>,
    /// The editor's on-stage marks (selection and hover boxes), drawn over
    /// the items. Empty for the player.
    pub overlay: &'a [Overlay],
    /// The editor's spatial grid, drawn behind the items. `None` for the
    /// player, or with snapping off.
    pub grid: Option<Grid>,
    /// What a lit project shows (DE-51): the player's is always `Lit`, and
    /// an unlit project draws the same in every mode.
    pub view: ViewMode,
    /// The editor's preview light (DE-50), at a stage point: lights a lit
    /// project besides its own lights. `None` for the player.
    pub preview_light: Option<Vec2>,
}

/// A grid of `spacing` stage units through stage point `origin` (where the
/// edited composition's origin is drawn).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Grid {
    pub spacing: Vec2,
    pub origin: Vec2,
}

/// An editor mark drawn over the stage, in screen pixels whatever the zoom.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Overlay {
    /// A 1 px rectangle outline around `rect` (stage coordinates), drawn
    /// `outset` logical pixels outside it, so it stays clear of edges it
    /// shares with what's drawn (the stage's, say).
    Box { rect: pick::Rect, color: [f32; 4], outset: f32 },
    /// `rect` filled.
    Fill { rect: pick::Rect, color: [f32; 4] },
    /// A 1 px outline through four stage points, in order: a box that
    /// turns and skews with what it surrounds.
    Outline { corners: [Vec2; 4], color: [f32; 4] },
    /// A transform handle at a stage point, the same size on screen at any
    /// zoom.
    Handle { at: Vec2, kind: HandleKind },
    /// A 1 px circle around stage point `center`, `radius` stage units
    /// across (so it scales with the zoom), solid or dashed.
    Circle { center: Vec2, radius: f32, color: [f32; 4], dashed: bool },
    /// Where a light is (DE-40): a small sun in the light's colour, ringed
    /// dark and haloed light so it shows on any art, the same size on
    /// screen at any zoom. `color` is opaque.
    LightMarker { at: Vec2, color: [f32; 4] },
    /// A 1 px line between two stage points: a piece of an outline being
    /// edited, or a curve handle's arm.
    Segment { from: Vec2, to: Vec2, color: [f32; 4] },
    /// A point being edited (DE-4), the same size on screen at any zoom.
    Point { at: Vec2, kind: PointMark },
}

/// How a [`Overlay::Point`] looks. White with a blue edge, or all blue
/// when selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointMark {
    /// A small square.
    Corner { selected: bool },
    /// A small disc.
    Smooth { selected: bool },
    /// The end of a curve handle: a smaller blue disc.
    Handle,
}

/// Half a point's mark across, in logical pixels.
pub const POINT_HALF: f32 = 3.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandleKind {
    /// A scale handle: a small white square with a blue edge.
    Square,
    /// The pivot (registration point): a small diamond with a dot.
    Pivot,
}

/// Half a scale handle's side, in logical pixels.
pub const HANDLE_HALF: f32 = 3.5;

/// A light marker's reach from its centre, rays included, in logical
/// pixels: what picking it allows.
pub const LIGHT_MARKER_RADIUS: f32 = 10.0;

/// How the stage is framed in the viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presentation {
    /// The editor's stage section: pasteboard, margin, shadow, and the
    /// never enlarged past 1 stage unit per logical pixel.
    Editor,
    /// The player: the stage fills the window (keeping its aspect ratio)
    /// between black bars, with no shadow or crosshair.
    Player,
}

/// Where the stage sits in the viewport.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Framing {
    /// Stage coordinates → physical pixels.
    pub view: Affine2,
    /// Stage size in physical pixels.
    pub stage_size: Vec2,
}

impl Framing {
    /// A `stage` of stage units with stage point `center` at the middle of
    /// a `viewport` of physical pixels, `fit` of them per stage unit.
    pub fn around(viewport: (u32, u32), stage: (f32, f32), center: Vec2, fit: f32) -> Self {
        let origin = Vec2::new(viewport.0 as f32, viewport.1 as f32) / 2.0 - center * fit;
        Self {
            view: Affine2::from_translation(origin) * Affine2::from_scale(Vec2::splat(fit)),
            stage_size: Vec2::new(stage.0, stage.1) * fit,
        }
    }
}

/// Fits a `stage` of stage units into a `viewport` of physical pixels,
/// centered.
/// - `Editor`: with a margin, never enlarging beyond 1 stage unit per
///   logical pixel.
/// - `Player`: as large as fits. In pixel-art mode the scale is rounded down
///   to a whole number once the viewport is at least as big as the stage,
///   so stage pixels stay square.
pub fn frame_stage(
    viewport: (u32, u32),
    stage: (f32, f32),
    scale: f32,
    presentation: Presentation,
    pixel_art: bool,
) -> Framing {
    let (vw, vh) = (viewport.0 as f32, viewport.1 as f32);
    let fit = match presentation {
        Presentation::Editor => {
            let margin = STAGE_MARGIN * scale;
            ((vw - 2.0 * margin) / stage.0).min((vh - 2.0 * margin) / stage.1).min(scale)
        }
        Presentation::Player => {
            let fit = (vw / stage.0).min(vh / stage.1);
            if pixel_art && fit >= 1.0 { fit.floor() } else { fit }
        }
    }
    .max(0.01);
    let size = Vec2::new(stage.0, stage.1) * fit;
    let origin = (Vec2::new(vw, vh) - size) / 2.0;
    Framing {
        view: Affine2::from_translation(origin) * Affine2::from_scale(Vec2::splat(fit)),
        stage_size: size,
    }
}

/// Pixel-art mode: moves an item to whole physical pixels. Only the
/// translation changes, so rotation and scale stay exact.
pub fn snap_to_pixels(mut m: Affine2) -> Affine2 {
    m.translation = m.translation.round();
    m
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    viewport: [f32; 2],
    _pad: [f32; 2],
}

/// A rotated solid rectangle in physical pixels (`quads.wgsl`), used for
/// the stage background, its shadow, and the editor's marks.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Quad {
    center: [f32; 2],
    half_size: [f32; 2],
    angle: f32,
    color: [f32; 4],
}

/// Per-item instance data (`scene.wgsl` locations 2..=7). Field order must
/// match the attribute list: `vertex_attr_array!` packs attributes back to
/// back, so any padding must come last.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ItemInstance {
    m0: [f32; 2],
    m1: [f32; 2],
    m2: [f32; 2],
    multiply: [f32; 4],
    add: [f32; 4],
    opacity: f32,
    _pad: f32,
}

const ITEM_ATTRIBUTES: [wgpu::VertexAttribute; 6] = wgpu::vertex_attr_array![
    2 => Float32x2, 3 => Float32x2, 4 => Float32x2, 5 => Float32x4, 6 => Float32x4, 7 => Float32
];

pub(crate) struct GpuMesh {
    pub(crate) vertices: wgpu::Buffer,
    pub(crate) indices: wgpu::Buffer,
    pub(crate) index_count: u32,
    paints: wgpu::BindGroup,
    paint_buffer: wgpu::Buffer,
    /// Each paint's path, for materials.
    paint_paths: Vec<u32>,
    /// The lit art pass's bind group, made when first drawn lit.
    pub(crate) lit: Option<lit::LitMesh>,
}

/// What a cached mesh was tessellated from, and its outline colour when
/// drawn as an outline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum MeshKey {
    /// A shape, by its address in `cache_owner`.
    Shape { addr: usize, outline: Option<[u8; 4]> },
    /// A glyph of a font at a size and weight (as bits), in a colour and a
    /// material (lit projects).
    Glyph {
        font: AssetId,
        glyph: u32,
        size: u32,
        weight: u32,
        color: [u8; 4],
        material: Option<MaterialId>,
        outline: Option<[u8; 4]>,
    },
}

impl MeshKey {
    fn outline(self) -> Option<[u8; 4]> {
        match self {
            MeshKey::Shape { outline, .. } | MeshKey::Glyph { outline, .. } => outline,
        }
    }
}

pub struct Renderer {
    format: wgpu::TextureFormat,
    quad_pipeline: wgpu::RenderPipeline,
    scene_pipeline: wgpu::RenderPipeline,
    globals: wgpu::Buffer,
    globals_bind_group: wgpu::BindGroup,
    globals_layout: wgpu::BindGroupLayout,
    paints_layout: wgpu::BindGroupLayout,
    quads: GrowBuffer,
    items: GrowBuffer,
    /// Tessellated shapes and glyphs. `None`: nothing to draw (an empty
    /// shape, a space).
    meshes: HashMap<MeshKey, Option<GpuMesh>>,
    cache_owner: usize,
    /// How finely `meshes` are flattened ([`tessellate::detail`]).
    detail: f32,
    /// How wide outline meshes are stroked, in stage units.
    outline_width: f32,
    /// Shapes' baked relief (`None`: flat), kept when `meshes` are rebuilt
    /// for another zoom: a bake takes milliseconds.
    reliefs: HashMap<MeshKey, Option<lit::ReliefMap>>,
    /// Shapes changing every frame, by address: their relief is baked
    /// coarsely until the cache is cleared.
    drafts: HashSet<usize>,
    typesetter: text::Typesetter,
    msaa: Option<((u32, u32), wgpu::TextureView)>,
    /// Lit frames' passes, made for the first one (ADR 0010).
    lit: Option<lit::Lit>,
}

impl Renderer {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let globals_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &globals_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: globals.as_entire_binding() }],
        });
        let paints_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("paints"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let target = [Some(wgpu::ColorTargetState {
            format,
            blend: Some(wgpu::BlendState::ALPHA_BLENDING),
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let multisample = wgpu::MultisampleState { count: SAMPLE_COUNT, ..Default::default() };

        let quad_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("quads"),
            source: wgpu::ShaderSource::Wgsl(include_str!("quads.wgsl").into()),
        });
        let quad_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("quads"),
            bind_group_layouts: &[Some(&globals_layout)],
            immediate_size: 0,
        });
        let quad_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("quads"),
            layout: Some(&quad_layout),
            vertex: wgpu::VertexState {
                module: &quad_shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<Quad>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x2, 1 => Float32x2, 2 => Float32, 3 => Float32x4
                    ],
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample,
            fragment: Some(wgpu::FragmentState {
                module: &quad_shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &target,
            }),
            multiview_mask: None,
            cache: None,
        });

        let scene_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("scene"),
            source: wgpu::ShaderSource::Wgsl(include_str!("scene.wgsl").into()),
        });
        let scene_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("scene"),
            bind_group_layouts: &[Some(&globals_layout), Some(&paints_layout)],
            immediate_size: 0,
        });
        let scene_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("scene"),
            layout: Some(&scene_layout),
            vertex: wgpu::VertexState {
                module: &scene_shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[
                    Some(wgpu::VertexBufferLayout {
                        array_stride: size_of::<tessellate::Vertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Uint32],
                    }),
                    Some(wgpu::VertexBufferLayout {
                        array_stride: size_of::<ItemInstance>() as u64,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &ITEM_ATTRIBUTES,
                    }),
                ],
            },
            // Tessellated winding isn't guaranteed; never cull.
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample,
            fragment: Some(wgpu::FragmentState {
                module: &scene_shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &target,
            }),
            multiview_mask: None,
            cache: None,
        });

        Self {
            format,
            quad_pipeline,
            scene_pipeline,
            globals,
            globals_bind_group,
            globals_layout,
            paints_layout,
            quads: GrowBuffer::new("quad instances"),
            items: GrowBuffer::new("item instances"),
            meshes: HashMap::new(),
            cache_owner: 0,
            detail: 1.0,
            outline_width: tessellate::OUTLINE_WIDTH,
            reliefs: HashMap::new(),
            drafts: HashSet::new(),
            typesetter: text::Typesetter::new(),
            msaa: None,
            lit: None,
        }
    }

    /// Forgets all cached meshes. Call when the project is replaced or its
    /// shapes are edited.
    pub fn clear_cache(&mut self) {
        self.meshes.clear();
        self.reliefs.clear();
        self.drafts.clear();
    }

    /// Meshes are keyed by shape address, which is only meaningful for the
    /// project that owns them: another one starts afresh.
    fn set_owner(&mut self, project: &Project) {
        let owner = project as *const Project as usize;
        if owner != self.cache_owner {
            self.clear_cache();
            self.cache_owner = owner;
        }
    }

    /// Forgets what's cached for `shape`, which changed in place in
    /// `project`, as it does while a drag previews. Until the cache is
    /// cleared, its relief is baked coarsely, to keep up.
    pub fn redraft_shape(&mut self, project: &Project, shape: &Shape) {
        self.set_owner(project);
        let changed = shape as *const Shape as usize;
        let keep = |key: &MeshKey| !matches!(key, MeshKey::Shape { addr, .. } if *addr == changed);
        self.meshes.retain(|key, _| keep(key));
        self.reliefs.retain(|key, _| keep(key));
        self.drafts.insert(changed);
    }

    /// Drops the meshes made for another zoom: all of them when curves need
    /// another level of detail, or the outlines, which stay thin on screen.
    /// `fit` is physical pixels per stage unit, `scale` per logical pixel.
    fn fit_meshes(&mut self, fit: f32, scale: f32) {
        let detail = tessellate::detail(fit);
        if detail != self.detail {
            self.detail = detail;
            self.meshes.clear();
        }
        let width = tessellate::OUTLINE_WIDTH / (fit / scale).max(1.0);
        if width != self.outline_width {
            self.outline_width = width;
            self.meshes.retain(|key, _| key.outline().is_none());
        }
    }

    /// Shapes and lays out text for drawing and for hit testing, from the
    /// asset files of the last frame drawn (or [`Typesetter::set_files`]).
    pub fn typesetter(&self) -> &text::Typesetter {
        &self.typesetter
    }

    /// Whether `key` has a mesh to draw, tessellating `shape` the first
    /// time (`None`: nothing to draw).
    fn mesh_for(
        &mut self,
        device: &wgpu::Device,
        key: MeshKey,
        shape: impl FnOnce(&Self) -> Option<Shape>,
    ) -> bool {
        if !self.meshes.contains_key(&key) {
            let mesh = shape(self).map(|shape| match key.outline() {
                Some([r, g, b, a]) => {
                    let color = Color::rgba8(r, g, b, a);
                    tessellate::tessellate_outline(&shape, color, self.outline_width, self.detail)
                }
                None => tessellate::tessellate(&shape, self.detail),
            });
            let gpu = mesh
                .filter(|m| !m.indices.is_empty() && !m.paints.is_empty())
                .map(|mesh| self.upload(device, &mesh));
            self.meshes.insert(key, gpu);
        }
        self.meshes[&key].is_some()
    }

    fn upload(&self, device: &wgpu::Device, mesh: &tessellate::Mesh) -> GpuMesh {
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mesh vertices"),
            contents: bytemuck::cast_slice(&mesh.vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mesh indices"),
            contents: bytemuck::cast_slice(&mesh.indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        let paint_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mesh paints"),
            contents: bytemuck::cast_slice(&mesh.paints),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let paints = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mesh paints"),
            layout: &self.paints_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: paint_buffer.as_entire_binding() }],
        });
        GpuMesh {
            vertices,
            indices,
            index_count: mesh.indices.len() as u32,
            paints,
            paint_buffer,
            paint_paths: mesh.paint_paths.clone(),
            lit: None,
        }
    }

    fn msaa_view(&mut self, device: &wgpu::Device, size: (u32, u32)) -> wgpu::TextureView {
        if self.msaa.as_ref().is_none_or(|(s, _)| *s != size) {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("msaa target"),
                size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: SAMPLE_COUNT,
                dimension: wgpu::TextureDimension::D2,
                format: self.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            self.msaa = Some((size, texture.create_view(&Default::default())));
        }
        self.msaa.as_ref().unwrap().1.clone()
    }

    /// Records `frame` into `encoder`, resolving into `view` (`size` physical
    /// pixels, single-sampled, in the renderer's format).
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        size: (u32, u32),
        frame: &Frame,
    ) {
        self.set_owner(frame.project);
        self.typesetter.set_files(frame.assets);
        let settings = &frame.project.settings;
        let framing = frame.framing.unwrap_or_else(|| {
            let stage = (settings.stage_width as f32, settings.stage_height as f32);
            frame_stage(size, stage, frame.scale, frame.presentation, settings.pixel_art)
        });
        self.fit_meshes(framing.view.matrix2.x_axis.x, frame.scale);

        // Background quads (shadow, stage), then items, then the crosshair.
        let (quads, under) = overlay_quads(&framing, size, frame, settings.background);
        let lighting = frame.scene.lighting.filter(|_| frame.view != ViewMode::Unlit);
        let mut instances = Vec::with_capacity(frame.scene.items.len());
        let mut lit_instances = Vec::new();
        let mut draws = Vec::with_capacity(frame.scene.items.len());
        for (i, item) in frame.scene.items.iter().enumerate() {
            let outline = frame.outlines.get(i).copied().flatten().map(Color::to_rgba8);
            let lit = lighting.is_some();
            let mut push = |key: MeshKey, local: Affine2| {
                let mut m = framing.view * item.transform * local;
                if settings.pixel_art {
                    m = snap_to_pixels(m);
                }
                if lit {
                    let at = item.transform * local;
                    draws.push((key, lit_instances.len() as u32));
                    lit_instances.push(lit::LitInstance::new(
                        m,
                        at,
                        item.color.multiply,
                        item.color.add,
                        item.opacity,
                    ));
                } else {
                    draws.push((key, instances.len() as u32));
                    instances.push(ItemInstance {
                        m0: m.matrix2.x_axis.to_array(),
                        m1: m.matrix2.y_axis.to_array(),
                        m2: m.translation.to_array(),
                        multiply: item.color.multiply,
                        add: item.color.add,
                        opacity: item.opacity,
                        _pad: 0.0,
                    });
                }
            };
            match &item.content {
                &DrawContent::Shape(shape) => {
                    let key = MeshKey::Shape { addr: shape as *const Shape as usize, outline };
                    if self.mesh_for(device, key, |_| Some(shape.clone())) {
                        if lit {
                            self.lit_mesh_for(
                                device,
                                queue,
                                key,
                                frame.project,
                                |i| shape.paths.get(i).and_then(|p| p.material),
                                Some(shape),
                            );
                        }
                        push(key, Affine2::IDENTITY);
                    }
                }
                DrawContent::Text { text, string } => {
                    let Some(layout) = self.typesetter.layout(text, string) else { continue };
                    let shift = Vec2::new(layout.shift(text.align), 0.0);
                    for glyph in &layout.glyphs {
                        let key = MeshKey::Glyph {
                            font: text.font,
                            glyph: glyph.id,
                            size: text.size.to_bits(),
                            weight: text.weight.to_bits(),
                            color: text.color.to_rgba8(),
                            material: text.material,
                            outline,
                        };
                        if self.mesh_for(device, key, |this| this.typesetter.glyph_shape(text, glyph.id)) {
                            if lit {
                                self.lit_mesh_for(device, queue, key, frame.project, |_| text.material, None);
                            }
                            push(key, Affine2::from_translation(glyph.offset + shift));
                        }
                    }
                }
                DrawContent::Bitmap(_) => {} // Not yet.
            }
        }

        queue.write_buffer(
            &self.globals,
            0,
            bytemuck::bytes_of(&Globals { viewport: [size.0 as f32, size.1 as f32], _pad: [0.0; 2] }),
        );
        self.quads.write(device, queue, bytemuck::cast_slice(&quads), wgpu::BufferUsages::VERTEX);
        self.items.write(device, queue, bytemuck::cast_slice(&instances), wgpu::BufferUsages::VERTEX);
        if let Some(lighting) = lighting {
            let lit = self.lit.get_or_insert_with(|| {
                lit::Lit::new(device, queue, &self.globals_layout, self.format, SAMPLE_COUNT)
            });
            let lit_frame = lit::LitFrame {
                lighting,
                lights: &frame.scene.lights,
                view: framing.view,
                mode: frame.view,
                preview: frame.preview_light,
                stage: Vec2::new(settings.stage_width as f32, settings.stage_height as f32),
                instances: &lit_instances,
            };
            let meshes = &self.meshes;
            let draws = draws.iter().filter_map(|(key, instance)| Some((meshes[key].as_ref()?, *instance)));
            lit.prepare(
                device,
                queue,
                encoder,
                &self.globals_bind_group,
                size,
                SAMPLE_COUNT,
                &lit_frame,
                draws,
                settings.background,
            );
        }
        let msaa = self.msaa_view(device, size);

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("stage"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &msaa,
                depth_slice: None,
                resolve_target: Some(view),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(match frame.presentation {
                        Presentation::Editor => PASTEBOARD,
                        Presentation::Player => LETTERBOX,
                    }),
                    store: wgpu::StoreOp::Discard,
                },
            })],
            ..Default::default()
        });
        pass.set_bind_group(0, &self.globals_bind_group, &[]);

        let quad_buffer = self.quads.buffer();
        if let (Some(lit), Some(buffer)) = (self.lit.as_ref().filter(|_| lighting.is_some()), quad_buffer) {
            // Lit: the shadow, then the lit stage (its background was lit
            // with it), then the grid and the marks, all unlit.
            let shadow = u32::from(frame.presentation == Presentation::Editor);
            pass.set_pipeline(&self.quad_pipeline);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..6, 0..shadow);
            lit.finish(&mut pass, (framing.view.translation, framing.stage_size), size);
            pass.set_bind_group(0, &self.globals_bind_group, &[]);
            pass.set_pipeline(&self.quad_pipeline);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..6, shadow + 1..quads.len() as u32);
            return;
        }
        pass.set_pipeline(&self.quad_pipeline);
        if let Some(buffer) = quad_buffer {
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..6, 0..under);
        }

        if let Some(item_buffer) = self.items.buffer() {
            pass.set_pipeline(&self.scene_pipeline);
            pass.set_vertex_buffer(1, item_buffer.slice(..));
            for (key, instance) in &draws {
                let mesh = self.meshes[key].as_ref().expect("only drawn with a mesh");
                pass.set_bind_group(1, &mesh.paints, &[]);
                pass.set_vertex_buffer(0, mesh.vertices.slice(..));
                pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..mesh.index_count, 0, *instance..*instance + 1);
            }
        }

        if let Some(buffer) = quad_buffer
            && quads.len() as u32 > under
        {
            pass.set_pipeline(&self.quad_pipeline);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..6, under..quads.len() as u32);
        }
    }

    /// Makes `key`'s lit bind group the first time it's drawn lit: its
    /// paints' materials and, for a shape, its baked relief.
    fn lit_mesh_for(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: MeshKey,
        project: &Project,
        material_of_path: impl Fn(usize) -> Option<MaterialId>,
        shape: Option<&Shape>,
    ) {
        let Some(Some(mesh)) = self.meshes.get(&key) else { return };
        if mesh.lit.is_some() {
            return;
        }
        let outline = key.outline().is_some();
        let surfaces = lit::surfaces(project, material_of_path, &mesh.paint_paths, outline);
        let lit = self.lit.get_or_insert_with(|| {
            lit::Lit::new(device, queue, &self.globals_layout, self.format, SAMPLE_COUNT)
        });
        let relief = shape.filter(|_| !outline).and_then(|shape| {
            let draft = self.drafts.contains(&(shape as *const Shape as usize));
            let map = self.reliefs.entry(key).or_insert_with(|| {
                let baked = if draft { relief::bake_draft(shape) } else { relief::bake(shape) };
                baked.map(|relief| lit::Lit::relief(device, queue, &relief))
            });
            map.as_ref()
        });
        let made = lit.mesh(device, &mesh.paint_buffer, &surfaces, relief);
        if let Some(Some(mesh)) = self.meshes.get_mut(&key) {
            mesh.lit = Some(made);
        }
    }
}

/// The stage's background (and, in the editor, its shadow), drawn under the
/// items, followed by the editor's marks, drawn over them.
/// Returns the quads and how many go under.
fn overlay_quads(
    framing: &Framing,
    viewport: (u32, u32),
    frame: &Frame,
    background: backstage_core::Color,
) -> (Vec<Quad>, u32) {
    let scale = frame.scale;
    let editor = frame.presentation == Presentation::Editor;
    let center = framing.view.translation + framing.stage_size / 2.0;
    let half = (framing.stage_size / 2.0).to_array();
    let mut quads = Vec::new();
    if editor {
        quads.push(Quad {
            center: (center + Vec2::splat(4.0 * scale)).to_array(),
            half_size: half,
            angle: 0.0,
            color: [0.0, 0.0, 0.0, 0.35],
        });
    }
    quads.push(Quad {
        center: center.to_array(),
        half_size: half,
        angle: 0.0,
        color: [background.r, background.g, background.b, background.a],
    });
    if let Some(grid) = frame.grid.filter(|g| {
        editor
            && g.spacing.x.is_finite()
            && g.spacing.y.is_finite()
            && g.origin.x.is_finite()
            && g.origin.y.is_finite()
            && g.spacing.x > 0.0
            && g.spacing.y > 0.0
            && scale.is_finite()
            && scale > 0.0
    }) {
        grid_quads(&mut quads, framing, viewport, grid, scale);
    }
    let under = quads.len() as u32;
    if let Some(origin) = frame.origin_marker.filter(|_| editor) {
        let p = framing.view.transform_point2(origin);
        let (px, py) = (p.x.floor() + 0.5, p.y.floor() + 0.5);
        let (arm, thick) = (7.0 * scale, scale.max(1.0));
        for half_size in [[arm, thick / 2.0], [thick / 2.0, arm]] {
            quads.push(Quad { center: [px, py], half_size, angle: 0.0, color: ORIGIN_MARKER });
        }
    }
    for overlay in frame.overlay.iter().filter(|_| editor) {
        match *overlay {
            Overlay::Box { rect, color, outset } => {
                box_quads(&mut quads, framing, rect, scale, outset * scale, color)
            }
            Overlay::Outline { corners, color } => {
                let t = scale.max(1.0) / 2.0;
                // Corners on pixel centres: crisp when the box is square on.
                let snap = |p: Vec2| p.floor() + 0.5;
                for i in 0..4 {
                    let a = snap(framing.view.transform_point2(corners[i]));
                    let b = snap(framing.view.transform_point2(corners[(i + 1) % 4]));
                    let d = b - a;
                    quads.push(Quad {
                        center: ((a + b) / 2.0).to_array(),
                        half_size: [d.length() / 2.0 + t, t],
                        angle: d.y.atan2(d.x),
                        color,
                    });
                }
            }
            Overlay::Handle { at, kind } => {
                let c = framing.view.transform_point2(at);
                let c = [c.x.floor() + 0.5, c.y.floor() + 0.5];
                let half = HANDLE_HALF * scale;
                let ring = scale.max(1.0);
                let (angle, dot) = match kind {
                    HandleKind::Square => (0.0, false),
                    HandleKind::Pivot => (std::f32::consts::FRAC_PI_4, true),
                };
                for (h, color) in [(half + ring, SELECTION), (half, [1.0; 4])] {
                    quads.push(Quad { center: c, half_size: [h, h], angle, color });
                }
                if dot {
                    quads.push(Quad { center: c, half_size: [ring, ring], angle: 0.0, color: SELECTION });
                }
            }
            Overlay::Circle { center, radius, color, dashed } => {
                circle_quads(&mut quads, framing, center, radius, scale, color, dashed)
            }
            Overlay::Segment { from, to, color } => {
                let (a, b) = (framing.view.transform_point2(from), framing.view.transform_point2(to));
                let (d, t) = (b - a, scale.max(1.0) / 2.0);
                quads.push(Quad {
                    center: ((a + b) / 2.0).to_array(),
                    half_size: [d.length() / 2.0 + t, t],
                    angle: d.y.atan2(d.x),
                    color,
                });
            }
            Overlay::Point { at, kind } => {
                let c = framing.view.transform_point2(at);
                let c = [c.x.floor() + 0.5, c.y.floor() + 0.5];
                let (half, ring) = (POINT_HALF * scale, scale.max(1.0));
                let inside = |selected: bool| if selected { SELECTION } else { [1.0; 4] };
                match kind {
                    PointMark::Corner { selected } => {
                        for (h, color) in [(half + ring, SELECTION), (half, inside(selected))] {
                            quads.push(Quad { center: c, half_size: [h, h], angle: 0.0, color });
                        }
                    }
                    PointMark::Smooth { selected } => {
                        disc_quads(&mut quads, c, half + ring * 1.5, SELECTION);
                        disc_quads(&mut quads, c, half + ring * 0.5, inside(selected));
                    }
                    PointMark::Handle => disc_quads(&mut quads, c, half, SELECTION),
                }
            }
            Overlay::LightMarker { at, color } => light_marker_quads(&mut quads, framing, at, scale, color),
            Overlay::Fill { rect, color } => {
                let a = framing.view.transform_point2(rect.min);
                let b = framing.view.transform_point2(rect.max);
                quads.push(Quad {
                    center: ((a + b) / 2.0).to_array(),
                    half_size: ((b - a).abs() / 2.0).to_array(),
                    angle: 0.0,
                    color,
                });
            }
        }
    }
    (quads, under)
}

/// The grid's lines across the stage, 1 px wide, every 2nd, 4th, … one if
/// they'd be closer than `GRID_MIN_GAP` on screen. Only those in the
/// `viewport`: zoomed in, a big stage has thousands.
fn grid_quads(quads: &mut Vec<Quad>, framing: &Framing, viewport: (u32, u32), grid: Grid, scale: f32) {
    let fit = framing.view.matrix2.x_axis.x;
    if !fit.is_finite()
        || fit <= 0.0
        || !scale.is_finite()
        || scale <= 0.0
        || !grid.spacing.x.is_finite()
        || !grid.spacing.y.is_finite()
        || !grid.origin.x.is_finite()
        || !grid.origin.y.is_finite()
        || !framing.view.translation.is_finite()
        || !framing.stage_size.is_finite()
    {
        return;
    }
    let thin = |mut step: f32| {
        if !step.is_finite() || step <= 0.0 {
            return 0.0;
        }
        let target = GRID_MIN_GAP * scale;
        while step * fit < target {
            let next = step * 2.0;
            if !next.is_finite() {
                return 0.0;
            }
            step = next;
        }
        step
    };
    let step_x = thin(grid.spacing.x);
    let step_y = thin(grid.spacing.y);
    let size = framing.stage_size / fit; // in stage units
    let t = scale.max(1.0) / 2.0;
    let top_left = framing.view.translation;
    let mid = top_left + framing.stage_size / 2.0;
    // Lines at origin + i × step inside 0..=size and in view, on each axis.
    let lines = |origin: f32, step: f32, extent: f32, corner: f32, pixels: u32| {
        let (from, to) = (-corner / fit, (pixels as f32 - corner) / fit);
        let lo = ((from.max(0.0) - origin) / step).ceil();
        let hi = ((to.min(extent) - origin) / step).floor();
        let range =
            (lo.is_finite() && hi.is_finite() && lo >= i64::MIN as f32 && hi <= i64::MAX as f32 && lo <= hi)
                .then_some((lo as i64)..=(hi as i64));
        range.into_iter().flatten().map(move |i| origin + i as f32 * step)
    };
    if step_x > 0.0 {
        for x in lines(grid.origin.x, step_x, size.x, top_left.x, viewport.0) {
            let sx = (top_left.x + x * fit).floor() + 0.5;
            quads.push(Quad {
                center: [sx, mid.y],
                half_size: [t, framing.stage_size.y / 2.0],
                angle: 0.0,
                color: GRID,
            });
        }
    }
    if step_y > 0.0 {
        for y in lines(grid.origin.y, step_y, size.y, top_left.y, viewport.1) {
            let sy = (top_left.y + y * fit).floor() + 0.5;
            quads.push(Quad {
                center: [mid.x, sy],
                half_size: [framing.stage_size.x / 2.0, t],
                angle: 0.0,
                color: GRID,
            });
        }
    }
}

/// A 1 px (logical) outline around `rect`, `outset` physical pixels
/// outside it, its edges on pixel centres so they stay crisp.
fn box_quads(
    quads: &mut Vec<Quad>,
    framing: &Framing,
    rect: pick::Rect,
    scale: f32,
    outset: f32,
    color: [f32; 4],
) {
    let a = framing.view.transform_point2(rect.min) - Vec2::splat(outset);
    let b = framing.view.transform_point2(rect.max) + Vec2::splat(outset);
    let (x0, y0) = (a.x.min(b.x).floor() + 0.5, a.y.min(b.y).floor() + 0.5);
    let (x1, y1) = (a.x.max(b.x).floor() + 0.5, a.y.max(b.y).floor() + 0.5);
    let t = scale.max(1.0) / 2.0;
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let (hw, hh) = ((x1 - x0) / 2.0, (y1 - y0) / 2.0);
    // Top and bottom span the corners; the sides fit between them.
    for y in [y0, y1] {
        quads.push(Quad { center: [cx, y], half_size: [hw + t, t], angle: 0.0, color });
    }
    for x in [x0, x1] {
        quads.push(Quad { center: [x, cy], half_size: [t, (hh - t).max(0.0)], angle: 0.0, color });
    }
}

/// A 1 px (logical) circle of `radius` stage units around stage point
/// `center`, as short straight segments about 6 px long on screen; dashed
/// draws every other one.
fn circle_quads(
    quads: &mut Vec<Quad>,
    framing: &Framing,
    center: Vec2,
    radius: f32,
    scale: f32,
    color: [f32; 4],
    dashed: bool,
) {
    let c = framing.view.transform_point2(center);
    let r = radius * framing.view.matrix2.x_axis.x;
    if !(r.is_finite() && r >= 1.0) {
        return;
    }
    // An even count, so dashes alternate all the way round.
    let n = ((std::f32::consts::TAU * r / (6.0 * scale)).ceil() as u32).clamp(16, 512).next_multiple_of(2);
    let t = scale.max(1.0) / 2.0;
    let point = |i: u32| {
        let a = std::f32::consts::TAU * i as f32 / n as f32;
        c + Vec2::new(a.cos(), a.sin()) * r
    };
    for i in (0..n).step_by(if dashed { 2 } else { 1 }) {
        let (a, b) = (point(i), point(i + 1));
        let d = b - a;
        // Solid segments overlap a little so the joins don't show gaps.
        let reach = if dashed { 0.0 } else { t };
        quads.push(Quad {
            center: ((a + b) / 2.0).to_array(),
            half_size: [d.length() / 2.0 + reach, t],
            angle: d.y.atan2(d.x),
            color,
        });
    }
}

/// A disc of `radius` physical pixels around `c`, as one horizontal strip
/// per pixel row (multisampling rounds its edge). `color` should be opaque.
fn disc_quads(quads: &mut Vec<Quad>, c: [f32; 2], radius: f32, color: [f32; 4]) {
    let rows = radius.ceil() as i32;
    for row in -rows..rows {
        // Each strip's width at the middle of its row.
        let y = row as f32 + 0.5;
        if y.abs() >= radius {
            continue;
        }
        let half = (radius * radius - y * y).sqrt();
        quads.push(Quad { center: [c[0], c[1] + y], half_size: [half, 0.5], angle: 0.0, color });
    }
}

/// A light's marker at stage point `at`: a pale halo, a dark ring, the
/// light's colour inside, and eight short rays.
fn light_marker_quads(quads: &mut Vec<Quad>, framing: &Framing, at: Vec2, scale: f32, color: [f32; 4]) {
    const HALO: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
    // Opaque: the disc's squares overlap.
    const DARK: [f32; 4] = [ORIGIN_MARKER[0], ORIGIN_MARKER[1], ORIGIN_MARKER[2], 1.0];
    let p = framing.view.transform_point2(at);
    let c = [p.x.floor() + 0.5, p.y.floor() + 0.5];
    let centre = Vec2::from(c);
    let s = scale.max(1.0);
    let rays = |quads: &mut Vec<Quad>, width: f32, from: f32, to: f32, color| {
        for k in 0..8 {
            let a = k as f32 * std::f32::consts::FRAC_PI_4;
            let dir = Vec2::new(a.cos(), a.sin());
            let mid = centre + dir * (from + to) / 2.0 * scale;
            quads.push(Quad {
                center: mid.to_array(),
                half_size: [(to - from) / 2.0 * scale, width / 2.0 * s],
                angle: a,
                color,
            });
        }
    };
    rays(quads, 3.0, 6.0, LIGHT_MARKER_RADIUS, HALO);
    disc_quads(quads, c, 6.5 * scale, HALO);
    rays(quads, 1.0, 6.5, LIGHT_MARKER_RADIUS - 0.5, DARK);
    disc_quads(quads, c, 5.0 * scale, DARK);
    disc_quads(quads, c, 4.0 * scale, [color[0], color[1], color[2], 1.0]);
}

/// A GPU buffer that grows (never shrinks) to fit what's written.
struct GrowBuffer {
    label: &'static str,
    buffer: Option<wgpu::Buffer>,
    used: u64,
}

impl GrowBuffer {
    fn new(label: &'static str) -> Self {
        Self { label, buffer: None, used: 0 }
    }

    fn write(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, bytes: &[u8], usage: wgpu::BufferUsages) {
        self.used = bytes.len() as u64;
        if bytes.is_empty() {
            return;
        }
        if self.buffer.as_ref().is_none_or(|b| b.size() < self.used) {
            self.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(self.label),
                size: self.used.next_power_of_two().max(256),
                usage: usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        queue.write_buffer(self.buffer.as_ref().unwrap(), 0, bytes);
    }

    fn buffer(&self) -> Option<&wgpu::Buffer> {
        self.buffer.as_ref().filter(|_| self.used > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_fits_inside_viewport_with_margin() {
        for (size, scale) in [((800, 600), 1.0), ((300, 900), 2.0), ((1920, 400), 1.5)] {
            let f = frame_stage(size, (550.0, 400.0), scale, Presentation::Editor, false);
            let (lo, hi) = (f.view.translation, f.view.translation + f.stage_size);
            let margin = STAGE_MARGIN * scale - 0.01;
            assert!(lo.x >= margin && hi.x <= size.0 as f32 - margin, "{size:?}");
            assert!(lo.y >= margin && hi.y <= size.1 as f32 - margin, "{size:?}");
        }
    }

    #[test]
    fn stage_never_upscales_past_scale() {
        let f = frame_stage((8000, 8000), (550.0, 400.0), 1.25, Presentation::Editor, false);
        assert!((f.stage_size - Vec2::new(550.0, 400.0) * 1.25).length() < 0.01);
        assert_eq!(f.view.transform_point2(Vec2::ZERO), f.view.translation);
    }

    #[test]
    fn a_zoomed_stage_is_centred_where_asked() {
        let f = Framing::around((800, 600), (550.0, 400.0), Vec2::new(100.0, 50.0), 8.0);
        assert_eq!(f.view.transform_point2(Vec2::new(100.0, 50.0)), Vec2::new(400.0, 300.0));
        assert_eq!(f.view.transform_point2(Vec2::new(101.0, 50.0)), Vec2::new(408.0, 300.0));
        assert_eq!(f.stage_size, Vec2::new(4400.0, 3200.0));
    }

    /// Zoomed in, only the grid lines in view are made, where they'd be
    /// among all of them.
    #[test]
    fn the_grid_makes_only_lines_in_view() {
        let stage = (20_000.0, 20_000.0);
        let lines = |viewport, f: &Framing| {
            let mut quads = Vec::new();
            grid_quads(
                &mut quads,
                f,
                viewport,
                Grid { spacing: Vec2::splat(1.0), origin: Vec2::splat(0.5) },
                1.0,
            );
            quads
        };
        let f = Framing::around((800, 600), stage, Vec2::splat(10_000.0), 16.0);
        let quads = lines((800, 600), &f);
        // 50 and 37.5 units across: a line each, none outside.
        assert_eq!(quads.len(), 50 + 38);
        assert!(quads[..50].iter().all(|q| (0.0..=800.5).contains(&q.center[0])));
        assert!(quads[50..].iter().all(|q| (0.0..=600.5).contains(&q.center[1])));
        // Panned off the stage: none.
        let away = Framing::around((800, 600), stage, Vec2::splat(-1000.0), 16.0);
        assert_eq!(lines((800, 600), &away).len(), 0);
    }

    #[test]
    fn rectangular_grid_uses_independent_axis_spacings() {
        let viewport = (400, 300);
        let stage = (400.0, 300.0);
        let f = Framing::around(viewport, stage, Vec2::new(200.0, 150.0), 1.0);
        let mut quads = Vec::new();
        grid_quads(
            &mut quads,
            &f,
            viewport,
            Grid { spacing: Vec2::new(52.0, 22.0), origin: Vec2::new(10.0, 7.0) },
            1.0,
        );
        // Vertical lines have width 1 px (half_size[0] == 0.5), horizontal have height 1 px.
        let xs: Vec<f32> = quads.iter().filter(|q| q.half_size[0] < 1.0).map(|q| q.center[0]).collect();
        let ys: Vec<f32> = quads.iter().filter(|q| q.half_size[1] < 1.0).map(|q| q.center[1]).collect();
        assert_eq!(xs, vec![10.5, 62.5, 114.5, 166.5, 218.5, 270.5, 322.5, 374.5]);
        assert_eq!(ys, (0..14).map(|i| 7.5 + i as f32 * 22.0).collect::<Vec<f32>>());

        // One axis below GRID_MIN_GAP thins independently of the other.
        let mut thinned = Vec::new();
        grid_quads(
            &mut thinned,
            &f,
            viewport,
            Grid { spacing: Vec2::new(5.0, 22.0), origin: Vec2::new(10.0, 7.0) },
            1.0,
        );
        let t_xs: Vec<f32> = thinned.iter().filter(|q| q.half_size[0] < 1.0).map(|q| q.center[0]).collect();
        let t_ys: Vec<f32> = thinned.iter().filter(|q| q.half_size[1] < 1.0).map(|q| q.center[1]).collect();
        assert_eq!(t_xs[1] - t_xs[0], 10.0);
        assert_eq!(t_ys[1] - t_ys[0], 22.0);
    }

    #[test]
    fn grid_quads_ignores_non_finite_and_invalid_inputs() {
        let viewport = (400, 300);
        let valid_framing = Framing::around(viewport, (400.0, 300.0), Vec2::new(200.0, 150.0), 1.0);
        let valid_grid = Grid { spacing: Vec2::splat(32.0), origin: Vec2::ZERO };

        for (framing, grid, scale) in [
            (&valid_framing, Grid { spacing: Vec2::new(f32::NAN, 32.0), ..valid_grid }, 1.0),
            (&valid_framing, Grid { spacing: Vec2::new(32.0, f32::INFINITY), ..valid_grid }, 1.0),
            (&valid_framing, Grid { origin: Vec2::new(f32::NAN, 0.0), ..valid_grid }, 1.0),
            (&valid_framing, Grid { origin: Vec2::new(0.0, f32::NEG_INFINITY), ..valid_grid }, 1.0),
            (&valid_framing, valid_grid, f32::NAN),
            (&valid_framing, valid_grid, f32::INFINITY),
            (&valid_framing, valid_grid, 0.0),
            (
                &Framing {
                    view: Affine2::from_scale(Vec2::splat(f32::NAN)),
                    stage_size: Vec2::new(400.0, 300.0),
                },
                valid_grid,
                1.0,
            ),
            (
                &Framing {
                    view: Affine2::from_scale(Vec2::splat(f32::INFINITY)),
                    stage_size: Vec2::new(400.0, 300.0),
                },
                valid_grid,
                1.0,
            ),
        ] {
            let mut quads = Vec::new();
            grid_quads(&mut quads, framing, viewport, grid, scale);
            assert!(quads.is_empty(), "expected no quads for invalid input");
        }
    }

    #[test]
    fn degenerate_viewports_stay_finite() {
        for size in [(0, 0), (1, 1), (10, 5000)] {
            let f = frame_stage(size, (550.0, 400.0), 1.0, Presentation::Editor, false);
            assert!(f.view.translation.is_finite() && f.stage_size.is_finite(), "{size:?}");
        }
    }

    #[test]
    fn item_attributes_match_the_struct_layout() {
        let offsets: Vec<u64> = ITEM_ATTRIBUTES.iter().map(|a| a.offset).collect();
        let s = ItemInstance::zeroed();
        let base = &s as *const _ as usize;
        let field = |p: *const f32| (p as usize - base) as u64;
        let expected = [
            field(s.m0.as_ptr()),
            field(s.m1.as_ptr()),
            field(s.m2.as_ptr()),
            field(s.multiply.as_ptr()),
            field(s.add.as_ptr()),
            field(&s.opacity),
        ];
        assert_eq!(offsets, expected);
    }

    #[test]
    fn player_fills_the_window_keeping_aspect() {
        // Wider window: bars left and right.
        let f = frame_stage((1100, 400), (550.0, 400.0), 1.0, Presentation::Player, false);
        assert_eq!(f.stage_size, Vec2::new(550.0, 400.0));
        assert_eq!(f.view.translation, Vec2::new(275.0, 0.0));
        // Taller window, enlarged: bars top and bottom.
        let f = frame_stage((1100, 1600), (550.0, 400.0), 1.0, Presentation::Player, false);
        assert_eq!(f.stage_size, Vec2::new(1100.0, 800.0));
        assert_eq!(f.view.translation, Vec2::new(0.0, 400.0));
    }

    #[test]
    fn pixel_art_player_uses_whole_number_scales() {
        let f = frame_stage((1000, 700), (320.0, 180.0), 1.0, Presentation::Player, true);
        assert_eq!(f.stage_size, Vec2::new(960.0, 540.0), "3×, not 3.125×");
        // Smaller than the stage: scale down smoothly rather than to 0×.
        let f = frame_stage((160, 90), (320.0, 180.0), 1.0, Presentation::Player, true);
        assert_eq!(f.stage_size, Vec2::new(160.0, 90.0));
    }

    #[test]
    fn pixel_snapping_rounds_translation_only() {
        let m = Affine2::from_scale_angle_translation(Vec2::splat(1.5), 0.3, Vec2::new(10.4, 7.6));
        let s = snap_to_pixels(m);
        assert_eq!(s.translation, Vec2::new(10.0, 8.0));
        assert_eq!(s.matrix2, m.matrix2);
    }
}

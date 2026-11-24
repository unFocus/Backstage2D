//! A stats overlay for the window: frame rate, CPU and GPU time, and memory,
//! in a built-in bitmap font (the engine has no text yet; that's M6).

use bytemuck::{Pod, Zeroable};
use std::time::Duration;

/// A glyph's cell in texels: 5 wide, 7 tall above the baseline, and one row
/// for descenders.
const GLYPH: (u32, u32) = (5, 8);
/// Texels from one glyph to the next, and from one line to the next.
const ADVANCE: f32 = 6.0;
const LINE: f32 = 10.0;
/// Around the text, inside the backing box.
const PADDING: f32 = 4.0;
const TEXT_COLOR: [f32; 4] = [0.93, 0.93, 0.9, 1.0];
const BOX_COLOR: [f32; 4] = [0.0, 0.0, 0.0, 0.65];
/// The atlas holds printable ASCII, then a solid cell for the box.
const SOLID: u32 = 95;

/// Printable ASCII, from space to tilde. `#` is lit.
#[rustfmt::skip]
const FONT: [(char, [&str; 8]); 95] = [
    (' ', [".....", ".....", ".....", ".....", ".....", ".....", ".....", "....."]),
    ('!', ["..#..", "..#..", "..#..", "..#..", "..#..", ".....", "..#..", "....."]),
    ('"', [".#.#.", ".#.#.", ".....", ".....", ".....", ".....", ".....", "....."]),
    ('#', [".#.#.", ".#.#.", "#####", ".#.#.", "#####", ".#.#.", ".#.#.", "....."]),
    ('$', ["..#..", ".####", "#.#..", ".###.", "..#.#", "####.", "..#..", "....."]),
    ('%', ["##...", "##..#", "...#.", "..#..", ".#...", "#..##", "...##", "....."]),
    ('&', [".##..", "#..#.", "#.#..", ".#...", "#.#.#", "#..#.", ".##.#", "....."]),
    ('\'', ["..#..", "..#..", ".....", ".....", ".....", ".....", ".....", "....."]),
    ('(', ["...#.", "..#..", ".#...", ".#...", ".#...", "..#..", "...#.", "....."]),
    (')', [".#...", "..#..", "...#.", "...#.", "...#.", "..#..", ".#...", "....."]),
    ('*', [".....", "..#..", "#.#.#", ".###.", "#.#.#", "..#..", ".....", "....."]),
    ('+', [".....", "..#..", "..#..", "#####", "..#..", "..#..", ".....", "....."]),
    (',', [".....", ".....", ".....", ".....", ".....", "..#..", "..#..", ".#..."]),
    ('-', [".....", ".....", ".....", "#####", ".....", ".....", ".....", "....."]),
    ('.', [".....", ".....", ".....", ".....", ".....", ".....", "..#..", "....."]),
    ('/', [".....", "....#", "...#.", "..#..", ".#...", "#....", ".....", "....."]),
    ('0', [".###.", "#...#", "#..##", "#.#.#", "##..#", "#...#", ".###.", "....."]),
    ('1', ["..#..", ".##..", "..#..", "..#..", "..#..", "..#..", ".###.", "....."]),
    ('2', [".###.", "#...#", "....#", "...#.", "..#..", ".#...", "#####", "....."]),
    ('3', ["#####", "...#.", "..#..", "...#.", "....#", "#...#", ".###.", "....."]),
    ('4', ["...#.", "..##.", ".#.#.", "#..#.", "#####", "...#.", "...#.", "....."]),
    ('5', ["#####", "#....", "####.", "....#", "....#", "#...#", ".###.", "....."]),
    ('6', ["..##.", ".#...", "#....", "####.", "#...#", "#...#", ".###.", "....."]),
    ('7', ["#####", "....#", "...#.", "..#..", ".#...", ".#...", ".#...", "....."]),
    ('8', [".###.", "#...#", "#...#", ".###.", "#...#", "#...#", ".###.", "....."]),
    ('9', [".###.", "#...#", "#...#", ".####", "....#", "...#.", ".##..", "....."]),
    (':', [".....", "..#..", ".....", ".....", ".....", "..#..", ".....", "....."]),
    (';', [".....", "..#..", ".....", ".....", "..#..", "..#..", ".#...", "....."]),
    ('<', ["...#.", "..#..", ".#...", "#....", ".#...", "..#..", "...#.", "....."]),
    ('=', [".....", ".....", "#####", ".....", "#####", ".....", ".....", "....."]),
    ('>', [".#...", "..#..", "...#.", "....#", "...#.", "..#..", ".#...", "....."]),
    ('?', [".###.", "#...#", "....#", "...#.", "..#..", ".....", "..#..", "....."]),
    ('@', [".###.", "#...#", "#.###", "#.#.#", "#.###", "#....", ".###.", "....."]),
    ('A', [".###.", "#...#", "#...#", "#####", "#...#", "#...#", "#...#", "....."]),
    ('B', ["####.", "#...#", "#...#", "####.", "#...#", "#...#", "####.", "....."]),
    ('C', [".###.", "#...#", "#....", "#....", "#....", "#...#", ".###.", "....."]),
    ('D', ["####.", "#...#", "#...#", "#...#", "#...#", "#...#", "####.", "....."]),
    ('E', ["#####", "#....", "#....", "####.", "#....", "#....", "#####", "....."]),
    ('F', ["#####", "#....", "#....", "####.", "#....", "#....", "#....", "....."]),
    ('G', [".###.", "#...#", "#....", "#.###", "#...#", "#...#", ".####", "....."]),
    ('H', ["#...#", "#...#", "#...#", "#####", "#...#", "#...#", "#...#", "....."]),
    ('I', [".###.", "..#..", "..#..", "..#..", "..#..", "..#..", ".###.", "....."]),
    ('J', ["..###", "...#.", "...#.", "...#.", "...#.", "#..#.", ".##..", "....."]),
    ('K', ["#...#", "#..#.", "#.#..", "##...", "#.#..", "#..#.", "#...#", "....."]),
    ('L', ["#....", "#....", "#....", "#....", "#....", "#....", "#####", "....."]),
    ('M', ["#...#", "##.##", "#.#.#", "#.#.#", "#...#", "#...#", "#...#", "....."]),
    ('N', ["#...#", "#...#", "##..#", "#.#.#", "#..##", "#...#", "#...#", "....."]),
    ('O', [".###.", "#...#", "#...#", "#...#", "#...#", "#...#", ".###.", "....."]),
    ('P', ["####.", "#...#", "#...#", "####.", "#....", "#....", "#....", "....."]),
    ('Q', [".###.", "#...#", "#...#", "#...#", "#.#.#", "#..#.", ".##.#", "....."]),
    ('R', ["####.", "#...#", "#...#", "####.", "#.#..", "#..#.", "#...#", "....."]),
    ('S', [".####", "#....", "#....", ".###.", "....#", "....#", "####.", "....."]),
    ('T', ["#####", "..#..", "..#..", "..#..", "..#..", "..#..", "..#..", "....."]),
    ('U', ["#...#", "#...#", "#...#", "#...#", "#...#", "#...#", ".###.", "....."]),
    ('V', ["#...#", "#...#", "#...#", "#...#", "#...#", ".#.#.", "..#..", "....."]),
    ('W', ["#...#", "#...#", "#...#", "#.#.#", "#.#.#", "#.#.#", ".#.#.", "....."]),
    ('X', ["#...#", "#...#", ".#.#.", "..#..", ".#.#.", "#...#", "#...#", "....."]),
    ('Y', ["#...#", "#...#", ".#.#.", "..#..", "..#..", "..#..", "..#..", "....."]),
    ('Z', ["#####", "....#", "...#.", "..#..", ".#...", "#....", "#####", "....."]),
    ('[', [".###.", ".#...", ".#...", ".#...", ".#...", ".#...", ".###.", "....."]),
    ('\\', [".....", "#....", ".#...", "..#..", "...#.", "....#", ".....", "....."]),
    (']', [".###.", "...#.", "...#.", "...#.", "...#.", "...#.", ".###.", "....."]),
    ('^', ["..#..", ".#.#.", "#...#", ".....", ".....", ".....", ".....", "....."]),
    ('_', [".....", ".....", ".....", ".....", ".....", ".....", ".....", "#####"]),
    ('`', [".#...", "..#..", ".....", ".....", ".....", ".....", ".....", "....."]),
    ('a', [".....", ".....", ".###.", "....#", ".####", "#...#", ".####", "....."]),
    ('b', ["#....", "#....", "####.", "#...#", "#...#", "#...#", "####.", "....."]),
    ('c', [".....", ".....", ".###.", "#....", "#....", "#...#", ".###.", "....."]),
    ('d', ["....#", "....#", ".####", "#...#", "#...#", "#...#", ".####", "....."]),
    ('e', [".....", ".....", ".###.", "#...#", "#####", "#....", ".###.", "....."]),
    ('f', ["..##.", ".#..#", ".#...", "###..", ".#...", ".#...", ".#...", "....."]),
    ('g', [".....", ".....", ".####", "#...#", "#...#", ".####", "....#", ".###."]),
    ('h', ["#....", "#....", "#.##.", "##..#", "#...#", "#...#", "#...#", "....."]),
    ('i', ["..#..", ".....", ".##..", "..#..", "..#..", "..#..", ".###.", "....."]),
    ('j', ["...#.", ".....", "..##.", "...#.", "...#.", "...#.", "#..#.", ".##.."]),
    ('k', ["#....", "#....", "#..#.", "#.#..", "##...", "#.#..", "#..#.", "....."]),
    ('l', [".##..", "..#..", "..#..", "..#..", "..#..", "..#..", ".###.", "....."]),
    ('m', [".....", ".....", "##.#.", "#.#.#", "#.#.#", "#.#.#", "#.#.#", "....."]),
    ('n', [".....", ".....", "#.##.", "##..#", "#...#", "#...#", "#...#", "....."]),
    ('o', [".....", ".....", ".###.", "#...#", "#...#", "#...#", ".###.", "....."]),
    ('p', [".....", ".....", "####.", "#...#", "#...#", "####.", "#....", "#...."]),
    ('q', [".....", ".....", ".####", "#...#", "#...#", ".####", "....#", "....#"]),
    ('r', [".....", ".....", "#.##.", "##..#", "#....", "#....", "#....", "....."]),
    ('s', [".....", ".....", ".####", "#....", ".###.", "....#", "####.", "....."]),
    ('t', [".#...", ".#...", "###..", ".#...", ".#...", ".#..#", "..##.", "....."]),
    ('u', [".....", ".....", "#...#", "#...#", "#...#", "#..##", ".##.#", "....."]),
    ('v', [".....", ".....", "#...#", "#...#", "#...#", ".#.#.", "..#..", "....."]),
    ('w', [".....", ".....", "#...#", "#...#", "#.#.#", "#.#.#", ".#.#.", "....."]),
    ('x', [".....", ".....", "#...#", ".#.#.", "..#..", ".#.#.", "#...#", "....."]),
    ('y', [".....", ".....", "#...#", "#...#", "#...#", ".####", "....#", ".###."]),
    ('z', [".....", ".....", "#####", "...#.", "..#..", ".#...", "#####", "....."]),
    ('{', ["...#.", "..#..", "..#..", ".#...", "..#..", "..#..", "...#.", "....."]),
    ('|', ["..#..", "..#..", "..#..", "..#..", "..#..", "..#..", "..#..", "....."]),
    ('}', [".#...", "..#..", "..#..", "...#.", "..#..", "..#..", ".#...", "....."]),
    ('~', [".....", ".....", ".#...", "#.#.#", "...#.", ".....", ".....", "....."]),
];

/// The atlas cell for `c`; anything outside printable ASCII shows as `?`.
fn cell(c: char) -> u32 {
    match c {
        ' '..='~' => c as u32 - ' ' as u32,
        _ => '?' as u32 - ' ' as u32,
    }
}

/// Every glyph side by side, then a solid cell: one byte a texel.
fn atlas() -> (u32, u32, Vec<u8>) {
    let width = (SOLID + 1) * GLYPH.0;
    let mut texels = vec![0u8; (width * GLYPH.1) as usize];
    for (index, (_, rows)) in FONT.iter().enumerate() {
        for (y, row) in rows.iter().enumerate() {
            for (x, lit) in row.chars().enumerate() {
                if lit == '#' {
                    texels[y * width as usize + index * GLYPH.0 as usize + x] = 255;
                }
            }
        }
    }
    for y in 0..GLYPH.1 {
        for x in 0..GLYPH.0 {
            texels[(y * width + SOLID * GLYPH.0 + x) as usize] = 255;
        }
    }
    (width, GLYPH.1, texels)
}

/// `overlay.wgsl`'s instance: a rectangle in pixels, the atlas texels it
/// shows, and a colour.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct Quad {
    pub rect: [f32; 4],
    pub texels: [f32; 4],
    pub color: [f32; 4],
}

/// The backing box, then one quad per visible glyph, with the box's top left
/// at `origin` and each texel `scale` pixels square.
pub fn layout(text: &str, origin: (f32, f32), scale: f32) -> Vec<Quad> {
    let lines: Vec<&str> = text.lines().collect();
    let columns = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0) as f32;
    let width = (columns * ADVANCE - (ADVANCE - GLYPH.0 as f32)).max(0.0) + 2.0 * PADDING;
    let height = (lines.len() as f32 * LINE - (LINE - GLYPH.1 as f32)).max(0.0) + 2.0 * PADDING;
    let mut quads = vec![Quad {
        rect: [origin.0, origin.1, width * scale, height * scale],
        texels: [(SOLID * GLYPH.0) as f32, 0.0, GLYPH.0 as f32, GLYPH.1 as f32],
        color: BOX_COLOR,
    }];
    for (row, line) in lines.iter().enumerate() {
        for (column, c) in line.chars().enumerate() {
            if c == ' ' {
                continue;
            }
            let x = origin.0 + (PADDING + column as f32 * ADVANCE) * scale;
            let y = origin.1 + (PADDING + row as f32 * LINE) * scale;
            quads.push(Quad {
                rect: [x, y, GLYPH.0 as f32 * scale, GLYPH.1 as f32 * scale],
                texels: [(cell(c) * GLYPH.0) as f32, 0.0, GLYPH.0 as f32, GLYPH.1 as f32],
                color: TEXT_COLOR,
            });
        }
    }
    quads
}

/// Frame times gathered since the overlay last updated.
#[derive(Debug, Default)]
pub struct Stats {
    /// From one present to the next, in milliseconds.
    intervals: Vec<f32>,
    cpu: Vec<f32>,
    gpu: Vec<[f32; 3]>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    pub fps: f32,
    pub frame_ms: f32,
    pub min_ms: f32,
    pub max_ms: f32,
    pub cpu_ms: f32,
    /// Per pass (`timing::PASSES`), when timestamps came back.
    pub gpu_ms: Option<[f32; 3]>,
}

impl Summary {
    /// GPU time as a share of the time between frames: how much of the
    /// frame budget our passes use.
    pub fn busy(&self) -> Option<f32> {
        let gpu: f32 = self.gpu_ms?.iter().sum();
        Some(100.0 * gpu / self.frame_ms)
    }
}

impl Stats {
    pub fn frame(&mut self, interval: Duration, cpu: Duration) {
        self.intervals.push(interval.as_secs_f32() * 1000.0);
        self.cpu.push(cpu.as_secs_f32() * 1000.0);
    }

    pub fn gpu(&mut self, passes: [f32; 3]) {
        self.gpu.push(passes);
    }

    /// The averages since the last call, which starts a new window. `None`
    /// before any frame.
    pub fn take(&mut self) -> Option<Summary> {
        if self.intervals.is_empty() {
            return None;
        }
        let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
        let frame_ms = mean(&self.intervals);
        let gpu_ms = (!self.gpu.is_empty()).then(|| {
            let n = self.gpu.len() as f32;
            self.gpu
                .iter()
                .fold([0.0; 3], |sum, p| [sum[0] + p[0], sum[1] + p[1], sum[2] + p[2]])
                .map(|t| t / n)
        });
        let summary = Summary {
            fps: 1000.0 / frame_ms,
            frame_ms,
            min_ms: self.intervals.iter().copied().fold(f32::INFINITY, f32::min),
            max_ms: self.intervals.iter().copied().fold(0.0, f32::max),
            cpu_ms: mean(&self.cpu),
            gpu_ms,
        };
        *self = Self::default();
        Some(summary)
    }
}

/// What the overlay reports besides frame times.
#[derive(Debug, Clone)]
pub struct Info {
    pub adapter: String,
    pub size: (u32, u32),
    pub present: &'static str,
    /// Whether the device has timestamp queries.
    pub timing: bool,
    /// wgpu's allocations in use and the memory blocks it reserved for
    /// them, when the backend reports them.
    pub gpu_memory: Option<(u64, u64)>,
    pub targets: u64,
    pub maps: u64,
    pub process: Option<u64>,
    /// The scene's own line: shapes, view, and so on.
    pub scene: String,
}

pub fn megabytes(bytes: u64) -> String {
    format!("{:.0} MB", bytes as f64 / 1e6)
}

/// The overlay's text.
pub fn text(info: &Info, summary: Option<&Summary>) -> String {
    let mut lines = vec![format!("{}   {}x{}   {}", info.adapter, info.size.0, info.size.1, info.present)];
    match summary {
        Some(s) => {
            lines.push(format!(
                "FPS {:.1}   frame {:.1} ms (min {:.1}, max {:.1})",
                s.fps, s.frame_ms, s.min_ms, s.max_ms
            ));
            let gpu = match (s.gpu_ms, info.timing) {
                (Some([art, light, last]), _) => format!(
                    "GPU {:.1} ms (art {art:.1}, light {light:.1}, final {last:.1})   busy {:.0}%",
                    art + light + last,
                    s.busy().unwrap_or(0.0)
                ),
                (None, true) => "GPU waiting for timings".into(),
                (None, false) => "GPU time: no timestamp queries here".into(),
            };
            lines.push(format!("CPU {:.1} ms   {gpu}", s.cpu_ms));
        }
        None => lines.push("measuring...".into()),
    }
    let ours = format!("targets {}, maps {}", megabytes(info.targets), megabytes(info.maps));
    let mut memory = match info.gpu_memory {
        Some((used, reserved)) => {
            format!("GPU memory {} used, {} reserved ({ours})", megabytes(used), megabytes(reserved))
        }
        None => format!("GPU memory: {ours}"),
    };
    if let Some(process) = info.process {
        memory += &format!("   process {}", megabytes(process));
    }
    lines.push(memory);
    lines.push(info.scene.clone());
    lines.join("\n")
}

/// The resident set size in a `/proc/self/status` text, in bytes.
pub fn parse_resident(status: &str) -> Option<u64> {
    let line = status.lines().find(|l| l.starts_with("VmRSS:"))?;
    let mut words = line.split_whitespace().skip(1);
    let amount: u64 = words.next()?.parse().ok()?;
    (words.next()? == "kB").then_some(amount * 1024)
}

/// This process's resident memory, where the system says (Linux).
pub fn process_memory() -> Option<u64> {
    parse_resident(&std::fs::read_to_string("/proc/self/status").ok()?)
}

/// Draws the text over whatever is already in the target.
pub struct Overlay {
    pipeline: wgpu::RenderPipeline,
    screen: wgpu::Buffer,
    bind: wgpu::BindGroup,
    quads: Option<(u64, wgpu::Buffer)>,
    count: u32,
    pub visible: bool,
}

impl Overlay {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let (width, height, texels) = atlas();
        let extent = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("font"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            texture.as_image_copy(),
            &texels,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width), rows_per_image: None },
            extent,
        );
        let screen = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("overlay"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("overlay"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let view = texture.create_view(&Default::default());
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("overlay"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: screen.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&view) },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("overlay"),
            source: wgpu::ShaderSource::Wgsl(include_str!("overlay.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("overlay"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("overlay"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<Quad>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4],
                })],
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
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        Self { pipeline, screen, bind, quads: None, count: 0, visible: true }
    }

    /// Lays out `text` in the top-left corner, each texel `scale` pixels.
    pub fn set_text(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, text: &str, scale: f32) {
        let margin = 4.0 * scale;
        let quads = layout(text, (margin, margin), scale);
        let bytes: &[u8] = bytemuck::cast_slice(&quads);
        if self.quads.as_ref().is_none_or(|(capacity, _)| *capacity < bytes.len() as u64) {
            let capacity = (bytes.len() as u64).next_power_of_two();
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("overlay quads"),
                size: capacity,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.quads = Some((capacity, buffer));
        }
        queue.write_buffer(&self.quads.as_ref().unwrap().1, 0, bytes);
        self.count = quads.len() as u32;
    }

    pub fn draw(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        size: (u32, u32),
    ) {
        let Some((_, quads)) = &self.quads else { return };
        if !self.visible || self.count == 0 {
            return;
        }
        let screen = [size.0 as f32, size.1 as f32, 0.0, 0.0];
        queue.write_buffer(&self.screen, 0, bytemuck::cast_slice(&screen));
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("overlay"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind, &[]);
        pass.set_vertex_buffer(0, quads.slice(..));
        pass.draw(0..6, 0..self.count);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::passes::{offscreen_texture, read_texture};
    use backstage_render::{FALLBACK_ENV, HeadlessGpu};
    use std::collections::HashMap;

    #[test]
    fn the_font_covers_printable_ascii_in_order_and_no_two_glyphs_match() {
        let mut seen = HashMap::new();
        for (i, (c, rows)) in FONT.iter().enumerate() {
            assert_eq!(*c as u32, ' ' as u32 + i as u32, "{c:?} is out of order");
            assert!(rows.iter().all(|r| r.len() == 5 && r.chars().all(|t| t == '#' || t == '.')), "{c:?}");
            if let Some(other) = seen.insert(rows, *c) {
                panic!("{c:?} and {other:?} share a bitmap");
            }
        }
        assert!(FONT.iter().filter(|(c, _)| *c != ' ').all(|(_, rows)| rows.concat().contains('#')));
    }

    #[test]
    fn the_atlas_puts_each_glyph_in_its_cell() {
        let (width, height, texels) = atlas();
        assert_eq!((width, height), (96 * 5, 8));
        let lit = |x: u32, y: u32| texels[(y * width + x) as usize] == 255;
        // 'A' is cell 33: its top row is ".###.".
        let a = cell('A') * 5;
        assert_eq!((0..5).map(|x| lit(a + x, 0)).collect::<Vec<_>>(), [false, true, true, true, false]);
        // 'g' reaches the descender row.
        assert!((0..5).any(|x| lit(cell('g') * 5 + x, 7)));
        assert!((0..5).all(|x| (0..8).all(|y| lit(SOLID * 5 + x, y))), "the box's cell is solid");
    }

    #[test]
    fn layout_places_glyphs_on_a_grid_inside_the_box() {
        let quads = layout("AB\n C", (10.0, 20.0), 2.0);
        // Two columns and two lines: 2*6-1 by 2*10-2 texels, plus padding.
        assert_eq!(quads[0].rect, [10.0, 20.0, (11.0 + 8.0) * 2.0, (18.0 + 8.0) * 2.0]);
        assert_eq!(quads[0].color, BOX_COLOR);
        // The space makes no quad.
        assert_eq!(quads.len(), 4);
        assert_eq!(quads[1].rect, [18.0, 28.0, 10.0, 16.0]);
        assert_eq!(quads[1].texels, [(cell('A') * 5) as f32, 0.0, 5.0, 8.0]);
        assert_eq!(quads[2].rect[0], 18.0 + 12.0);
        assert_eq!(quads[3].rect[..2], [18.0 + 12.0, 28.0 + 20.0]);
    }

    #[test]
    fn unknown_characters_show_as_a_question_mark() {
        let quads = layout("é", (0.0, 0.0), 1.0);
        assert_eq!(quads[1].texels[0], (cell('?') * 5) as f32);
    }

    #[test]
    fn stats_average_a_window_and_start_afresh() {
        let mut stats = Stats::default();
        assert_eq!(stats.take(), None);
        for ms in [15, 17, 16, 20] {
            stats.frame(Duration::from_millis(ms), Duration::from_millis(2));
        }
        stats.gpu([4.0, 2.0, 1.0]);
        stats.gpu([6.0, 2.0, 1.0]);
        let s = stats.take().unwrap();
        assert_eq!((s.frame_ms, s.min_ms, s.max_ms), (17.0, 15.0, 20.0));
        assert!((s.fps - 1000.0 / 17.0).abs() < 1e-3);
        assert!((s.cpu_ms - 2.0).abs() < 1e-4);
        assert_eq!(s.gpu_ms, Some([5.0, 2.0, 1.0]));
        assert!((s.busy().unwrap() - 800.0 / 17.0).abs() < 1e-3);
        assert_eq!(stats.take(), None, "the window starts again");
    }

    fn info() -> Info {
        Info {
            adapter: "Test GPU (Vulkan)".into(),
            size: (1920, 1080),
            present: "vsync",
            timing: true,
            gpu_memory: Some((201_000_000, 268_400_000)),
            targets: 184_000_000,
            maps: 16_400_000,
            process: Some(312_000_000),
            scene: "340 shapes".into(),
        }
    }

    #[test]
    fn the_text_reports_frames_gpu_time_and_memory() {
        let summary = Summary {
            fps: 60.0,
            frame_ms: 16.66,
            min_ms: 16.5,
            max_ms: 17.0,
            cpu_ms: 1.94,
            gpu_ms: Some([5.2, 1.6, 0.9]),
        };
        assert_eq!(
            text(&info(), Some(&summary)),
            "Test GPU (Vulkan)   1920x1080   vsync\n\
             FPS 60.0   frame 16.7 ms (min 16.5, max 17.0)\n\
             CPU 1.9 ms   GPU 7.7 ms (art 5.2, light 1.6, final 0.9)   busy 46%\n\
             GPU memory 201 MB used, 268 MB reserved (targets 184 MB, maps 16 MB)   process 312 MB\n\
             340 shapes"
        );
        let bare = Info { timing: false, gpu_memory: None, process: None, ..info() };
        let lines = text(&bare, Some(&Summary { gpu_ms: None, ..summary }));
        assert!(lines.contains("no timestamp queries"), "{lines}");
        assert!(lines.contains("GPU memory: targets 184 MB, maps 16 MB\n"), "{lines}");
        assert!(text(&info(), None).contains("measuring"));
    }

    #[test]
    fn resident_memory_comes_from_the_status_text() {
        let status = "Name:\tlit_vectors\nVmPeak:\t  900 kB\nVmRSS:\t  312500 kB\nThreads:\t9\n";
        assert_eq!(parse_resident(status), Some(312_500 * 1024));
        assert_eq!(parse_resident("Name:\tx\n"), None);
        assert_eq!(parse_resident("VmRSS:\t12 MB\n"), None);
        if cfg!(target_os = "linux") {
            assert!(process_memory().unwrap() > 1_000_000);
        }
    }

    const SIZE: (u32, u32) = (120, 60);
    const GREY: wgpu::Color = wgpu::Color { r: 0.5, g: 0.5, b: 0.5, a: 1.0 };

    /// Grey, then the overlay with `text` at scale 2, read back.
    fn draw(text: &str, visible: bool) -> Vec<u8> {
        // SAFETY: as in the passes' tests.
        unsafe { std::env::set_var(FALLBACK_ENV, "1") };
        let gpu = pollster::block_on(HeadlessGpu::new("overlay test")).expect("software adapter");
        let (device, queue) = (&gpu.device, &gpu.queue);
        let mut overlay = Overlay::new(device, queue, backstage_render::OFFSCREEN_FORMAT);
        overlay.set_text(device, queue, text, 2.0);
        overlay.visible = visible;
        let texture = offscreen_texture(device, SIZE);
        let view = texture.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("grey"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(GREY), store: wgpu::StoreOp::Store },
            })],
            ..Default::default()
        });
        overlay.draw(queue, &mut encoder, &view, SIZE);
        queue.submit([encoder.finish()]);
        read_texture(device, queue, &texture, SIZE).unwrap()
    }

    fn red(pixels: &[u8], x: u32, y: u32) -> u8 {
        pixels[((y * SIZE.0 + x) * 4) as usize]
    }

    #[test]
    fn the_overlay_draws_text_on_a_dark_box_and_nothing_else() {
        let grey = draw("H", false);
        let background = red(&grey, 0, 0);
        assert!(grey.chunks(4).all(|p| p[0] == background), "hidden draws nothing");

        let pixels = draw("H", true);
        // The box starts at the margin, 8 px in; the text 8 px further.
        let text = (16, 16);
        assert!(red(&pixels, text.0 + 1, text.1 + 1) > 220, "H's top-left texel is lit");
        assert!(
            red(&pixels, text.0 + 3, text.1 + 1) < background,
            "H's second column is open: the box shows"
        );
        assert!(red(&pixels, 9, 9) < background, "the box darkens");
        // Box: 5 + 8 texels wide, 8 + 8 tall, at scale 2.
        assert_eq!(red(&pixels, 8 + 26, 20), background, "right of the box");
        assert_eq!(red(&pixels, 20, 8 + 32), background, "below the box");
        assert_eq!(red(&pixels, 7, 7), background, "the margin");
    }
}

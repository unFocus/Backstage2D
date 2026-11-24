//! A throwaway experiment for ADR 0010: lit vector art, a bee-vision remap, and
//! a second clock. Kept out of the engine's API; its findings are in the ADR.
//!
//! ```sh
//! cargo run -p backstage_render --example lit_vectors
//! cargo run -p backstage_render --example lit_vectors -- --shot out.png --bee --light 300,200
//! cargo run --release -p backstage_render --example lit_vectors -- --bench 300 --size 1920x1080
//! ```
//!
//! Keys: B bee vision. 1, 2, 3, 4 set the plants' rate to ¼×, 1×, 8×, 64×.
//! L compares with unlit art. [ and ] change the bevel's width. V cycles lit,
//! albedo, normal map, and side by side. Esc quits. The pointer carries a light.
//!
//! The second round, a character with a custom normal map:
//!
//! ```sh
//! cargo run --release -p backstage_render --example lit_vectors -- --scene character
//! ```
//!
//! There, Tab chooses which light the pointer carries, and F compares the custom
//! map with the first round's silhouette-only bake.
//!
//! In either scene, I shows or hides the stats overlay (frame rate, CPU and GPU
//! time per pass, memory), and P turns vsync off or on. `--low-power` asks for
//! the integrated GPU on a laptop with two.

mod art;
mod character;
mod clocks;
mod height;
mod normal_map;
mod overlay;
mod passes;
mod timing;

use art::{ArtShape, Garden};
use backstage_core::Time;
use backstage_render::{HeadlessGpu, Presentation, adapter_options, frame_stage};
use character::CharacterScene;
use clocks::{Clocks, Rate};
use glam::{Affine2, Vec2};
use overlay::{Info, Overlay, Stats};
use passes::{Light, LitFrame, LitRenderer, ViewMode};
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId};

type Error = backstage_render::Error;

/// Dusk: dim and a little blue. Linear.
const AMBIENT: [f32; 3] = [0.10, 0.12, 0.20];
/// How long bee vision takes to fade in or out, in seconds.
const BEE_FADE: f32 = 0.4;
const DEFAULT_BEVEL: f32 = 14.0;
/// The plants start grown (see `art::growth`).
const PLANTS_START: Time = Time::from_secs(35);
/// A dungeon: nearly dark. Linear.
const DUNGEON_AMBIENT: [f32; 3] = [0.035, 0.035, 0.045];
/// Where the character scene's lights start: warm high left, cool low right.
const WARM_START: Vec2 = Vec2::new(90.0, 170.0);
const COOL_START: Vec2 = Vec2::new(560.0, 520.0);

#[derive(Debug, Default, PartialEq)]
struct Args {
    shot: Option<String>,
    bench: Option<u32>,
    size: Option<(u32, u32)>,
    bee: bool,
    unlit: bool,
    light: Option<(f32, f32)>,
    plants_at: Option<f64>,
    bevel: Option<f32>,
    character: bool,
    light2: Option<(f32, f32)>,
    view: Option<ViewMode>,
    silhouette: bool,
    export_normals: Option<String>,
    normals: Option<String>,
    low_power: bool,
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut parsed = Args::default();
    while let Some(flag) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{flag} needs a value"));
        match flag.as_str() {
            "--shot" => parsed.shot = Some(value()?),
            "--bee" => parsed.bee = true,
            "--unlit" => parsed.unlit = true,
            "--bench" => parsed.bench = Some(value()?.parse().map_err(|e| format!("--bench: {e}"))?),
            "--bevel" => parsed.bevel = Some(value()?.parse().map_err(|e| format!("--bevel: {e}"))?),
            "--plants-at" => {
                let text = value()?;
                let seconds = text.trim_end_matches('s').parse();
                parsed.plants_at = Some(seconds.map_err(|e| format!("--plants-at {text}: {e}"))?);
            }
            "--size" => {
                let text = value()?;
                let pair = text.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
                parsed.size = Some(pair.ok_or_else(|| format!("--size wants WxH, got {text}"))?);
            }
            "--light" | "--light2" => {
                let text = value()?;
                let pair = text.split_once(',').and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?)));
                let pair = Some(pair.ok_or_else(|| format!("{flag} wants X,Y, got {text}"))?);
                if flag == "--light" {
                    parsed.light = pair;
                } else {
                    parsed.light2 = pair;
                }
            }
            "--scene" => {
                parsed.character = match value()?.as_str() {
                    "garden" => false,
                    "character" => true,
                    other => return Err(format!("--scene wants garden or character, got {other}")),
                };
            }
            "--view" => {
                parsed.view = Some(match value()?.as_str() {
                    "lit" => ViewMode::Lit,
                    "albedo" => ViewMode::Albedo,
                    "normals" => ViewMode::Normals,
                    "sides" => ViewMode::SideBySide,
                    other => return Err(format!("--view wants lit, albedo, normals, or sides, got {other}")),
                });
            }
            "--silhouette" => parsed.silhouette = true,
            "--export-normals" => parsed.export_normals = Some(value()?),
            "--normals" => parsed.normals = Some(value()?),
            "--low-power" => parsed.low_power = true,
            other => return Err(format!("unknown option {other}")),
        }
    }
    Ok(parsed)
}

/// The light that follows the pointer.
fn pointer_light(at: Vec2) -> Light {
    Light { position: [at.x, at.y, 90.0], radius: 260.0, color: [1.6, 1.5, 1.35] }
}

/// The lantern's own light, spilling onto what's near it.
fn lantern_light(at: Vec2) -> Light {
    Light { position: [at.x, at.y + 26.0, 40.0], radius: 150.0, color: [1.3, 0.72, 0.28] }
}

/// A torch.
fn warm_light(at: Vec2) -> Light {
    Light { position: [at.x, at.y, 130.0], radius: 420.0, color: [3.0, 1.75, 0.8] }
}

/// A cold flame.
fn cool_light(at: Vec2) -> Light {
    Light { position: [at.x, at.y, 110.0], radius: 330.0, color: [0.45, 1.25, 3.0] }
}

enum Scene {
    Garden(Garden),
    Character(Box<CharacterScene>),
}

/// Everything that changes during a run.
struct State {
    scene: Scene,
    clocks: Clocks,
    pointer: Vec2,
    /// The character scene's second light.
    pointer2: Vec2,
    /// Whether the pointer carries the second light.
    second_selected: bool,
    mode: ViewMode,
    bee_target: bool,
    bee: f32,
    unlit: bool,
    bevel: f32,
}

impl State {
    fn new(args: &Args) -> Result<Self, String> {
        let start = args.plants_at.map(Time::from_secs_f64).unwrap_or(PLANTS_START);
        let bevel =
            args.bevel.unwrap_or(if args.character { character::SILHOUETTE_BEVEL } else { DEFAULT_BEVEL });
        let scene = if args.character {
            let mut scene = CharacterScene::new(args.normals.as_deref(), character::TEXEL)?;
            println!("{}", scene.report);
            if args.silhouette
                && let Some(took) = scene.show_authored(false, bevel)
            {
                println!("silhouette bake, bevel {bevel}: {took:.2?}");
            }
            Scene::Character(Box::new(scene))
        } else {
            Scene::Garden(Garden::new())
        };
        let start_pointer = if args.character { WARM_START } else { Vec2::new(420.0, 250.0) };
        Ok(Self {
            scene,
            clocks: Clocks::new(start),
            pointer: args.light.map_or(start_pointer, |(x, y)| Vec2::new(x, y)),
            pointer2: args.light2.map_or(COOL_START, |(x, y)| Vec2::new(x, y)),
            second_selected: false,
            // The character scene opens like the image that inspired it.
            mode: args.view.unwrap_or(if args.character { ViewMode::SideBySide } else { ViewMode::Lit }),
            bee_target: args.bee,
            bee: if args.bee { 1.0 } else { 0.0 },
            unlit: args.unlit,
            bevel,
        })
    }

    fn shapes(&self) -> &[ArtShape] {
        match &self.scene {
            Scene::Garden(garden) => &garden.shapes,
            Scene::Character(scene) => &scene.shapes,
        }
    }

    fn stage(&self) -> (f32, f32) {
        match &self.scene {
            Scene::Garden(_) => art::STAGE,
            Scene::Character(_) => character::STAGE,
        }
    }

    /// Stage → physical pixels, for an output this size.
    fn view(&self, output: (u32, u32)) -> Affine2 {
        frame_stage(self.mode.panel(output), self.stage(), 1.0, Presentation::Player, false).view
    }

    /// The pointer moved to `at` in output pixels. Side by side, it means the
    /// same stage point in whichever panel it's over.
    fn pointer_moved(&mut self, at: Vec2, output: (u32, u32)) {
        let panel = self.mode.panel(output);
        let at = Vec2::new(at.x % panel.0 as f32, at.y);
        let on_stage = self.view(output).inverse().transform_point2(at);
        if self.second_selected {
            self.pointer2 = on_stage;
        } else {
            self.pointer = on_stage;
        }
    }

    /// One logic tick.
    fn tick(&mut self) {
        self.clocks.tick();
        let step = (1.0 / 60.0) / BEE_FADE;
        self.bee = if self.bee_target { (self.bee + step).min(1.0) } else { (self.bee - step).max(0.0) };
    }

    fn frame<'a>(&self, items: &'a [art::Item], view: Affine2) -> LitFrame<'a> {
        let (ambient, lights) = match &self.scene {
            Scene::Garden(garden) => {
                let lantern = garden.lantern_at(self.clocks.world.now());
                (AMBIENT, [pointer_light(self.pointer), lantern_light(lantern)])
            }
            Scene::Character(_) => (DUNGEON_AMBIENT, [warm_light(self.pointer), cool_light(self.pointer2)]),
        };
        let stage = self.stage();
        LitFrame {
            items,
            view,
            stage: Vec2::new(stage.0, stage.1),
            mode: self.mode,
            ambient,
            lights,
            // Eased, so that the change reads as a shift rather than a cut.
            bee: self.bee * self.bee * (3.0 - 2.0 * self.bee),
            unlit: self.unlit,
        }
    }

    /// The overlay's line about the scene.
    fn describe(&self, items: &[art::Item]) -> String {
        let view = match self.mode {
            ViewMode::Lit => "lit",
            ViewMode::Albedo => "albedo",
            ViewMode::Normals => "normal map",
            ViewMode::SideBySide => "side by side",
        };
        let detail = match &self.scene {
            Scene::Character(scene) if scene.showing_authored => "custom map".to_string(),
            _ => format!("bevel {:.1}", self.bevel),
        };
        let paths: usize = items.iter().map(|item| self.shapes()[item.shape].shape.paths.len()).sum();
        format!("{} shapes ({paths} paths) drawn   view {view}   {detail}", items.len())
    }

    fn items(&self) -> Vec<art::Item> {
        match &self.scene {
            Scene::Garden(garden) => garden.items(self.clocks.world.now(), self.clocks.plants.now()),
            Scene::Character(scene) => scene.items(self.pointer, self.pointer2),
        }
    }
}

/// `--shot` and `--bench`: no window.
fn offscreen(args: &Args) -> Result<(), Error> {
    let gpu = pollster::block_on(HeadlessGpu::new("lit vectors"))?;
    println!("using {}", gpu.adapter_name);
    let mut state = State::new(args)?;
    if let Some(path) = &args.export_normals {
        let Scene::Character(scene) = &state.scene else {
            return Err("--export-normals needs --scene character".into());
        };
        normal_map::save(&scene.authored, path)?;
        println!("wrote {path}");
    }
    let stage = state.stage();
    let panels = if state.mode == ViewMode::SideBySide { 3 } else { 1 };
    let size = args.size.unwrap_or((stage.0 as u32 * panels, stage.1 as u32));
    let mut renderer = LitRenderer::new(&gpu.device, backstage_render::OFFSCREEN_FORMAT);
    report_bake(renderer.set_shapes(&gpu.device, &gpu.queue, state.shapes(), state.bevel), &state);
    let view = state.view(size);

    if let Some(frames) = args.bench {
        report_targets(size);
        let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("bench"),
            size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: backstage_render::OFFSCREEN_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let output = target.create_view(&Default::default());
        let started = Instant::now();
        for _ in 0..frames {
            state.tick();
            let items = state.items();
            let frame = state.frame(&items, view);
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            renderer.render(&gpu.device, &gpu.queue, &mut encoder, &output, size, &frame);
            gpu.queue.submit([encoder.finish()]);
            // Wait for the GPU, so that this measures its work and not just
            // how fast commands can be queued.
            gpu.device.poll(wgpu::PollType::wait_indefinitely())?;
        }
        let each = started.elapsed() / frames.max(1);
        println!("{frames} frames at {}x{}: {each:.2?} each, GPU work included", size.0, size.1);
    }
    if let Some(path) = &args.shot {
        let items = state.items();
        let pixels = passes::render_offscreen(
            &gpu.device,
            &gpu.queue,
            &mut renderer,
            size,
            &state.frame(&items, view),
        )?;
        image::save_buffer(path, &pixels, size.0, size.1, image::ColorType::Rgba8)?;
        println!("wrote {path}");
    }
    Ok(())
}

fn report_bake(took: Duration, state: &State) {
    let baked = state.shapes().iter().filter(|s| s.relief && s.prepared.is_none()).count();
    if baked > 0 {
        println!("bevel {}: baked {baked} shapes in {took:.2?}", state.bevel);
    }
}

fn report_targets(size: (u32, u32)) {
    let bytes = passes::target_bytes_per_pixel() * size.0 as u64 * size.1 as u64;
    println!(
        "targets at {}x{}: {:.0} MB ({} bytes a pixel, {}× MSAA)",
        size.0,
        size.1,
        bytes as f64 / (1024.0 * 1024.0),
        passes::target_bytes_per_pixel(),
        passes::SAMPLES,
    );
}

struct Gpu {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    view_format: wgpu::TextureFormat,
    renderer: LitRenderer,
    adapter: String,
    /// Whether the device has timestamp queries.
    timing: bool,
    present_modes: Vec<wgpu::PresentMode>,
    overlay: Overlay,
    /// Pixels per font texel.
    text_scale: f32,
}

/// What `P` switches to: vsync off if the surface allows it, else back on.
fn next_present_mode(current: wgpu::PresentMode, available: &[wgpu::PresentMode]) -> wgpu::PresentMode {
    use wgpu::PresentMode::{Fifo, Immediate, Mailbox};
    if current != Fifo {
        return Fifo;
    }
    [Immediate, Mailbox].into_iter().find(|m| available.contains(m)).unwrap_or(Fifo)
}

fn present_name(mode: wgpu::PresentMode) -> &'static str {
    match mode {
        wgpu::PresentMode::Fifo => "vsync",
        wgpu::PresentMode::Immediate => "no vsync",
        wgpu::PresentMode::Mailbox => "mailbox, no vsync",
        _ => "other present mode",
    }
}

struct App {
    instance: wgpu::Instance,
    gpu: Option<Gpu>,
    state: State,
    /// Real time not yet turned into ticks.
    backlog: Duration,
    last_frame: Instant,
    low_power: bool,
    stats: Stats,
    last_present: Option<Instant>,
    /// When the overlay's text last changed; `None` to change it next frame.
    overlay_updated: Option<Instant>,
    summary: Option<overlay::Summary>,
    error: Option<Error>,
}

impl App {
    fn create_gpu(&mut self, event_loop: &ActiveEventLoop) -> Result<Gpu, Error> {
        let (width, height) = match self.state.mode {
            // Three portrait panels, sized to fit a laptop's screen.
            ViewMode::SideBySide => (1500.0, 625.0),
            _ => self.state.stage(),
        };
        let attributes = Window::default_attributes()
            .with_title("Lit vectors (experiment)")
            .with_inner_size(LogicalSize::new(width, height));
        let window = Arc::new(event_loop.create_window(attributes)?);
        let surface = self.instance.create_surface(window.clone())?;
        let mut options = adapter_options(Some(&surface));
        if self.low_power {
            options.power_preference = wgpu::PowerPreference::LowPower;
        }
        let adapter = pollster::block_on(self.instance.request_adapter(&options))?;
        let name = format!("{} ({:?})", adapter.get_info().name, adapter.get_info().backend);
        println!("using {name}");
        let descriptor = wgpu::DeviceDescriptor {
            required_features: adapter.features() & wgpu::Features::TIMESTAMP_QUERY,
            ..Default::default()
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&descriptor))?;
        let size = window.inner_size();
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or("the window surface isn't supported by this adapter")?;
        // The final pass encodes sRGB itself, so it needs a non-sRGB view.
        let caps = surface.get_capabilities(&adapter);
        config.format = caps.formats.iter().copied().find(|f| !f.is_srgb()).unwrap_or(config.format);
        let view_format = config.format.remove_srgb_suffix();
        config.view_formats = if view_format != config.format { vec![view_format] } else { vec![] };
        config.present_mode = wgpu::PresentMode::Fifo;
        surface.configure(&device, &config);
        let mut renderer = LitRenderer::new(&device, view_format);
        report_bake(renderer.set_shapes(&device, &queue, self.state.shapes(), self.state.bevel), &self.state);
        report_targets((config.width, config.height));
        let timing = renderer.enable_timing(&device, &queue);
        let overlay = Overlay::new(&device, &queue, view_format);
        // Twice the font's size in logical pixels, in whole pixels so it stays crisp.
        let text_scale = (window.scale_factor() * 2.0).round().max(1.0) as f32;
        Ok(Gpu {
            window,
            surface,
            device,
            queue,
            config,
            view_format,
            renderer,
            adapter: name,
            timing,
            present_modes: caps.present_modes,
            overlay,
            text_scale,
        })
    }

    fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        // A stall shouldn't turn into a burst of ticks.
        self.backlog += (now - self.last_frame).min(Duration::from_millis(250));
        self.last_frame = now;
        let tick = Duration::from_secs_f64(1.0 / 60.0);
        while self.backlog >= tick {
            self.backlog -= tick;
            self.state.tick();
        }

        let Some(gpu) = self.gpu.as_mut() else { return };
        let texture = match gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                gpu.surface.configure(&gpu.device, &gpu.config);
                gpu.window.request_redraw();
                return;
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                gpu.window.request_redraw();
                return;
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                self.error = Some("the window surface failed validation".into());
                event_loop.exit();
                return;
            }
        };
        let view = texture.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(gpu.view_format),
            ..Default::default()
        });
        // Our own work, from here to submitting: not waiting for the display.
        let cpu_started = Instant::now();
        let size = (gpu.config.width, gpu.config.height);
        let items = self.state.items();
        let frame = self.state.frame(&items, self.state.view(size));
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        gpu.renderer.render(&gpu.device, &gpu.queue, &mut encoder, &view, size, &frame);
        gpu.overlay.draw(&gpu.queue, &mut encoder, &view, size);
        gpu.queue.submit([encoder.finish()]);
        gpu.renderer.submitted();
        let cpu = cpu_started.elapsed();
        gpu.window.pre_present_notify();
        gpu.queue.present(texture);
        gpu.window.request_redraw();

        let presented = Instant::now();
        if let Some(last) = self.last_present.replace(presented) {
            self.stats.frame(presented - last, cpu);
        }
        if let Some(times) = gpu.renderer.pass_times(&gpu.device) {
            self.stats.gpu(times);
        }
        if self.overlay_updated.is_none_or(|at| at.elapsed() >= Duration::from_millis(500)) {
            self.overlay_updated = Some(presented);
            if let Some(summary) = self.stats.take() {
                self.summary = Some(summary);
            }
            let (targets, maps) = gpu.renderer.memory();
            let info = Info {
                adapter: gpu.adapter.clone(),
                size,
                present: present_name(gpu.config.present_mode),
                timing: gpu.timing,
                gpu_memory: gpu
                    .device
                    .generate_allocator_report()
                    .map(|r| (r.total_allocated_bytes, r.total_reserved_bytes)),
                targets,
                maps,
                process: overlay::process_memory(),
                scene: self.state.describe(&items),
            };
            let text = overlay::text(&info, self.summary.as_ref());
            gpu.overlay.set_text(&gpu.device, &gpu.queue, &text, gpu.text_scale);
        }
    }

    fn toggle_vsync(&mut self) {
        let Some(gpu) = self.gpu.as_mut() else { return };
        gpu.config.present_mode = next_present_mode(gpu.config.present_mode, &gpu.present_modes);
        gpu.surface.configure(&gpu.device, &gpu.config);
        println!("present mode: {}", present_name(gpu.config.present_mode));
        // Frame times from before the switch would blur the new ones.
        self.stats = Stats::default();
        self.summary = None;
        self.overlay_updated = None;
    }

    fn key(&mut self, event_loop: &ActiveEventLoop, event: KeyEvent) {
        if event.state != ElementState::Pressed || event.repeat {
            return;
        }
        let set_plants = |state: &mut State, rate| state.clocks.plants.set_rate(rate);
        match event.logical_key.as_ref() {
            Key::Named(NamedKey::Escape) => event_loop.exit(),
            Key::Character("b") => self.state.bee_target = !self.state.bee_target,
            Key::Character("l") => self.state.unlit = !self.state.unlit,
            Key::Character("1") => set_plants(&mut self.state, Rate::new(1, 4)),
            Key::Character("2") => set_plants(&mut self.state, Rate::new(1, 1)),
            Key::Character("3") => set_plants(&mut self.state, Rate::new(8, 1)),
            Key::Character("4") => set_plants(&mut self.state, Rate::new(64, 1)),
            Key::Character("v") => self.state.mode = self.state.mode.next(),
            Key::Named(NamedKey::Tab) => self.state.second_selected = !self.state.second_selected,
            Key::Character("f") => self.toggle_authored(),
            Key::Character("i") => {
                if let Some(gpu) = self.gpu.as_mut() {
                    gpu.overlay.visible = !gpu.overlay.visible;
                }
            }
            Key::Character("p") => self.toggle_vsync(),
            Key::Character("[") => self.change_bevel(0.75),
            Key::Character("]") => self.change_bevel(1.0 / 0.75),
            _ => {}
        }
    }

    /// Switches the character between its custom map and a silhouette bake.
    fn toggle_authored(&mut self) {
        let bevel = self.state.bevel;
        let Scene::Character(scene) = &mut self.state.scene else { return };
        let authored = !scene.showing_authored;
        if let Some(took) = scene.show_authored(authored, bevel) {
            println!("silhouette bake, bevel {bevel}: {took:.2?}");
        }
        println!("showing the {} normals", if authored { "custom" } else { "silhouette" });
        self.upload_shapes();
    }

    fn change_bevel(&mut self, by: f32) {
        self.state.bevel = (self.state.bevel * by).clamp(1.0, 80.0);
        let bevel = self.state.bevel;
        if let Scene::Character(scene) = &mut self.state.scene {
            // The custom map has no bevel: only the comparison changes.
            if scene.showing_authored {
                return;
            }
            if let Some(took) = scene.show_authored(false, bevel) {
                println!("silhouette bake, bevel {bevel}: {took:.2?}");
            }
        }
        self.upload_shapes();
    }

    fn upload_shapes(&mut self) {
        if let Some(gpu) = self.gpu.as_mut() {
            let took =
                gpu.renderer.set_shapes(&gpu.device, &gpu.queue, self.state.shapes(), self.state.bevel);
            report_bake(took, &self.state);
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        match self.create_gpu(event_loop) {
            Ok(gpu) => {
                gpu.window.request_redraw();
                self.gpu = Some(gpu);
                self.last_frame = Instant::now();
            }
            Err(e) => {
                self.error = Some(e);
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(gpu) = self.gpu.as_mut()
                    && size.width > 0
                    && size.height > 0
                {
                    gpu.config.width = size.width;
                    gpu.config.height = size.height;
                    gpu.surface.configure(&gpu.device, &gpu.config);
                    gpu.window.request_redraw();
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                if let Some(gpu) = &self.gpu {
                    let output = (gpu.config.width, gpu.config.height);
                    self.state.pointer_moved(Vec2::new(position.x as f32, position.y as f32), output);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => self.key(event_loop, event),
            WindowEvent::RedrawRequested => self.redraw(event_loop),
            _ => {}
        }
    }
}

fn main() -> Result<(), Error> {
    let args = parse_args(std::env::args().skip(1))?;
    if args.shot.is_some() || args.bench.is_some() || args.export_normals.is_some() {
        return offscreen(&args);
    }
    let event_loop = EventLoop::new()?;
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(Box::new(
        event_loop.owned_display_handle(),
    )));
    let now = Instant::now();
    let mut app = App {
        instance,
        gpu: None,
        state: State::new(&args)?,
        backlog: Duration::ZERO,
        last_frame: now,
        low_power: args.low_power,
        stats: Stats::default(),
        last_present: None,
        overlay_updated: None,
        summary: None,
        error: None,
    };
    event_loop.run_app(&mut app)?;
    app.error.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Result<Args, String> {
        parse_args(list.iter().map(|s| s.to_string()))
    }

    #[test]
    fn parses_the_options() {
        assert_eq!(args(&[]).unwrap(), Args::default());
        let parsed = args(&["--shot", "a.png", "--bee", "--light", "10,20", "--plants-at", "30s"]).unwrap();
        assert_eq!(parsed.shot.as_deref(), Some("a.png"));
        assert!(parsed.bee);
        assert_eq!(parsed.light, Some((10.0, 20.0)));
        assert_eq!(parsed.plants_at, Some(30.0));
        assert_eq!(args(&["--size", "640x360"]).unwrap().size, Some((640, 360)));
    }

    #[test]
    fn refuses_bad_options() {
        for bad in [
            &["--nope"][..],
            &["--shot"],
            &["--light", "1"],
            &["--light2", "1"],
            &["--size", "9"],
            &["--bench", "x"],
            &["--scene", "moon"],
            &["--view", "x"],
            &["--normals"],
        ] {
            assert!(args(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn parses_the_character_options() {
        let parsed =
            args(&["--scene", "character", "--view", "sides", "--light2", "5,6", "--silhouette"]).unwrap();
        assert!(parsed.character && parsed.silhouette);
        assert_eq!(parsed.view, Some(ViewMode::SideBySide));
        assert_eq!(parsed.light2, Some((5.0, 6.0)));
        let files = args(&["--normals", "in.png", "--export-normals", "out.png"]).unwrap();
        assert_eq!(files.normals.as_deref(), Some("in.png"));
        assert_eq!(files.export_normals.as_deref(), Some("out.png"));
        assert!(args(&["--low-power"]).unwrap().low_power);
    }

    #[test]
    fn p_turns_vsync_off_where_the_surface_allows_and_back_on() {
        use wgpu::PresentMode::{Fifo, Immediate, Mailbox};
        assert_eq!(next_present_mode(Fifo, &[Fifo, Mailbox, Immediate]), Immediate);
        assert_eq!(next_present_mode(Fifo, &[Fifo, Mailbox]), Mailbox);
        assert_eq!(next_present_mode(Fifo, &[Fifo]), Fifo, "nothing else to switch to");
        assert_eq!(next_present_mode(Immediate, &[Fifo, Immediate]), Fifo);
        assert_eq!(next_present_mode(Mailbox, &[Fifo, Mailbox]), Fifo);
    }

    #[test]
    fn the_pointer_maps_to_the_same_stage_point_in_every_panel() {
        let mut state = State::new(&Args { view: Some(ViewMode::SideBySide), ..Args::default() }).unwrap();
        let output = (960 * 3, 540);
        state.pointer_moved(Vec2::new(100.0, 200.0), output);
        let first = state.pointer;
        assert!((first - Vec2::new(100.0, 200.0)).length() < 1e-3, "{first}");
        for panel in 1..3 {
            state.pointer_moved(Vec2::new(100.0 + 960.0 * panel as f32, 200.0), output);
            assert_eq!(state.pointer, first, "panel {panel}");
        }
        state.second_selected = true;
        state.pointer_moved(Vec2::new(50.0, 60.0), output);
        assert_eq!(state.pointer, first, "Tab moved the other light");
        assert!((state.pointer2 - Vec2::new(50.0, 60.0)).length() < 1e-3);
    }

    #[test]
    fn bee_vision_fades_in_and_out() {
        let mut state = State::new(&Args::default()).unwrap();
        state.bee_target = true;
        state.tick();
        assert!(state.bee > 0.0 && state.bee < 0.1);
        for _ in 0..60 {
            state.tick();
        }
        assert_eq!(state.bee, 1.0);
        state.bee_target = false;
        for _ in 0..60 {
            state.tick();
        }
        assert_eq!(state.bee, 0.0);
    }
}

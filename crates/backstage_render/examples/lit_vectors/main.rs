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
//! L compares with unlit art. [ and ] change the bevel's width. Esc quits.
//! The pointer carries a light.

mod art;
mod clocks;
mod height;
mod passes;

use art::{Garden, STAGE};
use backstage_core::Time;
use backstage_render::{HeadlessGpu, Presentation, adapter_options, frame_stage};
use clocks::{Clocks, Rate};
use glam::{Affine2, Vec2};
use passes::{Light, LitFrame, LitRenderer};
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
            "--light" => {
                let text = value()?;
                let pair = text.split_once(',').and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?)));
                parsed.light = Some(pair.ok_or_else(|| format!("--light wants X,Y, got {text}"))?);
            }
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

/// Everything that changes during a run.
struct State {
    garden: Garden,
    clocks: Clocks,
    pointer: Vec2,
    bee_target: bool,
    bee: f32,
    unlit: bool,
    bevel: f32,
}

impl State {
    fn new(args: &Args) -> Self {
        let start = args.plants_at.map(Time::from_secs_f64).unwrap_or(PLANTS_START);
        Self {
            garden: Garden::new(),
            clocks: Clocks::new(start),
            pointer: args.light.map_or(Vec2::new(420.0, 250.0), |(x, y)| Vec2::new(x, y)),
            bee_target: args.bee,
            bee: if args.bee { 1.0 } else { 0.0 },
            unlit: args.unlit,
            bevel: args.bevel.unwrap_or(DEFAULT_BEVEL),
        }
    }

    /// One logic tick.
    fn tick(&mut self) {
        self.clocks.tick();
        let step = (1.0 / 60.0) / BEE_FADE;
        self.bee = if self.bee_target { (self.bee + step).min(1.0) } else { (self.bee - step).max(0.0) };
    }

    fn frame<'a>(&self, items: &'a [art::Item], view: Affine2) -> LitFrame<'a> {
        let lantern = self.garden.lantern_at(self.clocks.world.now());
        LitFrame {
            items,
            view,
            stage: Vec2::new(STAGE.0, STAGE.1),
            ambient: AMBIENT,
            lights: [pointer_light(self.pointer), lantern_light(lantern)],
            // Eased, so that the change reads as a shift rather than a cut.
            bee: self.bee * self.bee * (3.0 - 2.0 * self.bee),
            unlit: self.unlit,
        }
    }

    fn items(&self) -> Vec<art::Item> {
        self.garden.items(self.clocks.world.now(), self.clocks.plants.now())
    }
}

fn fit(size: (u32, u32)) -> Affine2 {
    frame_stage(size, STAGE, 1.0, Presentation::Player, false).view
}

/// `--shot` and `--bench`: no window.
fn offscreen(args: &Args) -> Result<(), Error> {
    let gpu = pollster::block_on(HeadlessGpu::new("lit vectors"))?;
    println!("using {}", gpu.adapter_name);
    let size = args.size.unwrap_or((STAGE.0 as u32, STAGE.1 as u32));
    let mut state = State::new(args);
    let mut renderer = LitRenderer::new(&gpu.device, backstage_render::OFFSCREEN_FORMAT);
    report_bake(renderer.set_shapes(&gpu.device, &gpu.queue, &state.garden.shapes, state.bevel), &state);
    let view = fit(size);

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
    let baked = state.garden.shapes.iter().filter(|s| s.relief).count();
    println!("bevel {}: baked {baked} shapes in {took:.2?}", state.bevel);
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
}

struct App {
    instance: wgpu::Instance,
    gpu: Option<Gpu>,
    state: State,
    /// Real time not yet turned into ticks.
    backlog: Duration,
    last_frame: Instant,
    frames: u32,
    frames_since: Instant,
    error: Option<Error>,
}

impl App {
    fn create_gpu(&mut self, event_loop: &ActiveEventLoop) -> Result<Gpu, Error> {
        let attributes = Window::default_attributes()
            .with_title("Lit vectors (experiment)")
            .with_inner_size(LogicalSize::new(STAGE.0, STAGE.1));
        let window = Arc::new(event_loop.create_window(attributes)?);
        let surface = self.instance.create_surface(window.clone())?;
        let adapter = pollster::block_on(self.instance.request_adapter(&adapter_options(Some(&surface))))?;
        println!("using {} ({:?})", adapter.get_info().name, adapter.get_info().backend);
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))?;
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
        report_bake(
            renderer.set_shapes(&device, &queue, &self.state.garden.shapes, self.state.bevel),
            &self.state,
        );
        report_targets((config.width, config.height));
        Ok(Gpu { window, surface, device, queue, config, view_format, renderer })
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
        let size = (gpu.config.width, gpu.config.height);
        let items = self.state.items();
        let frame = self.state.frame(&items, fit(size));
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        gpu.renderer.render(&gpu.device, &gpu.queue, &mut encoder, &view, size, &frame);
        gpu.queue.submit([encoder.finish()]);
        gpu.window.pre_present_notify();
        gpu.queue.present(texture);
        gpu.window.request_redraw();

        self.frames += 1;
        if self.frames_since.elapsed() >= Duration::from_secs(5) {
            let each = self.frames_since.elapsed() / self.frames;
            println!("{each:.2?} a frame ({} shapes drawn)", items.len());
            self.frames = 0;
            self.frames_since = Instant::now();
        }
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
            Key::Character("[") => self.change_bevel(0.75),
            Key::Character("]") => self.change_bevel(1.0 / 0.75),
            _ => {}
        }
    }

    fn change_bevel(&mut self, by: f32) {
        self.state.bevel = (self.state.bevel * by).clamp(1.0, 80.0);
        if let Some(gpu) = self.gpu.as_mut() {
            let took =
                gpu.renderer.set_shapes(&gpu.device, &gpu.queue, &self.state.garden.shapes, self.state.bevel);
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
                self.frames_since = self.last_frame;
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
                    let view = fit((gpu.config.width, gpu.config.height));
                    let at = Vec2::new(position.x as f32, position.y as f32);
                    self.state.pointer = view.inverse().transform_point2(at);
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
    if args.shot.is_some() || args.bench.is_some() {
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
        state: State::new(&args),
        backlog: Duration::ZERO,
        last_frame: now,
        frames: 0,
        frames_since: now,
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
        for bad in [&["--nope"][..], &["--shot"], &["--light", "1"], &["--size", "9"], &["--bench", "x"]] {
            assert!(args(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn bee_vision_fades_in_and_out() {
        let mut state = State::new(&Args::default());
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

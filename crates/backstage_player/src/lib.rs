//! Standalone player: plays a published movie (or, for development, a
//! project folder) in its own window with the same core and renderer as the
//! editor's stage, without the editor.
//!
//! It's a library so a game can be one binary: a game crate's `main` calls
//! [`run`] with its [`Game`], and the player runs that code in each `step`.
//! The `backstage_player` binary is `run(NoGame)`: a movie without code.
//!
//! `backstage_player [movie.bs2m | project.bs2d] [--max-fps N] [--frames N] [--input-log] [--dev-keys]
//! [--record FILE] [--replay FILE]`
//!
//! `--input-log` prints each tick's presses and releases (with the pointer
//! and the project's actions then held), and each scene change, to stderr,
//! for checking input and the director by hand.
//!
//! `--record FILE` saves every tick's game input as an input log
//! (`backstage_core::replay`) when the player quits: a replay for a test.
//! `--replay FILE` plays one back from the game's start in place of live
//! input, which takes over when it ends.
//!
//! Sound plays on the default output device when the project has sounds
//! (`backstage_audio`); `BACKSTAGE_AUDIO=off` keeps it silent.
//!
//! Keys: F11 toggles fullscreen, Ctrl+Q quits. `--dev-keys` also enables
//! Space (pause), F (fullscreen), and Escape (quit), which otherwise pass
//! through to the game (`backstage_core::input`).

use anyhow::{Context, Result, bail};
use backstage_audio::{Bank, Feed, Message, Output, OutputError};
use backstage_core::input::Key as GameKey;
use backstage_core::replay::{InputLog, Playback};
use backstage_core::{
    AssetFiles, Game, InputEvent, InputFrame, InputState, Movie, PointerButton, Project, Ticker, Time, Vec2,
    World, evaluate, step,
};
use backstage_render::{Frame, Presentation, Renderer, adapter_options, frame_stage};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, KeyEvent, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::window::{Fullscreen, Window, WindowId};

#[derive(Debug, Default, PartialEq)]
struct Args {
    /// A movie file or a project folder.
    path: Option<PathBuf>,
    max_fps: Option<u32>,
    /// Quit after presenting this many frames (for automated tests).
    frames: Option<u64>,
    /// Print game input as it arrives.
    input_log: bool,
    /// Reserve Space (pause), F (fullscreen), and Escape (quit) for the
    /// player instead of passing them to the game.
    dev_keys: bool,
    /// Save each tick's game input here on quitting.
    record: Option<PathBuf>,
    /// Play this input log back from the start.
    replay: Option<PathBuf>,
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Args> {
    let usage = "usage: backstage_player [movie.bs2m | project.bs2d] [--max-fps N] [--frames N] [--input-log] \
                 [--dev-keys] [--record FILE] [--replay FILE]";
    let mut parsed = Args::default();
    while let Some(arg) = args.next() {
        let mut number = |flag: &str| -> Result<u64> {
            let value = args.next().with_context(|| format!("{flag} needs a value; {usage}"))?;
            match value.parse::<u64>() {
                Ok(n) if n > 0 => Ok(n),
                _ => bail!("{flag} needs a positive number, got {value:?}; {usage}"),
            }
        };
        match arg.as_str() {
            "--max-fps" => parsed.max_fps = Some(number("--max-fps")?.min(u32::MAX as u64) as u32),
            "--frames" => parsed.frames = Some(number("--frames")?),
            "--input-log" => parsed.input_log = true,
            "--dev-keys" => parsed.dev_keys = true,
            "--record" | "--replay" => {
                let file = args.next().with_context(|| format!("{arg} needs a file; {usage}"))?;
                let slot = if arg == "--record" { &mut parsed.record } else { &mut parsed.replay };
                *slot = Some(PathBuf::from(file));
            }
            flag if flag.starts_with("--") => bail!("unknown option {flag}; {usage}"),
            _ if parsed.path.is_some() => bail!("more than one movie or project given; {usage}"),
            path => parsed.path = Some(PathBuf::from(path)),
        }
    }
    Ok(parsed)
}

/// Opens a published movie (a file) or a project folder (a directory),
/// with its asset files. Any other file gets the movie reader's "not a
/// Backstage2D movie".
fn open(path: &Path) -> Result<Movie> {
    let opened = if path.is_dir() {
        backstage_core::load(path).map_err(anyhow::Error::from).and_then(|project| {
            let files = backstage_core::load_asset_files(&project, path)?;
            Ok(Movie { project, files })
        })
    } else {
        std::fs::read(path)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| backstage_core::read_movie(&bytes).map_err(anyhow::Error::from))
    };
    opened.with_context(|| format!("opening {}", path.display()))
}

/// The window title: the movie's publish title as is, or else the movie's
/// (or folder's) name without its extension, or the root composition's name
/// for the built-in sample.
fn title(path: Option<&Path>, project: &Project) -> String {
    let set = project.publish.title.trim();
    if !set.is_empty() {
        return set.to_owned();
    }
    let name = path.and_then(|p| p.file_stem()).map(|stem| stem.to_string_lossy().into_owned());
    let name = name
        .or_else(|| project.home_composition().map(|c| c.name.clone()))
        .unwrap_or_else(|| "Backstage2D".into());
    format!("{name} — Backstage2D")
}

/// Plays the movie or project named on the command line (or the built-in
/// sample) with `game` as its code, until the window closes.
pub fn run<G: Game>(game: G) -> Result<()> {
    play(game, None)
}

/// Plays `project` with `game` as its code: a game binary with its project
/// (and its asset `files`) built in. A movie or project named on the command
/// line still wins, so an edited copy can be tried with the same code.
pub fn run_project<G: Game>(game: G, project: Project, files: AssetFiles) -> Result<()> {
    play(game, Some(Movie { project, files }))
}

fn play<G: Game>(game: G, built_in: Option<Movie>) -> Result<()> {
    let args = parse_args(std::env::args().skip(1))?;
    let Movie { project, files } = match (&args.path, built_in) {
        (Some(path), _) => open(path)?,
        (None, Some(movie)) => movie,
        (None, None) => Movie { project: backstage_core::sample::bounce(), files: AssetFiles::new() },
    };
    let title = title(args.path.as_deref(), &project);
    let mut inputs = Inputs::default();
    if let Some(path) = &args.replay {
        let log = InputLog::load(path).with_context(|| format!("replaying {}", path.display()))?;
        eprintln!("backstage_player: replaying {} ticks from {}", log.ticks(), path.display());
        inputs.replay = Some(Playback::new(log));
    }
    if args.record.is_some() {
        inputs.record = Some(InputLog::default());
    }
    let event_loop = EventLoop::new().context("creating window event loop")?;
    let mut app = App::new(project, files, game, title, &args, inputs, &event_loop);
    event_loop.run_app(&mut app)?;
    // `exiting` already saves on normal exit and macOS AppKit `Cmd+Q`; call
    // again as a no-op fallback if `run_app` returns without `exiting`.
    app.save_record();
    match app.error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// Saves `log` to `record_path` once (clearing both so repeated calls at
/// shutdown are idempotent).
fn save_recorded_log(record_path: &mut Option<PathBuf>, log: &mut Option<InputLog>) -> Result<()> {
    let (Some(path), Some(log)) = (record_path.take(), log.take()) else {
        return Ok(());
    };
    log.save(&path).with_context(|| format!("saving the input log to {}", path.display()))?;
    eprintln!("backstage_player: recorded {} ticks to {}", log.ticks(), path.display());
    Ok(())
}

/// Where each tick's game input comes from: the window, or a replay until
/// it ends. When recording, every frame used is logged too.
#[derive(Debug, Default)]
struct Inputs {
    live: InputState,
    replay: Option<Playback>,
    record: Option<InputLog>,
}

impl Inputs {
    fn apply(&mut self, event: InputEvent) {
        self.live.apply(event);
    }

    /// The next tick's frame. While a replay lasts, live input is taken and
    /// dropped, so what happened meanwhile doesn't arrive all at once later.
    fn take_frame(&mut self) -> InputFrame {
        let live = self.live.take_frame();
        let replayed = self.replay.as_mut().and_then(Iterator::next);
        if self.replay.as_ref().is_some_and(Playback::is_done) {
            eprintln!("backstage_player: the replay ended; live input from here");
            self.replay = None;
        }
        let frame = replayed.unwrap_or(live);
        if let Some(log) = self.record.as_mut() {
            log.push(frame.clone());
        }
        frame
    }
}

/// The GPU side, created once the window exists.
struct Gpu {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    view_format: wgpu::TextureFormat,
    renderer: Renderer,
}

/// Play time that can be paused: elapsed time minus time spent paused.
struct Clock {
    started: Instant,
    paused_at: Option<Instant>,
    paused_total: Duration,
}

impl Clock {
    fn new() -> Self {
        Self { started: Instant::now(), paused_at: None, paused_total: Duration::ZERO }
    }

    /// Pauses or resumes; true if now paused.
    fn toggle_pause(&mut self) -> bool {
        match self.paused_at.take() {
            Some(at) => self.paused_total += at.elapsed(),
            None => self.paused_at = Some(Instant::now()),
        }
        self.paused_at.is_some()
    }

    fn now(&self) -> Time {
        let end = self.paused_at.unwrap_or_else(Instant::now);
        let played = end.duration_since(self.started).saturating_sub(self.paused_total);
        Time::from_ratio(played.as_nanos() as i64, 1_000_000_000)
    }
}

struct App<G> {
    project: Project,
    assets: AssetFiles,
    title: String,
    world: World,
    /// The game's code and state, run in every `step`.
    game: G,
    /// Turns play time into whole logic ticks.
    ticker: Ticker,
    /// Play time (on `clock`) already handed to the ticker.
    played: Time,
    /// Game input since the last tick (or a replay's), and any recording.
    input: Inputs,
    record_path: Option<PathBuf>,
    instance: wgpu::Instance,
    gpu: Option<Gpu>,
    clock: Clock,
    modifiers: ModifiersState,
    frame_interval: Option<Duration>,
    next_frame: Instant,
    frames_left: Option<u64>,
    input_log: bool,
    /// The game's sound, if it has any and a device is there.
    sound: Option<Sound>,
    dev_keys: bool,
    error: Option<anyhow::Error>,
}

/// The audio device and what it was last told about the world.
struct Sound {
    output: Output,
    feed: Feed,
}

impl Sound {
    /// Decodes the project's sounds and opens the device; `None` (after
    /// saying why, unless audio is off) if there's nothing to play or
    /// nowhere to play it. Files that don't decode are reported and play
    /// nothing.
    fn open(project: &Project, files: &AssetFiles, world: &World) -> Option<Sound> {
        if project.sounds.is_empty() {
            return None;
        }
        let (bank, problems) = Bank::load(project, files);
        for problem in problems {
            eprintln!("backstage_player: a sound file won't play: {problem}");
        }
        match Output::open(Arc::new(bank), project.tick()) {
            Ok(output) => {
                eprintln!("backstage_player: sound at {}", output.description);
                Some(Sound { output, feed: Feed::new(world) })
            }
            Err(OutputError::Off) => None,
            Err(e) => {
                eprintln!("backstage_player: playing without sound: {e}");
                None
            }
        }
    }
}

impl<G: Game> App<G> {
    fn new(
        project: Project,
        assets: AssetFiles,
        mut game: G,
        title: String,
        args: &Args,
        input: Inputs,
        event_loop: &EventLoop<()>,
    ) -> Self {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(Box::new(
            event_loop.owned_display_handle(),
        )));
        // The game from its start: the director's start scene, and the
        // game's start hooks.
        let world = backstage_core::game::start(&project, &mut game);
        let ticker = Ticker::new(project.tick());
        let sound = Sound::open(&project, &assets, &world);
        Self {
            project,
            assets,
            title,
            ticker,
            world,
            game,
            played: Time::ZERO,
            input,
            record_path: args.record.clone(),
            instance,
            gpu: None,
            clock: Clock::new(),
            modifiers: ModifiersState::empty(),
            frame_interval: args.max_fps.map(|fps| Duration::from_secs_f64(1.0 / fps as f64)),
            next_frame: Instant::now(),
            frames_left: args.frames,
            input_log: args.input_log,
            sound,
            dev_keys: args.dev_keys,
            error: None,
        }
    }

    fn fail(&mut self, event_loop: &ActiveEventLoop, error: anyhow::Error) {
        self.error = Some(error);
        event_loop.exit();
    }

    fn save_record(&mut self) {
        if let Err(e) = save_recorded_log(&mut self.record_path, &mut self.input.record) {
            // Print right away too: on macOS, AppKit `Cmd+Q` terminates after
            // `exiting` without returning from `run_app`.
            eprintln!("backstage_player: {e:#}");
            if self.error.is_none() {
                self.error = Some(e);
            }
        }
    }

    fn create_gpu(&self, event_loop: &ActiveEventLoop) -> Result<Gpu> {
        let settings = &self.project.settings;
        let attributes = Window::default_attributes()
            .with_title(&self.title)
            .with_inner_size(LogicalSize::new(settings.stage_width, settings.stage_height));
        let window = Arc::new(event_loop.create_window(attributes)?);
        let surface = self.instance.create_surface(window.clone())?;
        let adapter = pollster::block_on(self.instance.request_adapter(&adapter_options(Some(&surface))))
            .context("no GPU adapter can draw to this window")?;
        let info = adapter.get_info();
        eprintln!("backstage_player: using {} ({:?})", info.name, info.backend);
        let (device, queue) = pollster::block_on(
            adapter.request_device(&wgpu::DeviceDescriptor { label: Some("player"), ..Default::default() }),
        )?;

        let size = window.inner_size();
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .context("the window surface isn't supported by this adapter")?;
        // The renderer writes sRGB-encoded values directly, so it needs a
        // non-sRGB view of the swapchain.
        let caps = surface.get_capabilities(&adapter);
        config.format = caps.formats.iter().copied().find(|f| !f.is_srgb()).unwrap_or(config.format);
        let view_format = config.format.remove_srgb_suffix();
        config.view_formats = if view_format != config.format { vec![view_format] } else { vec![] };
        config.present_mode = wgpu::PresentMode::Fifo;
        surface.configure(&device, &config);
        let renderer = Renderer::new(&device, view_format);
        Ok(Gpu { window, surface, device, queue, config, view_format, renderer })
    }

    fn redraw(&mut self, event_loop: &ActiveEventLoop) {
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
                let error = anyhow::anyhow!("the window surface failed validation");
                self.fail(event_loop, error);
                return;
            }
        };
        let view = texture.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(gpu.view_format),
            ..Default::default()
        });
        // The world moves in whole ticks; this frame shows it as far past
        // the last tick as real time has gone.
        let now = self.clock.now();
        let elapsed = self.ticker.elapse(now - self.played);
        self.played = now;
        if elapsed.dropped > Time::ZERO {
            eprintln!("backstage_player: fell behind; skipped {} of play", elapsed.dropped);
        }
        let mut heard = Vec::new();
        for _ in 0..elapsed.ticks {
            let input = self.input.take_frame();
            if self.input_log {
                log_input(&self.project, self.world.ticks() + 1, &input);
            }
            let before = self.world.scene();
            step(&self.project, &mut self.world, &mut self.game, &input);
            if self.input_log && self.world.scene() != before {
                log_scene(&self.project, self.world.ticks(), before, self.world.scene());
            }
            if let Some(sound) = self.sound.as_mut() {
                heard.extend(sound.feed.tick(&self.project, &self.world));
            }
        }
        // The frame's sound, placed by the last tick it ran.
        if let Some(sound) = self.sound.as_mut()
            && elapsed.ticks > 0
        {
            sound.output.send(Message::Frame(self.world.ticks() - 1));
            for message in heard {
                sound.output.send(message);
            }
        }
        let shown = self.world.looking_ahead(&self.project, self.ticker.leftover());
        let scene = evaluate(&self.project, &shown, now);
        let frame = Frame {
            project: &self.project,
            assets: &self.assets,
            scene: &scene,
            scale: gpu.window.scale_factor() as f32,
            presentation: Presentation::Player,
            outlines: &[],
            origin_marker: None,
            overlay: &[],
            grid: None,
        };
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let size = (gpu.config.width, gpu.config.height);
        gpu.renderer.render(&gpu.device, &gpu.queue, &mut encoder, &view, size, &frame);
        gpu.queue.submit([encoder.finish()]);
        gpu.window.pre_present_notify();
        gpu.queue.present(texture);

        if let Some(left) = self.frames_left.as_mut() {
            *left -= 1;
            if *left == 0 {
                event_loop.exit();
                return;
            }
        }
        match self.frame_interval {
            Some(interval) => {
                self.next_frame = (self.next_frame + interval).max(Instant::now());
                event_loop.set_control_flow(ControlFlow::WaitUntil(self.next_frame));
            }
            None => gpu.window.request_redraw(),
        }
    }

    fn key(&mut self, event_loop: &ActiveEventLoop, event: KeyEvent) {
        let hit = shortcut(self.dev_keys, &event.logical_key.as_ref(), self.modifiers);
        if hit.is_none()
            && let PhysicalKey::Code(code) = event.physical_key
            && let Some(key) = game_key(code)
        {
            let down = event.state == ElementState::Pressed;
            self.input.apply(if down { InputEvent::KeyDown(key) } else { InputEvent::KeyUp(key) });
        }
        if event.state != ElementState::Pressed || event.repeat {
            return;
        }
        match hit {
            Some(Shortcut::Quit) => event_loop.exit(),
            Some(Shortcut::Pause) => {
                let paused = self.clock.toggle_pause();
                if let Some(sound) = self.sound.as_mut() {
                    sound.output.send(if paused { Message::Pause } else { Message::Resume });
                }
            }
            Some(Shortcut::Fullscreen) => {
                if let Some(gpu) = &self.gpu {
                    let full = gpu.window.fullscreen().is_some();
                    gpu.window.set_fullscreen(if full { None } else { Some(Fullscreen::Borderless(None)) });
                }
            }
            None => {}
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shortcut {
    Pause,
    Fullscreen,
    Quit,
}

/// Player shortcuts that suppress game input for the key. `F11` and `Ctrl+Q`
/// are always reserved; on macOS, `Cmd+Q` and `Ctrl+Cmd+F` are also reserved.
/// `Space`, `F`, and `Escape` require `--dev-keys`.
fn shortcut(dev_keys: bool, logical: &Key<&str>, modifiers: ModifiersState) -> Option<Shortcut> {
    shortcut_for(dev_keys, logical, modifiers, cfg!(target_os = "macos"))
}

fn shortcut_for(
    dev_keys: bool,
    logical: &Key<&str>,
    modifiers: ModifiersState,
    macos: bool,
) -> Option<Shortcut> {
    let ctrl = modifiers.control_key();
    let cmd = macos && modifiers.super_key();
    match logical {
        Key::Named(NamedKey::F11) => Some(Shortcut::Fullscreen),
        Key::Character("f") if ctrl && cmd => Some(Shortcut::Fullscreen),
        Key::Character("q") if ctrl || cmd => Some(Shortcut::Quit),
        Key::Named(NamedKey::Space) if dev_keys => Some(Shortcut::Pause),
        Key::Named(NamedKey::Escape) if dev_keys => Some(Shortcut::Quit),
        Key::Character("f") if dev_keys && !ctrl && !cmd => Some(Shortcut::Fullscreen),
        _ => None,
    }
}

impl<G: Game> App<G> {
    /// A window position (physical pixels) in stage coordinates.
    fn stage_point(&self, x: f64, y: f64) -> Option<Vec2> {
        let gpu = self.gpu.as_ref()?;
        Some(window_to_stage(
            (gpu.config.width, gpu.config.height),
            &self.project,
            Vec2::new(x as f32, y as f32),
        ))
    }
}

/// Where a window pixel falls on the stage, through the same framing the
/// renderer draws with, so a click lands where the game drew.
fn window_to_stage(viewport: (u32, u32), project: &Project, px: Vec2) -> Vec2 {
    let s = &project.settings;
    let framing = frame_stage(
        viewport,
        (s.stage_width as f32, s.stage_height as f32),
        1.0, // The player's framing doesn't depend on the scale factor.
        Presentation::Player,
        s.pixel_art,
    );
    framing.view.inverse().transform_point2(px)
}

/// One line for a tick where the director changed scene.
fn log_scene(
    project: &Project,
    tick: u64,
    from: Option<backstage_core::StateId>,
    to: Option<backstage_core::StateId>,
) {
    let name = |s: Option<backstage_core::StateId>| {
        s.and_then(|id| project.director.states.get(&id)).map_or("-".to_owned(), |s| s.name.clone())
    };
    eprintln!("tick {tick}: scene {} → {}", name(from), name(to));
}

/// One line for a tick where something went down or up.
fn log_input(project: &Project, tick: u64, input: &backstage_core::InputFrame) {
    if input.pressed.is_empty() && input.released.is_empty() {
        return;
    }
    let names = |set: &std::collections::BTreeSet<backstage_core::Binding>| {
        set.iter().map(|b| format!("{b:?}")).collect::<Vec<_>>().join(" ")
    };
    let actions: Vec<&str> =
        project.actions.keys().filter(|a| input.held(project, a)).map(String::as_str).collect();
    let pointer = input.pointer().map_or("off the window".into(), |p| format!("({:.1}, {:.1})", p.x, p.y));
    eprintln!(
        "tick {tick}: pressed [{}] released [{}] pointer {pointer}, actions held [{}]",
        names(&input.pressed),
        names(&input.released),
        actions.join(" ")
    );
}

fn pointer_button(button: MouseButton) -> Option<PointerButton> {
    match button {
        MouseButton::Left => Some(PointerButton::Primary),
        MouseButton::Right => Some(PointerButton::Secondary),
        MouseButton::Middle => Some(PointerButton::Middle),
        _ => None,
    }
}

/// Physical keys games can bind, and their names in `backstage_core::input`.
const GAME_KEYS: [(KeyCode, GameKey); 63] = [
    (KeyCode::KeyA, GameKey::KeyA),
    (KeyCode::KeyB, GameKey::KeyB),
    (KeyCode::KeyC, GameKey::KeyC),
    (KeyCode::KeyD, GameKey::KeyD),
    (KeyCode::KeyE, GameKey::KeyE),
    (KeyCode::KeyF, GameKey::KeyF),
    (KeyCode::KeyG, GameKey::KeyG),
    (KeyCode::KeyH, GameKey::KeyH),
    (KeyCode::KeyI, GameKey::KeyI),
    (KeyCode::KeyJ, GameKey::KeyJ),
    (KeyCode::KeyK, GameKey::KeyK),
    (KeyCode::KeyL, GameKey::KeyL),
    (KeyCode::KeyM, GameKey::KeyM),
    (KeyCode::KeyN, GameKey::KeyN),
    (KeyCode::KeyO, GameKey::KeyO),
    (KeyCode::KeyP, GameKey::KeyP),
    (KeyCode::KeyQ, GameKey::KeyQ),
    (KeyCode::KeyR, GameKey::KeyR),
    (KeyCode::KeyS, GameKey::KeyS),
    (KeyCode::KeyT, GameKey::KeyT),
    (KeyCode::KeyU, GameKey::KeyU),
    (KeyCode::KeyV, GameKey::KeyV),
    (KeyCode::KeyW, GameKey::KeyW),
    (KeyCode::KeyX, GameKey::KeyX),
    (KeyCode::KeyY, GameKey::KeyY),
    (KeyCode::KeyZ, GameKey::KeyZ),
    (KeyCode::Digit0, GameKey::Digit0),
    (KeyCode::Digit1, GameKey::Digit1),
    (KeyCode::Digit2, GameKey::Digit2),
    (KeyCode::Digit3, GameKey::Digit3),
    (KeyCode::Digit4, GameKey::Digit4),
    (KeyCode::Digit5, GameKey::Digit5),
    (KeyCode::Digit6, GameKey::Digit6),
    (KeyCode::Digit7, GameKey::Digit7),
    (KeyCode::Digit8, GameKey::Digit8),
    (KeyCode::Digit9, GameKey::Digit9),
    (KeyCode::ArrowUp, GameKey::ArrowUp),
    (KeyCode::ArrowDown, GameKey::ArrowDown),
    (KeyCode::ArrowLeft, GameKey::ArrowLeft),
    (KeyCode::ArrowRight, GameKey::ArrowRight),
    (KeyCode::Space, GameKey::Space),
    (KeyCode::Enter, GameKey::Enter),
    (KeyCode::Escape, GameKey::Escape),
    (KeyCode::Tab, GameKey::Tab),
    (KeyCode::Backspace, GameKey::Backspace),
    (KeyCode::ShiftLeft, GameKey::ShiftLeft),
    (KeyCode::ShiftRight, GameKey::ShiftRight),
    (KeyCode::ControlLeft, GameKey::ControlLeft),
    (KeyCode::ControlRight, GameKey::ControlRight),
    (KeyCode::AltLeft, GameKey::AltLeft),
    (KeyCode::AltRight, GameKey::AltRight),
    (KeyCode::F1, GameKey::F1),
    (KeyCode::F2, GameKey::F2),
    (KeyCode::F3, GameKey::F3),
    (KeyCode::F4, GameKey::F4),
    (KeyCode::F5, GameKey::F5),
    (KeyCode::F6, GameKey::F6),
    (KeyCode::F7, GameKey::F7),
    (KeyCode::F8, GameKey::F8),
    (KeyCode::F9, GameKey::F9),
    (KeyCode::F10, GameKey::F10),
    (KeyCode::F11, GameKey::F11),
    (KeyCode::F12, GameKey::F12),
];

/// The game's name for a physical key; `None` for keys games can't bind yet.
fn game_key(code: KeyCode) -> Option<GameKey> {
    GAME_KEYS.iter().find(|(c, _)| *c == code).map(|&(_, k)| k)
}

impl<G: Game> ApplicationHandler for App<G> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        match self.create_gpu(event_loop) {
            Ok(gpu) => {
                gpu.window.request_redraw();
                self.gpu = Some(gpu);
            }
            Err(e) => self.fail(event_loop, e),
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
            WindowEvent::ModifiersChanged(m) => self.modifiers = m.state(),
            WindowEvent::KeyboardInput { event, .. } => self.key(event_loop, event),
            WindowEvent::CursorMoved { position, .. } => {
                if let Some(at) = self.stage_point(position.x, position.y) {
                    self.input.apply(InputEvent::PointerMoved(at));
                }
            }
            WindowEvent::CursorLeft { .. } => self.input.apply(InputEvent::PointerLeft),
            WindowEvent::MouseInput { state, button, .. } => {
                if let Some(b) = pointer_button(button) {
                    let down = state == ElementState::Pressed;
                    self.input.apply(if down {
                        InputEvent::PointerDown(b)
                    } else {
                        InputEvent::PointerUp(b)
                    });
                }
            }
            WindowEvent::Focused(false) => self.input.apply(InputEvent::ReleaseAll),
            WindowEvent::RedrawRequested => self.redraw(event_loop),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _: &ActiveEventLoop) {
        // With a frame cap, wake up on schedule and draw the next frame.
        if self.frame_interval.is_some()
            && Instant::now() >= self.next_frame
            && let Some(gpu) = &self.gpu
        {
            gpu.window.request_redraw();
        }
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        self.save_record();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Result<Args> {
        parse_args(list.iter().map(|s| s.to_string()))
    }

    #[test]
    fn parses_project_and_options() {
        assert_eq!(args(&[]).unwrap(), Args::default());
        assert_eq!(
            args(&["p.bs2d", "--max-fps", "30", "--frames", "5"]).unwrap(),
            Args {
                path: Some(PathBuf::from("p.bs2d")),
                max_fps: Some(30),
                frames: Some(5),
                input_log: false,
                dev_keys: false,
                record: None,
                replay: None,
            }
        );
        assert!(args(&["--input-log"]).unwrap().input_log);
        let logs = args(&["--record", "out.ron", "--replay", "in.ron"]).unwrap();
        assert_eq!(logs.record, Some(PathBuf::from("out.ron")));
        assert_eq!(logs.replay, Some(PathBuf::from("in.ron")));
        assert!(args(&["--dev-keys"]).unwrap().dev_keys);
    }

    #[test]
    fn dev_keys_gate_space_f_and_escape() {
        let f = Key::Character("f");
        let q = Key::Character("q");
        let space = Key::Named(NamedKey::Space);
        let escape = Key::Named(NamedKey::Escape);
        let f11 = Key::Named(NamedKey::F11);
        let none = ModifiersState::empty();
        let ctrl = ModifiersState::CONTROL;
        let super_key = ModifiersState::SUPER;
        let ctrl_super = ModifiersState::CONTROL | ModifiersState::SUPER;

        for macos in [false, true] {
            assert_eq!(shortcut_for(false, &space, none, macos), None);
            assert_eq!(shortcut_for(false, &f, none, macos), None);
            assert_eq!(shortcut_for(false, &escape, none, macos), None);
            assert_eq!(shortcut_for(false, &f11, none, macos), Some(Shortcut::Fullscreen));
            assert_eq!(shortcut_for(false, &q, ctrl, macos), Some(Shortcut::Quit));
            assert_eq!(shortcut_for(false, &q, none, macos), None);

            assert_eq!(shortcut_for(true, &space, none, macos), Some(Shortcut::Pause));
            assert_eq!(shortcut_for(true, &f, none, macos), Some(Shortcut::Fullscreen));
            assert_eq!(shortcut_for(true, &f, ctrl, macos), None);
            assert_eq!(shortcut_for(true, &escape, none, macos), Some(Shortcut::Quit));
        }

        // Super only maps to Cmd shortcuts on macOS; Linux passes Super+Q/F through.
        assert_eq!(shortcut_for(false, &q, super_key, false), None);
        assert_eq!(shortcut_for(false, &f, ctrl_super, false), None);
        assert_eq!(shortcut_for(true, &f, super_key, false), Some(Shortcut::Fullscreen));

        assert_eq!(shortcut_for(false, &q, super_key, true), Some(Shortcut::Quit));
        assert_eq!(shortcut_for(false, &f, ctrl_super, true), Some(Shortcut::Fullscreen));
        assert_eq!(shortcut_for(true, &f, super_key, true), None);
    }

    #[test]
    fn recorded_log_saves_once_on_exit() {
        let path = std::env::temp_dir().join(format!("backstage-player-record-{}.ron", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut log = InputLog::default();
        log.push(InputFrame::default());
        let mut slot_path = Some(path.clone());
        let mut slot_log = Some(log);

        save_recorded_log(&mut slot_path, &mut slot_log).unwrap();
        assert!(slot_path.is_none() && slot_log.is_none());
        assert_eq!(InputLog::load(&path).unwrap().ticks(), 1);

        // Overwrite with sentinel and verify a second call is a no-op.
        std::fs::write(&path, "sentinel").unwrap();
        save_recorded_log(&mut slot_path, &mut slot_log).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "sentinel");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn rejects_bad_arguments() {
        for bad in [
            &["--max-fps"][..],
            &["--max-fps", "0"],
            &["--frames", "x"],
            &["--bogus"],
            &["a.bs2d", "b.bs2d"],
            &["--record"],
        ] {
            assert!(args(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_replay_feeds_its_frames_then_live_input_takes_over_and_both_are_recorded() {
        let enter = InputEvent::KeyDown(GameKey::Enter);
        let replayed: InputLog = {
            let mut keys = InputState::default();
            keys.apply(InputEvent::KeyDown(GameKey::ArrowLeft));
            (0..3).map(|_| keys.take_frame()).collect()
        };
        let mut inputs = Inputs {
            replay: Some(Playback::new(replayed.clone())),
            record: Some(InputLog::default()),
            ..Inputs::default()
        };
        inputs.apply(enter);
        let mut taken: Vec<InputFrame> = (0..3).map(|_| inputs.take_frame()).collect();
        assert_eq!(taken, replayed.frames().cloned().collect::<Vec<_>>(), "the replay's, not the live Enter");
        assert!(inputs.replay.is_none(), "it ended");
        let live = inputs.take_frame();
        assert!(live.key_held(GameKey::Enter), "live input from here, still holding Enter");
        assert!(live.pressed.is_empty(), "but its press, made during the replay, was dropped");
        inputs.apply(InputEvent::KeyDown(GameKey::Space));
        let pressed = inputs.take_frame();
        assert!(!pressed.pressed.is_empty(), "new presses arrive");
        taken.extend([live, pressed]);
        assert_eq!(inputs.record.unwrap().frames().cloned().collect::<Vec<_>>(), taken, "every frame used");
    }

    fn sample(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples").join(name)
    }

    #[test]
    fn opens_the_published_sample_movie() {
        let movie = open(&sample("bounce.bs2m")).unwrap();
        let project = backstage_core::load(&sample("bounce.bs2d")).unwrap();
        assert_eq!(movie.project, backstage_core::movie::strip_for_publishing(&project));
    }

    #[test]
    fn opens_a_project_folder() {
        let folder = sample("bounce.bs2d");
        assert_eq!(open(&folder).unwrap().project, backstage_core::load(&folder).unwrap());
    }

    #[test]
    fn a_project_folder_brings_its_asset_files() {
        let dir = std::env::temp_dir().join(format!("backstage-player-assets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut project = backstage_core::sample::bounce();
        let id = backstage_core::AssetId::from_raw(4);
        let path = PathBuf::from("assets/f.ttf");
        let kind = backstage_core::AssetKind::Font;
        project.assets.insert(id, backstage_core::Asset { name: "f".into(), path, kind });
        let mut files = AssetFiles::new();
        files.insert(id, &b"font"[..]);
        backstage_core::save(&project, &dir).unwrap();
        backstage_core::save_asset_files(&project, &files, &dir).unwrap();
        assert_eq!(open(&dir).unwrap(), Movie { project: project.clone(), files: files.clone() });

        // And a movie of it carries them too.
        let movie = dir.with_extension("bs2m");
        backstage_core::publish_to(&project, &files, &movie).unwrap();
        assert_eq!(open(&movie).unwrap(), Movie { project, files });

        std::fs::remove_file(dir.join("assets/f.ttf")).unwrap();
        let message = format!("{:#}", open(&dir).unwrap_err());
        assert!(message.contains("f.ttf"), "{message}");
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_file(&movie).unwrap();
    }

    #[test]
    fn refuses_a_file_that_is_not_a_movie() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let message = format!("{:#}", open(&path).unwrap_err());
        assert!(message.contains("Cargo.toml"), "{message}");
        assert!(message.contains("not a Backstage2D movie"), "{message}");
    }

    #[test]
    fn titles_come_from_the_file_name() {
        let project = backstage_core::sample::bounce();
        for path in ["dir/bounce.bs2m", "bounce.bs2d", "dir/bounce.bs2d/"] {
            assert_eq!(title(Some(Path::new(path)), &project), "bounce — Backstage2D", "{path}");
        }
        let root = project.home_composition().unwrap().name.clone();
        assert_eq!(title(None, &project), format!("{root} — Backstage2D"));
    }

    #[test]
    fn a_publish_title_wins() {
        let mut project = backstage_core::sample::bounce();
        project.publish.title = " Bouncing Ball ".into();
        assert_eq!(title(Some(Path::new("dir/bounce.bs2m")), &project), "Bouncing Ball");
    }

    #[test]
    fn window_pixels_map_onto_the_stage() {
        let project = backstage_core::sample::bounce(); // 550 × 400
        let at = |viewport, x, y| window_to_stage(viewport, &project, Vec2::new(x, y));
        // Exactly the stage's size: one to one.
        assert_eq!(at((550, 400), 10.0, 20.0), Vec2::new(10.0, 20.0));
        // Twice as wide and tall: scaled by 2.
        assert_eq!(at((1100, 800), 1100.0, 800.0), Vec2::new(550.0, 400.0));
        // Letterboxed: 1100 × 400 fits at scale 1 with 275 px bars each side.
        assert_eq!(at((1100, 400), 275.0, 0.0), Vec2::ZERO);
        assert_eq!(at((1100, 400), 0.0, 200.0), Vec2::new(-275.0, 200.0), "a bar is off the stage");
    }

    #[test]
    fn game_keys_and_buttons() {
        assert_eq!(game_key(KeyCode::KeyA), Some(GameKey::KeyA));
        assert_eq!(game_key(KeyCode::NumpadEnter), None, "not bindable yet");
        // Every game key, exactly once, from the winit key of the same W3C name.
        for (code, key) in GAME_KEYS {
            assert_eq!(format!("{code:?}"), key.name());
        }
        let mapped: Vec<GameKey> = GAME_KEYS.iter().map(|&(_, k)| k).collect();
        assert_eq!(mapped, GameKey::ALL, "in order, none missing");
        assert_eq!(pointer_button(MouseButton::Left), Some(PointerButton::Primary));
        assert_eq!(pointer_button(MouseButton::Back), None);
    }

    #[test]
    fn paused_clock_stands_still() {
        let mut clock = Clock::new();
        clock.toggle_pause();
        let t = clock.now();
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(clock.now(), t);
        clock.toggle_pause();
        std::thread::sleep(Duration::from_millis(20));
        assert!(clock.now() > t);
    }
}

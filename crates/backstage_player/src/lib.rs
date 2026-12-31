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

#![forbid(unsafe_code)]

#[cfg(not(target_arch = "wasm32"))]
use anyhow::bail;
use anyhow::{Context, Result};
use backstage_audio::{Bank, Feed, Message, Output, OutputError};
#[cfg(not(target_arch = "wasm32"))]
use backstage_core::GAME_MOVIE;
use backstage_core::input::Key as GameKey;
use backstage_core::replay::{InputLog, Playback};
use backstage_core::{
    AssetFiles, Game, InputEvent, InputFrame, InputState, Movie, PointerButton, Project, Ticker, Time, Vec2,
    World, evaluate, step,
};
use backstage_render::{Frame, Presentation, Renderer, adapter_options, frame_stage};
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::time::{Duration, Instant};
#[cfg(target_arch = "wasm32")]
use web_time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, KeyEvent, MouseButton, Touch, TouchPhase, WindowEvent};
#[cfg(target_arch = "wasm32")]
use winit::event_loop::EventLoopProxy;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::window::{Fullscreen, Window, WindowId};

#[cfg(not(target_arch = "wasm32"))]
macro_rules! log_info {
    ($($arg:tt)*) => { eprintln!($($arg)*) };
}
#[cfg(target_arch = "wasm32")]
macro_rules! log_info {
    ($($arg:tt)*) => { web_sys::console::log_1(&format!($($arg)*).into()) };
}

#[cfg(not(target_arch = "wasm32"))]
macro_rules! log_err {
    ($($arg:tt)*) => { eprintln!($($arg)*) };
}
#[cfg(target_arch = "wasm32")]
macro_rules! log_err {
    ($($arg:tt)*) => { web_sys::console::error_1(&format!($($arg)*).into()) };
}

/// Default `<canvas>` id looked up on the web when no canvas is passed in
/// [`WebOptions`].
#[cfg(target_arch = "wasm32")]
pub const DEFAULT_CANVAS_ID: &str = "backstage-stage";

/// Internal event sent from async WebGPU setup back to the winit event loop.
enum PlayerEvent {
    #[cfg(target_arch = "wasm32")]
    GpuReady(Result<Gpu>),
}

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

#[cfg(not(target_arch = "wasm32"))]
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
#[cfg(not(target_arch = "wasm32"))]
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
///
/// On the web (`wasm32`), plays the built-in sample with `game` on the page's
/// `#backstage-stage` canvas (or appends a new canvas).
pub fn run<G: Game + 'static>(game: G) -> Result<()> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        play(game, None, None)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let movie = Movie { project: backstage_core::sample::bounce(), files: AssetFiles::new() };
        run_web(game, movie, WebOptions::default())
    }
}

/// Plays `project` with `game` as its code: a game binary with its project
/// (and its asset `files`) built in. On desktop, a movie or project named on
/// the command line still wins, so an edited copy can be tried with the same
/// code.
pub fn run_project<G: Game + 'static>(game: G, project: Project, files: AssetFiles) -> Result<()> {
    let movie = Movie { project, files };
    #[cfg(not(target_arch = "wasm32"))]
    {
        play(game, Some(movie), None)
    }
    #[cfg(target_arch = "wasm32")]
    {
        run_web(game, movie, WebOptions::default())
    }
}

/// Plays the project folder `dir` with `game` as its code: what a project's
/// own `main.rs` calls, with its `CARGO_MANIFEST_DIR`, so `cargo run` there
/// plays the project as last saved. A movie or project named on the command
/// line wins, which is how the editor's Play passes unsaved edits. Then comes
/// the movie beside the program ([`GAME_MOVIE`]), which is how File → Publish
/// ships a game: its project's folder isn't there.
#[cfg(not(target_arch = "wasm32"))]
pub fn run_folder<G: Game + 'static>(game: G, dir: impl AsRef<Path>) -> Result<()> {
    play(game, None, Some(dir.as_ref()))
}

/// What a project's own game plays.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, PartialEq)]
struct Source {
    path: PathBuf,
    /// The window's title, if the project doesn't set one.
    title: Option<String>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Source {
    /// What the command line named (`given`), else the movie beside `program`
    /// (a published game), else the project in `dir`.
    fn of_a_game(given: Option<&Path>, program: Option<&Path>, dir: &Path) -> Result<Self> {
        if let Some(given) = given {
            return Ok(Self { path: given.to_owned(), title: None });
        }
        if let Some(program) = program {
            // macOS names the link a program was started by, not the program.
            let program = program.canonicalize().unwrap_or_else(|_| program.to_owned());
            let movie = program.with_file_name(GAME_MOVIE);
            if movie.is_file() {
                // As it was published, or as the player renamed it. Only
                // Windows' programs have an extension: `v1.2` is a whole name.
                let name = if cfg!(windows) { program.file_stem() } else { program.file_name() };
                let title = name.map(|name| name.to_string_lossy().into_owned());
                return Ok(Self { path: movie, title });
            }
        }
        if !dir.is_dir() {
            bail!("{GAME_MOVIE} is missing: it belongs in the same folder as this program");
        }
        Ok(Self { path: dir.to_owned(), title: None })
    }
}

/// Options for starting the player in a web page (`wasm32`).
#[cfg(target_arch = "wasm32")]
#[derive(Default)]
pub struct WebOptions {
    /// Canvas element to draw into. When `None`, the player looks for
    /// `<canvas id="backstage-stage">` and otherwise appends a new canvas to
    /// `document.body`.
    pub canvas: Option<web_sys::HtmlCanvasElement>,
    /// Optional document title override; otherwise the movie's publish title
    /// (or root composition name) is used.
    pub title: Option<String>,
    /// Called if WebGPU initialization or the surface fails.
    pub on_error: Option<Box<dyn FnOnce(String)>>,
}

/// Decodes a published `.bs2m` movie from `bytes` and starts the web player
/// with no game code (`NoGame`).
#[cfg(target_arch = "wasm32")]
pub fn run_movie_bytes(bytes: &[u8], options: WebOptions) -> Result<()> {
    let movie = backstage_core::read_movie(bytes).map_err(anyhow::Error::from)?;
    run_web(backstage_core::NoGame, movie, options)
}

/// Starts `game` with `movie` in a browser canvas via WebGPU and Web Audio.
/// Returns immediately once the winit web event loop is spawned.
#[cfg(target_arch = "wasm32")]
pub fn run_web<G: Game + 'static>(game: G, movie: Movie, options: WebOptions) -> Result<()> {
    use winit::platform::web::EventLoopExtWebSys;
    install_web_panic_hook();
    let Movie { project, files } = movie;
    let title = options.title.unwrap_or_else(|| title(None, &project));
    if let Some(doc) = web_sys::window().and_then(|w| w.document())
        && !title.is_empty()
    {
        doc.set_title(&title);
    }
    let event_loop =
        EventLoop::<PlayerEvent>::with_user_event().build().context("creating browser event loop")?;
    let proxy = event_loop.create_proxy();
    let app = App::new(
        project,
        files,
        game,
        title,
        &Args::default(),
        Inputs::default(),
        &event_loop,
        proxy,
        options.canvas,
        options.on_error,
    );
    event_loop.spawn_app(app);
    Ok(())
}

#[cfg(target_arch = "wasm32")]
fn install_web_panic_hook() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        std::panic::set_hook(Box::new(|info| {
            web_sys::console::error_1(&format!("backstage_player panic: {info}").into());
        }));
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn play<G: Game>(game: G, built_in: Option<Movie>, folder: Option<&Path>) -> Result<()> {
    let result = play_until_closed(game, built_in, folder);
    #[cfg(windows)]
    if let Err(error) = &result {
        show_without_console(error);
    }
    result
}

/// Shows `error` in a message box if there's nowhere to print it: a published
/// game has no console on Windows. One started with its output captured (by
/// the editor, or a test) has somewhere, and mustn't wait for a click.
#[cfg(windows)]
fn show_without_console(error: &anyhow::Error) {
    use std::os::windows::io::AsRawHandle;
    if !std::io::stderr().as_raw_handle().is_null() {
        return;
    }
    let program = std::env::current_exe().ok();
    let name = program.as_deref().and_then(Path::file_stem).map(|name| name.to_string_lossy().into_owned());
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title(name.unwrap_or_else(|| "Backstage2D".into()))
        .set_description(format!("{error:#}"))
        .show();
}

/// `folder` is the project's, for a project's own game.
#[cfg(not(target_arch = "wasm32"))]
fn play_until_closed<G: Game>(game: G, built_in: Option<Movie>, folder: Option<&Path>) -> Result<()> {
    let mut args = parse_args(std::env::args().skip(1))?;
    let mut own_title = None;
    if let Some(folder) = folder {
        let program = std::env::current_exe().ok();
        let source = Source::of_a_game(args.path.as_deref(), program.as_deref(), folder)?;
        (args.path, own_title) = (Some(source.path), source.title);
    }
    let Movie { project, files } = match (&args.path, built_in) {
        (Some(path), _) => open(path)?,
        (None, Some(movie)) => movie,
        (None, None) => Movie { project: backstage_core::sample::bounce(), files: AssetFiles::new() },
    };
    let own_title = own_title.filter(|_| project.publish.title.trim().is_empty());
    let title = own_title.unwrap_or_else(|| title(args.path.as_deref(), &project));
    let mut inputs = Inputs::default();
    if let Some(path) = &args.replay {
        let log = InputLog::load(path).with_context(|| format!("replaying {}", path.display()))?;
        log_info!("backstage_player: replaying {} ticks from {}", log.ticks(), path.display());
        inputs.replay = Some(Playback::new(log));
    }
    if args.record.is_some() {
        inputs.record = Some(InputLog::default());
    }
    let event_loop =
        EventLoop::<PlayerEvent>::with_user_event().build().context("creating window event loop")?;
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
#[cfg(not(target_arch = "wasm32"))]
fn save_recorded_log(record_path: &mut Option<PathBuf>, log: &mut Option<InputLog>) -> Result<()> {
    let (Some(path), Some(log)) = (record_path.take(), log.take()) else {
        return Ok(());
    };
    log.save(&path).with_context(|| format!("saving the input log to {}", path.display()))?;
    log_info!("backstage_player: recorded {} ticks to {}", log.ticks(), path.display());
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
            log_info!("backstage_player: the replay ended; live input from here");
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
    #[cfg(not(target_arch = "wasm32"))]
    record_path: Option<PathBuf>,
    instance: wgpu::Instance,
    gpu: Option<Gpu>,
    #[cfg(target_arch = "wasm32")]
    gpu_pending: bool,
    #[cfg(target_arch = "wasm32")]
    proxy: EventLoopProxy<PlayerEvent>,
    #[cfg(target_arch = "wasm32")]
    web_canvas: Option<web_sys::HtmlCanvasElement>,
    #[cfg(target_arch = "wasm32")]
    web_canvas_guard: Option<WebCanvasGuard>,
    #[cfg(target_arch = "wasm32")]
    on_error: Option<Box<dyn FnOnce(String)>>,
    clock: Clock,
    modifiers: ModifiersState,
    touch: TouchTracker,
    frame_interval: Option<Duration>,
    next_frame: Instant,
    frames_left: Option<u64>,
    input_log: bool,
    /// The game's sound, if it has any and a device is there.
    sound: SoundState,
    dev_keys: bool,
    error: Option<anyhow::Error>,
}

/// The audio device and what it was last told about the world.
struct Sound {
    output: Output,
    feed: Feed,
}

/// Lifecycle of the player's audio device.
///
/// On desktop, the device opens at startup. On the web, the sound bank is
/// decoded/baked at startup, and the Web Audio `AudioContext` opens on the
/// first user gesture so browser autoplay rules don't suspend or warn on it.
enum SoundState {
    Off,
    #[cfg(target_arch = "wasm32")]
    Pending(Arc<Bank>),
    // Boxed: cpal's WASAPI stream makes Sound large on Windows.
    Open(Box<Sound>),
}

impl SoundState {
    /// Decodes/bakes the project's sounds and (on native) opens the device.
    /// Files that don't decode are reported and play nothing.
    fn prepare(project: &Project, files: &AssetFiles, world: &World) -> Self {
        if project.sounds.is_empty() {
            return Self::Off;
        }
        let (bank, problems) = Bank::load(project, files);
        for problem in problems {
            log_err!("backstage_player: a sound file won't play: {problem}");
        }
        let bank = Arc::new(bank);
        #[cfg(target_arch = "wasm32")]
        {
            let _ = world;
            Self::Pending(bank)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            Self::open_bank(bank, project, world)
        }
    }

    fn open_bank(bank: Arc<Bank>, project: &Project, world: &World) -> Self {
        match Output::open(bank, project.tick()) {
            Ok(output) => {
                log_info!("backstage_player: sound at {}", output.description);
                Self::Open(Box::new(Sound { output, feed: Feed::new(world) }))
            }
            Err(OutputError::Off) => Self::Off,
            Err(e) => {
                log_err!("backstage_player: playing without sound: {e}");
                Self::Off
            }
        }
    }

    /// On the web, opens (or resumes) Web Audio inside a user gesture.
    #[cfg(target_arch = "wasm32")]
    fn unlock(&mut self, project: &Project, world: &World) {
        match std::mem::replace(self, Self::Off) {
            Self::Pending(bank) => *self = Self::open_bank(bank, project, world),
            Self::Open(sound) => {
                sound.output.resume();
                *self = Self::Open(sound);
            }
            Self::Off => {}
        }
    }

    fn open_mut(&mut self) -> Option<&mut Sound> {
        match self {
            Self::Open(sound) => Some(sound),
            _ => None,
        }
    }
}

impl<G: Game> App<G> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        project: Project,
        assets: AssetFiles,
        mut game: G,
        title: String,
        args: &Args,
        input: Inputs,
        event_loop: &EventLoop<PlayerEvent>,
        #[cfg(target_arch = "wasm32")] proxy: EventLoopProxy<PlayerEvent>,
        #[cfg(target_arch = "wasm32")] web_canvas: Option<web_sys::HtmlCanvasElement>,
        #[cfg(target_arch = "wasm32")] on_error: Option<Box<dyn FnOnce(String)>>,
    ) -> Self {
        let display = Box::new(event_loop.owned_display_handle());
        let instance = wgpu::InstanceDescriptor::new_with_display_handle(display);
        #[cfg(not(target_arch = "wasm32"))]
        let instance = wgpu::InstanceDescriptor {
            backends: pollster::block_on(backstage_render::backends()),
            ..instance
        };
        let instance = wgpu::Instance::new(instance);
        // The game from its start: the director's start scene, and the
        // game's start hooks.
        let world = backstage_core::game::start(&project, &mut game);
        let ticker = Ticker::new(project.tick());
        let sound = SoundState::prepare(&project, &assets, &world);
        Self {
            project,
            assets,
            title,
            ticker,
            world,
            game,
            played: Time::ZERO,
            input,
            #[cfg(not(target_arch = "wasm32"))]
            record_path: args.record.clone(),
            instance,
            gpu: None,
            #[cfg(target_arch = "wasm32")]
            gpu_pending: false,
            #[cfg(target_arch = "wasm32")]
            proxy,
            #[cfg(target_arch = "wasm32")]
            web_canvas,
            #[cfg(target_arch = "wasm32")]
            web_canvas_guard: None,
            #[cfg(target_arch = "wasm32")]
            on_error,
            clock: Clock::new(),
            modifiers: ModifiersState::empty(),
            touch: TouchTracker::default(),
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
        #[cfg(target_arch = "wasm32")]
        {
            let message = format!("{error:#}");
            log_err!("backstage_player: {message}");
            if let Some(canvas) = &self.web_canvas {
                let _ = canvas.set_attribute("data-backstage-error", &message);
            }
            if let Some(cb) = self.on_error.take() {
                cb(message);
            }
        }
        self.error = Some(error);
        event_loop.exit();
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn save_record(&mut self) {
        if let Err(e) = save_recorded_log(&mut self.record_path, &mut self.input.record) {
            // Print right away too: on macOS, AppKit `Cmd+Q` terminates after
            // `exiting` without returning from `run_app`.
            log_err!("backstage_player: {e:#}");
            if self.error.is_none() {
                self.error = Some(e);
            }
        }
    }

    fn create_window(&mut self, event_loop: &ActiveEventLoop) -> Result<Arc<Window>> {
        let settings = &self.project.settings;
        #[cfg(not(target_arch = "wasm32"))]
        let attributes = Window::default_attributes()
            .with_title(&self.title)
            .with_inner_size(LogicalSize::new(settings.stage_width, settings.stage_height));
        #[cfg(target_arch = "wasm32")]
        let attributes = {
            use wasm_bindgen::JsCast;
            use winit::platform::web::WindowAttributesExtWebSys;
            let existing = self.web_canvas.clone().or_else(|| {
                web_sys::window()
                    .and_then(|w| w.document())
                    .and_then(|d| d.get_element_by_id(DEFAULT_CANVAS_ID))
                    .and_then(|e| e.dyn_into::<web_sys::HtmlCanvasElement>().ok())
            });
            let mut attrs = Window::default_attributes()
                .with_title(&self.title)
                // Let browser shortcuts (F5, F11, Ctrl+R, etc.) and Tab focus
                // navigation pass through; `WebCanvasGuard` selectively handles
                // scroll keys and context menus.
                .with_prevent_default(false)
                .with_focusable(true);
            if let Some(canvas) = existing {
                self.web_canvas = Some(canvas.clone());
                attrs = attrs.with_canvas(Some(canvas));
            } else {
                attrs = attrs
                    .with_append(true)
                    .with_inner_size(LogicalSize::new(settings.stage_width, settings.stage_height));
            }
            attrs
        };
        let window = Arc::new(event_loop.create_window(attributes)?);
        #[cfg(target_arch = "wasm32")]
        {
            use winit::platform::web::WindowExtWebSys;
            if let Some(canvas) = window.canvas() {
                if self.web_canvas.is_none() {
                    self.web_canvas = Some(canvas.clone());
                }
                let style = canvas.style();
                let _ = style.set_property("touch-action", "none");
                let _ = style.set_property("user-select", "none");
                let _ = style.set_property("-webkit-user-select", "none");
                self.web_canvas_guard = WebCanvasGuard::attach(&canvas);
                let _ = canvas.focus();
            }
        }
        Ok(window)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn create_gpu(&mut self, event_loop: &ActiveEventLoop) -> Result<Gpu> {
        let window = self.create_window(event_loop)?;
        let opened = pollster::block_on(init_gpu(self.instance.clone(), window.clone()));
        if cfg!(windows) && opened.is_err() {
            // `backends` chose Direct3D 12, whose driver can list a GPU that it
            // can't open. Vulkan may.
            let any = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
            return pollster::block_on(init_gpu(any, window));
        }
        opened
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
            log_info!("backstage_player: fell behind; skipped {} of play", elapsed.dropped);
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
            if let Some(sound) = self.sound.open_mut() {
                heard.extend(sound.feed.tick(&self.project, &self.world));
            }
        }
        // The frame's sound, placed by the last tick it ran.
        if let Some(sound) = self.sound.open_mut()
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
            framing: None,
            outlines: &[],
            origin_marker: None,
            overlay: &[],
            grid: None,
            view: backstage_core::ViewMode::Lit,
            preview_light: None,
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
        #[cfg(target_arch = "wasm32")]
        if event.state == ElementState::Pressed {
            self.sound.unlock(&self.project, &self.world);
        }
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
                if let Some(sound) = self.sound.open_mut() {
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

    fn touch(&mut self, touch: Touch) {
        #[cfg(target_arch = "wasm32")]
        if touch.phase == TouchPhase::Started {
            self.sound.unlock(&self.project, &self.world);
        }
        // Ignore touches until the GPU/viewport is ready so a press never
        // lands without a stage position.
        let Some(at) = self.stage_point(touch.location.x, touch.location.y) else {
            return;
        };
        for event in self.touch.handle(touch.id, touch.phase, at) {
            self.input.apply(event);
        }
    }
}

/// Whether a browser `keydown` on the canvas should call `preventDefault()`
/// so playing doesn't scroll the page, while leaving browser shortcuts (`F5`,
/// `F11`, `Ctrl+R`, `Cmd+Q`, etc.) and `Tab` focus navigation untouched.
#[cfg(any(target_arch = "wasm32", test))]
fn should_prevent_default_key(code: &str, ctrl: bool, alt: bool, meta: bool) -> bool {
    if ctrl || alt || meta {
        return false;
    }
    matches!(code, "ArrowUp" | "ArrowDown" | "ArrowLeft" | "ArrowRight" | "Space")
}

/// Keeps `keydown` and `contextmenu` listeners on the web canvas: prevents page
/// scrolling on unmodified arrow/Space keys and suppresses the browser context
/// menu on right-click, while leaving browser shortcuts and Tab navigation alone.
#[cfg(target_arch = "wasm32")]
struct WebCanvasGuard {
    target: web_sys::EventTarget,
    keydown: wasm_bindgen::closure::Closure<dyn FnMut(web_sys::KeyboardEvent)>,
    contextmenu: wasm_bindgen::closure::Closure<dyn FnMut(web_sys::Event)>,
}

#[cfg(target_arch = "wasm32")]
impl WebCanvasGuard {
    fn attach(canvas: &web_sys::HtmlCanvasElement) -> Option<Self> {
        use wasm_bindgen::JsCast;
        let target: web_sys::EventTarget = canvas.clone().into();
        let keydown = wasm_bindgen::closure::Closure::wrap(Box::new(|event: web_sys::KeyboardEvent| {
            if should_prevent_default_key(&event.code(), event.ctrl_key(), event.alt_key(), event.meta_key())
            {
                event.prevent_default();
            }
        })
            as Box<dyn FnMut(web_sys::KeyboardEvent)>);
        let contextmenu = wasm_bindgen::closure::Closure::wrap(Box::new(|event: web_sys::Event| {
            event.prevent_default();
        }) as Box<dyn FnMut(web_sys::Event)>);
        target.add_event_listener_with_callback("keydown", keydown.as_ref().unchecked_ref()).ok()?;
        if target
            .add_event_listener_with_callback("contextmenu", contextmenu.as_ref().unchecked_ref())
            .is_err()
        {
            let _ = target.remove_event_listener_with_callback("keydown", keydown.as_ref().unchecked_ref());
            return None;
        }
        Some(Self { target, keydown, contextmenu })
    }
}

#[cfg(target_arch = "wasm32")]
impl Drop for WebCanvasGuard {
    fn drop(&mut self) {
        use wasm_bindgen::JsCast;
        let _ =
            self.target.remove_event_listener_with_callback("keydown", self.keydown.as_ref().unchecked_ref());
        let _ = self
            .target
            .remove_event_listener_with_callback("contextmenu", self.contextmenu.as_ref().unchecked_ref());
    }
}

/// Maps the first active touch finger into primary pointer events so games
/// controlled by the pointer work on touchscreens too.
#[derive(Debug, Default)]
struct TouchTracker {
    active: Option<u64>,
}

impl TouchTracker {
    fn reset(&mut self) {
        self.active = None;
    }

    fn handle(&mut self, id: u64, phase: TouchPhase, at: Vec2) -> Vec<InputEvent> {
        match phase {
            TouchPhase::Started if self.active.is_none() => {
                self.active = Some(id);
                vec![InputEvent::PointerMoved(at), InputEvent::PointerDown(PointerButton::Primary)]
            }
            TouchPhase::Moved if self.active == Some(id) => vec![InputEvent::PointerMoved(at)],
            TouchPhase::Ended if self.active == Some(id) => {
                self.active = None;
                vec![InputEvent::PointerMoved(at), InputEvent::PointerUp(PointerButton::Primary)]
            }
            TouchPhase::Cancelled if self.active == Some(id) => {
                self.active = None;
                vec![InputEvent::PointerCancelled(PointerButton::Primary)]
            }
            _ => Vec::new(),
        }
    }
}

/// Initializes wgpu's surface, adapter, device, and renderer for `window`.
/// Shared between desktop (`pollster::block_on`) and WebGPU (`spawn_local`).
async fn init_gpu(instance: wgpu::Instance, window: Arc<Window>) -> Result<Gpu> {
    let surface = instance.create_surface(window.clone())?;
    let adapter = instance
        .request_adapter(&adapter_options(Some(&surface)))
        .await
        .context("no GPU adapter can draw to this window (WebGPU may be unavailable in this browser)")?;
    let info = adapter.get_info();
    log_info!("backstage_player: using {} ({:?})", info.name, info.backend);
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor { label: Some("player"), ..Default::default() })
        .await?;

    let max = device.limits().max_texture_dimension_2d;
    let size = window.inner_size();
    let mut config = surface
        .get_default_config(&adapter, size.width.clamp(1, max), size.height.clamp(1, max))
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shortcut {
    Pause,
    Fullscreen,
    Quit,
}

/// Player shortcuts that suppress game input for the key. On desktop, `F11`
/// and `Ctrl+Q` are always reserved; on macOS, `Cmd+Q` and `Ctrl+Cmd+F` are
/// also reserved. On the web, browser shortcuts are left to the browser.
/// `Space`, `F`, and `Escape` require `--dev-keys`.
fn shortcut(dev_keys: bool, logical: &Key<&str>, modifiers: ModifiersState) -> Option<Shortcut> {
    if cfg!(target_arch = "wasm32") {
        return None;
    }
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
        let win = gpu.window.inner_size();
        Some(window_to_stage_scaled(
            (win.width, win.height),
            (gpu.config.width, gpu.config.height),
            &self.project,
            Vec2::new(x as f32, y as f32),
        ))
    }
}

/// Maps a pointer position in `window` physical pixels into stage coordinates,
/// scaling into `surface` pixels when the swapchain was capped at the GPU's
/// `max_texture_dimension_2d`.
fn window_to_stage_scaled(window: (u32, u32), surface: (u32, u32), project: &Project, px: Vec2) -> Vec2 {
    let scaled = if window.0 > 0 && window.1 > 0 && window != surface {
        Vec2::new(px.x * surface.0 as f32 / window.0 as f32, px.y * surface.1 as f32 / window.1 as f32)
    } else {
        px
    };
    window_to_stage(surface, project, scaled)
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
    log_info!("tick {tick}: scene {} → {}", name(from), name(to));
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
    log_info!(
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

impl<G: Game> ApplicationHandler<PlayerEvent> for App<G> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            match self.create_gpu(event_loop) {
                Ok(gpu) => {
                    gpu.window.request_redraw();
                    self.gpu = Some(gpu);
                }
                Err(e) => self.fail(event_loop, e),
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            if self.gpu_pending {
                return;
            }
            let window = match self.create_window(event_loop) {
                Ok(window) => window,
                Err(e) => {
                    self.fail(event_loop, e);
                    return;
                }
            };
            self.gpu_pending = true;
            let instance = self.instance.clone();
            let proxy = self.proxy.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let result = init_gpu(instance, window).await;
                let _ = proxy.send_event(PlayerEvent::GpuReady(result));
            });
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: PlayerEvent) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = (event_loop, event);
        }
        #[cfg(target_arch = "wasm32")]
        match event {
            PlayerEvent::GpuReady(Ok(mut gpu)) => {
                self.gpu_pending = false;
                let max = gpu.device.limits().max_texture_dimension_2d;
                let size = gpu.window.inner_size();
                if size.width > 0 && size.height > 0 {
                    let w = size.width.min(max);
                    let h = size.height.min(max);
                    if w != gpu.config.width || h != gpu.config.height {
                        gpu.config.width = w;
                        gpu.config.height = h;
                        gpu.surface.configure(&gpu.device, &gpu.config);
                    }
                }
                // Start play time once the GPU is actually ready so async
                // WebGPU setup isn't counted as dropped/catch-up ticks.
                self.clock = Clock::new();
                self.played = Time::ZERO;
                self.next_frame = Instant::now();
                gpu.window.request_redraw();
                self.gpu = Some(gpu);
            }
            PlayerEvent::GpuReady(Err(e)) => {
                self.gpu_pending = false;
                self.fail(event_loop, e);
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
                    let max = gpu.device.limits().max_texture_dimension_2d;
                    gpu.config.width = size.width.min(max);
                    gpu.config.height = size.height.min(max);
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
                #[cfg(target_arch = "wasm32")]
                if state == ElementState::Pressed {
                    self.sound.unlock(&self.project, &self.world);
                }
                if let Some(b) = pointer_button(button) {
                    let down = state == ElementState::Pressed;
                    self.input.apply(if down {
                        InputEvent::PointerDown(b)
                    } else {
                        InputEvent::PointerUp(b)
                    });
                }
            }
            WindowEvent::Touch(touch) => self.touch(touch),
            WindowEvent::Focused(false) => {
                self.touch.reset();
                self.input.apply(InputEvent::ReleaseAll);
            }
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
        #[cfg(not(target_arch = "wasm32"))]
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
    fn a_game_plays_the_movie_beside_it_or_else_its_project() {
        let root = std::env::temp_dir().join(format!("backstage-player-source-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (bin, project) = (root.join("bin"), root.join("game.bs2d"));
        std::fs::create_dir_all(&bin).unwrap();
        let program = bin.join(format!("My Game 1.2{}", std::env::consts::EXE_SUFFIX));
        let source = || Source::of_a_game(None, Some(&program), &project);
        let given = Path::new("other.bs2m");
        let named = Source { path: given.into(), title: None };
        assert_eq!(Source::of_a_game(Some(given), Some(&program), &project).unwrap(), named);
        assert!(source().unwrap_err().to_string().contains(GAME_MOVIE), "neither is there");
        std::fs::create_dir_all(&project).unwrap();
        assert_eq!(source().unwrap(), Source { path: project.clone(), title: None });
        std::fs::write(bin.join(GAME_MOVIE), "").unwrap();
        std::fs::write(&program, "").unwrap();
        let movie = bin.canonicalize().unwrap().join(GAME_MOVIE);
        let published = Source { path: movie.clone(), title: Some("My Game 1.2".into()) };
        assert_eq!(source().unwrap(), published);
        assert_eq!(Source::of_a_game(Some(given), Some(&program), &project).unwrap(), named);
        #[cfg(unix)]
        {
            let link = root.join("link");
            std::os::unix::fs::symlink(&program, &link).unwrap();
            assert_eq!(Source::of_a_game(None, Some(&link), &project).unwrap(), published);
        }
        std::fs::remove_dir_all(root).unwrap();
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

    #[test]
    fn touch_tracker_follows_first_finger_and_ignores_second() {
        let mut tracker = TouchTracker::default();
        let p0 = Vec2::new(10.0, 20.0);
        let p1 = Vec2::new(30.0, 40.0);
        let p2 = Vec2::new(99.0, 99.0);

        assert_eq!(
            tracker.handle(1, TouchPhase::Started, p0),
            vec![InputEvent::PointerMoved(p0), InputEvent::PointerDown(PointerButton::Primary)]
        );
        // A second finger is ignored while the first is down.
        assert!(tracker.handle(2, TouchPhase::Started, p2).is_empty());
        assert!(tracker.handle(2, TouchPhase::Moved, p2).is_empty());
        assert!(tracker.handle(2, TouchPhase::Ended, p2).is_empty());
        // The first finger moves and lifts cleanly.
        assert_eq!(tracker.handle(1, TouchPhase::Moved, p1), vec![InputEvent::PointerMoved(p1)]);
        assert_eq!(
            tracker.handle(1, TouchPhase::Ended, p1),
            vec![InputEvent::PointerMoved(p1), InputEvent::PointerUp(PointerButton::Primary)]
        );
        // A cancelled touch drops the hold without reporting a tap release.
        assert_eq!(
            tracker.handle(3, TouchPhase::Started, p2),
            vec![InputEvent::PointerMoved(p2), InputEvent::PointerDown(PointerButton::Primary)]
        );
        assert_eq!(
            tracker.handle(3, TouchPhase::Cancelled, p0),
            vec![InputEvent::PointerCancelled(PointerButton::Primary)]
        );
        // After cancellation, a new finger can become primary; reset drops it.
        assert_eq!(
            tracker.handle(4, TouchPhase::Started, p0),
            vec![InputEvent::PointerMoved(p0), InputEvent::PointerDown(PointerButton::Primary)]
        );
        tracker.reset();
        assert!(tracker.handle(4, TouchPhase::Ended, p0).is_empty());
    }

    #[test]
    fn capped_surface_scales_window_pointer_onto_stage() {
        let project = backstage_core::sample::bounce(); // 550 × 400
        // Window is wider than an 8192 px adapter limit: surface is capped at
        // 8192 × 4000 while pointer events span 10000 × 4000.
        let center =
            window_to_stage_scaled((10_000, 4_000), (8_192, 4_000), &project, Vec2::new(5_000.0, 2_000.0));
        assert!((center.x - 275.0).abs() < 1e-3 && (center.y - 200.0).abs() < 1e-3, "{center:?}");
        // Left edge of the 550×400 stage (at 10× vertical scale, 5500 px wide
        // inside the 8192 px surface -> x = 1346..6846 in surface px).
        let stage_left_win_x = 1_346.0 * 10_000.0 / 8_192.0;
        let left = window_to_stage_scaled(
            (10_000, 4_000),
            (8_192, 4_000),
            &project,
            Vec2::new(stage_left_win_x, 0.0),
        );
        assert!(left.x.abs() < 1e-3 && left.y.abs() < 1e-3, "{left:?}");
    }

    #[test]
    fn web_key_guard_prevents_scroll_keys_but_leaves_browser_shortcuts() {
        for code in ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "Space"] {
            assert!(should_prevent_default_key(code, false, false, false), "{code}");
            assert!(!should_prevent_default_key(code, true, false, false), "Ctrl+{code}");
            assert!(!should_prevent_default_key(code, false, false, true), "Meta+{code}");
            assert!(!should_prevent_default_key(code, false, true, false), "Alt+{code}");
        }
        // Tab must remain free so embedded canvases are never a keyboard trap.
        for code in ["Tab", "F5", "F11", "F12", "KeyR", "KeyQ", "Enter", "KeyA"] {
            assert!(!should_prevent_default_key(code, false, false, false), "{code}");
            assert!(!should_prevent_default_key(code, true, false, false), "Ctrl+{code}");
        }
    }
}

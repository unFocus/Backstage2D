//! A minimal stand-in for the tools process: listens on loopback, starts the
//! real `backstage_stage` binary, and speaks the protocol to it.

#![allow(dead_code)] // each test binary uses a different subset

use backstage_edit::Entry;
use backstage_protocol::{
    AssetBytes, FrameRing, PROTOCOL_VERSION, PenState, PointsState, Snapshot, TOKEN_ENV, ToStage, ToTools,
    Token, link, read_message, write_message,
};
use std::io;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

pub const TIMEOUT: Duration = Duration::from_secs(20);

/// The link token the harness hands its stages.
pub const TOKEN: Token = Token(*b"stage-test-token");

pub struct Frame {
    pub pixels: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
}

impl Frame {
    /// How many pixels are close to `color`.
    pub fn count(&self, color: [f32; 4]) -> usize {
        (0..self.height)
            .flat_map(|y| (0..self.width).map(move |x| (x, y)))
            .filter(|&(x, y)| color_close(self.pixel(x, y), color))
            .count()
    }

    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = (y * self.stride + x * 4) as usize;
        self.pixels[i..i + 4].try_into().unwrap()
    }
}

pub fn color_close(actual: [u8; 4], expected: [f32; 4]) -> bool {
    actual.iter().zip(expected).all(|(&a, e)| (a as f32 - e * 255.0).abs() <= 2.0)
}

pub struct StageHarness {
    // Declared first so the connection closes before the stage is killed.
    pub stream: Option<TcpStream>,
    launch: Launch,
    surface: Option<(u64, FrameRing, u32, u32, u32)>,
    /// Our end of the socket for shared textures.
    #[cfg(target_os = "linux")]
    sharing: Option<std::os::fd::OwnedFd>,
    /// Our Mach receive port for shared IOSurface textures.
    #[cfg(target_os = "macos")]
    sharing: Option<backstage_protocol::mach_ports::Receiver>,
    /// The current shared textures.
    #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
    pub shared: Option<SharedFrames>,
    /// The latest `ToTools::Points`. The stage sends one only when it
    /// changes, so a test waiting for something else mustn't lose it.
    pub points: Option<PointsState>,
    /// The latest `ToTools::Pen`, likewise.
    pub pen: PenState,
}

impl StageHarness {
    /// Starts the stage on the software adapter.
    pub fn spawn() -> Self {
        Self::spawn_with_fallback(true)
    }

    pub fn spawn_with_fallback(fallback: bool) -> Self {
        Self::start(Launch::new(fallback, Some(&TOKEN.to_hex())))
    }

    /// Starts the stage on the software adapter, able to share textures.
    #[cfg(target_os = "linux")]
    pub fn spawn_sharing() -> Self {
        let (ours, theirs) = backstage_protocol::fds::pair().unwrap();
        let mut stage = Self::start(Launch::with(true, Some(&TOKEN.to_hex()), Some(theirs.into())));
        stage.sharing = Some(ours);
        stage
    }

    /// Starts the stage on the software adapter, able to share textures.
    #[cfg(target_os = "macos")]
    pub fn spawn_sharing() -> Self {
        let receiver = backstage_protocol::mach_ports::channel().unwrap();
        let mut stage = Self::start(Launch::with_mach(true, Some(&TOKEN.to_hex()), &receiver));
        stage.sharing = Some(receiver);
        stage
    }

    /// As on Linux, though here every stage can share.
    #[cfg(windows)]
    pub fn spawn_sharing() -> Self {
        Self::spawn()
    }

    fn start(launch: Launch) -> Self {
        let stream = link::accept(&launch.listener, &TOKEN, TIMEOUT).expect("stage did not connect");
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        Self {
            stream: Some(stream),
            launch,
            surface: None,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            sharing: None,
            #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
            shared: None,
            points: None,
            pen: PenState::default(),
        }
    }

    fn stream(&mut self) -> &mut TcpStream {
        self.stream.as_mut().expect("socket already closed")
    }

    pub fn send(&mut self, msg: &ToStage) {
        write_message(self.stream(), msg).unwrap();
    }

    pub fn recv(&mut self) -> ToTools {
        read_message(self.stream()).expect("reading from stage")
    }

    /// Sends our `Hello` and returns the adapter name from the stage's.
    pub fn handshake(&mut self) -> String {
        self.send(&ToStage::Hello { version: PROTOCOL_VERSION });
        match self.recv() {
            ToTools::Hello { version, adapter, .. } => {
                assert_eq!(version, PROTOCOL_VERSION);
                adapter
            }
            other => panic!("expected Hello, got {other:?}"),
        }
    }

    /// Sends `Load` and returns the `(seq, hash)` of the stage's `Loaded`.
    pub fn load(&mut self, base: Snapshot, log: Vec<Entry>) -> (u64, u64) {
        self.load_with(base, Default::default(), log)
    }

    /// `load`, with asset files.
    pub fn load_with(&mut self, base: Snapshot, assets: AssetBytes, log: Vec<Entry>) -> (u64, u64) {
        self.send(&ToStage::Load { base, assets, log });
        self.recv_until(|m| match m {
            ToTools::Loaded { seq, hash } => Some((*seq, *hash)),
            _ => None,
        })
    }

    /// Loads the built-in sample project with no log.
    pub fn load_sample(&mut self) {
        self.load(Snapshot::of(&backstage_core::sample::bounce()).unwrap(), vec![]);
    }

    /// Submits an entry and returns the stage's `Committed` or `Rejected`
    /// for it.
    pub fn submit(&mut self, request: u64, entry: Entry) -> ToTools {
        self.send(&ToStage::Submit { request, entry });
        self.recv_until(|m| match m {
            ToTools::Committed { request: Some(r), .. } | ToTools::Rejected { request: r, .. }
                if *r == request =>
            {
                Some(m.clone())
            }
            _ => None,
        })
    }

    /// Receives messages until `f` returns `Some`, tracking the current ring.
    pub fn recv_until<T>(&mut self, mut f: impl FnMut(&ToTools) -> Option<T>) -> T {
        let deadline = Instant::now() + TIMEOUT;
        while Instant::now() < deadline {
            let msg = self.recv();
            if let ToTools::Surface { generation, path, width, height, stride } = &msg {
                let ring = FrameRing::open(Path::new(path), *stride, *height).unwrap();
                self.surface = Some((*generation, ring, *width, *height, *stride));
            }
            #[cfg(target_os = "linux")]
            if let ToTools::Shared { generation, width, height, slots, modifier, offset, stride } = msg {
                let socket = self.sharing.as_ref().expect("shared without a socket");
                let fds = backstage_protocol::fds::receive(socket, generation, slots as usize).unwrap();
                assert_eq!(modifier, 0, "only plain rows can be read here");
                self.shared = Some(SharedFrames { generation, fds, width, height, offset, stride });
            }
            #[cfg(windows)]
            if let ToTools::SharedD3d12 { generation, width, height, handles } = &msg {
                use std::os::windows::io::AsHandle;
                let process = self.launch.child.as_handle();
                let take = |&number| backstage_share::testing::take(process, number).unwrap();
                let handles = handles.iter().map(take).collect();
                self.shared =
                    Some(SharedFrames { generation: *generation, handles, width: *width, height: *height });
            }
            #[cfg(target_os = "macos")]
            if let ToTools::SharedIoSurface { generation, width, height, slots } = &msg {
                let receiver = self.sharing.as_ref().expect("shared without a Mach port");
                let ports = receiver.receive(*generation, *slots as usize).unwrap();
                let surfaces = ports
                    .into_iter()
                    .map(|port| {
                        let surface = backstage_share::testing::open(port).expect("IOSurface Mach port gone");
                        assert_eq!(surface.size(), Some((*width, *height)));
                        surface
                    })
                    .collect();
                self.shared =
                    Some(SharedFrames { generation: *generation, surfaces, width: *width, height: *height });
            }
            if let ToTools::Points(state) = &msg {
                self.points = Some(*state);
            }
            if let ToTools::Pen(state) = &msg {
                self.pen = *state;
            }
            if let Some(v) = f(&msg) {
                return v;
            }
        }
        panic!("timed out waiting for stage message");
    }

    /// Returns the next frame of the current generation.
    pub fn next_frame(&mut self) -> Frame {
        loop {
            let ready = self.recv_until(|m| match m {
                ToTools::FrameReady { generation, slot, seq } => Some((*generation, *slot, *seq)),
                _ => None,
            });
            let Some((current, ring, width, height, stride)) = &self.surface else { continue };
            if *current != ready.0 {
                continue;
            }
            if let Some(pixels) = ring.read(ready.1, ready.2) {
                return Frame { pixels, width: *width, height: *height, stride: *stride };
            }
        }
    }

    /// Asserts that no frame arrives for `quiet`: an idle stage draws
    /// nothing. Other messages (heartbeats) are fine.
    pub fn assert_no_frame_for(&mut self, quiet: Duration) {
        let frames = self.frames_for(quiet);
        assert_eq!(frames, 0, "frames drawn while idle");
    }

    /// Reads messages for `period` and counts the frames among them.
    pub fn frames_for(&mut self, period: Duration) -> usize {
        let stream = self.stream.as_mut().expect("socket already closed");
        let deadline = Instant::now() + period;
        let mut frames = 0;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            stream.set_read_timeout(Some(left)).unwrap();
            match read_message::<ToTools>(stream) {
                Ok(ToTools::FrameReady { .. }) => frames += 1,
                Ok(_) => {}
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => break,
                Err(e) => panic!("reading from stage: {e}"),
            }
        }
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        frames
    }

    /// Frame-ring files the stage currently has in its runtime directory.
    pub fn ring_files(&self) -> Vec<String> {
        let dir = self.launch.runtime_dir.join("backstage2d");
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            // The stage's `owner-<pid>.lock` stays until the next sweep.
            .filter(|name| name.starts_with("stage-"))
            .collect();
        names.sort();
        names
    }

    /// Polls until `ring_files()` satisfies `f`.
    pub fn wait_for_ring_files(&self, f: impl Fn(&[String]) -> bool) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let files = self.ring_files();
            if f(&files) || Instant::now() > deadline {
                return files;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn close_socket(&mut self) {
        self.stream.take();
    }

    pub fn wait_exit(&mut self) -> ExitStatus {
        self.launch.wait_exit()
    }
}

/// Whether software drawing can share textures here: lavapipe needs
/// `/dev/udmabuf`, which a container may not have. CI must.
#[cfg(target_os = "linux")]
pub fn can_share() -> bool {
    let there = std::fs::File::options().read(true).write(true).open("/dev/udmabuf");
    if let Err(e) = &there {
        assert!(std::env::var_os("CI").is_none(), "/dev/udmabuf: {e}");
        eprintln!("skipped: /dev/udmabuf: {e}");
    }
    there.is_ok()
}

/// Windows and macOS stages can always share.
#[cfg(any(windows, target_os = "macos"))]
pub fn can_share() -> bool {
    true
}

/// The textures a stage shares.
#[cfg(windows)]
pub struct SharedFrames {
    pub generation: u64,
    handles: Vec<std::os::windows::io::OwnedHandle>,
    width: u32,
    height: u32,
}

#[cfg(windows)]
impl SharedFrames {
    /// Copies the frame in `slot`.
    pub fn read(&self, slot: u32) -> Frame {
        let gpu = software_gpu();
        let (width, height, pixels) =
            backstage_share::testing::read(&gpu.device, &gpu.queue, &self.handles[slot as usize]);
        assert_eq!((width, height), (self.width, self.height));
        Frame { pixels: pixels.concat(), width, height, stride: width * 4 }
    }
}

/// The textures a stage shares.
#[cfg(target_os = "macos")]
pub struct SharedFrames {
    pub generation: u64,
    surfaces: Vec<backstage_share::testing::Surface>,
    width: u32,
    height: u32,
}

#[cfg(target_os = "macos")]
impl SharedFrames {
    /// Copies the frame in `slot`.
    pub fn read(&self, slot: u32) -> Frame {
        let (width, height, pixels) = self.surfaces[slot as usize].read().unwrap();
        assert_eq!((width, height), (self.width, self.height));
        Frame { pixels, width, height, stride: width * 4 }
    }
}

/// The GPU the harness's stages draw on.
#[cfg(windows)]
pub fn software_gpu() -> backstage_render::HeadlessGpu {
    pollster::block_on(backstage_render::HeadlessGpu::software("test")).unwrap()
}

/// The textures a stage shares, in plain rows.
#[cfg(target_os = "linux")]
pub struct SharedFrames {
    pub generation: u64,
    fds: Vec<std::os::fd::OwnedFd>,
    width: u32,
    height: u32,
    offset: u32,
    stride: u32,
}

#[cfg(target_os = "linux")]
impl SharedFrames {
    /// Copies the frame in `slot`.
    pub fn read(&self, slot: u32) -> Frame {
        let len = self.stride as usize * self.height as usize;
        let mut options = memmap2::MmapOptions::new();
        // SAFETY: the stage doesn't draw into a texture until we release it.
        let map = unsafe { options.len(self.offset as usize + len).map(&self.fds[slot as usize]) }.unwrap();
        let pixels = map[self.offset as usize..].to_vec();
        Frame { pixels, width: self.width, height: self.height, stride: self.stride }
    }
}

/// A launched stage child process.
pub enum StageChild {
    Std(Child),
    #[cfg(target_os = "macos")]
    Mach(backstage_protocol::mach_ports::Child),
}

impl StageChild {
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        match self {
            Self::Std(c) => c.try_wait(),
            #[cfg(target_os = "macos")]
            Self::Mach(c) => c.try_wait(),
        }
    }

    pub fn kill(&mut self) -> io::Result<()> {
        match self {
            Self::Std(c) => c.kill(),
            #[cfg(target_os = "macos")]
            Self::Mach(c) => c.kill(),
        }
    }

    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        match self {
            Self::Std(c) => c.wait(),
            #[cfg(target_os = "macos")]
            Self::Mach(c) => c.wait(),
        }
    }

    #[cfg(windows)]
    pub fn as_handle(&self) -> std::os::windows::io::BorrowedHandle<'_> {
        use std::os::windows::io::AsHandle;
        match self {
            Self::Std(c) => c.as_handle(),
        }
    }
}

/// A stage started against a loopback listener, before anything is accepted.
pub struct Launch {
    pub listener: TcpListener,
    pub child: StageChild,
    pub runtime_dir: PathBuf,
}

impl Launch {
    /// Starts the stage with `token` (hex) in its environment, or none.
    pub fn new(fallback: bool, token: Option<&str>) -> Self {
        Self::with(fallback, token, None)
    }

    fn prepare(fallback: bool, token: Option<&str>) -> (TcpListener, PathBuf, Command) {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let runtime_dir = std::env::temp_dir().join(format!(
            "backstage-stage-it-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&runtime_dir);
        std::fs::create_dir_all(&runtime_dir).unwrap();
        let listener = link::listen().unwrap();

        let mut cmd = Command::new(env!("CARGO_BIN_EXE_backstage_stage"));
        cmd.arg("--connect")
            .arg(listener.local_addr().unwrap().to_string())
            .env("XDG_RUNTIME_DIR", &runtime_dir)
            .env("BACKSTAGE_AUDIO", "off")
            .env_remove(TOKEN_ENV);
        if let Some(token) = token {
            cmd.env(TOKEN_ENV, token);
        }
        if fallback {
            cmd.env(backstage_render::FALLBACK_ENV, "1");
        }
        (listener, runtime_dir, cmd)
    }

    /// `new`, with the socket for shared textures as its standard input.
    pub fn with(fallback: bool, token: Option<&str>, sharing: Option<Stdio>) -> Self {
        let (listener, runtime_dir, mut cmd) = Self::prepare(fallback, token);
        if let Some(socket) = sharing {
            cmd.arg("--share-frames").stdin(socket);
        }
        let child = StageChild::Std(cmd.spawn().unwrap());
        Self { listener, child, runtime_dir }
    }

    /// `new`, handing the stage a Mach send right for shared IOSurface textures.
    #[cfg(target_os = "macos")]
    pub fn with_mach(
        fallback: bool,
        token: Option<&str>,
        receiver: &backstage_protocol::mach_ports::Receiver,
    ) -> Self {
        let (listener, runtime_dir, cmd) = Self::prepare(fallback, token);
        let child = StageChild::Mach(receiver.spawn_child(&cmd, false).unwrap());
        Self { listener, child, runtime_dir }
    }

    /// Waits for the stage to exit, failing the test if it doesn't.
    pub fn wait_exit(&mut self) -> ExitStatus {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < deadline, "stage did not exit");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Launch {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.runtime_dir);
    }
}

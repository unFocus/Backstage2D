//! Starts, watches, and restarts the `backstage_stage` process.
//!
//! Each start is a new *session*. Events from older sessions are tagged with
//! their session number so the UI can ignore them after a restart.

use crate::stderr_tail::{Keep, StderrTail};
use backstage_core::{CompId, NodeId, SoundId};
use backstage_edit::Entry;
use backstage_protocol::{
    CursorKind, FrameRing, PROTOCOL_VERSION, PenState, PickMode, PointsState, TOKEN_ENV, ToStage, ToTools,
    Token, link, read_message, write_message,
};
use gtk::glib;
use relm4::gtk;
use std::io;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How many of the stage's last stderr lines explain an early exit.
const STDERR_LINES: usize = 4;

/// Session numbers are unique across all supervisors in this process, so an
/// event can always be told apart from an older session's.
static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);

#[derive(Debug)]
pub enum StageEvent {
    Connected {
        pid: u32,
        adapter: String,
    },
    /// A new frame is waiting in [`Supervisor::take_frame`]. Sent at most
    /// once until the frame is taken, so a slow UI never queues frames.
    FrameAvailable,
    Alive,
    Log(String),
    /// Something for the status line: see `ToTools::Notice`.
    Notice(String),
    /// A sound starts to be heard, or it's over: see `ToTools::Listening`.
    Listening(Option<SoundId>),
    /// The stage is done with all sent before: see `ToTools::Synced`.
    Synced(u64),
    /// The stage finished `Load`: see `ToTools::Loaded`.
    Loaded {
        seq: u64,
        hash: u64,
    },
    /// The stage applied an entry: see `ToTools::Committed`.
    Committed {
        seq: u64,
        request: Option<u64>,
        /// Boxed: entries are large, and events are passed around by value.
        entry: Box<Entry>,
    },
    /// The stage refused a submitted entry.
    Rejected {
        request: u64,
        reason: String,
    },
    /// Where the stage sits in the stage section: see `ToTools::Framing`.
    Framing {
        origin: (f32, f32),
        scale: f32,
        zoom: u64,
    },
    /// The cursor the stage wants: see `ToTools::Cursor`.
    Cursor(CursorKind),
    /// The points selected on the stage: see `ToTools::Points`.
    Points(PointsState),
    /// The path being drawn on the stage: see `ToTools::Pen`.
    Pen(PenState),
    /// Nodes picked on the stage: see `ToTools::Picked`.
    Picked {
        comp: CompId,
        nodes: Vec<NodeId>,
        mode: PickMode,
    },
    /// An instance was double-clicked on the stage: see `ToTools::Enter`.
    Enter {
        comp: CompId,
        node: NodeId,
    },
    /// A text is to be added: see `ToTools::AddText`.
    AddText {
        comp: CompId,
        x: f32,
        y: f32,
    },
    /// A text's words are to be edited: see `ToTools::EditText`.
    EditText {
        comp: CompId,
        node: NodeId,
    },
    /// The right-click menu is to open: see `ToTools::Menu`.
    Menu {
        comp: CompId,
        x: f32,
        y: f32,
        instance: Option<NodeId>,
    },
    /// Shared textures can't be used, and why: call
    /// [`Supervisor::stop_sharing`].
    CannotShare(String),
    Exited(String),
}

/// A frame of the stage's.
#[derive(Debug)]
pub enum Frame {
    /// Our copy, out of the ring.
    Copied { pixels: glib::Bytes, width: u32, height: u32, stride: u32 },
    /// The stage's own texture.
    #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
    Shared { texture: backstage_show::SharedTexture, in_use: InUse },
}

/// Keeps the stage from drawing into a shared texture until it's dropped.
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
pub struct InUse {
    writer: Writer,
    generation: u64,
    slot: u32,
}

#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
impl std::fmt::Debug for InUse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "InUse({}, {})", self.generation, self.slot)
    }
}

#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
impl Drop for InUse {
    fn drop(&mut self) {
        send(&self.writer, &ToStage::Release { generation: self.generation, slot: self.slot });
    }
}

/// The connection to one session's stage, while there is one.
type Writer = Arc<Mutex<Option<TcpStream>>>;

/// What asks each stage to share its textures; `None` to copy frames. Locked
/// while the stage is told, so that a session starting meanwhile asks what holds.
type Offer = Arc<Mutex<Option<ToStage>>>;

fn send(writer: &Writer, msg: &ToStage) {
    if let Some(stream) = writer.lock().unwrap().as_mut() {
        let _ = write_message(stream, msg);
    }
}

/// Where the stage's frames are.
enum Surface {
    Ring {
        generation: u64,
        ring: FrameRing,
        width: u32,
        height: u32,
        stride: u32,
    },
    #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
    Shared {
        generation: u64,
        slots: Vec<backstage_show::SharedTexture>,
    },
}

#[derive(Default)]
struct LatestFrame {
    frame: Mutex<Option<Frame>>,
    pending: AtomicBool,
}

/// A running stage child process: on macOS, stages with shared textures are
/// spawned via `posix_spawn` so the Mach send right is child-specific.
enum StageChild {
    Std(Child),
    #[cfg(target_os = "macos")]
    Mach(backstage_protocol::mach_ports::Child),
}

impl StageChild {
    fn id(&self) -> u32 {
        match self {
            Self::Std(c) => c.id(),
            #[cfg(target_os = "macos")]
            Self::Mach(c) => c.id(),
        }
    }

    fn take_stderr(&mut self) -> Option<Box<dyn io::Read + Send>> {
        match self {
            Self::Std(c) => c.stderr.take().map(|s| Box::new(s) as Box<dyn io::Read + Send>),
            #[cfg(target_os = "macos")]
            Self::Mach(c) => c.take_stderr().map(|s| Box::new(s) as Box<dyn io::Read + Send>),
        }
    }

    fn kill(&mut self) -> io::Result<()> {
        match self {
            Self::Std(c) => c.kill(),
            #[cfg(target_os = "macos")]
            Self::Mach(c) => c.kill(),
        }
    }

    fn try_wait(&mut self) -> io::Result<Option<std::process::ExitStatus>> {
        match self {
            Self::Std(c) => c.try_wait(),
            #[cfg(target_os = "macos")]
            Self::Mach(c) => c.try_wait(),
        }
    }

    fn wait(&mut self) -> io::Result<std::process::ExitStatus> {
        match self {
            Self::Std(c) => c.wait(),
            #[cfg(target_os = "macos")]
            Self::Mach(c) => c.wait(),
        }
    }
}

pub struct Supervisor {
    stage_binary: PathBuf,
    session: u64,
    child: Option<StageChild>,
    writer: Writer,
    latest: Arc<LatestFrame>,
    offer: Offer,
}

impl Supervisor {
    /// `stage_binary` is the `backstage_stage` executable to launch.
    pub fn new(stage_binary: PathBuf) -> Self {
        backstage_protocol::runtime::sweep_stale();
        Self {
            stage_binary,
            session: 0,
            child: None,
            writer: Arc::default(),
            latest: Arc::default(),
            offer: Arc::default(),
        }
    }

    /// Asks stages started from now on for frames in shared textures, with
    /// this message ([`crate::frames::offer`]).
    pub fn share_frames(&mut self, offer: Option<ToStage>) {
        *self.offer.lock().unwrap() = offer;
    }

    /// Has the stage copy its frames from now on, and those started later.
    /// False if it was already told to.
    pub fn stop_sharing(&mut self) -> bool {
        let mut offer = self.offer.lock().unwrap();
        if offer.take().is_none() {
            return false;
        }
        self.send(&ToStage::ShareFrames { modifiers: Vec::new() });
        true
    }

    pub fn session(&self) -> u64 {
        self.session
    }

    /// Stops any running stage and starts a new one. `emit` is called from a
    /// background thread with the session number and each event.
    pub fn start(&mut self, emit: impl Fn(u64, StageEvent) + Send + 'static) -> io::Result<u64> {
        self.stop();
        let session = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
        self.session = session;
        self.writer = Arc::default();
        self.latest = Arc::default();

        let listener = link::listen()?;
        let token = Token(new_token()?);
        let mut command = Command::new(&self.stage_binary);
        command
            .arg("--connect")
            .arg(listener.local_addr()?.to_string())
            .env(TOKEN_ENV, token.to_hex())
            .stderr(Stdio::piped());
        #[cfg(not(any(windows, target_os = "macos")))]
        let sharing = Sharing::new(&self.offer, &mut command);
        #[cfg(not(target_os = "macos"))]
        let (sharing, mut child) = {
            let child = command
                .spawn()
                .map_err(|e| crate::cli::spawn_error(&self.stage_binary, "backstage_stage", e))?;
            #[cfg(windows)]
            let sharing = Sharing::new(&self.offer, &child);
            (sharing, StageChild::Std(child))
        };
        #[cfg(target_os = "macos")]
        let (sharing, mut child) = Sharing::spawn(&self.offer, &mut command)
            .map_err(|e| crate::cli::spawn_error(&self.stage_binary, "backstage_stage", e))?;
        drop(command); // the stage's end of the socket is the stage's alone
        let stage_pid = child.id();
        let stderr = child.take_stderr().expect("stderr is piped");
        let stderr = StderrTail::follow(
            stderr,
            format!("stage-stderr-{session}"),
            "",
            Keep::Last(STDERR_LINES),
            |_| {},
            drop,
        )?;
        self.child = Some(child);

        let writer = self.writer.clone();
        let latest = self.latest.clone();
        std::thread::Builder::new().name(format!("stage-session-{session}")).spawn(move || {
            let accepted = link::accept_until(&listener, &token, CONNECT_TIMEOUT, &|| stderr.closed());
            drop(listener);
            let reason = match accepted {
                Ok(stream) => run_session(stream, &writer, &latest, &sharing, &|e| emit(session, e)),
                // Closed stderr: the stage exited, and every line it wrote is in.
                Err(e) if e.kind() == io::ErrorKind::NotConnected => {
                    format!(
                        "stage exited before connecting: {}\nOut of date? `cargo build -p backstage_stage`",
                        last_words(&stderr.lines())
                    )
                }
                Err(e) => format!("stage did not connect: {e}"),
            };
            writer.lock().unwrap().take();
            remove_ring_files(stage_pid);
            emit(session, StageEvent::Exited(reason));
        })?;
        Ok(session)
    }

    /// Sends a message to the stage. Silently dropped if it isn't connected;
    /// the stage gets the current state again when it (re)connects.
    pub fn send(&self, msg: &ToStage) {
        send(&self.writer, msg);
    }

    pub fn take_frame(&self) -> Option<Frame> {
        self.latest.pending.store(false, Ordering::Release);
        self.latest.frame.lock().unwrap().take()
    }

    /// Whether a stage process is running (it may not have connected yet).
    pub fn is_running(&self) -> bool {
        self.child.is_some()
    }

    /// Simulates a crash: SIGKILL, no goodbye.
    pub fn kill(&mut self) {
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
        }
    }

    /// Asks the stage to exit, then makes sure it has.
    pub fn stop(&mut self) {
        self.send(&ToStage::Shutdown);
        if let Some(mut child) = self.child.take() {
            let deadline = Instant::now() + Duration::from_millis(500);
            while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Reaps the child after it exited on its own.
    pub fn reap(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A stage's last stderr lines on one line, for the banner.
fn last_words(lines: &[String]) -> String {
    let lines: Vec<&str> = lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
    if lines.is_empty() { "no error output".to_owned() } else { lines.join(" / ") }
}

/// A fresh secret for one session's link.
fn new_token() -> io::Result<[u8; 16]> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| io::Error::other(format!("no OS random numbers: {e}")))?;
    Ok(bytes)
}

/// What a session needs for shared textures.
struct Sharing {
    offer: Offer,
    /// Where the textures arrive. The stage has the other end.
    #[cfg(target_os = "linux")]
    socket: Option<std::os::fd::OwnedFd>,
    /// The stage's process, to take them out of, and the GPU to open them on.
    #[cfg(windows)]
    source: Option<(std::os::windows::io::OwnedHandle, backstage_show::Reader)>,
    /// Where the IOSurface Mach send rights arrive. The stage holds a send right.
    #[cfg(target_os = "macos")]
    channel: Option<backstage_protocol::mach_ports::Receiver>,
}

impl Sharing {
    /// Gives the stage that `command` starts its end of the socket, if there's
    /// an `offer`. Without a socket, frames are copied.
    #[cfg(target_os = "linux")]
    fn new(offer: &Offer, command: &mut Command) -> Self {
        if offer.lock().unwrap().is_some() {
            match backstage_protocol::fds::pair() {
                Ok((ours, stages)) => {
                    command.arg("--share-frames").stdin(stages);
                    return Self { offer: offer.clone(), socket: Some(ours) };
                }
                Err(e) => eprintln!("copying frames: no socket for shared textures: {e}"),
            }
        }
        Self { offer: Arc::default(), socket: None }
    }

    /// To share with `stage`, if there's an `offer`. If its GPU can't be
    /// opened, frames are copied.
    #[cfg(windows)]
    fn new(offer: &Offer, stage: &Child) -> Self {
        use std::os::windows::io::AsHandle;
        let gpu = match *offer.lock().unwrap() {
            Some(ToStage::ShareD3d12 { adapter }) => adapter,
            _ => return Self { offer: Arc::default(), source: None },
        };
        let process = stage.as_handle().try_clone_to_owned().map_err(|e| e.to_string());
        match process.and_then(|process| Ok((process, backstage_show::Reader::new(gpu)?))) {
            Ok(source) => Self { offer: offer.clone(), source: Some(source) },
            Err(e) => {
                eprintln!("copying frames: {e}");
                Self { offer: Arc::default(), source: None }
            }
        }
    }

    /// Allocates a private Mach receive port and hands the stage a child-only
    /// send right at spawn time, if there's an `offer`. If that fails for any
    /// reason, the stage is started without one, and frames are copied.
    #[cfg(target_os = "macos")]
    fn spawn(offer: &Offer, command: &mut Command) -> io::Result<(Self, StageChild)> {
        Self::spawn_with(offer, command, |channel, command| channel.spawn_child(command, true))
    }

    /// `spawn`, with what starts a stage that has a send right.
    #[cfg(target_os = "macos")]
    fn spawn_with(
        offer: &Offer,
        command: &mut Command,
        spawn_child: impl FnOnce(
            &backstage_protocol::mach_ports::Receiver,
            &Command,
        ) -> io::Result<backstage_protocol::mach_ports::Child>,
    ) -> io::Result<(Self, StageChild)> {
        if offer.lock().unwrap().is_some() {
            let shared = backstage_protocol::mach_ports::channel()
                .and_then(|channel| spawn_child(&channel, command).map(|child| (channel, child)));
            match shared {
                Ok((channel, child)) => {
                    let sharing = Self { offer: offer.clone(), channel: Some(channel) };
                    return Ok((sharing, StageChild::Mach(child)));
                }
                // If the stage can't run at all, starting it below says so.
                Err(e) => eprintln!("copying frames: no stage with a Mach port for shared textures: {e}"),
            }
        }
        let child = command.spawn()?;
        Ok((Self { offer: Arc::default(), channel: None }, StageChild::Std(child)))
    }

    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    fn new(_offer: &Offer, _command: &mut Command) -> Self {
        Self { offer: Arc::default() }
    }
}

/// Reads stage messages until the connection ends. Returns why it ended.
fn run_session(
    mut stream: TcpStream,
    writer: &Writer,
    latest: &LatestFrame,
    sharing: &Sharing,
    emit: &dyn Fn(StageEvent),
) -> String {
    let mut write_half = match stream.try_clone() {
        Ok(s) => s,
        Err(e) => return format!("socket error: {e}"),
    };
    if let Err(e) = write_message(&mut write_half, &ToStage::Hello { version: PROTOCOL_VERSION }) {
        return format!("handshake failed: {e}");
    }
    let offered = {
        let offer = sharing.offer.lock().unwrap();
        *writer.lock().unwrap() = Some(write_half);
        if let Some(ask) = &*offer {
            send(writer, ask);
        }
        offer.is_some()
    };
    // Which way frames travel, for the log, once it's not the only way.
    let mut said = None;
    let mut say = |how: String| {
        if offered && said.as_ref() != Some(&how) {
            emit(StageEvent::Log(format!("frames are {how}")));
            said = Some(how);
        }
    };

    let mut surface: Option<Surface> = None;
    loop {
        let msg = match read_message::<ToTools>(&mut stream) {
            Ok(msg) => msg,
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return "stage exited".into(),
            Err(e) => return format!("connection error: {e}"),
        };
        match msg {
            ToTools::Hello { version, .. } if version != PROTOCOL_VERSION => {
                return format!("protocol mismatch: stage {version}, tools {PROTOCOL_VERSION}");
            }
            ToTools::Hello { pid, adapter, .. } => emit(StageEvent::Connected { pid, adapter }),
            ToTools::Surface { generation, path, width, height, stride } => {
                surface = match FrameRing::open(Path::new(&path), stride, height) {
                    Ok(ring) => {
                        say("copied".into());
                        Some(Surface::Ring { generation, ring, width, height, stride })
                    }
                    Err(e) => {
                        emit(StageEvent::Log(format!("cannot map {path}: {e}")));
                        None
                    }
                };
            }
            #[cfg(target_os = "linux")]
            ToTools::Shared { generation, width, height, slots, modifier, offset, stride } => {
                let Some(socket) = &sharing.socket else {
                    return "the stage shared textures unasked".into();
                };
                surface = match backstage_protocol::fds::receive(socket, generation, slots as usize) {
                    Ok(fds) => {
                        say(format!("shared, in layout {modifier:#x}"));
                        let slot = |fd| backstage_show::SharedTexture {
                            fd: Arc::new(fd),
                            width,
                            height,
                            modifier,
                            offset,
                            stride,
                        };
                        Some(Surface::Shared { generation, slots: fds.into_iter().map(slot).collect() })
                    }
                    Err(e) => {
                        emit(StageEvent::CannotShare(format!("receiving shared textures: {e}")));
                        None
                    }
                };
            }
            #[cfg(not(target_os = "linux"))]
            ToTools::Shared { .. } => return "the stage shared textures unasked".into(),
            #[cfg(windows)]
            ToTools::SharedD3d12 { generation, width, height, handles } => {
                use std::os::windows::io::AsHandle;
                let Some((stage, reader)) = &sharing.source else {
                    return "the stage shared textures unasked".into();
                };
                let take = |&handle| reader.take(stage.as_handle(), handle, (width, height));
                // All of them, even if one fails: the stage leaves closing them to us.
                let taken: Vec<_> = handles.iter().map(take).collect();
                surface = match taken.into_iter().collect() {
                    Ok(slots) => {
                        say("shared".into());
                        Some(Surface::Shared { generation, slots })
                    }
                    Err(e) => {
                        emit(StageEvent::CannotShare(e));
                        None
                    }
                };
            }
            #[cfg(not(windows))]
            ToTools::SharedD3d12 { .. } => return "the stage shared textures unasked".into(),
            #[cfg(target_os = "macos")]
            ToTools::SharedIoSurface { generation, width, height, slots } => {
                let Some(channel) = &sharing.channel else {
                    return "the stage shared textures unasked".into();
                };
                surface = match channel.receive(generation, slots as usize) {
                    Ok(ports) => {
                        let opened: Result<Vec<_>, _> = ports
                            .into_iter()
                            .map(|port| backstage_show::lookup(port, (width, height)))
                            .collect();
                        match opened {
                            Ok(slots) => {
                                say("shared IOSurface".into());
                                Some(Surface::Shared { generation, slots })
                            }
                            Err(e) => {
                                emit(StageEvent::CannotShare(e));
                                None
                            }
                        }
                    }
                    Err(e) => {
                        emit(StageEvent::CannotShare(format!("receiving shared textures: {e}")));
                        None
                    }
                };
            }
            #[cfg(not(target_os = "macos"))]
            ToTools::SharedIoSurface { .. } => return "the stage shared textures unasked".into(),
            ToTools::FrameReady { generation, slot, seq } => {
                let frame = match &surface {
                    Some(Surface::Ring { generation: current, ring, width, height, stride })
                        if *current == generation =>
                    {
                        // `None` means the stage already overwrote this slot: drop it.
                        ring.read(slot, seq).map(|pixels| Frame::Copied {
                            pixels: glib::Bytes::from_owned(pixels),
                            width: *width,
                            height: *height,
                            stride: *stride,
                        })
                    }
                    #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
                    Some(Surface::Shared { generation: current, slots }) if *current == generation => {
                        slots.get(slot as usize).map(|texture| Frame::Shared {
                            texture: texture.clone(),
                            in_use: InUse { writer: writer.clone(), generation, slot },
                        })
                    }
                    _ => None,
                };
                if let Some(frame) = frame {
                    let skipped = latest.frame.lock().unwrap().replace(frame);
                    drop(skipped); // unlocked: this may tell the stage
                    if !latest.pending.swap(true, Ordering::AcqRel) {
                        emit(StageEvent::FrameAvailable);
                    }
                }
            }
            ToTools::Heartbeat => emit(StageEvent::Alive),
            ToTools::Log(line) => emit(StageEvent::Log(line)),
            ToTools::Notice(text) => emit(StageEvent::Notice(text)),
            ToTools::Listening(sound) => emit(StageEvent::Listening(sound)),
            ToTools::Synced(id) => emit(StageEvent::Synced(id)),
            ToTools::Loaded { seq, hash } => emit(StageEvent::Loaded { seq, hash }),
            ToTools::Committed { seq, request, entry } => {
                emit(StageEvent::Committed { seq, request, entry: Box::new(entry) })
            }
            ToTools::Rejected { request, reason } => emit(StageEvent::Rejected { request, reason }),
            ToTools::Picked { comp, nodes, mode } => emit(StageEvent::Picked { comp, nodes, mode }),
            ToTools::Framing { origin, scale, zoom } => emit(StageEvent::Framing { origin, scale, zoom }),
            ToTools::Cursor(cursor) => emit(StageEvent::Cursor(cursor)),
            ToTools::Points(points) => emit(StageEvent::Points(points)),
            ToTools::Pen(pen) => emit(StageEvent::Pen(pen)),
            ToTools::Enter { comp, node } => emit(StageEvent::Enter { comp, node }),
            ToTools::AddText { comp, x, y } => emit(StageEvent::AddText { comp, x, y }),
            ToTools::EditText { comp, node } => emit(StageEvent::EditText { comp, node }),
            ToTools::Menu { comp, x, y, instance } => emit(StageEvent::Menu { comp, x, y, instance }),
        }
    }
}

/// A killed stage can't clean up its frame rings or its owner lock; do it
/// for it. (Anything missed here, the next editor's sweep takes.)
fn remove_ring_files(stage_pid: u32) {
    let Ok(dir) = backstage_protocol::runtime_dir() else { return };
    let prefix = format!("stage-{stage_pid}-");
    let lock = format!("owner-{stage_pid}.lock");
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(&prefix) || name == lock {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    fn offer() -> Offer {
        Arc::new(Mutex::new(Some(ToStage::ShareIoSurface)))
    }

    /// macOS refusing the Mach port costs the shared textures, not the stage.
    #[test]
    fn a_refused_mach_port_still_starts_the_stage() {
        let refuse = |_: &_, _: &Command| Err(io::Error::from(io::ErrorKind::PermissionDenied));
        let mut command = Command::new("/usr/bin/true");
        let (sharing, mut child) = Sharing::spawn_with(&offer(), &mut command, refuse).unwrap();
        assert!(child.wait().unwrap().success());
        assert!(matches!(child, StageChild::Std(_)));
        assert!(sharing.channel.is_none());
        assert!(sharing.offer.lock().unwrap().is_none(), "the stage would be asked to share");
    }

    #[test]
    fn a_missing_stage_is_still_an_error() {
        let mut command = Command::new("/nonexistent/backstage_stage");
        let error = Sharing::spawn(&offer(), &mut command).err().expect("nothing to start");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }
}

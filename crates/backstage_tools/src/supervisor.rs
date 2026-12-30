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
    Exited(String),
}

#[derive(Debug)]
pub struct Frame {
    pub pixels: glib::Bytes,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
}

#[derive(Default)]
struct LatestFrame {
    frame: Mutex<Option<Frame>>,
    pending: AtomicBool,
}

pub struct Supervisor {
    stage_binary: PathBuf,
    session: u64,
    child: Option<Child>,
    writer: Arc<Mutex<Option<TcpStream>>>,
    latest: Arc<LatestFrame>,
}

impl Supervisor {
    /// `stage_binary` is the `backstage_stage` executable to launch.
    pub fn new(stage_binary: PathBuf) -> Self {
        backstage_protocol::runtime::sweep_stale();
        Self { stage_binary, session: 0, child: None, writer: Arc::default(), latest: Arc::default() }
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
        let mut child = Command::new(&self.stage_binary)
            .arg("--connect")
            .arg(listener.local_addr()?.to_string())
            .env(TOKEN_ENV, token.to_hex())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| crate::cli::spawn_error(&self.stage_binary, "backstage_stage", e))?;
        let stage_pid = child.id();
        let stderr = child.stderr.take().expect("stderr is piped");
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
                Ok(stream) => run_session(stream, &writer, &latest, &|e| emit(session, e)),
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
        if let Some(stream) = self.writer.lock().unwrap().as_mut() {
            let _ = write_message(stream, msg);
        }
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

/// Reads stage messages until the connection ends. Returns why it ended.
fn run_session(
    mut stream: TcpStream,
    writer: &Mutex<Option<TcpStream>>,
    latest: &LatestFrame,
    emit: &dyn Fn(StageEvent),
) -> String {
    let mut write_half = match stream.try_clone() {
        Ok(s) => s,
        Err(e) => return format!("socket error: {e}"),
    };
    if let Err(e) = write_message(&mut write_half, &ToStage::Hello { version: PROTOCOL_VERSION }) {
        return format!("handshake failed: {e}");
    }
    *writer.lock().unwrap() = Some(write_half);

    let mut surface: Option<(u64, FrameRing, u32, u32, u32)> = None;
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
                    Ok(ring) => Some((generation, ring, width, height, stride)),
                    Err(e) => {
                        emit(StageEvent::Log(format!("cannot map {path}: {e}")));
                        None
                    }
                };
            }
            // Never asked for so far (`ToStage::ShareFrames`).
            ToTools::Shared { .. } => return "the stage shared textures unasked".into(),
            ToTools::FrameReady { generation, slot, seq } => {
                let Some((current, ring, width, height, stride)) = &surface else { continue };
                if *current != generation {
                    continue;
                }
                // `None` means the stage already overwrote this slot: drop it.
                if let Some(pixels) = ring.read(slot, seq) {
                    *latest.frame.lock().unwrap() = Some(Frame {
                        pixels: glib::Bytes::from_owned(pixels),
                        width: *width,
                        height: *height,
                        stride: *stride,
                    });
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

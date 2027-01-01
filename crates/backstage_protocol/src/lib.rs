//! Messages and transport shared by the stage and tools processes.
//!
//! Control messages travel as length-prefixed postcard frames over a
//! loopback TCP connection, opened with a token ([`link`]). Rendered stage
//! frames travel through a shared-memory ring ([`FrameRing`]) so the
//! connection only carries small notifications, or as shared textures
//! ([`ToTools::Shared`]), which aren't copied. See
//! `docs/adr/0002-stage-process-isolation.md`.
//!
//! Document data (the project snapshot and log entries) travels as RON text
//! inside the postcard messages. Core types leave default fields out when
//! serializing (`skip_serializing_if`), which only a self-describing format
//! can read back; postcard can't.

pub mod dirs;
#[cfg(target_os = "linux")]
pub mod fds;
mod frame_ring;
mod host;
pub mod link;
#[cfg(target_os = "macos")]
pub mod mach_ports;
pub mod runtime;
mod seqlock;
#[cfg(test)]
mod seqlock_loom;
#[cfg(windows)]
pub mod title_bar;

/// What `seqlock.rs` runs on. Its Loom test gives it Loom's instead.
mod atomic {
    pub use std::sync::atomic::{AtomicU64, Ordering, fence};
}

pub use frame_ring::{FRAME_SLOTS, FrameRing};
pub use host::DocumentHost;
pub use link::{TOKEN_ENV, Token};

use backstage_core::{
    AnimId, AssetFiles, AssetId, CompId, EditorPrefs, LoadError, NodeId, Note, Project, SaveError, SoundId,
    Time,
};
use backstage_edit::{DrawMode, DrawPaint, Entry, Figure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::io::{self, Read, Write};
use std::path::PathBuf;

/// Bumped on any incompatible change to the messages below.
pub const PROTOCOL_VERSION: u32 = 37;

/// Upper bound on a single control message, to reject garbage early. Big
/// enough for a project snapshot.
const MAX_MESSAGE_LEN: u32 = 64 << 20;

/// The most asset bytes a document may hold while it's edited: `Load` sends
/// them all in one message, with the project and its log.
pub const MAX_ASSET_BYTES: usize = 48 << 20;

/// A whole project as its canonical files (`backstage_core::to_files`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// `(path relative to the project directory, contents)`.
    pub files: Vec<(String, String)>,
}

impl Snapshot {
    pub fn of(project: &Project) -> Result<Self, SaveError> {
        let files = backstage_core::to_files(project)?;
        Ok(Self {
            files: files
                .into_iter()
                .map(|(path, text)| (path.to_string_lossy().into_owned(), text))
                .collect(),
        })
    }

    /// Parses and validates the project.
    pub fn project(&self) -> Result<Project, LoadError> {
        let files: Vec<_> =
            self.files.iter().map(|(path, text)| (PathBuf::from(path), text.clone())).collect();
        backstage_core::from_files(&files)
    }
}

/// A project's asset files (`backstage_core::AssetFiles`) on the wire, by
/// raw asset id in id order.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AssetBytes {
    pub files: Vec<(u64, Vec<u8>)>,
}

impl AssetBytes {
    pub fn of(files: &AssetFiles) -> Self {
        Self { files: files.iter().map(|(id, bytes)| (id.raw(), bytes.to_vec())).collect() }
    }

    pub fn files(&self) -> AssetFiles {
        self.files.iter().map(|(id, bytes)| (AssetId::from_raw(*id), bytes.clone())).collect()
    }
}

/// Tools → stage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ToStage {
    Hello {
        version: u32,
    },
    /// Size of the stage section in physical pixels, plus the scale factor
    /// that maps logical (widget) coordinates to physical ones.
    Resize {
        width: u32,
        height: u32,
        scale: f64,
    },
    /// Pointer input over the stage section.
    Pointer(PointerEvent),
    /// Abandon the on-stage gesture in progress, if any (Escape), committing
    /// nothing.
    CancelGesture,
    Shutdown,
    /// The document to edit: a base project, its asset files, and the log
    /// to replay onto it. Sent on every (re)connect. The stage answers with
    /// `Loaded`.
    Load {
        base: Snapshot,
        assets: AssetBytes,
        #[serde(with = "ron_text")]
        log: Vec<Entry>,
    },
    /// Asks the stage to apply an entry. Answered with `Committed` or
    /// `Rejected` carrying the same `request`.
    Submit {
        request: u64,
        #[serde(with = "ron_text")]
        entry: Entry,
    },
    /// What the editor shows and its playhead: `composition` (the root if
    /// `None`) plays `animation` (its default if `None`), its clock reads
    /// `time` now, and it advances only if `playing`. Without one, the stage
    /// plays the root from zero. (The IDs and `Time` are plain strings, so
    /// they are safe in postcard.)
    Transport {
        composition: Option<CompId>,
        animation: Option<AnimId>,
        time: Time,
        playing: bool,
    },
    /// The editor's selection, which the stage mirrors (ADR 0005): nodes of
    /// composition `comp`, in order, the last one primary. Sent on every
    /// change and on every connect.
    Selection {
        comp: CompId,
        nodes: Vec<NodeId>,
    },
    /// Asset bytes for entries to come (ADR 0004's addendum): sent before
    /// the `Submit` whose `AddAsset` declares them, since commands never
    /// carry bytes. The stage keeps them for the rest of the session, as
    /// `Load` would send them again. An id always names the same bytes.
    PutAssets(AssetBytes),
    /// The editor's prefs, which the stage mirrors (ADR 0005): the spatial
    /// grid it draws and snaps drags to. Editor state, not an edit, so they
    /// never enter the log. Sent on every change and after every `Load`.
    Prefs {
        #[serde(with = "ron_text")]
        prefs: EditorPrefs,
    },
    /// The editor's current tool, which the stage mirrors (ADR 0005): what
    /// a press on the stage does. Session state, never saved. Sent on every
    /// change and after every `Load`.
    Tool(Tool),
    /// Does something to the points selected on the stage (DE-4): a button
    /// or key of the Points tool. Ignored without any, or during a drag.
    Points(PointsAction),
    /// What the drawing tools paint new shapes with (DE-2), which the stage
    /// mirrors (ADR 0005). Session state, never saved. Sent on every change
    /// and after every `Load`.
    Paint(DrawPaint),
    /// Does something to the path being drawn with the Pen tool (DE-2).
    /// Ignored without one; a press held is dropped first.
    Pen(PenAction),
    /// How far the editor is zoomed in, and on what, which the stage
    /// mirrors (ADR 0005). Session state, never saved. Sent on every change
    /// and after every `Load` (which fits). Answered with a `Framing`, even
    /// an unchanged one, once there's a surface and a document.
    ///
    /// `id` is new with every `Zoom` sent (it only grows), and the `Framing`
    /// that follows echoes it, so the editor can tell a framing of this zoom
    /// from one still on its way from an earlier one.
    Zoom {
        id: u64,
        zoom: Zoom,
    },
    /// The primary button was clicked twice here, by the desktop's timing.
    /// Follows the second click's `Pointer` events. With the Select tool,
    /// answered with `Enter` if there's an instance there.
    DoubleClick(PointerAt),
    /// What a drawn shape does to those it's over (DE-7), which the stage
    /// mirrors (ADR 0005). Session state, never saved. Sent on every change
    /// and after every `Load`.
    DrawMode(DrawMode),
    /// Answered with `Synced` and the same number, once all sent before it
    /// has been dealt with and what came of it reported (ADR 0005).
    Sync(u64),
    /// The secondary button was pressed here, with any tool: picks what's
    /// there unless it's selected already (nothing there clears the
    /// selection), then answers `Menu`. Ignored during a press or while a
    /// path is being drawn.
    Menu(PointerAt),
    /// Plays this once, in place of what's still playing, or stops that
    /// (`None`). Answered with `Listening`, or a `Notice` if it can't be
    /// heard.
    Listen(Option<Heard>),
    /// Send frames in shared textures from now on, laid out in one of these
    /// ways (DRM modifiers), which the tools process can read; or in the ring
    /// again, if there are none. The stage answers with `Shared`, or with
    /// `Surface` if it can't share, and says why in a `Log`.
    ShareFrames {
        modifiers: Vec<u64>,
    },
    /// The tools process is done with the frame in this shared texture.
    Release {
        generation: u64,
        slot: u32,
    },
    /// `ShareFrames` for Windows: the tools process can read textures of the
    /// GPU with this LUID. `SharedD3d12` answers it, or `Surface`, and an empty
    /// `ShareFrames` ends it.
    ShareD3d12 {
        adapter: u64,
    },
    /// `ShareFrames` for macOS: the tools process can receive IOSurface Mach
    /// send rights over the inherited Mach channel (`mach_ports`).
    /// `SharedIoSurface` answers it, or `Surface`, and an empty `ShareFrames`
    /// ends it.
    ShareIoSurface,
    /// The brush used by the Grid tool to stamp or erase instances.
    Stamp(StampBrush),
}

/// What the Grid tool stamps or erases on the stage.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StampBrush {
    pub comp: Option<CompId>,
    pub tags: Vec<String>,
    pub erase: bool,
}

/// What the editor listens to.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Heard {
    Sound(SoundId),
    /// A beat of one note on an instrument of a song, by its place there.
    Note {
        song: SoundId,
        instrument: u32,
        note: Note,
    },
}

/// What of the stage the stage section shows.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub enum Zoom {
    /// A scene's composition: the whole stage, at most at 100%, also after a
    /// resize. Another one: its art, as it is when first shown, then held
    /// there while it plays or is edited.
    #[default]
    Fit,
    /// Stage point `center` in the middle, `scale` logical pixels per stage
    /// unit (clamped to `MIN..=MAX`).
    At { center: (f32, f32), scale: f32 },
}

impl Zoom {
    pub const MIN: f32 = 0.05;
    pub const MAX: f32 = 32.0;
}

/// What a press on the stage does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
pub enum Tool {
    /// Select, move, scale, and rotate what's there.
    #[default]
    Select,
    /// Place a light (DE-40): a click puts one there, and a drag sets its
    /// radius.
    Light,
    /// Edit a shape's points and bend its edges (DE-4).
    Points,
    /// Draw a shape across a drag (DE-2).
    Rectangle,
    Ellipse,
    Line,
    /// Draw a path point by point (DE-2).
    Pen,
    /// Give the path clicked the current fill (DE-6).
    Bucket,
    /// Put a text where the click is, or edit the words of the one there
    /// (EP-35).
    Text,
    /// Stamp composition instances onto the level grid.
    Grid,
}

impl Tool {
    /// In the strip's order.
    pub const ALL: [Tool; 10] = [
        Tool::Select,
        Tool::Points,
        Tool::Rectangle,
        Tool::Ellipse,
        Tool::Line,
        Tool::Pen,
        Tool::Bucket,
        Tool::Text,
        Tool::Light,
        Tool::Grid,
    ];

    /// What it draws, if it draws across a drag.
    pub fn figure(self) -> Option<Figure> {
        match self {
            Tool::Rectangle => Some(Figure::Rectangle),
            Tool::Ellipse => Some(Figure::Ellipse),
            Tool::Line => Some(Figure::Line),
            Tool::Select
            | Tool::Points
            | Tool::Pen
            | Tool::Bucket
            | Tool::Text
            | Tool::Light
            | Tool::Grid => None,
        }
    }

    /// A press makes something new, and never picks what's there. (A press
    /// with the Text tool can do either.)
    pub fn makes(self) -> bool {
        matches!(self, Tool::Light | Tool::Pen | Tool::Grid) || self.figure().is_some()
    }
}

/// What the Pen tool's keys and buttons do to the path being drawn. Nothing
/// if there's none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PenAction {
    /// Ends it open.
    Finish,
    /// Joins its last point to its first, and ends it.
    Close,
    /// Takes back its last point.
    RemoveLast,
}

/// The path being drawn with the Pen tool: none, with no points.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PenState {
    pub points: u32,
    /// There are enough points to finish it with, or close it.
    pub drawable: bool,
}

/// What the Points tool's buttons and keys do to the selected points.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum PointsAction {
    /// Adds a point halfway along each edge between selected points, or
    /// after the only one.
    Add,
    Delete,
    /// Takes their handles away.
    Corner,
    /// Lines their handles up, making those that are missing.
    Smooth,
    /// Moves them, in stage units.
    Nudge(f32, f32),
}

/// The Points tool's selection, for its buttons: what each would act on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PointsState {
    /// A shape's points are shown.
    pub shape: bool,
    /// How many are selected.
    pub selected: u32,
    /// `PointsAction::Add` has an edge to add to.
    pub add: bool,
    /// Deleting them would leave a shape.
    pub delete: bool,
    /// Some selected point has handles to take away.
    pub corner: bool,
    /// Some selected point could be smooth and isn't.
    pub smooth: bool,
}

/// Pointer input over the stage section, in logical pixels. Only the
/// primary button presses (`Down`) and releases (`Up`); between them the
/// pointer is held, and `Move`s keep coming even outside the section.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum PointerEvent {
    Move(PointerAt),
    Down(PointerAt),
    Up(PointerAt),
    /// The pointer left the stage section (while not held).
    Leave,
}

impl PointerEvent {
    /// Where it happened, except for `Leave`.
    pub fn at(&self) -> Option<PointerAt> {
        match *self {
            PointerEvent::Move(at) | PointerEvent::Down(at) | PointerEvent::Up(at) => Some(at),
            PointerEvent::Leave => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PointerAt {
    pub x: f32,
    pub y: f32,
    pub modifiers: Modifiers,
}

impl PointerAt {
    /// At `(x, y)` with no modifiers held.
    pub fn new(x: f32, y: f32) -> Self {
        Self { x, y, modifiers: Modifiers::default() }
    }
}

/// Keyboard modifiers held during a pointer event. `ctrl` is the primary
/// shortcut modifier (Command on macOS, once there's a macOS editor).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

/// Stage → tools.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ToTools {
    Hello {
        version: u32,
        pid: u32,
        adapter: String,
    },
    /// A new frame ring was created (after a resize). Frames in older
    /// generations must no longer be read.
    Surface {
        generation: u64,
        path: String,
        width: u32,
        height: u32,
        stride: u32,
    },
    /// A frame to show, in a slot of the ring or a shared texture.
    FrameReady {
        generation: u64,
        slot: u32,
        seq: u64,
    },
    Log(String),
    Heartbeat,
    /// The document from `Load` is ready: `seq` entries replayed, and its
    /// `Document::hash`, for the tools process to compare with its copy.
    Loaded {
        seq: u64,
        hash: u64,
    },
    /// An entry was applied and given sequence number `seq`. `request` is
    /// set when it came from a `Submit`.
    Committed {
        seq: u64,
        request: Option<u64>,
        #[serde(with = "ron_text")]
        entry: Entry,
    },
    /// A submitted entry was not applied; the document is unchanged.
    Rejected {
        request: u64,
        reason: String,
    },
    /// Nodes picked on the stage (ADR 0005): the editor applies `mode` to
    /// its selection, if it still edits `comp`, and sends `Selection` back.
    /// The stage has already applied it to its mirror.
    Picked {
        comp: CompId,
        nodes: Vec<NodeId>,
        mode: PickMode,
    },
    /// Where the stage sits in the stage section: stage point `p` is at
    /// `origin + p × scale` in logical pixels of the section. Sent before
    /// the first frame and whenever it changes (a resize, a new document,
    /// a new stage size). `zoom`: the `id` of the last `Zoom` it follows
    /// (0 before the first).
    Framing {
        origin: (f32, f32),
        scale: f32,
        zoom: u64,
    },
    /// The pointer cursor for what's under it on the stage. Sent when it
    /// changes.
    Cursor(CursorKind),
    /// The points selected on the stage, for the Points tool's buttons.
    /// Sent when it changes (nothing is selected until then).
    Points(PointsState),
    /// The path being drawn with the Pen tool, for its buttons and keys.
    /// Sent when it changes (there's none until then).
    Pen(PenState),
    /// Instance `node` of `comp` was double-clicked: the editor enters the
    /// composition it shows, if it still edits `comp`.
    Enter {
        comp: CompId,
        node: NodeId,
    },
    /// The Text tool was pressed at (`x`, `y`) of the space of `comp`'s root,
    /// where there's no text: the editor adds one, with its baseline starting
    /// there, if it still edits `comp`. The stage doesn't, since the text may
    /// bring the project its first font.
    AddText {
        comp: CompId,
        x: f32,
        y: f32,
    },
    /// Text `node` of `comp`, which any `Picked` before this selected, was
    /// pressed with the Text tool, or double-clicked: the editor has its
    /// words ready to type over.
    EditText {
        comp: CompId,
        node: NodeId,
    },
    /// Something for the status line: what drawing a shape came to (DE-7).
    /// Follows the `Committed` and `Picked` it's about, if any.
    Notice(String),
    /// This sound starts playing now, for `ToStage::Listen`, or it's over
    /// (`None`). Not sent for a note.
    Listening(Option<SoundId>),
    /// Answers `Sync`: everything sent before it is done.
    Synced(u64),
    /// Answers `ToStage::Menu`, after any `Picked`: the editor opens the
    /// right-click menu for its selection at (`x`, `y`), as sent, if it still
    /// edits `comp`. `instance`: the one there, inside groups too, whose
    /// composition the menu offers to edit.
    Menu {
        comp: CompId,
        x: f32,
        y: f32,
        instance: Option<NodeId>,
    },
    /// Frames now come in textures that both processes open (`ShareFrames`),
    /// one for each slot, instead of the ring. Their descriptors were sent
    /// first, in order (`fds`). Each holds R, G, B, and A bytes, at `offset`
    /// in its memory, in rows of `stride`, arranged as `modifier` says.
    ///
    /// The stage doesn't draw into a texture again until it gets the
    /// `Release` of the frame in it.
    Shared {
        generation: u64,
        width: u32,
        height: u32,
        slots: u32,
        modifier: u64,
        offset: u32,
        stride: u32,
    },
    /// `Shared` for Windows: Direct3D 12 textures of R, G, B, and A bytes, one
    /// for each slot. Each is a handle of the stage's process that the tools
    /// process takes over: it copies the handle and closes the stage's, which
    /// stays open until then, however soon the next `SharedD3d12` follows.
    SharedD3d12 {
        generation: u64,
        width: u32,
        height: u32,
        handles: Vec<u64>,
    },
    /// `Shared` for macOS: IOSurface-backed Metal textures of R, G, B, and A
    /// bytes, one for each slot. Their Mach send rights were sent first, in
    /// order (`mach_ports`).
    SharedIoSurface {
        generation: u64,
        width: u32,
        height: u32,
        slots: u32,
    },
}

/// Pointer cursors the stage asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CursorKind {
    #[default]
    Default,
    /// Over a node a press would select.
    Pointer,
    /// Over a selected node: a press drags it.
    Move,
    /// Scale handles, by their direction on screen.
    ResizeNs,
    ResizeEw,
    ResizeNwse,
    ResizeNesw,
    /// Just outside a corner: a press rotates.
    Rotate,
    /// A press places something (the light tool).
    Crosshair,
    /// Over a text the Text tool would edit.
    Text,
}

/// How a pick changes the selection. Shared by the stage (its mirror) and
/// the editor (the selection itself) so they can't disagree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PickMode {
    /// The picked nodes become the selection.
    Replace,
    /// Picked nodes not yet selected are added.
    Add,
    /// Selected picked nodes are removed; the others are added.
    Toggle,
}

impl PickMode {
    /// The selection after picking `picked` with `current` selected. Nodes
    /// added go at the end, so the last one picked becomes the primary.
    pub fn apply(self, current: &[NodeId], picked: &[NodeId]) -> Vec<NodeId> {
        let mut out = match self {
            PickMode::Replace => Vec::new(),
            PickMode::Add | PickMode::Toggle => current.to_vec(),
        };
        for &node in picked {
            match out.iter().position(|n| *n == node) {
                Some(i) if self == PickMode::Toggle => {
                    out.remove(i);
                }
                Some(_) => {}
                None => out.push(node),
            }
        }
        out
    }
}

/// Serializes a document value as a one-line RON string (see the crate
/// docs for why).
mod ron_text {
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de::DeserializeOwned};

    pub fn serialize<T: Serialize, S: Serializer>(value: &T, s: S) -> Result<S::Ok, S::Error> {
        backstage_core::io::to_ron_line(value).map_err(serde::ser::Error::custom)?.serialize(s)
    }

    pub fn deserialize<'de, T: DeserializeOwned, D: Deserializer<'de>>(d: D) -> Result<T, D::Error> {
        let text = String::deserialize(d)?;
        backstage_core::io::from_ron_line(&text).map_err(serde::de::Error::custom)
    }
}

/// Writes one length-prefixed message. A message over the size limit is an
/// error, since the peer would reject it and hang up.
pub fn write_message<T: Serialize>(w: &mut impl Write, msg: &T) -> io::Result<()> {
    let bytes = postcard::to_stdvec(msg).map_err(io::Error::other)?;
    if bytes.len() > MAX_MESSAGE_LEN as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("message too large: {} bytes", bytes.len()),
        ));
    }
    w.write_all(&(bytes.len() as u32).to_le_bytes())?;
    w.write_all(&bytes)?;
    w.flush()
}

/// Reads one length-prefixed message. Returns `UnexpectedEof` when the peer
/// hangs up.
pub fn read_message<T: DeserializeOwned>(r: &mut impl Read) -> io::Result<T> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len);
    if len > MAX_MESSAGE_LEN {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("message too large: {len} bytes")));
    }
    let mut buf = vec![0u8; len as usize];
    r.read_exact(&mut buf)?;
    postcard::from_bytes(&buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Directory holding the stage's frame rings and Play's temporary movie
/// ([`dirs::runtime_dir`] for where), created on disk if it does not yet
/// exist, and claimed for this process (see [`runtime`]) so another editor
/// never sweeps our files away.
pub fn runtime_dir() -> io::Result<PathBuf> {
    let dir = dirs::runtime_dir()?;
    std::fs::create_dir_all(&dir)?;
    runtime::claim(&dir)?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::Props;
    use backstage_core::sample::{self, ids};
    use backstage_edit::Command;
    use proptest::prelude::*;

    fn round_trip<T: Serialize + DeserializeOwned>(msg: &T) -> T {
        let mut buf = Vec::new();
        write_message(&mut buf, msg).unwrap();
        let mut r = buf.as_slice();
        let back = read_message(&mut r).unwrap();
        assert!(r.is_empty(), "trailing bytes after one message");
        back
    }

    fn any_to_stage() -> impl Strategy<Value = ToStage> {
        prop_oneof![
            any::<u32>().prop_map(|version| ToStage::Hello { version }),
            (any::<u32>(), any::<u32>(), 0.1f64..8.0).prop_map(|(width, height, scale)| ToStage::Resize {
                width,
                height,
                scale
            }),
            any_pointer().prop_map(ToStage::Pointer),
            Just(ToStage::CancelGesture),
            Just(ToStage::Shutdown),
            (
                proptest::collection::vec((".*", ".*"), 0..4),
                proptest::collection::vec(
                    (any::<u64>(), proptest::collection::vec(any::<u8>(), 0..64)),
                    0..3
                ),
                proptest::collection::vec(any_entry(), 0..4)
            )
                .prop_map(|(files, assets, log)| ToStage::Load {
                    base: Snapshot { files },
                    assets: AssetBytes { files: assets },
                    log
                }),
            (any::<u64>(), any_entry()).prop_map(|(request, entry)| ToStage::Submit { request, entry }),
            (
                proptest::option::of(any::<u64>()),
                proptest::option::of(any::<u64>()),
                any::<i64>(),
                any::<bool>()
            )
                .prop_map(|(comp, anim, flicks, playing)| ToStage::Transport {
                    composition: comp.map(backstage_core::CompId::from_raw),
                    animation: anim.map(backstage_core::AnimId::from_raw),
                    time: backstage_core::Time::from_flicks(flicks),
                    playing,
                }),
            (any::<u64>(), proptest::collection::vec(any::<u64>(), 0..4)).prop_map(|(comp, nodes)| {
                ToStage::Selection {
                    comp: backstage_core::CompId::from_raw(comp),
                    nodes: nodes.into_iter().map(backstage_core::NodeId::from_raw).collect(),
                }
            }),
            (
                1u32..240,
                any::<bool>(),
                0.0f32..1e4,
                any::<(bool, bool, bool)>(),
                proptest::sample::select(backstage_core::ViewMode::ALL.to_vec()),
                (0.0f32..1e4, 0.0f32..1e4, -1e4f32..1e4, -1e4f32..1e4, ".*", ".*"),
            )
                .prop_map(
                    |(
                        tps,
                        time_snap,
                        spatial_grid,
                        (spatial_snap, hide_keys, preview_light),
                        view,
                        (cell_w, cell_h, origin_x, origin_y, prefix, group),
                    )| {
                        ToStage::Prefs {
                            prefs: EditorPrefs {
                                time_grid: backstage_core::TimeGrid::new(tps),
                                time_snap,
                                spatial_grid,
                                spatial_snap,
                                hide_keys,
                                view,
                                preview_light,
                                level_grid: backstage_core::LevelGrid {
                                    cell_w,
                                    cell_h,
                                    origin_x,
                                    origin_y,
                                    prefix,
                                    group,
                                },
                            },
                        }
                    }
                ),
            proptest::sample::select(Tool::ALL.to_vec()).prop_map(ToStage::Tool),
            (-1e6f32..1e6, -1e6f32..1e6).prop_map(|(x, y)| ToStage::DoubleClick(PointerAt::new(x, y))),
            (-1e6f32..1e6, -1e6f32..1e6).prop_map(|(x, y)| ToStage::Menu(PointerAt::new(x, y))),
            proptest::option::of(any::<u64>())
                .prop_map(|id| { ToStage::Listen(id.map(|id| Heard::Sound(SoundId::from_raw(id)))) }),
            (any::<u64>(), any::<u32>(), 0u8..128).prop_map(|(id, instrument, note)| {
                let song = SoundId::from_raw(id);
                ToStage::Listen(Some(Heard::Note { song, instrument, note: Note(note) }))
            }),
            // Colours travel as files keep them: 8 bits a channel.
            (any::<([u8; 4], bool)>(), any::<[u8; 4]>(), any::<bool>(), 0.0f32..1e3).prop_map(
                |((fill, filled), stroke, outlined, width)| {
                    let color = |[r, g, b, a]: [u8; 4]| backstage_core::Color::rgba8(r, g, b, a);
                    ToStage::Paint(DrawPaint {
                        fill: color(fill),
                        filled,
                        stroke: color(stroke),
                        outlined,
                        width,
                    })
                }
            ),
            any::<u64>().prop_map(|id| ToStage::Zoom { id, zoom: Zoom::Fit }),
            proptest::collection::vec(any::<u64>(), 0..4)
                .prop_map(|modifiers| ToStage::ShareFrames { modifiers }),
            (any::<u64>(), any::<u32>()).prop_map(|(generation, slot)| ToStage::Release { generation, slot }),
            any::<u64>().prop_map(|adapter| ToStage::ShareD3d12 { adapter }),
            Just(ToStage::ShareIoSurface),
            (any::<u64>(), any::<(f32, f32)>(), 0.01f32..100.0)
                .prop_map(|(id, center, scale)| ToStage::Zoom { id, zoom: Zoom::At { center, scale } }),
            (proptest::option::of(any::<u64>()), proptest::collection::vec(".*", 0..4), any::<bool>())
                .prop_map(|(comp, tags, erase)| {
                    ToStage::Stamp(StampBrush {
                        comp: comp.map(backstage_core::CompId::from_raw),
                        tags,
                        erase,
                    })
                }),
        ]
    }

    fn any_pointer() -> impl Strategy<Value = PointerEvent> {
        let at = (-1e6f32..1e6, -1e6f32..1e6, any::<(bool, bool, bool)>()).prop_map(
            |(x, y, (shift, ctrl, alt))| PointerAt { x, y, modifiers: Modifiers { shift, ctrl, alt } },
        );
        prop_oneof![
            at.clone().prop_map(PointerEvent::Move),
            at.clone().prop_map(PointerEvent::Down),
            at.prop_map(PointerEvent::Up),
            Just(PointerEvent::Leave),
        ]
    }

    /// Entries whose text form must survive exactly: arbitrary floats and
    /// strings go through RON.
    fn any_entry() -> impl Strategy<Value = Entry> {
        prop_oneof![
            Just(Entry::Undo),
            Just(Entry::Redo),
            (-1e6f32..1e6, -1e6f32..1e6).prop_map(|(x, y)| Entry::Do(Command::SetRest {
                comp: ids::STAGE,
                node: ids::GROUND,
                rest: Props::at(x, y)
            })),
            ".*".prop_map(|name| Entry::Do(Command::RenameNode {
                comp: ids::STAGE,
                node: ids::GROUND,
                name
            })),
            proptest::collection::vec(".*", 0..4).prop_map(|tags| Entry::Do(Command::SetNodeTags {
                comp: ids::STAGE,
                node: ids::GROUND,
                tags
            })),
        ]
    }

    fn any_to_tools() -> impl Strategy<Value = ToTools> {
        prop_oneof![
            (any::<u32>(), any::<u32>(), ".*").prop_map(|(version, pid, adapter)| ToTools::Hello {
                version,
                pid,
                adapter
            }),
            (any::<u64>(), ".*", any::<u32>(), any::<u32>(), any::<u32>()).prop_map(
                |(generation, path, width, height, stride)| ToTools::Surface {
                    generation,
                    path,
                    width,
                    height,
                    stride
                }
            ),
            (any::<u64>(), any::<u32>(), any::<u64>())
                .prop_map(|(generation, slot, seq)| ToTools::FrameReady { generation, slot, seq }),
            (any::<(u64, u64)>(), any::<(u32, u32, u32, u32, u32)>()).prop_map(
                |((generation, modifier), (width, height, slots, offset, stride))| ToTools::Shared {
                    generation,
                    width,
                    height,
                    slots,
                    modifier,
                    offset,
                    stride,
                }
            ),
            (any::<u64>(), any::<(u32, u32)>(), proptest::collection::vec(any::<u64>(), 0..5)).prop_map(
                |(generation, (width, height), handles)| ToTools::SharedD3d12 {
                    generation,
                    width,
                    height,
                    handles,
                }
            ),
            (any::<u64>(), any::<(u32, u32, u32)>()).prop_map(|(generation, (width, height, slots))| {
                ToTools::SharedIoSurface { generation, width, height, slots }
            }),
            ".*".prop_map(ToTools::Log),
            Just(ToTools::Heartbeat),
            (any::<u64>(), any::<u64>()).prop_map(|(seq, hash)| ToTools::Loaded { seq, hash }),
            (any::<u64>(), proptest::option::of(any::<u64>()), any_entry())
                .prop_map(|(seq, request, entry)| ToTools::Committed { seq, request, entry }),
            (any::<u64>(), ".*").prop_map(|(request, reason)| ToTools::Rejected { request, reason }),
            (
                any::<u64>(),
                proptest::collection::vec(any::<u64>(), 0..4),
                prop_oneof![Just(PickMode::Replace), Just(PickMode::Add), Just(PickMode::Toggle)]
            )
                .prop_map(|(comp, nodes, mode)| ToTools::Picked {
                    comp: backstage_core::CompId::from_raw(comp),
                    nodes: nodes.into_iter().map(NodeId::from_raw).collect(),
                    mode,
                }),
            any::<(u64, u64)>().prop_map(|(comp, node)| ToTools::Enter {
                comp: backstage_core::CompId::from_raw(comp),
                node: NodeId::from_raw(node),
            }),
            (any::<u64>(), -1e6f32..1e6, -1e6f32..1e6).prop_map(|(comp, x, y)| ToTools::AddText {
                comp: backstage_core::CompId::from_raw(comp),
                x,
                y,
            }),
            any::<(u64, u64)>().prop_map(|(comp, node)| ToTools::EditText {
                comp: backstage_core::CompId::from_raw(comp),
                node: NodeId::from_raw(node),
            }),
            (any::<u64>(), -1e6f32..1e6, -1e6f32..1e6, any::<Option<u64>>()).prop_map(
                |(comp, x, y, instance)| ToTools::Menu {
                    comp: backstage_core::CompId::from_raw(comp),
                    x,
                    y,
                    instance: instance.map(NodeId::from_raw),
                }
            ),
            (-1e6f32..1e6, -1e6f32..1e6, 0.0f32..100.0, any::<u64>())
                .prop_map(|(x, y, scale, zoom)| ToTools::Framing { origin: (x, y), scale, zoom }),
            prop_oneof![
                Just(CursorKind::Default),
                Just(CursorKind::Pointer),
                Just(CursorKind::Move),
                Just(CursorKind::ResizeNs),
                Just(CursorKind::ResizeEw),
                Just(CursorKind::ResizeNwse),
                Just(CursorKind::ResizeNesw),
                Just(CursorKind::Rotate),
                Just(CursorKind::Crosshair),
                Just(CursorKind::Text),
            ]
            .prop_map(ToTools::Cursor),
        ]
    }

    proptest! {
        #[test]
        fn to_stage_round_trips(msg in any_to_stage()) {
            prop_assert_eq!(round_trip(&msg), msg);
        }

        #[test]
        fn to_tools_round_trips(msg in any_to_tools()) {
            prop_assert_eq!(round_trip(&msg), msg);
        }

        /// The tools process parses whatever the stage sends; garbage must
        /// produce an error, never a panic.
        #[test]
        fn garbage_never_panics(bytes in proptest::collection::vec(any::<u8>(), 0..256)) {
            let mut r = bytes.as_slice();
            let _ = read_message::<ToTools>(&mut r);
            let mut r = bytes.as_slice();
            let _ = read_message::<ToStage>(&mut r);
        }
    }

    /// Why document data goes as RON text: core types skip default fields
    /// when serializing, and postcard can't tell a field was skipped.
    #[test]
    fn core_types_do_not_survive_postcard() {
        let key = backstage_core::Key::new(
            backstage_core::Time::ZERO,
            backstage_core::Value::Number(1.0),
            backstage_core::Ease::Linear,
        );
        let bytes = postcard::to_stdvec(&key).unwrap();
        assert!(postcard::from_bytes::<backstage_core::Key>(&bytes).is_err());

        let entry = Entry::Do(Command::SetKey {
            comp: ids::BALL,
            anim: ids::BALL_BOUNCE,
            node: ids::BALL_BODY,
            property: backstage_core::Property::Y,
            key,
        });
        let msg = ToStage::Submit { request: 1, entry };
        assert_eq!(round_trip(&msg), msg);
    }

    #[test]
    fn picks_replace_add_and_toggle_with_the_last_picked_primary() {
        use ids::{EYES, FREE_BALL, GROUND};
        let current = [GROUND, EYES];
        assert_eq!(PickMode::Replace.apply(&current, &[FREE_BALL]), [FREE_BALL]);
        assert_eq!(PickMode::Replace.apply(&current, &[]), []);
        assert_eq!(
            PickMode::Add.apply(&current, &[FREE_BALL, GROUND]),
            [GROUND, EYES, FREE_BALL],
            "no duplicates"
        );
        assert_eq!(PickMode::Add.apply(&current, &[]), current);
        assert_eq!(PickMode::Toggle.apply(&current, &[GROUND]), [EYES], "selected: out");
        assert_eq!(
            PickMode::Toggle.apply(&current, &[FREE_BALL]),
            [GROUND, EYES, FREE_BALL],
            "new: in, primary"
        );
        assert_eq!(PickMode::Toggle.apply(&[], &[GROUND, GROUND]), [], "twice: in and out again");
    }

    #[test]
    fn snapshots_carry_the_whole_project() {
        let project = sample::bounce();
        let mut files = AssetFiles::new();
        files.insert(AssetId::from_raw(3), &b"font bytes"[..]);
        files.insert(AssetId::from_raw(1), Vec::new());
        let msg = ToStage::Load {
            base: Snapshot::of(&project).unwrap(),
            assets: AssetBytes::of(&files),
            log: vec![Entry::Undo],
        };
        let ToStage::Load { base, assets, log } = round_trip(&msg) else { panic!() };
        assert_eq!(base.project().unwrap(), project);
        assert_eq!(assets.files(), files);
        assert_eq!(log, vec![Entry::Undo]);

        let broken = Snapshot { files: vec![] };
        assert!(broken.project().is_err());
    }

    #[test]
    fn oversized_messages_are_not_sent() {
        let mut buf = Vec::new();
        let err = write_message(&mut buf, &ToTools::Log("x".repeat(MAX_MESSAGE_LEN as usize))).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert!(buf.is_empty());
    }

    #[test]
    fn eof_between_messages_is_unexpected_eof() {
        let mut r: &[u8] = &[];
        assert_eq!(read_message::<ToStage>(&mut r).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn oversized_length_is_rejected_without_allocating() {
        let mut bytes = (MAX_MESSAGE_LEN + 1).to_le_bytes().to_vec();
        bytes.extend([0; 16]);
        let err = read_message::<ToTools>(&mut bytes.as_slice()).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn truncated_message_is_an_error() {
        let mut buf = Vec::new();
        write_message(&mut buf, &ToTools::Log("hello".into())).unwrap();
        buf.pop();
        assert!(read_message::<ToTools>(&mut buf.as_slice()).is_err());
    }

    /// Wire-format regression check: any change here means old and new
    /// processes can't talk. Update the snapshot only together with a
    /// `PROTOCOL_VERSION` bump.
    #[test]
    fn wire_format_snapshot() {
        fn hex<T: Serialize>(msg: &T) -> String {
            postcard::to_stdvec(msg).unwrap().iter().map(|b| format!("{b:02x}")).collect()
        }
        let mut out = format!("PROTOCOL_VERSION = {PROTOCOL_VERSION}\n");
        for msg in [
            ToStage::Hello { version: PROTOCOL_VERSION },
            ToStage::Resize { width: 1920, height: 1080, scale: 1.25 },
            ToStage::Pointer(PointerEvent::Move(PointerAt::new(10.5, 20.0))),
            ToStage::Pointer(PointerEvent::Down(PointerAt {
                x: 1.0,
                y: 2.0,
                modifiers: Modifiers { shift: true, ctrl: false, alt: true },
            })),
            ToStage::Pointer(PointerEvent::Up(PointerAt::new(3.0, 4.0))),
            ToStage::Pointer(PointerEvent::Leave),
            ToStage::CancelGesture,
            ToStage::Shutdown,
            ToStage::Load {
                base: Snapshot { files: vec![("project.ron".into(), "()".into())] },
                assets: AssetBytes { files: vec![(5, vec![0xab, 0xcd])] },
                log: vec![Entry::Undo, Entry::Redo],
            },
            ToStage::Submit { request: 7, entry: Entry::Undo },
            ToStage::Transport {
                composition: Some(ids::BALL),
                animation: Some(ids::STAGE_MAIN),
                time: backstage_core::Time::from_ratio(1, 2),
                playing: true,
            },
            ToStage::Selection { comp: ids::STAGE, nodes: vec![ids::GROUND, ids::EYES] },
            ToStage::PutAssets(AssetBytes { files: vec![(6, vec![0xef])] }),
            ToStage::Prefs {
                prefs: EditorPrefs {
                    spatial_snap: true,
                    hide_keys: true,
                    view: backstage_core::ViewMode::Normals,
                    preview_light: true,
                    ..Default::default()
                },
            },
            ToStage::Transport {
                composition: None,
                animation: None,
                time: backstage_core::Time::ZERO,
                playing: false,
            },
            ToStage::Tool(Tool::Select),
            ToStage::Tool(Tool::Light),
            ToStage::Tool(Tool::Points),
            ToStage::Points(PointsAction::Add),
            ToStage::Points(PointsAction::Delete),
            ToStage::Points(PointsAction::Corner),
            ToStage::Points(PointsAction::Smooth),
            ToStage::Points(PointsAction::Nudge(1.0, -10.0)),
            ToStage::Zoom { id: 1, zoom: Zoom::Fit },
            ToStage::Tool(Tool::Rectangle),
            ToStage::Tool(Tool::Ellipse),
            ToStage::Tool(Tool::Line),
            ToStage::Tool(Tool::Pen),
            ToStage::Tool(Tool::Bucket),
            ToStage::Tool(Tool::Text),
            ToStage::Tool(Tool::Grid),
            ToStage::Stamp(StampBrush::default()),
            ToStage::Stamp(StampBrush {
                comp: Some(ids::BALL),
                tags: vec!["solid".into(), "tile".into()],
                erase: true,
            }),
            ToStage::Pen(PenAction::Finish),
            ToStage::Pen(PenAction::Close),
            ToStage::Pen(PenAction::RemoveLast),
            ToStage::Paint(DrawPaint::default()),
            ToStage::Paint(DrawPaint { filled: false, outlined: false, width: 2.5, ..Default::default() }),
            ToStage::Zoom { id: 300, zoom: Zoom::At { center: (275.0, 200.5), scale: 8.0 } },
            ToStage::DoubleClick(PointerAt::new(12.0, 34.5)),
            ToStage::DrawMode(DrawMode::Merge),
            ToStage::DrawMode(DrawMode::Separate),
            ToStage::Sync(9),
            ToStage::Menu(PointerAt::new(12.0, 34.5)),
            ToStage::Listen(Some(Heard::Sound(SoundId::from_raw(7)))),
            ToStage::Listen(Some(Heard::Note { song: SoundId::from_raw(7), instrument: 1, note: Note(60) })),
            ToStage::Listen(None),
            ToStage::ShareFrames { modifiers: vec![0, 0x0200_0000_0080_1603] },
            ToStage::Release { generation: 2, slot: 1 },
            ToStage::ShareD3d12 { adapter: 0x1_2345 },
            ToStage::ShareIoSurface,
        ] {
            out += &format!("{msg:?} => {}\n", hex(&msg));
        }
        for msg in [
            ToTools::Hello { version: PROTOCOL_VERSION, pid: 4242, adapter: "gpu".into() },
            ToTools::Surface { generation: 2, path: "/run/x".into(), width: 640, height: 480, stride: 2560 },
            ToTools::FrameReady { generation: 2, slot: 1, seq: 300 },
            ToTools::Log("hi".into()),
            ToTools::Heartbeat,
            ToTools::Loaded { seq: 3, hash: 0xfeed },
            ToTools::Committed { seq: 4, request: Some(7), entry: Entry::Undo },
            ToTools::Committed { seq: 5, request: None, entry: Entry::Redo },
            ToTools::Rejected { request: 8, reason: "no".into() },
            ToTools::Picked { comp: ids::STAGE, nodes: vec![ids::GROUND], mode: PickMode::Replace },
            ToTools::Picked { comp: ids::STAGE, nodes: vec![], mode: PickMode::Add },
            ToTools::Picked { comp: ids::BALL, nodes: vec![ids::BALL_BODY], mode: PickMode::Toggle },
            ToTools::Framing { origin: (24.0, 31.5), scale: 0.88, zoom: 300 },
            ToTools::Cursor(CursorKind::Default),
            ToTools::Cursor(CursorKind::ResizeNwse),
            ToTools::Cursor(CursorKind::Rotate),
            ToTools::Cursor(CursorKind::Crosshair),
            ToTools::Cursor(CursorKind::Text),
            ToTools::Points(PointsState {
                shape: true,
                selected: 2,
                add: true,
                delete: true,
                corner: false,
                smooth: true,
            }),
            ToTools::Pen(PenState { points: 3, drawable: true }),
            ToTools::Enter { comp: ids::STAGE, node: ids::FREE_BALL },
            ToTools::AddText { comp: ids::STAGE, x: 12.0, y: 34.5 },
            ToTools::EditText { comp: ids::STAGE, node: ids::FREE_BALL },
            ToTools::Notice("hi".into()),
            ToTools::Listening(Some(SoundId::from_raw(7))),
            ToTools::Listening(None),
            ToTools::Synced(9),
            ToTools::Menu { comp: ids::STAGE, x: 12.0, y: 34.5, instance: Some(ids::FREE_BALL) },
            ToTools::Shared {
                generation: 3,
                width: 640,
                height: 480,
                slots: 4,
                modifier: 0x0200_0000_0080_1603,
                offset: 0,
                stride: 2560,
            },
            ToTools::SharedD3d12 { generation: 3, width: 640, height: 480, handles: vec![0x1a4, 0x1a8] },
            ToTools::SharedIoSurface { generation: 3, width: 640, height: 480, slots: 4 },
        ] {
            out += &format!("{msg:?} => {}\n", hex(&msg));
        }
        insta::assert_snapshot!(out);
    }
}

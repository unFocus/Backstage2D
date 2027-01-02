//! The editor window: panels around a live stage section.

use crate::actions;
use crate::animation_menu::AnimationAsk;
use crate::arrange::{self, Arrange, Clipboard};
use crate::build_view::{self, BuildStrip, Report};
use crate::clocks;
use crate::code_editor::{self, CodeEditor, Target};
use crate::code_files::{CodeId, CodeWatch};
use crate::context_menu::{self, Do};
use crate::delete_key::DeleteKey;
use crate::fonts;
use crate::game_build::{self, BuildEvent, BuildFailure, BuiltGame, GameBuilds, Purpose};
use crate::game_publish::Destination;
use crate::health::{AfterExit, StageHealth};
use crate::import;
use crate::imports::{self, Imports, ImportsModel, ImportsMsg};
use crate::keys::{self, KeyEdit, PickedKeys};
use crate::layers::{self, LayersModel, LayersOutput};
use crate::library::{self, Dragged, Library, LibraryModel, LibraryMsg, LibraryOutput};
use crate::open_document::{Handover, OpenDocument};
use crate::path;
use crate::pen;
use crate::play::{Player, PlayerEvent};
use crate::preferences::{DesktopEnv, Preferences, PreferencesDialog, ResolvedMenuPrefs};
use crate::project_code::same_folder;
use crate::properties::{self, Properties, PropertiesModel, PropertiesMsg, PropertiesOutput};
use crate::recovery::{self, Candidate, Recovery};
use crate::scenes;
use crate::selection::{self, Deletes, SelectionSync};
use crate::smoke::{self, FieldInput, MenuBarStep, SmokeStep, SmokeTest};
use crate::song_editor::{Playing, SongEditor, SongModel, SongMsg, SongOutput};
use crate::songs::{self, SongEdit};
use crate::sounds;
use crate::stage_view::StageView;
use crate::starter::{self, Engine};
use crate::supervisor::{Frame, StageEvent, Supervisor};
use crate::text;
use crate::timeline::{
    Playhead, Timeline, TimelineModel, TimelineMsg, TimelineOutput, layers_only, pick_animation, unanimated,
};
use crate::tool_options::{
    self, CurrentPaint, PaintChange, ToolOptions, ToolOptionsModel, ToolOptionsOutput,
};
use crate::tools::{self, ToolState, ToolStrip, ToolStripMsg, ToolStripOutput};
use crate::tree;
use crate::trust::Trust;
use crate::ui_driver::UiDriver;
use crate::update;
use crate::view_bar::{ViewBar, ViewBarModel, ViewBarOutput};
use crate::web_publish;
use crate::welcome::{self, Ask, Start, Welcome, WelcomeModel};
use crate::working_copy::{self, CommitError, PutError, SaveToError, WorkingCopy};
use crate::zoom::{self, Framing, PanAction, PanBy, PanInput, Panning, TouchPress, ZoomBy, ZoomState};
use backstage_core::{
    AnimId, Animation, AssetFiles, AssetId, ClockId, CompId, EditorPrefs, LevelGrid, MaterialId, NodeId,
    NodeKind, Project, SoundId, StateId, Time, TimeGrid, Vec2, ViewMode,
};
use backstage_edit::{self as edit, At, Combine, CompositionError, DrawMode, Entry};
use backstage_protocol::{
    CursorKind, Heard, Modifiers, PenAction, PenState, PickMode, PointerAt, PointerEvent, PointsAction,
    PointsState, StampBrush, ToStage, Tool,
};
use gtk::{gdk, gio, glib, prelude::*};
use relm4::actions::{AccelsPlus, ActionName, RelmAction};
use relm4::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Trusts the project in `dir` without asking, unless files above its folder
/// would have a say in its build: the user hasn't been asked about those, so
/// Play will.
fn trust_unasked(trust: &Trust, dir: &Path) -> std::io::Result<()> {
    let above = game_build::settings_above(dir)?;
    if let Some(file) = &above {
        eprintln!("Play will ask before building {}: {} applies to it", dir.display(), file.display());
    }
    trust.set(dir, above.is_none())
}

/// After a save from `from` to `dir`: a new folder is trusted as the old one
/// was, since the code in it is the old one's. That also drops a yes that was
/// about another project, gone since from that folder.
fn carry_trust(from: Option<&Path>, dir: &Path) {
    if from.is_some_and(|from| same_folder(from, dir)) {
        return;
    }
    let carried = Trust::open().and_then(|trust| match from {
        Some(from) if trust.is_trusted(from) => trust_unasked(&trust, dir),
        _ => trust.set(dir, false),
    });
    if let Err(e) = carried {
        eprintln!("trusted projects: {e}");
    }
}

/// The stage status line's frame rate. A paused stage with nothing changing
/// draws no frames at all, which is idle, not stuck (a hang shows up as a
/// missed heartbeat instead).
fn frame_rate(fps: u32) -> String {
    if fps == 0 { "idle".into() } else { format!("{fps} fps") }
}

/// The GTK (CSS) cursor name for what the stage asks for. There's no
/// standard rotate cursor; the crosshair stands in.
fn cursor_name(cursor: CursorKind) -> &'static str {
    match cursor {
        CursorKind::Default => "default",
        CursorKind::Pointer => "pointer",
        CursorKind::Move => "move",
        CursorKind::ResizeNs => "ns-resize",
        CursorKind::ResizeEw => "ew-resize",
        CursorKind::ResizeNwse => "nwse-resize",
        CursorKind::ResizeNesw => "nesw-resize",
        CursorKind::Rotate | CursorKind::Crosshair => "crosshair",
        CursorKind::Text => "text",
    }
}

/// A pointer event's position and modifiers, for the stage.
fn pointer_at(state: gdk::ModifierType, x: f64, y: f64) -> PointerAt {
    #[cfg(target_os = "macos")]
    let ctrl = state.contains(gdk::ModifierType::META_MASK);
    #[cfg(not(target_os = "macos"))]
    let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
    let modifiers = Modifiers {
        shift: state.contains(gdk::ModifierType::SHIFT_MASK),
        ctrl,
        alt: state.contains(gdk::ModifierType::ALT_MASK),
    };
    PointerAt { x: x as f32, y: y as f32, modifiers }
}

/// Under the UI driver, the smoke test saves screenshots in this directory.
pub const SHOTS_ENV: &str = "BACKSTAGE_UI_SHOTS";

/// Project directory to open at startup, unless the command line names
/// one; with neither, none opens.
pub const PROJECT_ENV: &str = "BACKSTAGE_PROJECT";

/// Formats a primary-modifier shortcut label (`⌘K` / `⇧⌘K` on macOS,
/// `Ctrl+K` / `Ctrl+Shift+K` elsewhere).
pub(crate) fn primary_shortcut(shift: bool, key: &str) -> String {
    primary_shortcut_for(shift, key, cfg!(target_os = "macos"))
}

fn primary_shortcut_for(shift: bool, key: &str, macos: bool) -> String {
    match (macos, shift) {
        (true, false) => format!("⌘{key}"),
        (true, true) => format!("⇧⌘{key}"),
        (false, false) => format!("Ctrl+{key}"),
        (false, true) => format!("Ctrl+Shift+{key}"),
    }
}

/// Formats a GTK 4 accelerator trigger (`<Meta>...` on macOS, `<Control>...`
/// elsewhere). GTK 4 maps `<Primary>` to `<Control>` everywhere, not `⌘`.
pub(crate) fn primary_accel(shift: bool, key: &str) -> String {
    primary_accel_for(shift, key, cfg!(target_os = "macos"))
}

fn primary_accel_for(shift: bool, key: &str, macos: bool) -> String {
    match (macos, shift) {
        (true, false) => format!("<Meta>{key}"),
        (true, true) => format!("<Meta><Shift>{key}"),
        (false, false) => format!("<Control>{key}"),
        (false, true) => format!("<Control><Shift>{key}"),
    }
}

fn new_build_label(build: &update::Build) -> String {
    format!("Backstage2D {} is ready", build.version)
}

fn look_for_new_build(sender: &ComponentSender<App>) {
    let s = sender.clone();
    update::check(move |build| s.input(AppMsg::NewBuild(build)));
}

/// What the editor starts with.
pub struct Startup {
    /// Path to the `backstage_stage` binary.
    pub stage_binary: PathBuf,
    /// Path to the `backstage_player` binary, which Play runs.
    pub player_binary: PathBuf,
    /// The project to open; `None` shows the welcome screen.
    pub project: Option<PathBuf>,
}

relm4::new_action_group!(AppActions, "app");
relm4::new_stateless_action!(PreferencesAction, AppActions, "preferences");
relm4::new_stateless_action!(QuitAction, AppActions, "quit");

relm4::new_action_group!(WinActions, "win");
relm4::new_stateless_action!(NewAction, WinActions, "new");
relm4::new_stateless_action!(OpenAction, WinActions, "open");
relm4::new_stateless_action!(ImportAction, WinActions, "import");
relm4::new_stateless_action!(SaveAction, WinActions, "save");
relm4::new_stateless_action!(SaveAsAction, WinActions, "save-as");
relm4::new_stateless_action!(PlayAction, WinActions, "play");
relm4::new_stateless_action!(AddGameCodeAction, WinActions, "add-game-code");
relm4::new_stateless_action!(PublishAction, WinActions, "publish");
relm4::new_stateless_action!(PublishWebAction, WinActions, "publish-web");
relm4::new_stateless_action!(CloseAction, WinActions, "close");
relm4::new_stateless_action!(ToggleGridSnapAction, WinActions, "toggle-grid-snap");
relm4::new_stateless_action!(NextViewAction, WinActions, "next-view");
relm4::new_stateless_action!(TogglePreviewLightAction, WinActions, "toggle-preview-light");
relm4::new_stateless_action!(ZoomInAction, WinActions, "zoom-in");
relm4::new_stateless_action!(ZoomOutAction, WinActions, "zoom-out");
relm4::new_stateless_action!(ZoomActualAction, WinActions, "zoom-actual");
relm4::new_stateless_action!(ZoomFitAction, WinActions, "zoom-fit");
relm4::new_stateless_action!(UndoAction, WinActions, "undo");
relm4::new_stateless_action!(RedoAction, WinActions, "redo");
relm4::new_stateless_action!(CarveAction, WinActions, "carve");
relm4::new_stateless_action!(CutOutAction, WinActions, "cut-out");
relm4::new_stateless_action!(UnionAction, WinActions, "union");
relm4::new_stateless_action!(SubtractAction, WinActions, "subtract");
relm4::new_stateless_action!(IntersectAction, WinActions, "intersect");
relm4::new_stateless_action!(FullscreenAction, WinActions, "fullscreen");

/// The action that gives the stage the focus. In no menu: a panel's fields
/// activate it when Enter or Escape leaves them.
pub const FOCUS_STAGE: &str = "win.focus-stage";

/// What to do once unsaved changes are dealt with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Then {
    New,
    Open,
    /// Open the built-in sample, untitled.
    Sample,
    /// Close the project, leaving the window open with no project.
    Close,
    /// Close the window and quit.
    Quit,
    /// Give the project, now saved, game code.
    AddGameCode,
}

/// Controls inside the window's CSD `HeaderBar`, when one is attached.
struct HeaderControls {
    bar: gtk::HeaderBar,
    hamburger: gtk::MenuButton,
    undo: gtk::Button,
    redo: gtk::Button,
    restart: gtk::Button,
    kill: gtk::Button,
}

pub struct App {
    window: gtk::ApplicationWindow,
    /// Editor-wide user preferences (`preferences.ron`).
    prefs: Preferences,
    desktop: DesktopEnv,
    /// Whether the window started without a custom CSD `HeaderBar` (so
    /// Windows/macOS draw a native OS title bar).
    started_native_titlebar: bool,
    header_controls: Option<HeaderControls>,
    popover_menubar: gtk::PopoverMenuBar,
    prefs_dialog: Option<PreferencesDialog>,
    /// A newer build that's out, which the stage section says.
    new_build: Option<update::Build>,
    /// Says so over the stage.
    new_build_button: gtk::Button,
    /// Set once the window may really close; its close request asks first.
    may_close: Rc<Cell<bool>>,
    supervisor: Supervisor,
    /// Whether the first shared frame was fine (`frames::check`).
    checked_sharing: bool,
    /// The player Play runs the project in.
    player: Player,
    /// The build of the project's game code that Play is waiting for.
    builds: GameBuilds,
    /// What the running build is for, if it's Publish: Play otherwise.
    publishing: Option<Publishing>,
    /// The project's code files, as the Library lists them.
    code: CodeWatch,
    /// The project the user chose to open single files of, without trusting
    /// it, until the editor quits.
    opened_alone: Option<PathBuf>,
    /// What it's doing, over the stage.
    build_strip: BuildStrip,
    /// Over the stage while no project is open.
    welcome: Welcome,
    /// The window with the last build's errors, until the next one starts.
    /// The user may have closed it.
    build_report: Option<gtk::Window>,
    /// The open project, and whether the stage can take edits to it.
    document: OpenDocument,
    stage_view: StageView,
    health: StageHealth,
    smoke: Option<SmokeTest>,
    /// A smoke step that clicks on the stage, waiting for the framing that
    /// answers the last zoom.
    smoke_waiting: Option<SmokeStep>,
    /// Real input for the smoke test, when run under `backstage_uidriver`.
    ui_driver: Option<UiDriver>,
    /// Smoke screenshots go here (`BACKSTAGE_UI_SHOTS`), numbered.
    shots: Option<(PathBuf, u32)>,
    /// The primary button is held on the stage section: a drag there may be
    /// in progress, which Escape cancels.
    stage_held: bool,
    /// What of the stage the section shows: the editor's, which the stage
    /// mirrors (ADR 0005).
    zoom: ZoomState,
    /// The lighting toggle and the zoom, at the stage's bottom right.
    view_bar: Controller<ViewBar>,
    /// What the view bar was last told.
    view_shown: ViewBarModel,
    /// Where the pointer is over the stage section, in logical pixels: what
    /// the wheel zooms at.
    pointer: Option<Vec2>,
    /// Space is held over the stage: a press pans.
    space: bool,
    /// Who's panning the stage by a drag, if anyone.
    panning: Panning,
    /// The primary press, a finger's held back until it's not a pinch.
    press: TouchPress,
    /// The cursor the stage asked for, shown unless panning.
    cursor: CursorKind,
    timeline: Controller<Timeline>,
    /// The open song's editor, in the timeline's place, and that song. While
    /// one is open, the stage goes on showing the edited composition.
    song_editor: Controller<SongEditor>,
    song: Option<SoundId>,
    /// The timeline, or the song editor.
    bottom: gtk::Stack,
    /// Where the timeline goes instead, in the left column, while it has only
    /// layers to show.
    layers_slot: gtk::Box,
    /// The edited composition, once it has shown its timeline: that stays
    /// until another is edited.
    animating: Option<CompId>,
    /// The composition the timeline was last placed for.
    placed_for: Option<CompId>,
    /// Another composition changed the room the stage has: it's fitted again
    /// once the stage has its new size.
    refit: bool,
    /// Whether the song editor is what `bottom` shows.
    song_shown: bool,
    /// The paned they're the bottom of, whether it had its first position, and
    /// where it was before the song.
    main_paned: Option<gtk::Paned>,
    paned_placed: Rc<Cell<bool>>,
    paned_before: Option<i32>,
    /// Something in the song is held, to drag: Escape puts it back.
    song_held: bool,
    /// The sound the stage plays for Listen.
    heard: Option<SoundId>,
    /// The edited composition's animation and clock; the stage mirrors it.
    playhead: Playhead,
    properties: Controller<Properties>,
    /// The tool strip at the stage's left edge.
    tool_strip: Controller<ToolStrip>,
    tool_options: Controller<ToolOptions>,
    /// The points selected on the stage (DE-4), as it last said.
    points: PointsState,
    /// The path being drawn on the stage (DE-2), as it last said.
    pen: PenState,
    /// New, Open, Close, or Quit, waiting for that path to be finished.
    leaving: pen::Leaving<Then>,
    /// The tool: the editor's, which the stage mirrors (ADR 0005).
    tools: ToolState,
    /// What the drawing tools paint new shapes with.
    paint: CurrentPaint,
    /// What a drawn shape does to those it's over (DE-7).
    draw_mode: DrawMode,
    /// What the user chose for the Grid Paint tool to stamp or erase.
    stamp: StampBrush,
    /// What it stamps in the edited composition, which the stage mirrors:
    /// `stamp`, unless that can't go there.
    stamp_shown: StampBrush,
    /// Presses with the Grid Paint tool, until a field of its bar that they
    /// left has been heard from.
    grid_presses: Vec<(PointerEvent, bool)>,
    /// The selected nodes of the edited composition, in order, the last
    /// one primary. The editor owns it; the stage mirrors it (ADR 0005).
    selection: Vec<NodeId>,
    selection_sync: SelectionSync,
    /// A request that adds nodes to a composition (an import, a paste), and
    /// those nodes: selected when the stage commits it.
    pending_select: Option<(u64, CompId, Vec<NodeId>)>,
    /// The request adding a text whose words are to be typed over then.
    pending_words: Option<u64>,
    /// The last text the Text tool added, and the stage's presses: a
    /// double-click adds one, not two.
    added_text: Option<NodeId>,
    presses: text::Presses,
    /// How the next new text looks: as the last one whose look was edited.
    text_style: Option<text::TextStyle>,
    /// The keys picked on the timeline.
    picked_keys: PickedKeys,
    /// Where they'll be once the stage commits this request, which moves them.
    pending_keys: Option<(u64, PickedKeys)>,
    /// An animation being added to a composition, shown when the stage
    /// commits it.
    pending_animation: Option<(u64, CompId, AnimId)>,
    /// A new composition to edit once this request commits.
    pending_enter: Option<(u64, LibraryOutput)>,
    /// They're held, to drag: Escape puts them back.
    keys_held: bool,
    clipboard: Clipboard,
    /// The number of the last `Sync` sent, and whether the stage has yet to
    /// answer it: it may still report an edit or a pick.
    sync: u64,
    syncing: bool,
    /// What was asked for since then that acts on the document or the
    /// selection (`waits`). It waits for them: two quick presses of
    /// Duplicate make a copy of the copy.
    waiting: VecDeque<Waiting>,
    /// `update` is running what waited, not something new.
    replaying: bool,
    /// Saving, closing, playing, and publishing (`commits_first`), asked for
    /// while the stage had yet to answer an edit.
    settled: VecDeque<AppMsg>,
    /// `update` is running one of those: what was being typed is committed.
    settling: bool,
    /// What arrives now is from the field that one of those had commit.
    committing: bool,
    /// The edits that field made, until the stage has answered. One that
    /// starts again gets them again.
    typed: Vec<Entry>,
    /// There's no stage that takes edits, and none on its way.
    stage_over: bool,
    /// The last thing asked for was a right-click menu: it may open.
    menu_wanted: bool,
    menu: Option<context_menu::Shown>,
    library: Controller<Library>,
    /// The material picked in the Library, shown in Properties until any
    /// pick (on the stage, in the outliner, Escape, or another Library
    /// row), or until the edited composition or the document changes.
    inspected: Option<library::Item>,
    /// The weights the document's fonts can draw, once read from their files.
    font_weights: RefCell<HashMap<AssetId, Option<(f32, f32)>>>,
    imports: Controller<Imports>,
    /// Expanded tree nodes: editor session state, for the timeline's
    /// outliner and its keys.
    expanded: BTreeSet<NodeId>,
    /// The breadcrumb: the edited composition, entered from the root.
    /// Session state; `[root]` when a document opens.
    path: Vec<CompId>,
    /// The breadcrumb's buttons, over the stage's top-left corner.
    crumbs: gtk::Box,
    input: relm4::Sender<AppMsg>,
    status: String,
    banner: Option<String>,
    frames_this_second: u32,
    fps: u32,
}

/// A game to publish once its program is built.
struct Publishing {
    to: Destination,
    /// The project as it was when Publish was pressed.
    movie: Vec<u8>,
}

/// What the user asks for when they want a build for `purpose`.
fn asked_for(purpose: Purpose) -> AppMsg {
    match purpose {
        Purpose::Play => AppMsg::Play,
        Purpose::Publish => AppMsg::Publish,
    }
}

#[derive(Debug)]
pub enum AppMsg {
    Stage {
        session: u64,
        event: StageEvent,
    },
    StageResized {
        width: u32,
        height: u32,
        scale: f64,
    },
    Pointer(PointerEvent),
    /// The primary button, or a finger, pressed on the stage, moved while
    /// down, or released. `touch`: a finger's press.
    Press(PointerEvent, bool),
    /// What a press with the Grid Paint tool waited for is done.
    PressSettled,
    /// Two fingers began to pinch: a finger's press isn't one.
    PinchBegin,
    /// The wheel or two fingers over the stage: pan, or zoom with Ctrl.
    Scroll {
        dx: f32,
        dy: f32,
        /// Wheel notches, not a touchpad's pixels.
        notches: bool,
        modifiers: Modifiers,
    },
    /// The middle button on the stage, which pans it.
    Middle(PointerEvent),
    /// Space went down or up, over the stage.
    Space(bool),
    /// Zoom or pan the stage.
    Zoom(ZoomBy),
    /// Ctrl+0: fit the stage, or the composition's art.
    ZoomFit,
    /// User asked for a restart: forgives earlier crashes.
    RestartStage,
    /// Automatic restart after a crash.
    AutoRestartStage,
    KillStage,
    Tick,
    /// Keyboard focus moved: the menus' Undo and Redo may now mean a text
    /// field's (`App::sync_edit_actions`, run after every message).
    FocusMoved,
    Undo,
    Redo,
    /// A composition was dropped at this point of the stage section.
    Drop(CompId, Vec2),
    /// Put an instance of `placed` in composition `into`, at `to` in its
    /// space.
    Place {
        placed: CompId,
        into: CompId,
        to: Vec2,
    },
    /// Ctrl+': snap to the spatial grid (and show it), or stop.
    ToggleGridSnap,
    /// Ctrl+L: the stage's next view of a lit project (DE-51).
    NextView,
    /// Ctrl+Shift+L: the preview light on or off (DE-50).
    TogglePreviewLight,
    /// The view bar's light button, on or off.
    PreviewLight(bool),
    /// V, L, or the tool strip: what a press on the stage does.
    SetTool(Tool),
    /// A button or key of the Points tool.
    Points(PointsAction),
    /// A button of the Pen tool.
    Pen(PenAction),
    /// Carve the selected lines into the filled shape selected with them.
    Carve,
    /// Cut the selected shapes out of what's under them, or combine them.
    Combine(Combine),
    /// Cut, copy, paste, duplicate, select all, or restack.
    Arrange(Arrange),
    /// Ease or delete the keys picked on the timeline.
    Keys(KeyEdit),
    /// Delete or Backspace on the stage; `repeat` if it's held down, `cut`
    /// with Shift.
    Delete {
        repeat: bool,
        cut: bool,
    },
    /// The fill or stroke new shapes get, from the tool's bar.
    Paint(PaintChange),
    DrawMode(DrawMode),
    /// The Grid Paint tool's brush, from its tool options bar.
    Stamp(StampBrush),
    /// The level grid settings, from the Grid Paint tool options bar.
    LevelGrid(LevelGrid),
    /// The primary button was clicked twice on the stage.
    DoubleClick(PointerAt),
    /// Put the cursor in the words of this text, if it's the selection.
    EditWords(CompId, NodeId),
    /// The secondary button on the stage: its menu (EP-25).
    RightClick(PointerAt),
    /// Picked from a right-click menu.
    Menu(Do),
    /// Arrow keys: move the selection by this many stage pixels.
    Nudge(f32, f32),
    Timeline(TimelineOutput),
    /// From the song editor.
    Song(SongOutput),
    /// Enter: play or pause the timeline, or the open song.
    TogglePlay,
    Properties(PropertiesOutput),
    Library(LibraryOutput),
    /// Escape: cancel the drag on the stage, if one is held, or else
    /// select nothing.
    Escape,
    /// Smoke test: take a screenshot (the window has redrawn by now), then
    /// carry out the step.
    SmokeShot(&'static str, Option<SmokeStep>),
    /// Smoke test: carry out a step that had to wait for the stage.
    SmokeStep(SmokeStep),
    /// Smoke test: a moment after File → Close, check nothing is open and
    /// open the startup project again.
    SmokeReopen,
    /// Smoke test: check the welcome screen, then click Open Sample.
    SmokeOpenSample,
    /// Smoke test: press Enter on the welcome screen.
    SmokePressNew,
    /// Fields smoke test: check what the last input to Properties did.
    SmokeCheckField(FieldInput),
    /// Menu bar smoke test: check what the last F10/menu input did.
    SmokeCheckMenuBar(MenuBarStep),
    /// Edit this composition, entered from the current one.
    Enter(CompId),
    /// Go back to this depth of the breadcrumb (0 is the root).
    GoTo(usize),
    /// What was being typed when this was asked for has been submitted. It
    /// goes on once the stage has committed that.
    Settled(Box<AppMsg>),
    New,
    Open,
    /// Open the built-in sample, untitled.
    OpenSample,
    /// File → Close: close the project, not the window.
    Close,
    Save,
    SaveAs,
    /// File → Add Game Code.
    AddGameCode,
    /// File → Play (Ctrl+Enter): run the edited project in the player.
    Play,
    /// The user lets Play and Publish build and run the code of the project
    /// in this folder. Then does what it was asked for.
    TrustCode(PathBuf, Purpose),
    /// The build of the game got further, or ended.
    Build {
        build: u64,
        event: BuildEvent,
    },
    /// The strip's Stop: stop building the game.
    StopBuild,
    /// A player that Play started exited.
    Player {
        run: u64,
        event: PlayerEvent,
    },
    /// Smoke test: a moment after a replaced player stopped, check the new
    /// one still runs.
    SmokeCheckPlaying,
    /// Build smoke test: click the strip's Stop.
    SmokeStopBuild,
    /// Build smoke test: press Copy All in the report.
    SmokeCopyErrors,
    /// Build smoke test: what the clipboard has after that.
    SmokeErrorsCopied(String),
    /// Build smoke test: whether Save As closed the report, and freed it.
    SmokeReportGone(bool),
    /// File → Publish: write the movie where the publish settings say, or
    /// build the game of a project with code.
    Publish,
    /// The user picked where to publish an untitled project.
    PublishTo(PathBuf),
    /// File → Import… (Ctrl+R): pick an SVG or a font to bring in.
    Import,
    /// The user picked a file to import.
    ImportPath(PathBuf),
    /// File → Publish for Web…: write a static WebGPU/WASM folder.
    PublishWeb,
    /// The same, once the user knows that game code is left out.
    PublishWebWithoutCode,
    /// The user picked the output folder for Publish for Web.
    PublishWebTo {
        runtime: PathBuf,
        output: PathBuf,
    },
    /// The user picked where to Save As; then carry on with `Then`.
    SaveTo(PathBuf, Option<Then>),
    /// The user picked a project to open. `discard` drops the current
    /// copy's unsaved edits (they chose Don't Save).
    OpenPath {
        path: PathBuf,
        discard: bool,
    },
    /// The window's close button, or File → Quit.
    CloseRequested,
    /// The path being drawn is finished: carries on with what waited for it.
    CheckUnsaved(Then),
    /// Answer to "Save changes?": `None` is Cancel, `Some(true)` Save,
    /// `Some(false)` Don't Save.
    UnsavedAnswer(Then, Option<bool>),
    /// A crashed editor left unsaved edits; `more` other directories also
    /// have some.
    OfferRestore {
        candidate: Candidate,
        more: usize,
    },
    RestoreAnswer(Candidate, RestoreChoice),
    /// Delete a recovery directory: the user confirmed Discard.
    DeleteRecovery(PathBuf),
    /// Edit → Preferences… (Ctrl+, / ⌘,).
    OpenPreferences,
    /// A setting changed in the Preferences dialog.
    PreferencesChanged(Preferences),
    /// Look for new builds, or stop.
    LookForBuilds(bool),
    /// A newer build is out.
    NewBuild(update::Build),
    /// Open the newer build's page.
    GetNewBuild,
    /// Files of the project's code may have come, gone, or moved.
    CodeChanged,
    /// Open this code file in the user's code editor.
    OpenCode(CodeId),
    /// Whether the user trusts the project in `dir`, whose `file` they opened.
    OpenAnswer {
        dir: PathBuf,
        file: PathBuf,
        line: Option<u32>,
        trust: bool,
    },
    /// Open this file of the project at this line: a link in the errors.
    OpenCodeAt(PathBuf, u32),
    /// The user chose what this file opens in.
    CodeEditorChosen(CodeEditor, Target),
    /// The code editor didn't start, and why.
    CodeEditorFailed(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RestoreChoice {
    Restore,
    Discard,
    NotNow,
}

#[relm4::component(pub)]
impl SimpleComponent for App {
    type Init = Startup;
    type Input = AppMsg;
    type Output = ();

    view! {
        gtk::ApplicationWindow {
            #[watch]
            set_title: Some(&model.title()),
            set_default_size: (1400, 900),
            connect_close_request[sender, may_close] => move |_| {
                if may_close.get() {
                    glib::Propagation::Proceed
                } else {
                    sender.input(AppMsg::CloseRequested);
                    glib::Propagation::Stop
                }
            },

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,

                // Windows/KDE-style top menu bar (and right-aligned quick controls).
                gtk::Box {
                    add_css_class: "backstage-menubar",
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 6,
                    #[watch]
                    set_visible: model.resolved_menu().show_menu_bar,

                    #[local_ref]
                    popover_menubar -> gtk::PopoverMenuBar {
                        set_valign: gtk::Align::Center,
                    },
                    gtk::Box {
                        set_hexpand: true,
                    },
                    gtk::Button {
                        set_icon_name: "edit-undo-symbolic",
                        set_tooltip_text: Some(&format!("Undo ({})", primary_shortcut(false, "Z"))),
                        add_css_class: "flat",
                        #[watch]
                        set_sensitive: model.can_step(false),
                        connect_clicked => AppMsg::Undo,
                    },
                    gtk::Button {
                        set_icon_name: "edit-redo-symbolic",
                        set_tooltip_text: Some(&format!("Redo ({})", primary_shortcut(true, "Z"))),
                        add_css_class: "flat",
                        #[watch]
                        set_sensitive: model.can_step(true),
                        connect_clicked => AppMsg::Redo,
                    },
                    gtk::Button {
                        set_label: "Restart Stage",
                        add_css_class: "flat",
                        connect_clicked => AppMsg::RestartStage,
                    },
                    gtk::Button {
                        set_label: "Kill Stage",
                        set_tooltip_text: Some("SIGKILL the stage process to test crash recovery"),
                        add_css_class: "flat",
                        connect_clicked => AppMsg::KillStage,
                    },
                },

                // Fallback top controls when started with a native OS title bar
                // (Windows/macOS) and switched to header-bar mode before restart.
                gtk::Box {
                    add_css_class: "backstage-menubar",
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 6,
                    #[watch]
                    set_visible: model.started_native_titlebar && !model.resolved_menu().show_menu_bar,

                    gtk::MenuButton {
                        set_icon_name: "open-menu-symbolic",
                        set_tooltip_text: Some("Menu"),
                        set_menu_model: Some(&hamburger),
                        add_css_class: "flat",
                        #[watch]
                        set_visible: model.resolved_menu().hamburger_visible(),
                    },
                    gtk::Button {
                        set_icon_name: "edit-undo-symbolic",
                        set_tooltip_text: Some(&format!("Undo ({})", primary_shortcut(false, "Z"))),
                        add_css_class: "flat",
                        #[watch]
                        set_sensitive: model.can_step(false),
                        connect_clicked => AppMsg::Undo,
                    },
                    gtk::Button {
                        set_icon_name: "edit-redo-symbolic",
                        set_tooltip_text: Some(&format!("Redo ({})", primary_shortcut(true, "Z"))),
                        add_css_class: "flat",
                        #[watch]
                        set_sensitive: model.can_step(true),
                        connect_clicked => AppMsg::Redo,
                    },
                    gtk::Box {
                        set_hexpand: true,
                    },
                    gtk::Button {
                        set_label: "Restart Stage",
                        add_css_class: "flat",
                        connect_clicked => AppMsg::RestartStage,
                    },
                    gtk::Button {
                        set_label: "Kill Stage",
                        set_tooltip_text: Some("SIGKILL the stage process to test crash recovery"),
                        add_css_class: "flat",
                        connect_clicked => AppMsg::KillStage,
                    },
                },

                #[name = "main_paned"]
                gtk::Paned {
                    set_vexpand: true,
                    set_orientation: gtk::Orientation::Vertical,
                set_shrink_end_child: false,
                // The timeline keeps its height; the stage takes the rest.
                set_resize_end_child: false,

                #[wrap(Some)]
                set_start_child = &gtk::Paned {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_position: 240,
                    set_shrink_start_child: false,
                    #[wrap(Some)]
                    set_start_child = &gtk::Paned {
                        set_orientation: gtk::Orientation::Vertical,
                        set_position: 350,
                        #[wrap(Some)]
                        set_start_child = &gtk::Paned {
                            set_orientation: gtk::Orientation::Vertical,
                            set_position: 260,
                            set_start_child: Some(&library_widget),
                            set_end_child: Some(&imports_widget),
                        },
                        set_shrink_end_child: false,
                        set_end_child: Some(layers_slot),
                    },

                    #[wrap(Some)]
                    set_end_child = &gtk::Paned {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_position: 880,
                        set_shrink_end_child: false,
                        set_resize_end_child: false,

                        #[wrap(Some)]
                        set_start_child = &gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            append: &tool_strip_widget,
                            gtk::Overlay {
                                set_hexpand: true,
                                #[local_ref]
                                stage_view -> StageView {
                                    add_controller = gtk::EventControllerMotion {
                                        connect_motion[sender] => move |c, x, y| {
                                            let state = c.current_event_state();
                                            // Held: the drag gestures below report moves.
                                            if !state.intersects(HELD) {
                                                sender.input(AppMsg::Pointer(PointerEvent::Move(pointer_at(state, x, y))));
                                            }
                                        },
                                        connect_leave[sender] => move |c| {
                                            // While held, the stage keeps getting moves (the
                                            // press grabs the pointer); it hasn't really left.
                                            if !c.current_event_state().intersects(HELD) {
                                                sender.input(AppMsg::Pointer(PointerEvent::Leave));
                                            }
                                        },
                                    },
                                    // On the second release, so a click then a drag is still
                                    // a drag. Added before the drag gesture, GTK runs it after:
                                    // the stage has the click by then.
                                    add_controller = gtk::GestureClick {
                                        connect_released[sender] => move |g, clicks, x, y| {
                                            if clicks == 2 {
                                                let at = pointer_at(g.current_event_state(), x, y);
                                                sender.input(AppMsg::DoubleClick(at));
                                            }
                                        },
                                    },
                                    add_controller = gtk::GestureClick {
                                        set_button: gdk::BUTTON_SECONDARY,
                                        connect_pressed[sender] => move |g, _, x, y| {
                                            if let Some(stage) = g.widget() {
                                                stage.grab_focus();
                                            }
                                            let at = pointer_at(g.current_event_state(), x, y);
                                            sender.input(AppMsg::RightClick(at));
                                        },
                                    },
                                    // The primary button, and moves while it's held (also
                                    // outside the stage section: the press grabs the pointer).
                                    add_controller = gtk::GestureDrag {
                                        connect_drag_begin[sender] => move |g, x, y| {
                                            // A field being edited commits and lets the
                                            // keys go: V is a tool again, not a letter.
                                            if let Some(stage) = g.widget() {
                                                stage.grab_focus();
                                            }
                                            let at = pointer_at(g.current_event_state(), x, y);
                                            // Touch comes in sequences; a mouse's events don't.
                                            let touch = g.current_sequence().is_some();
                                            sender.input(AppMsg::Press(PointerEvent::Down(at), touch));
                                        },
                                        connect_drag_update[sender] => move |g, dx, dy| {
                                            let Some((x, y)) = g.start_point() else { return };
                                            let at = pointer_at(g.current_event_state(), x + dx, y + dy);
                                            sender.input(AppMsg::Press(PointerEvent::Move(at), false));
                                        },
                                        connect_drag_end[sender] => move |g, dx, dy| {
                                            let Some((x, y)) = g.start_point() else { return };
                                            let at = pointer_at(g.current_event_state(), x + dx, y + dy);
                                            sender.input(AppMsg::Press(PointerEvent::Up(at), false));
                                        },
                                    },
                                    // A composition dragged from the Library.
                                    add_controller = gtk::DropTarget {
                                        set_actions: gdk::DragAction::COPY,
                                        set_types: &[Dragged::static_type()],
                                        connect_drop[sender] => move |target, value, x, y| {
                                            let Ok(Dragged(comp)) = value.get() else { return false };
                                            if let Some(stage) = target.widget() {
                                                stage.grab_focus();
                                            }
                                            sender.input(AppMsg::Drop(comp, Vec2::new(x as f32, y as f32)));
                                            true
                                        },
                                    },
                                    // The middle button pans.
                                    add_controller = gtk::GestureDrag {
                                        set_button: gdk::BUTTON_MIDDLE,
                                        connect_drag_begin[sender] => move |g, x, y| {
                                            let at = pointer_at(g.current_event_state(), x, y);
                                            sender.input(AppMsg::Middle(PointerEvent::Down(at)));
                                        },
                                        connect_drag_update[sender] => move |g, dx, dy| {
                                            let Some((x, y)) = g.start_point() else { return };
                                            let at = pointer_at(g.current_event_state(), x + dx, y + dy);
                                            sender.input(AppMsg::Middle(PointerEvent::Move(at)));
                                        },
                                        connect_drag_end[sender] => move |g, dx, dy| {
                                            let Some((x, y)) = g.start_point() else { return };
                                            let at = pointer_at(g.current_event_state(), x + dx, y + dy);
                                            sender.input(AppMsg::Middle(PointerEvent::Up(at)));
                                        },
                                    },
                                    add_controller = gtk::EventControllerScroll {
                                        set_flags: gtk::EventControllerScrollFlags::BOTH_AXES,
                                        connect_scroll[sender] => move |c, dx, dy| {
                                            let modifiers = pointer_at(c.current_event_state(), 0.0, 0.0).modifiers;
                                            let notches = c.unit() == gdk::ScrollUnit::Wheel;
                                            let (dx, dy) = (dx as f32, dy as f32);
                                            sender.input(AppMsg::Scroll { dx, dy, notches, modifiers });
                                            glib::Propagation::Stop
                                        },
                                    },
                                    // A pinch zooms between the fingers. GTK's scale
                                    // counts from its start, so each change is the
                                    // ratio to the last.
                                    // Two fingers: zoom, and on a touchscreen pan with them.
                                    // Every update, not only a change of scale: sliding
                                    // two fingers keeps their spread.
                                    add_controller = gtk::GestureZoom {
                                        connect_begin[sender, pinched] => move |g, _| {
                                            pinched.set((1.0, centre_of(g)));
                                            // The drag gesture still follows the first finger,
                                            // whose press is now the pinch's.
                                            sender.input(AppMsg::PinchBegin);
                                        },
                                        connect_update[sender, pinched] => move |g, _| {
                                            let (scale, to) = (g.scale_delta(), centre_of(g));
                                            let (last, from) = pinched.replace((scale, to));
                                            let (Some(from), Some(to)) = (from, to) else { return };
                                            let factor = (scale / last) as f32;
                                            if factor != 1.0 || from != to {
                                                sender.input(AppMsg::Zoom(ZoomBy::Pinch { factor, from, to }));
                                            }
                                        },
                                    },
                                },
                                add_overlay: &view_bar_widget,
                                add_overlay: &top_left,
                                add_overlay = &gtk::Label {
                                    add_css_class: "backstage-stage-status",
                                    set_halign: gtk::Align::Start,
                                    set_valign: gtk::Align::End,
                                    set_margin_all: 8,
                                    // Clear of the view bar.
                                    set_margin_end: 240,
                                    set_ellipsize: gtk::pango::EllipsizeMode::End,
                                    #[watch]
                                    set_label: &format!("{} · {}", model.status, frame_rate(model.fps)),
                                },
                                add_overlay = &gtk::Label {
                                    add_css_class: "backstage-stage-banner",
                                    set_halign: gtk::Align::Center,
                                    set_valign: gtk::Align::Center,
                                    set_margin_all: 16,
                                    set_justify: gtk::Justification::Center,
                                    set_wrap: true,
                                    set_wrap_mode: gtk::pango::WrapMode::WordChar,
                                    set_max_width_chars: 56,
                                    #[watch]
                                    set_visible: model.banner.is_some() && model.document.is_open(),
                                    #[watch]
                                    set_label: model.banner.as_deref().unwrap_or_default(),
                                },
                                // Last, so it covers the rest.
                                add_overlay: &welcome_widget,
                            },
                        },
                        set_end_child: Some(&properties_widget),
                    },
                },
                set_end_child: Some(&bottom),
                },
            },
        }
    }

    fn init(startup: Startup, root: Self::Root, sender: ComponentSender<Self>) -> ComponentParts<Self> {
        relm4::set_global_css(&format!("{CSS}{}", layers::drop_css()));
        if crate::direct_composition::opaque() {
            relm4::set_global_css(OPAQUE_CSS);
        }
        crate::appearance::follow_system();
        let prefs = Preferences::load();
        let desktop = DesktopEnv::current();
        let started_native_titlebar = prefs.resolved(desktop).uses_native_titlebar(desktop.platform);
        let hamburger = menubar(false);
        let top_bar_model = top_menubar();
        let popover_menubar = gtk::PopoverMenuBar::from_model(Some(&top_bar_model));
        let header_controls = (!started_native_titlebar).then(|| build_header_controls(&hamburger, &sender));
        let Startup { stage_binary, player_binary, project } = startup;
        let opened = match &project {
            Some(dir) => open_copy(dir).map(Some),
            None => Ok(None),
        };
        let (copy, load_error) = match opened {
            Ok(copy) => (copy, None),
            Err(e) => (None, Some(e)),
        };
        let may_close = Rc::new(Cell::new(false));
        let ui_driver = match UiDriver::from_env() {
            Some(Ok(driver)) => Some(driver),
            Some(Err(e)) => {
                eprintln!("{e}");
                None
            }
            None => None,
        };
        let delete_key = DeleteKey::default();
        let mut model = App {
            window: root.clone(),
            prefs,
            desktop,
            started_native_titlebar,
            header_controls,
            popover_menubar: popover_menubar.clone(),
            prefs_dialog: None,
            new_build: None,
            new_build_button: gtk::Button::new(),
            may_close: may_close.clone(),
            supervisor: {
                let mut supervisor = Supervisor::new(stage_binary);
                supervisor.share_frames(crate::frames::offer(&gtk::prelude::WidgetExt::display(&root)));
                supervisor
            },
            checked_sharing: false,
            player: Player::new(player_binary),
            builds: GameBuilds::default(),
            publishing: None,
            code: {
                let s = sender.clone();
                CodeWatch::new(move || s.input(AppMsg::CodeChanged))
            },
            opened_alone: None,
            build_strip: BuildStrip::new({
                let s = sender.clone();
                move || s.input(AppMsg::StopBuild)
            }),
            welcome: Welcome::new(
                {
                    let s = sender.clone();
                    move |ask| {
                        s.input(match ask {
                            Ask::Start(Start::New) => AppMsg::New,
                            Ask::Start(Start::Open) => AppMsg::Open,
                            Ask::Start(Start::Sample) => AppMsg::OpenSample,
                            Ask::GetNewBuild => AppMsg::GetNewBuild,
                            Ask::LookForBuilds(on) => AppMsg::LookForBuilds(on),
                        })
                    }
                },
                |key| primary_shortcut(false, key),
            ),
            build_report: None,
            document: OpenDocument::new(copy),
            stage_view: StageView::default(),
            song_editor: SongEditor::builder()
                .launch(delete_key.clone())
                .forward(sender.input_sender(), AppMsg::Song),
            song: None,
            bottom: gtk::Stack::new(),
            layers_slot: gtk::Box::new(gtk::Orientation::Vertical, 0),
            animating: None,
            placed_for: None,
            refit: false,
            song_shown: false,
            main_paned: None,
            paned_placed: Rc::default(),
            paned_before: None,
            song_held: false,
            heard: None,
            timeline: Timeline::builder()
                .launch(delete_key.clone())
                .forward(sender.input_sender(), AppMsg::Timeline),
            playhead: Playhead::new(None),
            properties: Properties::builder().launch(()).forward(sender.input_sender(), AppMsg::Properties),
            tool_options: ToolOptions::builder().launch(()).forward(sender.input_sender(), |out| match out {
                ToolOptionsOutput::Points(action) => AppMsg::Points(action),
                ToolOptionsOutput::Pen(action) => AppMsg::Pen(action),
                ToolOptionsOutput::Paint(change) => AppMsg::Paint(change),
                ToolOptionsOutput::Mode(mode) => AppMsg::DrawMode(mode),
                ToolOptionsOutput::Stamp(stamp) => AppMsg::Stamp(stamp),
                ToolOptionsOutput::LevelGrid(grid) => AppMsg::LevelGrid(grid),
            }),
            points: PointsState::default(),
            pen: PenState::default(),
            leaving: pen::Leaving::default(),
            tool_strip: ToolStrip::builder().launch(()).forward(sender.input_sender(), |out| match out {
                ToolStripOutput::Chose(tool) => AppMsg::SetTool(tool),
            }),
            tools: ToolState::default(),
            paint: CurrentPaint::default(),
            draw_mode: DrawMode::default(),
            stamp: StampBrush::default(),
            stamp_shown: StampBrush::default(),
            grid_presses: Vec::new(),
            selection: Vec::new(),
            selection_sync: SelectionSync::default(),
            pending_select: None,
            pending_words: None,
            added_text: None,
            presses: text::Presses::default(),
            text_style: None,
            picked_keys: PickedKeys::default(),
            pending_keys: None,
            pending_animation: None,
            pending_enter: None,
            keys_held: false,
            clipboard: Clipboard::default(),
            sync: 0,
            syncing: false,
            waiting: VecDeque::new(),
            replaying: false,
            settled: VecDeque::new(),
            settling: false,
            committing: false,
            typed: Vec::new(),
            stage_over: false,
            menu_wanted: false,
            menu: None,
            library: Library::builder().launch(()).forward(sender.input_sender(), AppMsg::Library),
            inspected: None,
            font_weights: RefCell::default(),
            imports: Imports::builder().launch(()).detach(),
            expanded: BTreeSet::new(),
            path: Vec::new(),
            crumbs: gtk::Box::new(gtk::Orientation::Horizontal, 2),
            input: sender.input_sender().clone(),
            health: StageHealth::new(Instant::now()),
            smoke: SmokeTest::from_env(ui_driver.is_some()),
            smoke_waiting: None,
            ui_driver,
            shots: std::env::var_os(SHOTS_ENV).map(|dir| (PathBuf::from(dir), 0)),
            zoom: ZoomState::default(),
            view_bar: ViewBar::builder().launch(()).forward(sender.input_sender(), |out| match out {
                ViewBarOutput::PreviewLight(on) => AppMsg::PreviewLight(on),
                ViewBarOutput::Step(closer) => AppMsg::Zoom(ZoomBy::Step(closer)),
                ViewBarOutput::Actual => AppMsg::Zoom(ZoomBy::Actual),
                ViewBarOutput::Fit => AppMsg::ZoomFit,
            }),
            view_shown: ViewBarModel::default(),
            pointer: None,
            space: false,
            panning: Panning::default(),
            press: TouchPress::default(),
            cursor: CursorKind::default(),
            stage_held: false,
            status: "Stage starting…".into(),
            banner: None,
            frames_this_second: 0,
            fps: 0,
        };
        let stage_view = &model.stage_view;
        let bottom = model.bottom.clone();
        bottom.set_vhomogeneous(false);
        bottom.add_named(model.timeline.widget(), Some("timeline"));
        bottom.add_named(model.song_editor.widget(), Some("song"));
        let properties_widget = model.properties.widget().clone();
        let imports_widget = model.imports.widget().clone();
        let library_widget = model.library.widget().clone();
        let tool_strip_widget = model.tool_strip.widget().clone();
        let view_bar_widget = model.view_bar.widget().clone();
        let welcome_widget = model.welcome.widget().clone();
        // Over the stage's top left: where you are, then the tool's options.
        let top_left = gtk::Box::new(gtk::Orientation::Vertical, 4);
        top_left.set_halign(gtk::Align::Start);
        top_left.set_valign(gtk::Align::Start);
        top_left.set_margin_start(8);
        top_left.set_margin_top(8);
        let options = model.tool_options.widget();
        options.set_halign(gtk::Align::Start);
        let pinched = Rc::new(Cell::new((1.0, None)));
        let crumbs_widget = &model.crumbs;
        crumbs_widget.add_css_class("backstage-crumbs");
        crumbs_widget.set_halign(gtk::Align::Start);
        top_left.append(crumbs_widget);
        top_left.append(options);
        top_left.append(model.build_strip.widget());
        // Under the rest, so it covers none of it.
        let new_build = &model.new_build_button;
        new_build.set_halign(gtk::Align::Start);
        new_build.set_tooltip_text(Some("Open its page in your browser"));
        // The stage keeps the keys.
        new_build.set_focus_on_click(false);
        let s = sender.clone();
        new_build.connect_clicked(move |_| s.input(AppMsg::GetNewBuild));
        top_left.append(new_build);
        // Delete or Backspace on the stage: `selection::deletes`, or the last
        // point of the path being drawn. Only while the stage has the focus:
        // the outliner and the Library have their own.
        let s = sender.clone();
        delete_key.connect(
            &model.stage_view,
            || true,
            move |repeat, cut| s.input(AppMsg::Delete { repeat, cut }),
        );
        delete_key.watch(&root);
        let popover_menubar = &model.popover_menubar;
        wire_menubar_focus(popover_menubar, &root, &model.stage_view);
        let layers_slot = &model.layers_slot;
        let widgets = view_output!();
        if crate::direct_composition::opaque() {
            // GTK keeps room for an arrow whatever the CSS says.
            for_each_popover(root.upcast_ref(), &mut |popover| popover.set_has_arrow(false));
        }
        if let Some(controls) = &model.header_controls {
            root.set_titlebar(Some(&controls.bar));
        }
        model.sync_header_controls();
        model.main_paned = Some(widgets.main_paned.clone());
        // The timeline (with its outliner) starts TIMELINE_H tall, whatever
        // height the window opens at. Not from `max_position`: that already
        // leaves the timeline its minimum height.
        let placed = model.paned_placed.clone();
        widgets.main_paned.connect_max_position_notify(move |p| {
            if !placed.get() && p.max_position() > 0 {
                placed.set(true);
                p.set_position((p.height() - TIMELINE_H).clamp(p.min_position(), p.max_position()));
            }
        });
        root.add_controller(shortcuts(&root, &sender));
        space_pans(&root, &sender, &model.stage_view);
        register_file_actions(&root, &sender);
        let focus_stage = gio::SimpleAction::new(FOCUS_STAGE.trim_start_matches("win."), None);
        let stage = model.stage_view.clone();
        focus_stage.connect_activate(move |_, _| {
            stage.grab_focus();
        });
        root.add_action(&focus_stage);
        if uses_native_menubar(cfg!(target_os = "macos")) {
            relm4::main_application().set_menubar(Some(&menubar(true)));
        }
        if let Some(e) = &load_error {
            model.banner = Some(format!("Could not open the project:\n{e:#}"));
        }
        model.path = model.document.copy().map(|c| vec![c.document().project().home()]).unwrap_or_default();
        model.playhead.composition = model.path.first().copied();
        model.expand_all();
        model.refresh_panels();

        let s = sender.clone();
        model.stage_view.connect_stage_resized(move |width, height, scale| {
            s.input(AppMsg::StageResized { width, height, scale });
        });
        let s = sender.clone();
        glib::timeout_add_seconds_local(1, move || {
            s.input(AppMsg::Tick);
            glib::ControlFlow::Continue
        });
        if model.smoke.is_some() {
            glib::timeout_add_local_once(crate::smoke::SMOKE_TIMEOUT, || {
                eprintln!("smoke: timed out");
                std::process::exit(1);
            });
        }
        if model.document.is_open() {
            sender.input(AppMsg::RestartStage);
        } else {
            model.status = "No project".into();
            let step = model.smoke.as_mut().and_then(|s| s.welcomed(load_error.is_some()));
            model.run_smoke_step(step, &sender);
        }
        // Once the window is up, offer the newest unsaved work a crashed
        // editor left behind. The rest wait for later launches.
        let candidates = Recovery::root().map(|root| recovery::scan(&root)).unwrap_or_default();
        if let Some(candidate) = candidates.first().cloned() {
            let s = sender.clone();
            let more = candidates.len() - 1;
            glib::idle_add_local_once(move || s.input(AppMsg::OfferRestore { candidate, more }));
        }
        if model.prefs.check_for_updates {
            look_for_new_build(&sender);
        }

        ComponentParts { model, widgets }
    }

    fn shutdown(&mut self, _widgets: &mut Self::Widgets, _output: relm4::Sender<()>) {
        self.builds.stop();
        self.player.stop();
        // Unsaved edits stay in the recovery directory.
        self.document.close(false);
    }

    fn update(&mut self, msg: AppMsg, sender: ComponentSender<Self>) {
        if !self.replaying {
            self.note_menu(&msg);
        }
        if self.syncing && waits(&msg, self.stage_held || self.keys_held || self.song_held) {
            self.waiting.push_back(Waiting { msg, typed: self.committing });
            return;
        }
        if !self.settling && commits_first(&msg) {
            return self.commit_field_first(msg, &sender);
        }
        match msg {
            AppMsg::Stage { session, event } if self.document.accepts(session) => {
                self.health.saw_event(Instant::now());
                self.handle_stage_event(event, &sender);
            }
            AppMsg::Stage { .. } => {} // from a stage we already replaced or closed
            AppMsg::StageResized { width, height, scale } => {
                self.supervisor.send(&ToStage::Resize { width, height, scale });
                if std::mem::take(&mut self.refit) {
                    self.zoom_fit();
                }
            }
            AppMsg::Pointer(p) => self.on_pointer(p),
            // The press took the focus from a field of the tool's bar, whose
            // new value is for this stroke. It gets here as a field's does in
            // `commit_field_first`: before anything idle runs.
            AppMsg::Press(p, touch)
                if !self.grid_presses.is_empty()
                    || (self.tools.tool() == Tool::Grid && matches!(p, PointerEvent::Down(_))) =>
            {
                if self.grid_presses.is_empty() {
                    let s = sender.clone();
                    glib::idle_add_local_full(glib::Priority::HIGH_IDLE, move || {
                        s.input(AppMsg::PressSettled);
                        glib::ControlFlow::Break
                    });
                }
                self.grid_presses.push((p, touch));
            }
            AppMsg::Press(p, touch) => self.on_press(p, touch),
            AppMsg::PressSettled => self.send_grid_presses(),
            AppMsg::PinchBegin => {
                self.send_grid_presses();
                if self.press.pinch() {
                    self.supervisor.send(&ToStage::CancelGesture);
                }
            }
            AppMsg::Middle(p) => {
                self.pan(PanBy::Middle, p);
            }
            AppMsg::Scroll { dx, dy, notches, modifiers: Modifiers { shift, ctrl, .. } } => {
                self.zoom_by(zoom::scrolled(dx, dy, notches, shift, ctrl, self.pointer));
            }
            AppMsg::Space(held) => {
                self.space = held;
                self.show_cursor();
            }
            AppMsg::Zoom(by) => self.zoom_by(by),
            AppMsg::ZoomFit => self.zoom_fit(),
            // With no project there's nothing for a stage to show (also a
            // restart scheduled by a crash just before Close).
            AppMsg::RestartStage | AppMsg::AutoRestartStage if !self.document.is_open() => {}
            AppMsg::RestartStage => self.start_stage(&sender, true),
            // Unless something else, like File → Open, started one since.
            AppMsg::AutoRestartStage if !self.document.is_stage_gone() => {}
            AppMsg::AutoRestartStage => self.start_stage(&sender, false),
            AppMsg::KillStage => self.supervisor.kill(),
            AppMsg::Undo if self.pen_key(pen::Key::Undo) => {}
            AppMsg::Redo if self.pen_key(pen::Key::Redo) => {}
            AppMsg::Undo => self.submit(Entry::Undo),
            AppMsg::Redo => self.submit(Entry::Redo),
            AppMsg::SetTool(tool) => self.set_tool(tool),
            AppMsg::Points(action) => {
                self.points_action(action);
            }
            AppMsg::Pen(action) => self.send_edit(&ToStage::Pen(action)),
            AppMsg::Delete { .. } if self.pen_key(pen::Key::Delete) => {}
            AppMsg::Delete { repeat, cut } => {
                match selection::deletes(self.tools.tool(), self.points.selected, repeat, self.stage_held) {
                    Some(Deletes::Points) => {
                        self.points_action(PointsAction::Delete);
                    }
                    Some(Deletes::Nodes) if cut => self.combine_selection(Combine::CutOut),
                    Some(Deletes::Nodes) => self.delete_selection(),
                    None => {}
                }
            }
            AppMsg::Carve => self.carve_selection(),
            // As with Delete, whose key this shares: the path being drawn
            // comes first.
            AppMsg::Combine(Combine::CutOut) if self.pen_key(pen::Key::Delete) => {}
            AppMsg::Combine(how) => self.combine_selection(how),
            AppMsg::Arrange(what) => self.arrange(what),
            AppMsg::Keys(what) => self.edit_keys(what),
            AppMsg::Paint(change) => {
                if let Some(msg) = self.paint.set(change) {
                    self.supervisor.send(&msg);
                    self.show_tool_options();
                }
            }
            AppMsg::DrawMode(mode) => {
                if self.draw_mode != mode {
                    self.draw_mode = mode;
                    self.supervisor.send(&ToStage::DrawMode(mode));
                    self.show_tool_options();
                }
            }
            AppMsg::Stamp(asked) => {
                self.stamp = tool_options::chosen_stamp(asked, &self.stamp_shown, &self.stamp);
                self.update_stamp();
                self.show_tool_options();
            }
            AppMsg::LevelGrid(grid) => self.set_prefs(|p| p.level_grid = grid),
            // Space+click pans: the stage never saw these.
            AppMsg::DoubleClick(_) if self.space => {}
            // On a text, the stage picks it.
            AppMsg::DoubleClick(at) => self.send_edit(&ToStage::DoubleClick(at)),
            AppMsg::EditWords(comp, node) => {
                if self.edited() == Some(comp) && self.selection == [node] {
                    self.properties.emit(PropertiesMsg::EditWords);
                }
            }
            // The stage picks what's there, then answers `StageEvent::Menu`.
            AppMsg::RightClick(at) => {
                if self.document.is_open() && !self.stage_held && self.pen.points == 0 {
                    self.send_edit(&ToStage::Menu(at));
                }
            }
            AppMsg::Menu(what) => self.on_menu(what),
            // What's under it is settled now: the view can move while the
            // edit waits for the stage.
            AppMsg::Drop(placed, at) => match self.place_at(at) {
                Some((into, to)) => {
                    SimpleComponent::update(self, AppMsg::Place { placed, into, to }, sender.clone());
                }
                None => self.status = NOT_READY.into(),
            },
            AppMsg::Place { placed, into, to } => self.place(placed, into, to),
            AppMsg::Nudge(dx, dy) => self.update_nudge(dx, dy),
            AppMsg::Timeline(out) => self.on_timeline(out),
            AppMsg::Song(out) => self.on_song(out),
            AppMsg::TogglePlay if self.pen_key(pen::Key::Enter) => {}
            AppMsg::TogglePlay if self.song.is_some() => {
                self.on_song(SongOutput::Listen(self.heard != self.song));
            }
            AppMsg::TogglePlay => self.toggle_play(),
            AppMsg::Properties(out) => self.on_properties(out),
            AppMsg::Library(out) => self.on_library(out),
            AppMsg::Escape if self.song_held => self.song_editor.emit(SongMsg::CancelDrag),
            AppMsg::Escape if self.keys_held => self.timeline.emit(TimelineMsg::CancelDrag),
            AppMsg::Escape if self.stage_held => self.supervisor.send(&ToStage::CancelGesture),
            AppMsg::Escape if self.pen_key(pen::Key::Escape) => {}
            AppMsg::Escape => {
                self.picked_keys.clear();
                self.select(None);
            }
            AppMsg::ToggleGridSnap => self.set_prefs(|p| p.spatial_snap = !p.spatial_snap),
            AppMsg::NextView => {
                self.set_prefs(|p| p.view = p.view.next());
                self.status_view_change(false);
            }
            AppMsg::TogglePreviewLight => {
                self.set_prefs(|p| p.preview_light = !p.preview_light);
                self.status_view_change(true);
            }
            AppMsg::PreviewLight(on)
                if self.document.copy().is_none_or(|c| c.prefs().preview_light == on) => {}
            AppMsg::PreviewLight(on) => {
                self.set_prefs(|p| p.preview_light = on);
                self.status_view_change(true);
            }
            AppMsg::SmokeStep(step) => self.run_smoke_step(Some(step), &sender),
            AppMsg::SmokeShot(name, step) => {
                self.smoke_shot(name);
                self.run_smoke_step(step, &sender);
            }
            AppMsg::SmokeReopen => self.smoke_reopen(&sender),
            AppMsg::SmokePressNew => self.smoke_press_new(&sender),
            AppMsg::SmokeOpenSample => self.smoke_open_sample(&sender),
            AppMsg::SmokeCheckField(input) => {
                let result = self.smoke_check_field(input);
                self.smoke_shot("field");
                if let Some(step) = self.smoke.as_mut().and_then(|s| s.field_checked(result)) {
                    // The next click aims at where a field is, once GTK has
                    // laid out the panel the wheel's check scrolled back.
                    let sender = sender.clone();
                    glib::timeout_add_local_once(Duration::from_millis(200), move || {
                        sender.input(AppMsg::SmokeStep(step));
                    });
                }
            }
            AppMsg::SmokeCheckMenuBar(step) => {
                let result = self.smoke_check_menubar(step);
                self.smoke_shot("menubar");
                let next = self.smoke.as_mut().and_then(|s| s.menubar_checked(result));
                self.run_smoke_step(next, &sender);
            }
            AppMsg::Enter(comp) => {
                let path = path::enter(&self.path, comp);
                self.edit_path(path);
            }
            AppMsg::GoTo(depth) => {
                let path = path::go_to(&self.path, depth);
                self.edit_path(path);
            }
            AppMsg::Settled(msg) => {
                self.committing = false;
                self.settled.push_back(*msg);
            }
            AppMsg::New => self.check_unsaved(Then::New, &sender),
            AppMsg::Open => self.check_unsaved(Then::Open, &sender),
            AppMsg::OpenSample => self.check_unsaved(Then::Sample, &sender),
            AppMsg::Close => self.check_unsaved(Then::Close, &sender),
            AppMsg::Save => self.save(None, &sender),
            AppMsg::SaveAs => self.save_as(None, &sender),
            AppMsg::SaveTo(picked, then) => match working_copy::save_target(&picked) {
                Ok(dir) => self.save_to(&dir, then, &sender),
                Err(e) => self.alert("Could not save", &e),
            },
            AppMsg::Play => self.play(&sender),
            AppMsg::AddGameCode => self.add_game_code(&sender),
            AppMsg::TrustCode(dir, purpose) => self.trust_code(&dir, purpose, &sender),
            AppMsg::Build { build, event: BuildEvent::Compiling(name) } => {
                if self.builds.current() == Some(build) {
                    self.build_strip.compiling(name);
                    let step = self.smoke.as_mut().and_then(SmokeTest::compiling);
                    self.run_smoke_step(step, &sender);
                }
            }
            AppMsg::Build { build, event: BuildEvent::Ended(result) } => {
                self.game_built(build, result, &sender)
            }
            AppMsg::StopBuild => {
                self.stop_build();
                let shown = self.build_strip.widget().is_visible();
                let step = self.smoke.as_mut().and_then(|s| s.build_stopped(shown));
                self.run_smoke_step(step, &sender);
            }
            AppMsg::SmokeStopBuild => {
                self.smoke_shot("building");
                if let Err(why) = self.smoke_click_stop() {
                    self.run_smoke_step(Some(SmokeStep::Fail(why)), &sender);
                }
            }
            AppMsg::SmokeCopyErrors => self.smoke_copy_errors(&sender),
            AppMsg::SmokeReportGone(gone) => {
                let step = self.smoke.as_mut().and_then(|s| s.report_gone(gone));
                self.run_smoke_step(step, &sender);
            }
            AppMsg::SmokeErrorsCopied(text) => {
                let folder = self.document.copy().and_then(|c| c.path()).map(|p| p.display().to_string());
                let step =
                    self.smoke.as_mut().and_then(|s| s.errors_copied(&text, &folder.unwrap_or_default()));
                self.run_smoke_step(step, &sender);
            }
            AppMsg::Player { run, event: PlayerEvent::Exited { report } } => {
                let current = self.player.running().is_some_and(|(r, _)| r == run);
                if let Some(report) = report.as_deref().filter(|_| current) {
                    self.status = "The game stopped".into();
                    self.alert("The game stopped", report);
                } else if current {
                    self.status = "Game closed".into();
                }
                let step = self.smoke.as_mut().and_then(|s| s.player_exited(run, report.as_deref()));
                self.run_smoke_step(step, &sender);
            }
            AppMsg::SmokeCheckPlaying => {
                let running = self.player.running().map(|(run, _)| run);
                let step = self.smoke.as_mut().and_then(|s| s.still_playing(running));
                self.run_smoke_step(step, &sender);
            }
            AppMsg::Publish => self.publish(&sender),
            AppMsg::PublishTo(picked) => match working_copy::publish_target(&picked) {
                Ok(path) => self.publish_to(&path),
                Err(e) => self.alert("Could not publish", &e),
            },
            AppMsg::Import => self.import(&sender),
            AppMsg::ImportPath(path) => self.import_path(&path),
            AppMsg::PublishWeb => self.publish_web(&sender),
            AppMsg::PublishWebWithoutCode => self.choose_web_folder(&sender),
            AppMsg::PublishWebTo { runtime, output } => self.publish_web_to(&runtime, &output),
            AppMsg::OpenPath { path, discard } => self.open_path(&path, discard, &sender),
            AppMsg::CloseRequested => self.check_unsaved(Then::Quit, &sender),
            AppMsg::CheckUnsaved(then) => self.check_unsaved(then, &sender),
            AppMsg::UnsavedAnswer(_, None) => {}
            AppMsg::UnsavedAnswer(then, Some(true)) => self.save(Some(then), &sender),
            AppMsg::UnsavedAnswer(then, Some(false)) => self.proceed(then, true, &sender),
            AppMsg::OfferRestore { candidate, more } => self.offer_restore(candidate, more, &sender),
            AppMsg::RestoreAnswer(candidate, choice) => self.answer_restore(candidate, choice, &sender),
            AppMsg::DeleteRecovery(dir) => {
                eprintln!("discarding unsaved edits in {}", dir.display());
                if let Err(e) = std::fs::remove_dir_all(&dir) {
                    self.alert("Could not discard the unsaved changes", &format!("{}: {e}", dir.display()));
                }
            }
            AppMsg::OpenPreferences => self.open_preferences(&sender),
            AppMsg::PreferencesChanged(next) => self.apply_preferences(next, &sender),
            AppMsg::LookForBuilds(on) => {
                if let Some(next) = self.prefs.with_update_check(on) {
                    self.apply_preferences(next, &sender);
                }
            }
            // Unless it was turned off while the site was asked.
            AppMsg::NewBuild(build) => {
                if self.prefs.check_for_updates {
                    self.new_build = Some(build);
                    self.show_welcome();
                }
            }
            AppMsg::GetNewBuild => self.get_new_build(),
            AppMsg::CodeChanged => {
                self.sync_add_game_code();
                if self.code.refresh() {
                    // Only the Library: another panel's field may be in use.
                    self.refresh_library();
                }
            }
            AppMsg::OpenCode(file) => self.open_code(file, &sender),
            AppMsg::OpenAnswer { dir, file, line, trust } => {
                let folder = if trust { Some(dir.clone()) } else { None };
                self.open_answer(&dir, Target { folder, file, line }, &sender);
            }
            AppMsg::OpenCodeAt(file, line) => {
                if let Some(dir) = self.document.copy().and_then(|c| c.path()) {
                    let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_owned());
                    self.open_file(dir, file, Some(line), &sender);
                }
            }
            AppMsg::CodeEditorChosen(editor, target) => {
                if let Some(next) = self.prefs.with_code_editor(Some(editor)) {
                    self.apply_preferences(next, &sender);
                }
                self.open_target(target, &sender);
            }
            AppMsg::CodeEditorFailed(why) => self.code_editor_failed(&why, &sender),
            AppMsg::FocusMoved => {}
            AppMsg::Tick => {
                self.fps = std::mem::take(&mut self.frames_this_second);
                self.build_strip.refresh();
                if self.health.is_stalled(Instant::now()) {
                    // Hung, not crashed: kill it and let the exit path restart it.
                    self.status = "Stage stopped responding".into();
                    self.supervisor.kill();
                }
            }
        }
        self.run_settled(&sender);
        self.sync_edit_actions();
        self.sync_header_controls();
        self.show_view_bar();
    }
}

impl App {
    fn resolved_menu(&self) -> ResolvedMenuPrefs {
        self.prefs.resolved(self.desktop)
    }

    fn sync_header_controls(&self) {
        let Some(controls) = &self.header_controls else { return };
        let resolved = self.resolved_menu();
        let header_mode = !resolved.show_menu_bar;
        controls.hamburger.set_visible(resolved.hamburger_visible());
        controls.undo.set_visible(header_mode);
        controls.redo.set_visible(header_mode);
        controls.restart.set_visible(header_mode);
        controls.kill.set_visible(header_mode);
        controls.undo.set_sensitive(self.can_step(false));
        controls.redo.set_sensitive(self.can_step(true));
        if resolved.show_menu_bar {
            controls.bar.add_css_class("backstage-plain-titlebar");
        } else {
            controls.bar.remove_css_class("backstage-plain-titlebar");
        }
    }

    fn open_preferences(&mut self, sender: &ComponentSender<Self>) {
        if let Some(dialog) = &self.prefs_dialog {
            dialog.sync(&self.prefs);
            dialog.present();
            return;
        }
        let s = sender.clone();
        let dialog = PreferencesDialog::new(
            &self.window,
            &self.prefs,
            self.desktop,
            self.started_native_titlebar,
            move |next| s.input(AppMsg::PreferencesChanged(next)),
        );
        dialog.present();
        self.prefs_dialog = Some(dialog);
    }

    fn apply_preferences(&mut self, next: Preferences, sender: &ComponentSender<Self>) {
        let checked = self.prefs.check_for_updates;
        self.prefs = next;
        if !self.prefs.check_for_updates {
            self.new_build = None;
        } else if !checked {
            look_for_new_build(sender);
        }
        if let Err(e) = self.prefs.save() {
            eprintln!("preferences: could not save: {e}");
            self.status = format!("Could not save preferences: {e}");
        }
        if let Some(dialog) = &self.prefs_dialog {
            dialog.sync(&self.prefs);
        }
        self.show_welcome();
    }

    /// The welcome screen, unless a project is open, and the newer build, if
    /// one is out.
    fn show_welcome(&self) {
        let new_build = self.new_build.as_ref().map(new_build_label);
        self.new_build_button.set_label(new_build.as_deref().unwrap_or_default());
        self.new_build_button.set_visible(new_build.is_some());
        self.welcome.show(&WelcomeModel {
            open: self.document.is_open(),
            problem: self.banner.clone(),
            new_build,
            looks_for_builds: update::available().then_some(self.prefs.check_for_updates),
        });
    }

    fn get_new_build(&self) {
        let Some(build) = &self.new_build else { return };
        let page = build.page.clone();
        gtk::UriLauncher::new(&page).launch(Some(&self.window), None::<&gio::Cancellable>, move |opened| {
            if let Err(e) = opened {
                eprintln!("opening {page}: {e}");
            }
        });
    }

    /// Enables the Edit menu's Undo and Redo, and what's in `arrange` and
    /// `keys`: always
    /// for a focused text field, if they act on it, else when they'd do
    /// something to the document.
    fn sync_edit_actions(&self) {
        let text = focused_text(&self.window).is_some();
        let steps = [("undo", text || self.can_step(false)), ("redo", text || self.can_step(true))];
        let arranges = arrange::items().map(|item| {
            let name = item.action.trim_start_matches("win.");
            (name, (text && item.in_text.is_some()) || self.can_arrange(item.what))
        });
        let can_key = self.document.is_ready() && !self.picked_keys.is_empty();
        let keys = keys::items().map(|item| (item.action.trim_start_matches("win."), can_key));
        for (name, enabled) in steps.into_iter().chain(arranges).chain(keys) {
            if let Some(action) =
                self.window.lookup_action(name).and_then(|a| a.downcast::<gio::SimpleAction>().ok())
            {
                action.set_enabled(enabled);
            }
        }
    }

    /// Tells the view bar what it shows, if that changed.
    fn show_view_bar(&mut self) {
        let mut shown = ViewBarModel::default();
        if let (Some(copy), Some(comp)) = (self.document.copy(), self.edited()) {
            shown = ViewBarModel {
                open: true,
                lit: copy.document().project().lighting_for(None, comp).is_some(),
                preview_light: copy.prefs().preview_light,
                scale: self.zoom.scale(),
            };
        }
        if shown != self.view_shown {
            self.view_shown = shown;
            self.view_bar.emit(shown);
        }
    }

    fn zoom_by(&mut self, by: ZoomBy) {
        let size = self.stage_size();
        if self.document.is_open()
            && let Some(msg) = self.zoom.change(by, size)
        {
            self.supervisor.send(&msg);
        }
    }

    fn zoom_fit(&mut self) {
        if self.document.is_open() {
            let msg = self.zoom.fit();
            self.supervisor.send(&msg);
        }
    }

    /// The pointer over the stage, or the primary button on it.
    /// The primary button or a finger on the stage.
    fn on_press(&mut self, p: PointerEvent, touch: bool) {
        for p in self.press.input(p, touch) {
            self.on_pointer(p);
        }
    }

    fn send_grid_presses(&mut self) {
        for (p, touch) in std::mem::take(&mut self.grid_presses) {
            self.on_press(p, touch);
        }
    }

    fn on_pointer(&mut self, p: PointerEvent) {
        // Space+drag pans: the press never reaches the stage.
        if !self.pan(PanBy::Primary, p) {
            return;
        }
        match p {
            PointerEvent::Leave => self.pointer = None,
            PointerEvent::Down(at) => {
                self.stage_held = true;
                self.presses.press(Vec2::new(at.x, at.y), Instant::now(), double_click());
                // A press on the stage is a pick, even on empty space with
                // nothing selected.
                if self.inspected.take().is_some() {
                    self.refresh_panels();
                }
            }
            PointerEvent::Up(_) => {
                self.stage_held = false;
                // Space went down during the drag.
                self.show_cursor();
            }
            PointerEvent::Move(_) => {}
        }
        let done = matches!(p, PointerEvent::Up(_));
        self.supervisor.send(&ToStage::Pointer(p));
        if done {
            self.sync();
        }
    }

    /// Routes a button's event on the stage through any pan: true if it's
    /// the stage's to have.
    fn pan(&mut self, by: PanBy, p: PointerEvent) -> bool {
        let input = match p {
            PointerEvent::Down(at) => PanInput::Down(Vec2::new(at.x, at.y)),
            PointerEvent::Move(at) => PanInput::Move(Vec2::new(at.x, at.y)),
            PointerEvent::Up(at) => PanInput::Up(Vec2::new(at.x, at.y)),
            PointerEvent::Leave => return true,
        };
        let (PanInput::Down(point) | PanInput::Move(point) | PanInput::Up(point)) = input;
        self.pointer = Some(point);
        match self.panning.input(by, input, self.space, self.stage_held) {
            PanAction::Stage => return true,
            PanAction::Ignore => {}
            PanAction::Start => self.show_cursor(),
            PanAction::By(by) => self.zoom_by(ZoomBy::Pan(by)),
            PanAction::End => {
                self.show_cursor();
                // The stage picks up the hover where the pan let go.
                if let Some(at) = p.at() {
                    self.supervisor.send(&ToStage::Pointer(PointerEvent::Move(at)));
                }
            }
        }
        false
    }

    /// The cursor over the stage: a hand while panning, or about to (not
    /// while the stage has a drag of its own), else what the stage asked
    /// for.
    fn show_cursor(&self) {
        let name = match (self.panning.active(), self.space && !self.stage_held) {
            (true, _) => "grabbing",
            (false, true) => "grab",
            (false, false) => cursor_name(self.cursor),
        };
        self.stage_view.set_cursor_from_name(Some(name));
    }

    fn title(&self) -> String {
        match self.document.copy() {
            None => "Backstage2D".into(),
            Some(c) if c.is_dirty() => format!("{} • — Backstage2D", c.display_name()),
            Some(c) => format!("{} — Backstage2D", c.display_name()),
        }
    }

    fn alert(&self, message: &str, detail: &str) {
        eprintln!("{message}: {detail}");
        gtk::AlertDialog::builder()
            .message(message)
            .detail(detail)
            .modal(true)
            .build()
            .show(Some(&self.window));
    }

    /// Carries on with `then`, first asking to save if there are unsaved
    /// changes. A path being drawn isn't in the document, so it's finished
    /// first, and this runs again once it's there.
    fn check_unsaved(&mut self, then: Then, sender: &ComponentSender<Self>) {
        let Some(then) = self.leaving.ask(self.pen, then) else {
            return self.supervisor.send(&ToStage::Pen(PenAction::Finish));
        };
        let Some(copy) = self.document.copy().filter(|c| c.is_dirty()) else {
            return self.proceed(then, false, sender);
        };
        let dialog = gtk::AlertDialog::builder()
            .message(format!("Save changes to “{}”?", copy.display_name()))
            .detail("Your changes will be lost if you don't save them.")
            .buttons(["Cancel", "Don't Save", "Save"])
            .cancel_button(0)
            .default_button(2)
            .modal(true)
            .build();
        let s = sender.clone();
        dialog.choose(Some(&self.window), None::<&gio::Cancellable>, move |answer| {
            let answer = match answer {
                Ok(2) => Some(true),
                Ok(1) => Some(false),
                _ => None,
            };
            s.input(AppMsg::UnsavedAnswer(then, answer));
        });
    }

    /// Unsaved changes are dealt with: saved, or to be dropped if `discard`.
    fn proceed(&mut self, then: Then, discard: bool, sender: &ComponentSender<Self>) {
        match then {
            Then::New => match new_copy(Project::blank(), AssetFiles::new(), None) {
                Ok(copy) => self.replace_copy(copy, discard, sender),
                Err(e) => self.alert("Could not create a project", &format!("{e:#}")),
            },
            Then::Sample => match new_copy(backstage_core::sample::bounce(), AssetFiles::new(), None) {
                Ok(copy) => self.replace_copy(copy, discard, sender),
                Err(e) => self.alert("Could not open the sample", &format!("{e:#}")),
            },
            Then::Close => self.close_project(discard, sender),
            Then::Open => {
                let dialog = gtk::FileDialog::builder().title("Open Project").modal(true).build();
                let s = sender.clone();
                dialog.select_folder(Some(&self.window), None::<&gio::Cancellable>, move |picked| {
                    if let Some(path) = picked.ok().and_then(|f| f.path()) {
                        s.input(AppMsg::OpenPath { path, discard });
                    }
                });
            }
            Then::Quit => {
                if discard {
                    self.document.close(true);
                }
                self.may_close.set(true);
                self.window.close();
            }
            Then::AddGameCode => self.add_game_code(sender),
        }
    }

    /// Replaces the document with the project at `path`, keeping the
    /// running stage: it gets the new document with `Load`.
    fn open_path(&mut self, path: &Path, discard: bool, sender: &ComponentSender<Self>) {
        match open_copy(path) {
            Ok(copy) => self.replace_copy(copy, discard, sender),
            Err(e) => self.alert("Could not open the project", &format!("{e:#}")),
        }
    }

    /// The composition being edited: the end of the breadcrumb.
    fn edited(&self) -> Option<CompId> {
        let project = self.document.copy()?.document().project();
        Some(self.path.last().copied().unwrap_or(project.home()))
    }

    /// The animation the timeline shows, in the current document.
    fn shown_animation(&self) -> Option<&Animation> {
        let project = self.document.copy()?.document().project();
        let comp = project.compositions.get(&self.edited()?)?;
        comp.animations.get(&self.playhead.animation?)
    }

    /// Starts editing the composition at the end of `path`: the selection
    /// clears, every group expands, and the playhead shows its default
    /// animation, paused at 0.
    fn edit_path(&mut self, path: Vec<CompId>) {
        // It's to be edited: a song gives the timeline back.
        let closed = self.song.take().is_some();
        if self.change_path(path) {
            self.inspected = None;
            self.refresh_panels();
        } else if closed {
            self.refresh_panels();
        }
    }

    /// [`edit_path`](Self::edit_path), but Properties goes on showing what was
    /// picked in the Library, and the panels aren't told. `false` if it's
    /// edited already.
    fn change_path(&mut self, path: Vec<CompId>) -> bool {
        let Some(copy) = self.document.copy() else { return false };
        let project = copy.document().project();
        let path = path::prune(&path, project);
        if path == self.path {
            return false;
        }
        let comp = *path.last().expect("prune keeps the root");
        let mut playhead = Playhead::new(pick_animation(project, comp, None));
        playhead.composition = Some(comp);
        self.playhead = playhead;
        self.path = path;
        self.selection.clear();
        self.picked_keys.clear();
        self.expand_all();
        // After the transport, so the framing that answers the fit is of
        // the new composition.
        self.send_transport();
        self.zoom_fit();
        true
    }

    /// The composition of the scene Properties shows.
    fn inspected_scenes(&self) -> Option<CompId> {
        let Some(library::Item::Scene(id)) = &self.inspected else { return None };
        Some(self.document.copy()?.document().project().director.states.get(id)?.comp)
    }

    /// Rebuilds the breadcrumb's buttons. Hidden at the root.
    fn show_crumbs(&self) {
        while let Some(child) = self.crumbs.first_child() {
            self.crumbs.remove(&child);
        }
        let Some(copy) = self.document.copy() else { return };
        let names = path::crumbs(&self.path, copy.document().project());
        self.crumbs.set_visible(names.len() > 1);
        for (depth, name) in names.iter().enumerate() {
            if depth > 0 {
                self.crumbs.append(&gtk::Label::new(Some("›")));
            }
            let crumb = gtk::Button::with_label(name);
            crumb.add_css_class("flat");
            if depth + 1 == names.len() {
                crumb.set_sensitive(false);
            } else {
                let input = self.input.clone();
                crumb.connect_clicked(move |_| input.emit(AppMsg::GoTo(depth)));
            }
            self.crumbs.append(&crumb);
        }
    }

    fn send_transport(&self) {
        self.supervisor.send(&self.playhead.message(Instant::now()));
    }

    fn show_playhead(&self) {
        let local = self.playhead.local(self.shown_animation(), Instant::now());
        self.timeline.emit(TimelineMsg::SetPlayhead(local));
        self.timeline.emit(TimelineMsg::SetPlaying(self.playhead.is_playing()));
        // Keyed properties follow it.
        let (Some(copy), Some(comp), Some(&node)) =
            (self.document.copy(), self.edited(), self.selection.last())
        else {
            return;
        };
        let comp = copy.document().project().compositions.get(&comp);
        if let Some(values) = comp.and_then(|c| properties::Values::build(c, self.at(), node)) {
            self.properties.emit(PropertiesMsg::SetValues(node, values));
        }
    }

    /// The playhead now, for an edit made there.
    fn at(&self) -> At {
        At { anim: self.playhead.animation, clock: self.playhead.clock(Instant::now()) }
    }

    /// Stops playing at `at`, a moment just shown, so that an edit goes there.
    fn hold(&mut self, at: At) {
        let local = self.shown_animation().map(|a| at.local(a));
        if let Some(local) =
            local.filter(|_| self.playhead.is_playing() && at.anim == self.playhead.animation)
        {
            self.seek(local);
        }
    }

    /// Rebuilds the timeline and properties from the document, after it
    /// changed or was replaced, or the selection or animation changed.
    /// Falls back to another animation if the shown one is gone, and drops
    /// a selection whose node is gone.
    fn refresh_panels(&mut self) {
        self.sync_add_game_code();
        self.code.show(self.document.copy().and_then(|c| c.path()));
        self.show_welcome();
        // With no project, the document view, the timeline's grid, the
        // Library's +, and the tools have nothing to edit.
        self.tool_strip.widget().set_sensitive(self.document.is_open());
        self.properties.widget().set_sensitive(self.document.is_open());
        self.timeline.widget().set_sensitive(self.document.is_open());
        self.library.widget().set_sensitive(self.document.is_open());
        self.show_song();
        let layers_only = self.layers_only();
        self.place_timeline(layers_only);
        let Some(copy) = self.document.copy() else {
            self.timeline.emit(TimelineMsg::SetModel(TimelineModel::default()));
            self.timeline.emit(TimelineMsg::SetLayers(LayersModel::default()));
            self.library.emit(LibraryMsg::SetModel(LibraryModel::default()));
            self.imports.emit(ImportsMsg::SetModel(ImportsModel::default()));
            self.properties.emit(PropertiesMsg::SetModel(Box::default()));
            self.show_tool_options();
            return;
        };
        let project = copy.document().project();
        // An undo could remove the edited composition: go back out.
        let path = path::prune(&self.path, project);
        if path != self.path {
            self.change_path(path);
            return self.refresh_panels();
        }
        let comp = *path.last().expect("prune keeps the root");
        let exists = |id: &NodeId| project.compositions.get(&comp).is_some_and(|c| c.nodes.contains_key(id));
        self.selection.retain(exists);
        let selection = self.selection.clone();
        let primary = selection.last().copied();
        let inspected = self.inspected.as_ref();
        self.expanded.retain(exists);
        let anim = pick_animation(project, comp, self.playhead.animation);
        let repicked = anim != self.playhead.animation;
        if repicked {
            self.playhead.pick(anim);
        }
        let shown = project.compositions.get(&comp).zip(anim).and_then(|(c, a)| c.animations.get(&a));
        let moved = shown.is_some_and(|a| self.playhead.keep_inside(a));
        if copy.prefs().hide_keys {
            self.picked_keys.clear();
        }
        self.picked_keys.retain(project.compositions.get(&comp), anim);
        let timeline = TimelineModel {
            selected: selection.clone(),
            picked: self.picked_keys.keys().clone(),
            layers_only,
            ..TimelineModel::build(project, copy.prefs(), comp, anim, &self.expanded)
        };
        let rows = project
            .compositions
            .get(&comp)
            .map(|c| {
                // As the timeline's rows are.
                let keyed = anim.and_then(|a| c.animations.get(&a)).filter(|_| !copy.prefs().hide_keys);
                tree::visible_rows(c, keyed, &self.expanded)
            })
            .unwrap_or_default();
        let layers = LayersModel { rows, selected: selection.clone() };
        let properties = PropertiesModel::build(
            project,
            &copy.display_name(),
            copy.prefs(),
            comp,
            primary,
            self.at(),
            inspected,
        )
        .with_weights(|id| self.weights(copy, id));
        if let Some(msg) = self.selection_sync.update(comp, &selection) {
            self.supervisor.send(&msg);
        }
        if repicked || moved {
            self.send_transport();
        }
        self.timeline.emit(TimelineMsg::SetModel(timeline));
        self.properties.emit(PropertiesMsg::SetModel(Box::new(properties)));
        self.timeline.emit(TimelineMsg::SetLayers(layers));
        self.refresh_library();
        self.imports.emit(ImportsMsg::SetModel(ImportsModel::build(project, copy.assets())));
        self.show_playhead();
        self.show_crumbs();
        self.update_stamp();
        self.show_tool_options();
    }

    /// Whether the edited composition shows only its layers: nothing in it is
    /// animated, and it wasn't since it was opened.
    fn layers_only(&mut self) -> bool {
        let comp = self.edited().zip(self.document.copy()).and_then(|(comp, copy)| {
            copy.document().project().compositions.get(&comp).map(|c| (comp, unanimated(c)))
        });
        comp.is_some_and(|(comp, unanimated)| layers_only(&mut self.animating, comp, unanimated))
    }

    /// Puts the timeline under the stage, or in the left column with
    /// `layers_only`, where it leaves the stage the room.
    fn place_timeline(&mut self, layers_only: bool) {
        let timeline = self.timeline.widget();
        let there = timeline.parent().is_some_and(|p| p == *self.layers_slot.upcast_ref::<gtk::Widget>());
        if layers_only != there {
            if layers_only {
                self.bottom.remove(timeline);
                self.layers_slot.append(timeline);
            } else {
                self.layers_slot.remove(timeline);
                self.bottom.add_named(timeline, Some("timeline"));
                if self.song.is_none() {
                    self.bottom.set_visible_child_name("timeline");
                }
            }
        }
        self.layers_slot.set_visible(layers_only);
        let under = !layers_only || self.song.is_some();
        let comp = self.edited();
        // The stage was fitted to the room it had.
        if self.placed_for != comp {
            self.placed_for = comp;
            self.refit = under != self.bottom.get_visible();
        }
        self.bottom.set_visible(under);
    }

    /// Shows the edited composition's timeline, with an animation to edit.
    fn animate(&mut self) {
        // The song has its place, or its key area was hidden.
        self.song = None;
        self.set_prefs(|p| p.hide_keys = false);
        self.animating = self.edited();
        let comp = self
            .edited()
            .zip(self.document.copy())
            .and_then(|(comp, copy)| copy.document().project().compositions.get(&comp));
        if comp.is_some_and(|c| c.animations.is_empty()) {
            self.edit_animation(&AnimationAsk::New);
        }
        self.refresh_panels();
    }

    /// The weights font `id` of `copy` can draw.
    fn weights(&self, copy: &WorkingCopy, id: AssetId) -> Option<(f32, f32)> {
        let bytes = copy.assets().get(id)?;
        *self.font_weights.borrow_mut().entry(id).or_insert_with(|| fonts::weights(bytes))
    }

    /// Rebuilds the Library's list from the document and the code files.
    fn refresh_library(&self) {
        let Some((copy, comp)) = self.document.copy().zip(self.edited()) else { return };
        let model = LibraryModel::build(copy.document().project(), comp, self.inspected.clone());
        self.library.emit(LibraryMsg::SetModel(model.with_code(self.code.files())));
    }

    /// Every group of the edited composition starts expanded.
    fn expand_all(&mut self) {
        let comp = self.edited();
        self.expanded = self
            .document
            .copy()
            .and_then(|c| c.document().project().compositions.get(&comp?).map(tree::expandable))
            .unwrap_or_default();
    }

    fn toggle_expand(&mut self, node: NodeId) {
        if !self.expanded.remove(&node) {
            self.expanded.insert(node);
        }
        self.refresh_panels();
    }

    fn on_layers(&mut self, out: LayersOutput) {
        match out {
            LayersOutput::Select(nodes, mode) => {
                self.selection = mode.apply(&self.selection, &nodes);
                self.inspected = None;
                self.refresh_panels();
            }
            LayersOutput::ToggleExpand(node) => self.toggle_expand(node),
            // The path being drawn comes first here too, as it does for undo.
            LayersOutput::Delete { .. } if self.pen_key(pen::Key::Delete) => {}
            LayersOutput::Delete { repeat: true, .. } => {}
            LayersOutput::Delete { cut: true, .. } => self.combine_selection(Combine::CutOut),
            LayersOutput::Delete { .. } => self.delete_selection(),
            LayersOutput::Enter(comp) => {
                let path = path::enter(&self.path, comp);
                self.edit_path(path);
            }
            LayersOutput::Move { nodes, to } => self.rearrange(&nodes, to),
            LayersOutput::Rename { node, name } => {
                self.on_properties(PropertiesOutput::Rename { node, name })
            }
            LayersOutput::ToggleFlag(node, flag) => {
                let entry = self.document.copy().and_then(|c| {
                    let project = c.document().project();
                    layers::flags_edit(
                        project,
                        self.path.last().copied().unwrap_or(project.home()),
                        &layers::flagged(&self.selection, node),
                        flag,
                    )
                });
                if let Some(entry) = entry {
                    self.submit(entry);
                }
            }
            LayersOutput::Menu { node, enters, at } => {
                // Decided only now: what this waited for may have changed the
                // selection, or taken the node.
                let comp = self
                    .edited()
                    .zip(self.document.copy())
                    .and_then(|(comp, copy)| copy.document().project().compositions.get(&comp));
                if node.is_some_and(|n| comp.is_none_or(|c| !c.nodes.contains_key(&n))) {
                    return;
                }
                if layers::menu_picks(&self.selection, node) {
                    self.select(node);
                }
                self.open_menu(enters, at);
            }
        }
    }

    /// Keeps the right-click menu to the last thing asked for. While the
    /// stage is busy, a right-click waits, and by the time its menu could open
    /// the user may have clicked elsewhere, and the menu's Delete would take
    /// that.
    fn note_menu(&mut self, msg: &AppMsg) {
        let Some(wanted) = asks_for_menu(msg) else { return };
        self.menu_wanted = wanted;
        if let Some(menu) = self.menu.take() {
            menu.close();
        }
        // A press goes straight to the stage, so it would be picked first.
        if matches!(msg, AppMsg::Press(PointerEvent::Down(_), _)) {
            self.waiting.retain(|w| !matches!(w.msg, AppMsg::RightClick(_)));
        }
    }

    /// Whether a menu may open now: nothing was asked for since, and it's not
    /// an earlier right-click's.
    fn menu_allowed(&self) -> bool {
        self.menu_wanted && !self.waiting.iter().any(|w| asks_for_menu(&w.msg) == Some(true))
    }

    /// What a right-click menu is for, with a project open.
    fn menu_target(&self) -> Option<context_menu::Target<'_>> {
        Some(context_menu::Target {
            project: self.document.copy()?.document().project(),
            comp: self.edited()?,
            at: self.at(),
            selection: &self.selection,
            clipboard: &self.clipboard,
            ready: self.document.is_ready(),
        })
    }

    /// Opens the right-click menu for the selection, at `at` in the window.
    /// `enters`: the composition of the instance clicked, if one was.
    fn open_menu(&mut self, enters: Option<CompId>, at: (f32, f32)) {
        if self.stage_held || self.pen.points > 0 {
            return;
        }
        // As any pick does, leave a Library material for the selection.
        if self.inspected.take().is_some() {
            self.refresh_panels();
        }
        if let Some(menu) = self.menu_target().map(|target| target.menu(enters)) {
            self.show_menu(at, &menu);
        }
    }

    fn show_menu(&mut self, at: (f32, f32), menu: &[Vec<context_menu::Item>]) {
        if !self.menu_allowed() {
            return;
        }
        self.menu_wanted = false;
        let input = self.input.clone();
        let chosen = move |what| input.emit(AppMsg::Menu(what));
        self.menu = Some(context_menu::show(&self.window, &self.stage_view, at, menu, chosen));
    }

    fn on_menu(&mut self, what: Do) {
        match what {
            Do::Enter(comp) => self.on_layers(LayersOutput::Enter(comp)),
            Do::Edit(comp) => self.on_library(LibraryOutput::Edit(comp)),
            Do::Arrange(what) => self.arrange(what),
            Do::Delete => self.delete_selection(),
            Do::Keys(what) => self.edit_keys(what),
            Do::Flag(flag) => {
                let entry = self.menu_target().and_then(|t| context_menu::flag_entry(&t, flag));
                if let Some(entry) = entry {
                    self.submit(entry);
                }
            }
            Do::RestFromHere { node, property, at } => {
                let (Some(copy), Some(comp)) = (self.document.copy(), self.edited()) else { return };
                match edit::rest_from_here(copy.document().project(), comp, &at, node, property) {
                    Ok(command) => self.submit(Entry::Do(command)),
                    Err(why) => self.say_keys(why),
                }
            }
            Do::ZoomFit => self.zoom_fit(),
            Do::NewComposition => self.on_library(LibraryOutput::NewComposition),
            Do::RenameComposition(comp) => self.library.emit(LibraryMsg::StartRename(comp)),
            Do::PlaceComposition(comp) => match self.place_at(self.stage_size() / 2.0) {
                Some((into, to)) => self.place(comp, into, to),
                None => self.status = NOT_READY.into(),
            },
            Do::RemoveComposition(comp) => self.on_library(LibraryOutput::RemoveComposition(comp)),
            Do::NewMaterial => self.on_library(LibraryOutput::NewMaterial),
            Do::RemoveMaterial(id) => self.on_library(LibraryOutput::RemoveMaterial(id)),
            Do::EditScene(id) => self.on_library(LibraryOutput::EditScene(id)),
            Do::Listen(id) => self.on_library(LibraryOutput::Listen(id)),
            Do::NewSound => self.on_library(LibraryOutput::NewSound),
            Do::NewSong => self.on_library(LibraryOutput::NewSong),
            Do::OpenSong(id) => self.on_library(LibraryOutput::OpenSong(id)),
            Do::Song(id, edit) => self.edit_song(id, edit),
            Do::RemoveSound(id) => self.on_library(LibraryOutput::RemoveSound(id)),
            Do::NewScene => self.on_library(LibraryOutput::NewScene),
            Do::RemoveScene(id) => self.on_library(LibraryOutput::RemoveScene(id)),
            Do::NewAction => self.on_library(LibraryOutput::NewAction),
            Do::RemoveAction(name) => self.on_library(LibraryOutput::RemoveAction(name)),
            Do::NewClock => self.on_library(LibraryOutput::NewClock),
            Do::RemoveClock(id) => self.on_library(LibraryOutput::RemoveClock(id)),
            Do::RemoveAsset(id) => self.on_library(LibraryOutput::RemoveAsset(id)),
            Do::OpenCode(file) => self.on_library(LibraryOutput::OpenCode(file)),
            Do::ShowCode(file) => self.show_code(file),
        }
    }

    /// Editing a composition from the Library (straight from the root), or
    /// showing a material; adding, renaming, or removing either.
    fn on_library(&mut self, out: LibraryOutput) {
        let Some(copy) = self.document.copy() else { return };
        let project = copy.document().project();
        match out {
            LibraryOutput::Edit(comp) => {
                let path = path::open(&self.path, comp, project);
                self.edit_path(path);
            }
            LibraryOutput::EditScene(id) => {
                let Some(scene) = project.director.states.get(&id) else { return };
                let path = path::open(&self.path, scene.comp, project);
                self.edit_path(path);
                self.inspected = Some(library::Item::Scene(id));
                self.refresh_panels();
            }
            // Edited once the stage commits it.
            LibraryOutput::NewScene if self.document.is_ready() => {
                let id = StateId::new();
                let entry = scenes::add_scene(project, id, CompId::new(), NodeId::new());
                self.pending_enter =
                    self.request(entry).map(|request| (request, LibraryOutput::EditScene(id)));
            }
            LibraryOutput::NewSound if self.document.is_ready() => {
                let id = SoundId::new();
                let entry = sounds::add_sound(project, id);
                self.inspected = Some(library::Item::Sound(id));
                self.submit(entry);
            }
            LibraryOutput::RemoveSound(id) => {
                if let Some(entry) = sounds::remove_sound(project, id) {
                    self.submit(entry);
                    self.library.emit(LibraryMsg::Removing(library::Item::Sound(id)));
                }
            }
            LibraryOutput::Listen(id) => self.supervisor.send(&ToStage::Listen(Some(Heard::Sound(id)))),
            // Opened once the stage commits it.
            LibraryOutput::NewSong if self.document.is_ready() => {
                let id = SoundId::new();
                let entry = songs::add_song(project, id);
                self.pending_enter =
                    self.request(entry).map(|request| (request, LibraryOutput::OpenSong(id)));
            }
            LibraryOutput::OpenSong(id) => {
                self.song = Some(id);
                self.inspected = Some(library::Item::Sound(id));
                self.refresh_panels();
            }
            LibraryOutput::RemoveScene(id) => match scenes::remove_scene(project, id) {
                Ok(entry) => {
                    self.submit(entry);
                    self.library.emit(LibraryMsg::Removing(library::Item::Scene(id)));
                }
                Err(why) => self.status = why,
            },
            LibraryOutput::Inspect(id) => {
                // While one song is open, another one picked opens instead.
                if let Some(library::Item::Sound(song)) = id
                    && self.song.is_some()
                    && songs::song(project, song).is_some()
                {
                    self.song = Some(song);
                }
                self.inspected = id;
                self.refresh_panels();
            }
            // Edited once the stage commits it.
            LibraryOutput::NewComposition => {
                let id = CompId::new();
                let command = edit::add_composition(project, id, NodeId::new());
                self.pending_enter =
                    self.request(Entry::Do(command)).map(|request| (request, LibraryOutput::Edit(id)));
            }
            LibraryOutput::RenameComposition(comp, name) => {
                match edit::rename_composition(project, comp, &name) {
                    Ok(command) => self.submit(Entry::Do(command)),
                    Err(CompositionError::Unchanged) => {}
                    Err(why) => self.status = why.to_string(),
                }
            }
            LibraryOutput::RemoveComposition(comp) => match edit::remove_composition(project, comp) {
                Ok(command) => {
                    self.submit(Entry::Do(command));
                    // At once: another Delete before the commit has nothing to do.
                    self.library.emit(LibraryMsg::Removing(library::Item::Composition(comp)));
                }
                Err(why) => self.status = why.to_string(),
            },
            // Shown once the stage commits it; until the stage is ready,
            // nothing is submitted, so nothing is shown.
            LibraryOutput::NewMaterial if self.document.is_ready() => {
                let id = MaterialId::new();
                let entry = properties::add_material(project, id);
                self.inspected = Some(library::Item::Material(id));
                self.submit(entry);
            }
            LibraryOutput::NewAction if self.document.is_ready() => {
                let (name, entry) = actions::add_action(project);
                self.inspected = Some(library::Item::Action(name));
                self.submit(entry);
            }
            LibraryOutput::NewClock if self.document.is_ready() => {
                let id = ClockId::new();
                let entry = clocks::add_clock(project, id);
                self.inspected = Some(library::Item::Clock(id));
                self.submit(entry);
            }
            LibraryOutput::NewMaterial
            | LibraryOutput::NewSound
            | LibraryOutput::NewSong
            | LibraryOutput::NewScene
            | LibraryOutput::NewAction
            | LibraryOutput::NewClock => {}
            LibraryOutput::RemoveAction(name) => match actions::remove_action(project, &name) {
                Ok(entry) => {
                    self.submit(entry);
                    self.library.emit(LibraryMsg::Removing(library::Item::Action(name)));
                }
                Err(why) => self.status = why,
            },
            LibraryOutput::RemoveClock(id) => match clocks::remove_clock(project, id) {
                Ok(entry) => {
                    self.submit(entry);
                    self.library.emit(LibraryMsg::Removing(library::Item::Clock(id)));
                }
                Err(why) => self.status = why,
            },
            LibraryOutput::RemoveMaterial(id) => match properties::remove_material(project, id) {
                Ok(entry) => {
                    self.submit(entry);
                    self.library.emit(LibraryMsg::Removing(library::Item::Material(id)));
                }
                Err(why) => self.status = why,
            },
            LibraryOutput::RemoveAsset(id) => match imports::remove_asset(project, id) {
                Ok(entry) => {
                    self.submit(entry);
                    self.library.emit(LibraryMsg::Removing(library::Item::Asset(id)));
                }
                Err(why) => self.status = why,
            },
            LibraryOutput::OpenCode(file) => self.input.emit(AppMsg::OpenCode(file)),
            LibraryOutput::Menu(item, at) => {
                let menu = context_menu::library_menu(
                    project,
                    self.edited(),
                    self.at(),
                    item,
                    self.document.is_ready(),
                    self.pen.points > 0,
                );
                self.show_menu(at, &menu);
            }
        }
    }

    /// The code file `id`, by its full path, with the project's folder.
    /// `None`, and the status says so, if it's gone.
    fn code_file(&mut self, id: CodeId) -> Option<(PathBuf, PathBuf)> {
        let dir = self.document.copy()?.path()?;
        // The command line's path may be relative.
        let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_owned());
        let file = self.code.files().get(id).map(|file| dir.join(&file.path)).filter(|file| file.is_file());
        if file.is_none() {
            self.status = "That file isn't there any more".into();
        }
        Some((dir, file?))
    }

    /// Opens a code file from the Library.
    fn open_code(&mut self, id: CodeId, sender: &ComponentSender<Self>) {
        let Some((dir, file)) = self.code_file(id) else { return };
        self.open_file(dir, file, None, sender);
    }

    /// Opens `file` of the project in `dir` in the user's code editor, first
    /// asking whether they trust the project.
    fn open_file(&mut self, dir: PathBuf, file: PathBuf, line: Option<u32>, sender: &ComponentSender<Self>) {
        if Trust::open().is_ok_and(|trust| trust.is_trusted(&dir)) {
            self.open_target(Target { folder: Some(dir), file, line }, sender);
        } else if self.opened_alone.as_ref() == Some(&dir) {
            self.open_target(Target { folder: None, file, line }, sender);
        } else {
            self.ask_to_open(dir, file, line, sender);
        }
    }

    /// Asks whether to trust the project in `dir` before opening `file` of it:
    /// code editors look for the project around a file, and may build it.
    fn ask_to_open(
        &mut self,
        dir: PathBuf,
        file: PathBuf,
        line: Option<u32>,
        sender: &ComponentSender<Self>,
    ) {
        let dialog = gtk::AlertDialog::builder()
            .message("Do you trust this project?")
            .detail(format!(
                "A code editor may build the project of a file it opens, which runs the project's code, and \
                 that can do anything your account can. Trust it only if you wrote it or trust who did. Play \
                 then won't ask.\n\nYou can open only the file, but some code editors find the project by \
                 themselves.\n\n{}",
                dir.display()
            ))
            .buttons(["Cancel", "Only the File", "Trust and Open"])
            .cancel_button(0)
            .default_button(0)
            .modal(true)
            .build();
        let s = sender.input_sender().clone();
        dialog.choose(Some(&self.window), None::<&gio::Cancellable>, move |answer| {
            if let Ok(answer @ 1..=2) = answer {
                s.emit(AppMsg::OpenAnswer { dir, file, line, trust: answer == 2 });
            }
        });
    }

    /// Opens `target`, with a folder if the user now trusts the project in
    /// `dir`: that's remembered.
    fn open_answer(&mut self, dir: &Path, target: Target, sender: &ComponentSender<Self>) {
        if target.folder.is_none() {
            self.opened_alone = Some(dir.to_owned());
        } else if let Err(e) = Trust::open().and_then(|list| list.set(dir, true)) {
            let why = format!("remembering that you trust this project: {e}");
            return self.alert("Could not open the file", &why);
        }
        self.open_target(target, sender);
    }

    /// Opens `target`, first asking in what if the user hasn't said yet.
    fn open_target(&mut self, target: Target, sender: &ComponentSender<Self>) {
        let s = sender.input_sender().clone();
        let Some(editor) = &self.prefs.code_editor else {
            code_editor::ask(&self.window, move |editor| {
                s.emit(AppMsg::CodeEditorChosen(editor, target.clone()));
            });
            return;
        };
        let launch = match editor.launch(&target, &code_editor::Places::here()) {
            Ok(launch) => launch,
            Err(why) => return self.code_editor_failed(&why, sender),
        };
        let Some(launch) = launch else {
            let file = gio::File::for_path(&target.file);
            let launcher = gtk::FileLauncher::new(Some(&file));
            // Or a sandboxed app could only read it.
            launcher.set_writable(true);
            launcher.launch(Some(&self.window), None::<&gio::Cancellable>, move |opened| {
                // Dismissed: the system asked what to open it with.
                if let Err(e) = opened
                    && !e.matches(gtk::DialogError::Dismissed)
                {
                    s.emit(AppMsg::CodeEditorFailed(e.message().to_owned()));
                }
            });
            return;
        };
        let started = code_editor::start(&launch, move |why| {
            // The window may have closed meanwhile.
            let _ = s.send(AppMsg::CodeEditorFailed(why));
        });
        if let Err(e) = started {
            let why = format!("{}: {e}", launch.program.display());
            return self.code_editor_failed(&why, sender);
        }
        eprintln!("opened {} with {}", target.file.display(), launch.program.display());
        let name = target.file.file_name().unwrap_or_default().to_string_lossy();
        self.status = match target.folder {
            Some(_) => format!("Opened {name} in your code editor"),
            None => format!("Opened {name} alone (project not trusted)"),
        };
        let step = self.smoke.as_mut().and_then(SmokeTest::code_opened);
        self.run_smoke_step(step, sender);
    }

    /// Says why the code editor didn't start, and offers to choose another.
    fn code_editor_failed(&mut self, why: &str, sender: &ComponentSender<Self>) {
        eprintln!("could not open the file: {why}");
        let dialog = gtk::AlertDialog::builder()
            .message("Could not open the file")
            .detail(format!("{why}\n\nYou can choose another code editor in Preferences."))
            .buttons(["Cancel", "Preferences"])
            .cancel_button(0)
            .default_button(1)
            .modal(true)
            .build();
        let s = sender.input_sender().clone();
        dialog.choose(Some(&self.window), None::<&gio::Cancellable>, move |answer| {
            if matches!(answer, Ok(1)) {
                s.emit(AppMsg::OpenPreferences);
            }
        });
    }

    /// Shows a code file in the system's file manager.
    fn show_code(&mut self, id: CodeId) {
        let Some((_, file)) = self.code_file(id) else { return };
        let window = self.window.clone();
        gtk::FileLauncher::new(Some(&gio::File::for_path(&file))).open_containing_folder(
            Some(&self.window),
            None::<&gio::Cancellable>,
            move |shown| {
                if let Err(e) = shown {
                    eprintln!("showing {}: {e}", file.display());
                    let dialog = gtk::AlertDialog::builder().message("Could not show the file").modal(true);
                    dialog.detail(e.message()).build().show(Some(&window));
                }
            },
        );
    }

    /// The composition that instance `node` of `comp` shows.
    fn shown_by(&self, comp: CompId, node: NodeId) -> Option<CompId> {
        let project = self.document.copy()?.document().project();
        match project.compositions.get(&comp)?.nodes.get(&node)?.kind {
            NodeKind::Instance(ref i) => Some(i.comp),
            _ => None,
        }
    }

    fn select(&mut self, node: Option<NodeId>) {
        self.selection = node.into_iter().collect();
        self.inspected = None;
        self.refresh_panels();
    }

    /// Deletes the selected nodes, except locked ones, as one entry.
    fn delete_selection(&mut self) {
        if !self.document.is_ready() || self.selection.is_empty() {
            return;
        }
        let (Some(copy), Some(comp)) = (self.document.copy(), self.edited()) else { return };
        match edit::remove_nodes(copy.document().project(), comp, &self.selection) {
            Some(command) => {
                self.submit(Entry::Do(command));
                // At once: another Delete before the commit has nothing to do.
                self.select(None);
                // In the outliner, GTK would focus and select another row
                // once this one goes, and the next Delete would take that.
                self.stage_view.grab_focus();
            }
            None => self.status = "Locked: unlock it in the timeline to delete it".into(),
        }
    }

    /// Whether the menu offers `what`.
    fn can_arrange(&self, what: Arrange) -> bool {
        let open = self.document.is_open() && self.pen.points == 0;
        open && match what {
            Arrange::Copy => !self.selection.is_empty(),
            Arrange::SelectAll => true,
            Arrange::Paste => self.document.is_ready() && !self.clipboard.is_empty(),
            Arrange::Cut | Arrange::Duplicate | Arrange::Restack(_) => {
                self.document.is_ready() && !self.selection.is_empty()
            }
            Arrange::Group | Arrange::MakeComposition => {
                self.document.is_ready() && !self.selection.is_empty()
            }
            Arrange::Ungroup => self.document.is_ready() && self.group_selected(),
        }
    }

    fn group_selected(&self) -> bool {
        let project = self.document.copy().map(|copy| copy.document().project());
        let comp = project.zip(self.edited()).and_then(|(p, comp)| p.compositions.get(&comp));
        comp.is_some_and(|c| {
            let group = |id| c.nodes.get(id).is_some_and(|n| matches!(n.kind, NodeKind::Group));
            self.selection.iter().any(group)
        })
    }

    /// Does an Edit menu command, as one entry at most, or says why it
    /// can't. Nothing while a drag is held or a path is being drawn.
    fn arrange(&mut self, what: Arrange) {
        if self.stage_held || self.pen.points > 0 {
            return;
        }
        let changes = !matches!(what, Arrange::Copy | Arrange::SelectAll);
        let (Some(copy), Some(comp)) = (self.document.copy(), self.edited()) else { return };
        if changes && !self.document.is_ready() {
            return;
        }
        let project = copy.document().project();
        let at = self.at();
        let selection = &self.selection;
        let done = match what {
            Arrange::SelectAll => {
                self.selection = edit::selectable_nodes(project, comp, &at);
                self.inspected = None;
                self.refresh_panels();
                return;
            }
            Arrange::Copy => edit::copy_nodes(project, comp, &at, selection).map(|clip| {
                self.status = arrange::said("Copied", clip.count());
                self.clipboard.copied(clip);
            }),
            Arrange::Cut => edit::cut_nodes(project, comp, &at, selection).map(|(clip, command)| {
                self.status = arrange::said("Cut", clip.count());
                self.clipboard.cut(clip);
                self.submit(Entry::Do(command));
                self.select(None);
                // As after Delete: the outliner's row goes too.
                self.stage_view.grab_focus();
            }),
            Arrange::Paste => {
                let Some((clip, offset)) = self.clipboard.next() else {
                    self.status = "Nothing to paste".into();
                    return;
                };
                let placed = match selection.last() {
                    None if self.clipboard.back_in_place() => {
                        edit::put_back_nodes(project, comp, &at, clip, &mut NodeId::new)
                    }
                    above => {
                        let above = above.copied();
                        edit::paste_nodes(project, comp, &at, clip, above, offset, &mut NodeId::new)
                    }
                };
                placed.map(|placed| {
                    self.clipboard.pasted();
                    self.submit_placed("Pasted", comp, placed);
                })
            }
            Arrange::Duplicate => {
                edit::duplicate_nodes(project, comp, &at, selection, arrange::STEP, &mut NodeId::new)
                    .map(|placed| self.submit_placed("Duplicated", comp, placed))
            }
            Arrange::Restack(how) => edit::restack(project, comp, selection, how).map(|command| {
                self.status = arrange::restacked(how).into();
                self.submit(Entry::Do(command));
            }),
            Arrange::Group => edit::group_nodes(project, comp, &at, selection, NodeId::new())
                .map(|made| self.submit_regrouped("Grouped", comp, made)),
            Arrange::MakeComposition => {
                edit::make_composition(project, comp, &at, selection, arrange::made_ids())
                    .map(|made| self.submit_regrouped("Made a composition", comp, made))
            }
            Arrange::Ungroup => edit::ungroup_nodes(project, comp, &at, selection)
                .map(|made| self.submit_regrouped("Ungrouped", comp, made)),
        };
        if let Err(why) = done {
            self.status = why.to_string();
        }
    }

    /// The edited composition, and the point of its space shown at `at` of
    /// the stage section, on the grid with snapping on.
    fn place_at(&self, at: Vec2) -> Option<(CompId, Vec2)> {
        let (copy, comp) = (self.document.copy()?, self.edited()?);
        let shown = self.zoom.stage_point(at, self.stage_size())?;
        let prefs = copy.prefs();
        let grid = prefs.spatial_snap.then_some(prefs.spatial_grid);
        Some((comp, point_in(copy.document().project(), comp, shown, grid)))
    }

    /// Puts an instance of `placed` on composition `comp`, at `to` in its
    /// space, and selects it, or says why it can't.
    fn place(&mut self, placed: CompId, comp: CompId, to: Vec2) {
        let shown = self.edited() == Some(comp);
        let ready = self.document.is_ready();
        if let Some(why) = cant_place(ready, self.pen.points > 0, self.stage_held, shown) {
            self.status = why.into();
            return;
        }
        let Some(copy) = self.document.copy() else { return };
        let (project, id) = (copy.document().project(), NodeId::new());
        match edit::place_composition(project, comp, &self.at(), placed, id, to) {
            Ok(command) => {
                self.status = format!("Placed {}", project.compositions[&placed].name);
                self.submit_and_select(comp, command, vec![id]);
            }
            Err(why) => self.status = why.to_string(),
        }
    }

    /// Adds a text to `comp` where the Text tool was pressed (`at`, in its
    /// root's space), selected, with its words ready to type over (EP-35).
    fn add_text(&mut self, comp: CompId, at: Vec2) {
        let shown = self.edited() == Some(comp);
        // The press this answers may still be held.
        if let Some(why) = cant_place(self.document.is_ready(), false, false, shown) {
            self.status = why.into();
            return;
        }
        // A double-click's second press, whose first added one.
        if let Some(added) = self.added_text.filter(|_| self.presses.again()) {
            if self.pending_words.is_some() {
                return; // it isn't in yet, and gets the cursor when it is
            }
            if self.selection == [added] {
                self.properties.emit(PropertiesMsg::EditWords);
                return;
            }
        }
        let Some(copy) = self.document.copy() else { return };
        let node = NodeId::new();
        let ids = (node, AssetId::new());
        let project = copy.document().project();
        let weights = |id| self.weights(copy, id);
        let Some(new) = text::new_text(project, copy.assets(), (comp, at), ids, self.text_style, weights)
        else {
            return;
        };
        if new.files.as_ref().is_some_and(|files| !self.put_assets(files)) {
            return;
        }
        self.submit_and_select(comp, new.command, vec![node]);
        self.added_text = Some(node);
        self.pending_words = self.pending_select.as_ref().map(|(request, ..)| *request);
        self.status = match new.files {
            Some(_) => "Added a text, and a font for it".into(),
            None => "Added a text".into(),
        };
    }

    /// The stage section's size, in logical pixels.
    fn stage_size(&self) -> Vec2 {
        Vec2::new(self.stage_view.width() as f32, self.stage_view.height() as f32)
    }

    /// Submits new nodes, to be selected once they're there.
    fn submit_placed(&mut self, verb: &str, comp: CompId, placed: edit::Placed) {
        self.status = arrange::said(verb, placed.nodes.len());
        self.submit_and_select(comp, placed.command, placed.nodes);
    }

    /// Submits a new group, or what was in old ones, to be selected then.
    /// Puts rows dragged in the outliner where they were dropped.
    fn rearrange(&mut self, nodes: &[NodeId], to: edit::Spot) {
        if self.stage_held || self.pen.points > 0 || !self.document.is_ready() {
            return;
        }
        let (Some(copy), Some(comp)) = (self.document.copy(), self.edited()) else { return };
        match edit::rearrange_nodes(copy.document().project(), comp, &self.at(), nodes, to) {
            Ok(Some(made)) => self.submit_regrouped("Moved", comp, made),
            Ok(None) => {}
            Err(e) => self.status = e.to_string(),
        }
    }

    fn submit_regrouped(&mut self, verb: &str, comp: CompId, made: edit::Regrouped) {
        self.status = arrange::regrouped(verb, made.cost);
        self.submit_and_select(comp, made.command, made.nodes);
        // As after Delete: the outliner's row goes, or goes into the group.
        self.stage_view.grab_focus();
    }

    fn submit_and_select(&mut self, comp: CompId, command: edit::Command, nodes: Vec<NodeId>) {
        self.inspected = None;
        let request = self.request(Entry::Do(command));
        self.pending_select = request.map(|request| (request, comp, nodes));
    }

    /// Sends something the stage may answer with an edit or a pick.
    fn send_edit(&mut self, msg: &ToStage) {
        self.supervisor.send(msg);
        self.sync();
    }

    /// Holds what `waits` until the stage is done with all sent so far.
    fn sync(&mut self) {
        // One that isn't ready may never answer, and takes no edits anyway.
        if self.document.is_ready() {
            self.sync += 1;
            self.syncing = true;
            self.supervisor.send(&ToStage::Sync(self.sync));
        }
    }

    /// Commits the field being typed in, then asks for `msg` again. The edit
    /// gets here through its panel's messages and then this one's, which all
    /// run before anything idle does.
    fn commit_field_first(&mut self, msg: AppMsg, sender: &ComponentSender<Self>) {
        self.committing = true;
        let field = properties::commit_focused(&self.window).filter(|_| !leaves(&msg));
        let (sender, mut msg) = (sender.clone(), Some(msg));
        glib::idle_add_local_full(glib::Priority::HIGH_IDLE, move || {
            // Typing goes on where it was.
            if let Some(field) = &field {
                field.resume();
            }
            if let Some(msg) = msg.take() {
                sender.input(AppMsg::Settled(Box::new(msg)));
            }
            glib::ControlFlow::Break
        });
    }

    /// Runs what waited for the stage to answer every edit, once it has. If
    /// no stage will, what was typed is lost: a save goes on without it, and
    /// leaving the document is left for the user to ask again.
    fn run_settled(&mut self, sender: &ComponentSender<Self>) {
        let mut lost = false;
        if self.stage_over && !self.settled.is_empty() {
            lost = !self.typed.is_empty() || !self.waiting.is_empty();
            self.typed.clear();
            self.waiting.clear();
        }
        while !self.syncing
            && self.waiting.is_empty()
            && self.typed.is_empty()
            && let Some(msg) = self.settled.pop_front()
        {
            if lost && leaves(&msg) {
                self.alert(
                    "The last change couldn't be made",
                    "What was being typed needs the stage, which has stopped. Use Restart Stage and type it \
                     again, or close again to go on without it.",
                );
                continue;
            }
            self.settling = true;
            SimpleComponent::update(self, msg, sender.clone());
            self.settling = false;
            if lost {
                self.status = "Went on without what was being typed: the stage has stopped".into();
            }
        }
    }

    /// Runs what waited for the stage, up to the next edit it's sent.
    fn run_waiting(&mut self, sender: &ComponentSender<Self>) {
        while !self.syncing
            && let Some(Waiting { msg, typed }) = self.waiting.pop_front()
        {
            self.replaying = true;
            let committing = std::mem::replace(&mut self.committing, typed);
            SimpleComponent::update(self, msg, sender.clone());
            self.committing = committing;
            self.replaying = false;
        }
        if !self.syncing {
            self.typed.clear();
        }
    }

    /// Gives a stage that has just loaded the document what was typed while
    /// there was none, or was sent to one that stopped before it answered.
    fn send_typed(&mut self, sender: &ComponentSender<Self>) {
        let committing = std::mem::replace(&mut self.committing, true);
        for entry in std::mem::take(&mut self.typed) {
            self.submit(entry);
        }
        self.committing = committing;
        self.run_waiting(sender);
    }

    /// Nothing sent so far will be answered: the stage it was for is gone.
    /// What was typed just before a save is kept for the next one.
    fn forget_requests(&mut self) {
        self.syncing = false;
        self.waiting.retain(|w| w.typed);
        self.pending_select = None;
        self.pending_words = None;
        self.pending_keys = None;
        self.pending_animation = None;
        self.pending_enter = None;
        // Moved keys would otherwise stay where they were let go.
        self.timeline.emit(TimelineMsg::CancelDrag);
        self.song_editor.emit(SongMsg::CancelDrag);
        // Whatever stage played it, it's not this one.
        self.heard = None;
        self.song_editor.emit(SongMsg::Heard(None));
    }

    /// What was typed was for a document that's gone.
    fn forget_typed(&mut self) {
        self.typed.clear();
        self.waiting.clear();
    }

    /// Carves the selected lines into the filled shape selected with them,
    /// as one entry, or says why it can't.
    fn carve_selection(&mut self) {
        if !self.document.is_ready() {
            return;
        }
        let (Some(copy), Some(comp)) = (self.document.copy(), self.edited()) else { return };
        let at = self.at();
        match edit::carve_lines(copy.document().project(), comp, &at, &self.selection) {
            Ok(carved) => {
                self.submit(Entry::Do(carved.command));
                self.status = "Carved: its depth is in Properties → Relief".into();
                // The lines' nodes go; what they're in now stays selected.
                self.select(Some(carved.body));
            }
            Err(why) => self.status = why.to_string(),
        }
    }

    /// Cuts the selected shapes out of what's under them, or combines them,
    /// as one entry, or says why it can't.
    fn combine_selection(&mut self, how: Combine) {
        if !self.document.is_ready() {
            return;
        }
        let (Some(copy), Some(comp)) = (self.document.copy(), self.edited()) else { return };
        let at = self.at();
        match edit::combine_shapes(copy.document().project(), comp, &at, &self.selection, how) {
            Ok(combined) => {
                self.submit(Entry::Do(combined.command));
                self.status = match (how, combined.changed.len()) {
                    (Combine::CutOut, 1) => "Cut out of the shape under it".into(),
                    (Combine::CutOut, n) => format!("Cut out of the {n} shapes under it"),
                    _ => "Combined into the lowest shape".into(),
                };
                // What was cut out is gone, as after Delete. Otherwise the
                // shape that stayed is selected.
                self.select(if how == Combine::CutOut { None } else { combined.changed.first().copied() });
                // As after Delete: the outliner's row goes too.
                self.stage_view.grab_focus();
            }
            Err(why) => self.status = why.to_string(),
        }
    }

    /// Goes on showing an action just renamed from `name` to `to`, and says
    /// that code that uses what was may need the new name too.
    fn follow_rename(&mut self, name: String, to: String) {
        // A scene or a clock can have an action's name.
        let actions = self.document.copy().map(|c| &c.document().project().actions);
        let gone = actions.is_some_and(|a| !a.contains_key(&name) && a.contains_key(&to));
        if gone && self.inspected == Some(library::Item::Action(name.clone())) {
            self.inspected = Some(library::Item::Action(to.clone()));
        }
        if self.document.copy().and_then(|c| c.path()).is_some_and(game_build::has_code) {
            self.status =
                format!("Renamed “{name}” to “{to}”. Game code that uses “{name}” needs the new name");
        }
    }

    /// Says why a field's edit can't be made, and shows what it was again.
    fn say_field(&mut self, why: String) {
        self.status = why;
        self.refresh_panels();
    }

    /// Turns a properties change into an entry for the stage (or, for the
    /// grid, a prefs change). Nothing is sent if it wouldn't change anything.
    fn on_properties(&mut self, out: PropertiesOutput) {
        if let PropertiesOutput::EditGrid(edit) = out {
            // Applied to the prefs as they are now, not as Properties last
            // showed them.
            return self.set_prefs(|p| *p = properties::grid_edit(p, edit).unwrap_or_else(|| p.clone()));
        }
        if let PropertiesOutput::Hold(at) = out {
            return self.hold(at);
        }
        if let PropertiesOutput::Listen(what) = out {
            return self.supervisor.send(&ToStage::Listen(what));
        }
        if let PropertiesOutput::EditSong(id, edit) = out {
            return self.edit_song(id, edit);
        }
        if let PropertiesOutput::OpenSong(id) = out {
            return self.on_library(LibraryOutput::OpenSong(id));
        }
        let Some(copy) = self.document.copy() else { return };
        let project = copy.document().project();
        let comp = self.path.last().copied().unwrap_or(project.home());
        let entry = match out {
            PropertiesOutput::EditValue { node, property, value, at } => {
                edit::set_values(project, comp, &at, node, &[(property, value)]).map(Entry::Do)
            }
            PropertiesOutput::SetKeyed { node, property, on, at } => {
                match edit::key_here(project, comp, &at, node, property, on) {
                    Ok(command) => Some(Entry::Do(command)),
                    Err(why) => return self.say_keys(why),
                }
            }
            PropertiesOutput::KeyMenu { node, property, at, place } => {
                let menu =
                    context_menu::property_menu(project, comp, at, node, property, self.document.is_ready());
                return self.show_menu(place, &menu);
            }
            PropertiesOutput::Hold(_) => unreachable!("handled above: it's no edit"),
            PropertiesOutput::Rename { node, name } => properties::rename(project, comp, node, &name),
            PropertiesOutput::SetTags { node, tags } => properties::set_tags_edit(project, comp, node, tags),
            PropertiesOutput::ToggleTag { node, tag } => {
                properties::toggle_tag_edit(project, comp, node, &tag)
            }
            PropertiesOutput::EditSettings(field) => properties::settings_edit(project, field),
            PropertiesOutput::EditGrid(_)
            | PropertiesOutput::Listen(_)
            | PropertiesOutput::EditSong(..)
            | PropertiesOutput::OpenSong(_) => {
                unreachable!("handled above: they aren't entries")
            }
            PropertiesOutput::EditPublish { title, output } => {
                properties::publish_edit(project, title.as_deref(), output.as_deref())
            }
            PropertiesOutput::EditLighting { owner, field } => {
                properties::lighting_edit(project, &owner, field)
            }
            PropertiesOutput::OwnLighting { scene, own } => {
                properties::scene_lighting_edit(project, scene, own)
            }
            PropertiesOutput::AssignMaterial { node, material } => {
                properties::material_assign(project, comp, node, material)
            }
            PropertiesOutput::NewMaterialFor { node } => {
                properties::assign_new_material(project, comp, node, MaterialId::new())
            }
            PropertiesOutput::EditSound { id, field } => match sounds::sound_edit(project, id, field) {
                Ok(entry) => entry,
                Err(why) => return self.say_field(why),
            },
            PropertiesOutput::EditScene { id, edit } => match scenes::scene_edit(project, id, edit) {
                Ok(entry) => entry,
                Err(why) => return self.say_field(why),
            },
            PropertiesOutput::EditAction { name, edit } => {
                // Its new name, if it got one since the panel showed it.
                let name = match &self.inspected {
                    Some(library::Item::Action(now)) if !project.actions.contains_key(&name) => now.clone(),
                    _ => name,
                };
                match actions::action_edit(project, &name, edit) {
                    Ok(entry) => entry,
                    Err(why) => return self.say_field(why),
                }
            }
            PropertiesOutput::EditClock { id, field } => match clocks::clock_edit(project, id, field) {
                Ok(entry) => entry,
                Err(why) => return self.say_field(why),
            },
            PropertiesOutput::EditMaterial { id, field } => properties::material_edit(project, id, field),
            PropertiesOutput::EditRelief { node, edit } => {
                crate::relief::relief_edit(project, comp, node, edit)
            }
            PropertiesOutput::EditPaint { node, path, edit } => {
                crate::paint::paint_edit(project, comp, node, path, edit)
            }
            PropertiesOutput::EditPlay { node, edit } => {
                edit::play_edit(project, comp, node, edit).map(Entry::Do)
            }
            PropertiesOutput::EditText { node, field } => {
                text::text_edit(project, comp, node, field, |id| self.weights(copy, id))
            }
            PropertiesOutput::EditLight { node, field } => properties::light_edit(project, comp, node, field),
        };
        if let Some(entry) = entry {
            self.text_style = text::TextStyle::edited(project, &entry).or(self.text_style);
            self.submit(entry);
        }
    }

    /// Changes song `id`, or says why it can't. Either way the panels show it
    /// as it is.
    fn edit_song(&mut self, id: SoundId, edit: SongEdit) {
        let Some(copy) = self.document.copy() else { return };
        match songs::song_edit(copy.document().project(), id, edit) {
            Ok(Some(entry)) if self.document.is_ready() => self.submit(entry),
            Ok(_) => self.refresh_panels(),
            Err(why) => self.say_field(why),
        }
    }

    fn on_song(&mut self, out: SongOutput) {
        // It may have waited until its song was closed.
        if let SongOutput::Edit(id, edit) = out {
            return self.edit_song(id, edit);
        }
        let Some(id) = self.song else {
            // It closed with something held.
            self.song_held = false;
            return;
        };
        match out {
            SongOutput::Edit(..) => unreachable!("done above"),
            SongOutput::Inspect(row) => {
                self.inspected = Some(library::Item::Instrument(id, row));
                self.refresh_panels();
            }
            SongOutput::Listen(on) => {
                self.supervisor.send(&ToStage::Listen(on.then_some(Heard::Sound(id))));
            }
            // One at a time: the song goes on instead.
            SongOutput::Note(..) if self.heard.is_some() => {}
            SongOutput::Note(instrument, note) => {
                let heard = Heard::Note { song: id, instrument: instrument as u32, note };
                self.supervisor.send(&ToStage::Listen(Some(heard)));
            }
            SongOutput::Close => {
                self.song = None;
                self.refresh_panels();
            }
            SongOutput::Held(held) => self.song_held = held,
            SongOutput::Menu { row, block, at } => {
                let Some(copy) = self.document.copy() else { return };
                let project = copy.document().project();
                let menu = context_menu::song_menu(project, id, row, block, self.document.is_ready());
                self.show_menu(at, &menu);
            }
            SongOutput::RowMenu { row, at } => {
                let menu = context_menu::instrument_menu(id, row, self.document.is_ready());
                self.show_menu(at, &menu);
            }
        }
    }

    /// Song `id` as the editor shows it, if it's one.
    fn song_model(&self, id: SoundId) -> Option<SongModel> {
        let project = self.document.copy()?.document().project();
        let song = songs::song(project, id)?.clone();
        let sound = &project.sounds[&id];
        Some(SongModel { id, name: sound.name.clone(), song, speed: project.clock_speed(sound.clock) })
    }

    /// Shows the open song in the timeline's place, or the timeline if there's
    /// none, or it's gone. The song editor gets the room its grid needs, and
    /// gives it back.
    fn show_song(&mut self) {
        let open = self.song.and_then(|id| self.song_model(id)).map(Box::new);
        self.song = open.as_ref().map(|song| song.id);
        let is = open.is_some();
        let was = std::mem::replace(&mut self.song_shown, is);
        if was || is {
            self.song_editor.emit(SongMsg::Show(open));
        }
        if was == is {
            return;
        }
        let shown = if is { "song" } else { "timeline" };
        // The timeline may be in the left column.
        if self.bottom.child_by_name(shown).is_some() {
            self.bottom.set_visible_child_name(shown);
        }
        self.song_held = false;
        // Also one that's yet to start.
        if !is {
            self.supervisor.send(&ToStage::Listen(None));
        }
        let Some(paned) = &self.main_paned else { return };
        if is {
            // As much as leaves what's above whole.
            let least = paned.start_child().map_or(0, |c| c.measure(gtk::Orientation::Vertical, -1).0);
            let to = (paned.height() * 2 / 5).max(least);
            // Nothing was under the stage yet if only layers were shown.
            let placed = self.paned_placed.replace(true);
            let now = if placed { paned.position() } else { paned.height() - TIMELINE_H };
            if now > to || !placed {
                self.paned_before = Some(now);
                paned.set_position(to.min(now));
            }
        } else if let Some(before) = self.paned_before.take() {
            paned.set_position(before);
        }
    }

    fn on_timeline(&mut self, out: TimelineOutput) {
        match out {
            TimelineOutput::Scrub(t) => self.seek(t),
            TimelineOutput::Layers(out) => self.on_layers(out),
            TimelineOutput::PickKeys(anim, keys) => {
                self.picked_keys = PickedKeys::new(anim, keys);
                self.refresh_panels();
            }
            TimelineOutput::KeysHeld(held) => self.keys_held = held,
            TimelineOutput::MoveKeys { anim, keys, by } => self.move_keys(anim, &keys, by),
            TimelineOutput::DeleteKeys => self.edit_keys(KeyEdit::Delete),
            TimelineOutput::KeysMenu { at } => {
                let (Some(copy), Some(comp)) = (self.document.copy(), self.edited()) else { return };
                // What this waited for may have taken them.
                if !self.picked_keys.is_empty() {
                    let project = copy.document().project();
                    let menu =
                        context_menu::keys_menu(project, comp, &self.picked_keys, self.document.is_ready());
                    self.show_menu(at, &menu);
                }
            }
            TimelineOutput::Animate => self.animate(),
            TimelineOutput::SetHideKeys(hide) => self.set_prefs(|p| p.hide_keys = hide),
            TimelineOutput::TogglePlay => self.toggle_play(),
            TimelineOutput::PickAnimation(id) => {
                self.playhead.pick(Some(id));
                self.send_transport();
                self.refresh_panels();
            }
            TimelineOutput::Animation(ask) => self.edit_animation(&ask),
            TimelineOutput::SetSnap(on) => self.set_prefs(|p| p.time_snap = on),
            TimelineOutput::SetGrid(tps) => self.set_prefs(|p| p.time_grid = TimeGrid::new(tps)),
        }
    }

    /// Does what the timeline's animation menu asked, as one entry, or says
    /// why it can't.
    fn edit_animation(&mut self, ask: &AnimationAsk) {
        let (Some(copy), Some(comp)) = (self.document.copy(), self.edited()) else { return };
        let project = copy.document().project();
        let new = AnimId::new();
        let mut said = ask.held(project, comp);
        let request = match ask.command(project, comp, new) {
            Ok(command) => self.request(Entry::Do(command)),
            Err(edit::AnimationError::Unchanged) => None,
            Err(why) => {
                said = Some(why.to_string());
                None
            }
        };
        match request {
            Some(request) if ask.adds() => self.pending_animation = Some((request, comp, new)),
            Some(_) => {}
            // The menu shows what was asked for: put it back.
            None => self.refresh_panels(),
        }
        if let Some(why) = said {
            self.timeline.emit(TimelineMsg::SayAnimation(why.clone()));
            self.status = why;
        }
    }

    /// Moves keys dragged on the timeline, as one entry. They stay picked.
    fn move_keys(&mut self, anim: backstage_core::AnimId, keys: &BTreeSet<edit::KeyAt>, by: Time) {
        let (Some(copy), Some(comp)) = (self.document.copy(), self.edited()) else { return };
        let moved = edit::move_keys(copy.document().project(), comp, anim, keys, by);
        let request = match moved {
            Ok((command, keys)) => {
                let request = self.request(Entry::Do(command));
                self.pending_keys = request.map(|request| (request, PickedKeys::new(anim, keys)));
                request
            }
            Err(why) => {
                self.say_keys(why);
                None
            }
        };
        // Nothing will be committed, so put them back.
        if request.is_none() {
            self.timeline.emit(TimelineMsg::CancelDrag);
        }
    }

    /// Eases or deletes the picked keys, as one entry.
    fn edit_keys(&mut self, what: KeyEdit) {
        let (Some(copy), Some(comp)) = (self.document.copy(), self.edited()) else { return };
        match self.picked_keys.command(copy.document().project(), comp, what) {
            Ok(command) => self.submit(Entry::Do(command)),
            Err(why) => self.say_keys(why),
        }
    }

    fn say_keys(&mut self, why: edit::KeysError) {
        if why == edit::KeysError::Locked {
            self.status = "Locked: unlock the node to change its keys".into();
        }
    }

    fn seek(&mut self, t: Time) {
        self.playhead.seek(t);
        self.send_transport();
        self.show_playhead();
    }

    fn toggle_play(&mut self) {
        let anim = self.shown_animation().cloned();
        self.playhead.toggle(anim.as_ref(), Instant::now());
        self.send_transport();
        self.show_playhead();
    }

    /// Editor prefs are view state (ADR 0005), not edits: the stage
    /// mirrors them, and they're saved with the project on Save.
    /// Says on the status line what a view key changed: the view, or the
    /// preview light.
    fn status_view_change(&mut self, light: bool) {
        let Some(copy) = self.document.copy() else { return };
        let Some(comp) = self.edited() else { return };
        let lit = copy.document().project().lighting_for(None, comp).is_some();
        self.status = view_status(copy.prefs(), lit, light);
    }

    /// Switches the tool, which the stage mirrors, and shows it in the
    /// strip and the status line.
    fn set_tool(&mut self, tool: Tool) {
        self.tool_strip.emit(ToolStripMsg::Show(tool));
        if tool == Tool::Grid {
            self.update_stamp();
        }
        if let Some(msg) = self.tools.set(tool) {
            self.supervisor.send(&msg);
            self.status = tool_status(tool).to_owned();
            self.show_tool_options();
        }
    }

    /// Works out the brush for the edited composition, and tells the stage if
    /// it's another.
    fn update_stamp(&mut self) {
        let Some((copy, edited)) = self.document.copy().zip(self.edited()) else {
            return;
        };
        let project = copy.document().project();
        let shown = tool_options::usable_stamp(&mut self.stamp, project, edited);
        if self.stamp_shown != shown {
            self.stamp_shown = shown;
            self.supervisor.send(&ToStage::Stamp(self.stamp_shown.clone()));
        }
    }

    fn show_tool_options(&self) {
        let (open, level_grid, compositions, used_tags) = match (self.document.copy(), self.edited()) {
            (Some(copy), Some(edited)) => {
                let project = copy.document().project();
                (
                    true,
                    copy.prefs().level_grid.clone(),
                    tool_options::paintable_compositions(project, edited),
                    project.used_tags(),
                )
            }
            _ => (false, LevelGrid::default(), Vec::new(), Vec::new()),
        };
        self.tool_options.emit(ToolOptionsModel {
            open,
            tool: self.tools.tool(),
            points: self.points,
            pen: self.pen,
            paint: self.paint,
            mode: self.draw_mode,
            stamp: self.stamp_shown.clone(),
            level_grid,
            compositions,
            used_tags,
        });
    }

    /// The path being drawn on the stage is as far as `pen` says. Once
    /// there's none, what waited for it goes on.
    fn set_pen(&mut self, pen: PenState) {
        self.pen = pen;
        self.show_tool_options();
        if let Some(then) = self.leaving.ready(pen) {
            self.input.emit(AppMsg::CheckUnsaved(then));
        }
    }

    /// Gives `key` to the path being drawn, if there is one: whether it
    /// took it.
    fn pen_key(&mut self, key: pen::Key) -> bool {
        let answer = pen::answer(self.pen, key);
        if let Some(pen::Answer::Act(action)) = answer {
            self.send_edit(&ToStage::Pen(action));
        }
        answer.is_some()
    }

    /// The document's own undo or redo has something to do, or for undo,
    /// the path being drawn has a point to take back.
    fn can_step(&self, redo: bool) -> bool {
        let drawing = self.pen.points > 0;
        self.can_edit(|c| match redo {
            true => !drawing && c.document().can_redo(),
            false => drawing || c.document().can_undo(),
        })
    }

    /// Does `action` to the points selected on the stage: whether there
    /// are any.
    fn points_action(&mut self, action: PointsAction) -> bool {
        let any = self.tools.tool() == Tool::Points && self.points.selected > 0;
        if any {
            self.send_edit(&ToStage::Points(action));
        }
        any
    }

    fn set_prefs(&mut self, change: impl FnOnce(&mut EditorPrefs)) {
        let Some(copy) = self.document.copy_mut() else { return };
        let mut prefs = copy.prefs().clone();
        change(&mut prefs);
        if let Some(msg) = copy.set_prefs(prefs) {
            self.supervisor.send(&msg);
            self.refresh_panels();
        }
    }

    /// Makes `copy` the document, keeping the running stage if it can: the
    /// stage gets the new document with `Load`. `discard` drops the old
    /// copy's unsaved edits.
    fn replace_copy(&mut self, copy: WorkingCopy, discard: bool, sender: &ComponentSender<Self>) {
        self.banner = None;
        self.stop_build();
        self.close_build_report();
        let project = copy.document().project();
        self.playhead = Playhead::new(pick_animation(project, project.home(), None));
        // Also while another scene becomes the start one.
        self.playhead.composition = Some(project.home());
        self.path = vec![project.home()];
        let handover = self.document.replace(copy, discard);
        self.forget_typed();
        self.stage_over = false;
        // A font's file may have changed on disk since.
        self.font_weights.borrow_mut().clear();
        self.forget_requests();
        self.clipboard.clear();
        self.zoom.clear();
        self.selection.clear();
        self.picked_keys.clear();
        self.inspected = None;
        self.stamp = StampBrush::default();
        self.stamp_shown = StampBrush::default();
        self.expand_all();
        self.refresh_panels();
        match handover {
            Handover::StartStage => self.start_stage(sender, true),
            // `Connected` sends it everything.
            Handover::WaitForStage => {}
            Handover::Send(load) => {
                self.supervisor.send(&load);
                if let Some(copy) = self.document.copy() {
                    self.supervisor.send(&copy.prefs_message());
                }
                self.supervisor.send(&self.tools.message());
                self.supervisor.send(&self.paint.message());
                self.supervisor.send(&ToStage::DrawMode(self.draw_mode));
                self.supervisor.send(&ToStage::Stamp(self.stamp_shown.clone()));
                let zoom = self.zoom.message();
                self.supervisor.send(&zoom);
                self.send_transport();
            }
        }
    }

    /// File → Close: drops the document and stops the stage, leaving the
    /// window with no project. `discard` drops its unsaved edits.
    fn close_project(&mut self, discard: bool, sender: &ComponentSender<Self>) {
        if !self.document.close(discard) {
            return;
        }
        self.stop_build();
        self.close_build_report();
        // With no copy, its last events are ignored: its exit won't restart it.
        self.supervisor.stop();
        self.forget_typed();
        self.forget_requests();
        self.clipboard.clear();
        self.stage_held = false;
        self.points = PointsState::default();
        self.set_pen(PenState::default());
        self.stamp = StampBrush::default();
        self.stamp_shown = StampBrush::default();
        self.zoom.clear();
        self.panning = Panning::default();
        self.cursor = CursorKind::default();
        self.stage_view.clear_frame();
        self.stage_view.set_cursor_from_name(None);
        self.selection.clear();
        self.picked_keys.clear();
        self.inspected = None;
        self.selection_sync.reset();
        self.expanded.clear();
        self.path.clear();
        self.playhead = Playhead::new(None);
        self.fps = 0;
        self.frames_this_second = 0;
        self.status = "No project".into();
        self.banner = None;
        self.refresh_panels();
        let step = self.smoke.as_mut().and_then(SmokeTest::closed);
        self.run_smoke_step(step, sender);
    }

    fn offer_restore(&mut self, candidate: Candidate, more: usize, sender: &ComponentSender<Self>) {
        if let Some(smoke) = self.smoke.as_mut() {
            let step = smoke.restore_offered();
            if step == Some(SmokeStep::Restore) {
                return self.answer_restore(candidate, RestoreChoice::Restore, sender);
            }
            return self.run_smoke_step(step, sender);
        }
        let edits =
            if candidate.unsaved == 1 { "1 edit".to_owned() } else { format!("{} edits", candidate.unsaved) };
        let when = candidate
            .modified
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .and_then(|d| glib::DateTime::from_unix_local(d.as_secs() as i64).ok())
            .and_then(|t| t.format("%b %e, %H:%M").ok())
            .map_or_else(String::new, |t| format!(" (last edit {t})"));
        let mut detail = format!("Backstage2D closed without saving {edits}{when}.");
        if more > 0 {
            detail.push_str(&format!("\n{more} more set(s) of unsaved changes will be offered next time."));
        }
        let dialog = gtk::AlertDialog::builder()
            .message(format!("Restore unsaved changes to “{}”?", candidate.name))
            .detail(detail)
            .buttons(["Not Now", "Discard", "Restore"])
            .cancel_button(0)
            .default_button(2)
            .modal(true)
            .build();
        let s = sender.clone();
        dialog.choose(Some(&self.window), None::<&gio::Cancellable>, move |answer| {
            let choice = match answer {
                Ok(2) => RestoreChoice::Restore,
                Ok(1) => RestoreChoice::Discard,
                _ => RestoreChoice::NotNow,
            };
            s.input(AppMsg::RestoreAnswer(candidate, choice));
        });
    }

    fn answer_restore(
        &mut self,
        candidate: Candidate,
        choice: RestoreChoice,
        sender: &ComponentSender<Self>,
    ) {
        match choice {
            RestoreChoice::NotNow => {}
            RestoreChoice::Restore => match WorkingCopy::restore(&candidate.dir) {
                Ok(copy) => {
                    eprintln!("restored {} entries from {}", copy.document().seq(), candidate.dir.display());
                    // The fresh startup copy has nothing worth keeping.
                    self.replace_copy(copy, true, sender);
                }
                Err(e) => self.alert("Could not restore the unsaved changes", &e),
            },
            RestoreChoice::Discard => {
                let dialog = gtk::AlertDialog::builder()
                    .message(format!("Discard unsaved changes to “{}”?", candidate.name))
                    .detail("This can't be undone.")
                    .buttons(["Cancel", "Discard"])
                    .cancel_button(0)
                    .default_button(0)
                    .modal(true)
                    .build();
                let s = sender.clone();
                dialog.choose(Some(&self.window), None::<&gio::Cancellable>, move |answer| {
                    if matches!(answer, Ok(1)) {
                        s.input(AppMsg::DeleteRecovery(candidate.dir));
                    }
                });
            }
        }
    }

    /// Save: to the project's path, or Save As if it has none.
    fn save(&mut self, then: Option<Then>, sender: &ComponentSender<Self>) {
        match self.document.copy().map(|c| c.path().map(Path::to_owned)) {
            None => {}
            Some(Some(dir)) => self.save_to(&dir, then, sender),
            Some(None) => self.save_as(then, sender),
        }
    }

    /// File → Import…: picks an SVG or a font to import.
    fn import(&mut self, sender: &ComponentSender<Self>) {
        if !self.document.is_open() {
            return;
        }
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        let (svg, fonts) = (vec!["svg", "svgz"], fonts::EXTENSIONS.to_vec());
        for (name, suffixes) in [
            ("SVG images and fonts", [svg.clone(), fonts.clone()].concat()),
            ("SVG images", svg),
            ("Fonts", fonts),
        ] {
            let filter = gtk::FileFilter::new();
            filter.set_name(Some(name));
            suffixes.iter().for_each(|s| filter.add_suffix(s));
            filters.append(&filter);
        }
        let dialog = gtk::FileDialog::builder().title("Import").modal(true).filters(&filters).build();
        let s = sender.clone();
        dialog.open(Some(&self.window), None::<&gio::Cancellable>, move |picked| {
            if let Some(path) = picked.ok().and_then(|f| f.path()) {
                s.input(AppMsg::ImportPath(path));
            }
        });
    }

    /// Imports the file at `path`: a font into the Library, or an SVG into
    /// the edited composition. An SVG's bytes go to the stage first, then one
    /// entry adds the source, the composition, and an instance on top, which
    /// is selected once it commits.
    fn import_path(&mut self, path: &Path) {
        let Some(edited) = self.edited() else { return };
        if !self.document.is_ready() {
            return self.alert("Could not import", "The stage isn't ready yet; try again in a moment.");
        }
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) => return self.alert("Could not import", &format!("{}: {e}", path.display())),
        };
        let Some(copy) = self.document.copy_mut() else { return };
        let file_name = path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        if path.extension().is_some_and(|e| e.to_str().is_some_and(fonts::is_font_file)) {
            let project = copy.document().project();
            let imported = import::font_entry(project, copy.assets(), &bytes, &file_name, AssetId::new());
            return match imported {
                Ok(font) => self.import_font(font, path),
                Err(e) => self.alert("Could not import", &format!("{}: {e}", path.display())),
            };
        }
        let mut nodes = NodeId::new;
        let ids = import::Ids {
            asset: AssetId::new(),
            comp: CompId::new(),
            placed: NodeId::new(),
            nodes: &mut nodes,
        };
        let imported = match import::import_entry(copy.document().project(), edited, &bytes, &file_name, ids)
        {
            Ok(imported) => imported,
            Err(e) => return self.alert("Could not import", &format!("{}: {e}", path.display())),
        };
        if !self.put_assets(&imported.files) {
            return;
        }
        if let Some((request, message)) = self.document.submit(imported.entry) {
            self.pending_select = Some((request, edited, vec![imported.placed]));
            self.send_edit(&message);
        }
        eprintln!("importing {}", path.display());
        if let Some(text) = import::warnings_text(&imported.warnings) {
            self.alert(&format!("Imported {file_name}, with changes"), &text);
        }
    }

    fn import_font(&mut self, font: import::FontImport, path: &Path) {
        if !self.put_assets(&font.files) {
            return;
        }
        self.submit(font.entry);
        self.status = format!("Imported the font “{}”", font.name);
        eprintln!("importing {}", path.display());
        if let Some(warning) = &font.warning {
            self.alert("Check this font's licence", warning);
        }
    }

    /// Keeps `files` and sends them to the stage, for an entry about to
    /// declare them. `false`, and an alert, if they can't be added.
    fn put_assets(&mut self, files: &AssetFiles) -> bool {
        let Some(copy) = self.document.copy_mut() else { return false };
        match copy.put_assets(files) {
            Ok(message) => self.supervisor.send(&message),
            Err(PutError::AutosaveFailed { message, error }) => {
                eprintln!("autosave failed: {error}");
                self.banner =
                    Some(format!("Autosave failed: {error}\nEdits from now on are only in memory."));
                self.supervisor.send(&message);
            }
            Err(e @ (PutError::Conflict(_) | PutError::TooLarge { .. })) => {
                self.alert("Could not import", &e.to_string());
                return false;
            }
        }
        true
    }

    fn save_as(&mut self, then: Option<Then>, sender: &ComponentSender<Self>) {
        let Some(copy) = self.document.copy() else { return };
        let dialog = gtk::FileDialog::builder()
            .title("Save Project As")
            .initial_name(format!("{}.{}", copy.display_name(), working_copy::PROJECT_EXTENSION))
            .modal(true)
            .build();
        let s = sender.clone();
        dialog.save(Some(&self.window), None::<&gio::Cancellable>, move |picked| {
            // Cancelling also cancels whatever the save was for.
            if let Some(path) = picked.ok().and_then(|f| f.path()) {
                s.input(AppMsg::SaveTo(path, then));
            }
        });
    }

    fn save_to(&mut self, dir: &Path, then: Option<Then>, sender: &ComponentSender<Self>) {
        let Some(copy) = self.document.copy_mut() else { return };
        let from = copy.path().map(Path::to_owned);
        let result = copy.save_to(dir);
        let saved = match result {
            Ok(()) => true,
            Err(SaveToError::AutosaveFailed(e)) => {
                eprintln!("autosave failed: {e}");
                self.banner = Some(format!("Autosave failed: {e}\nEdits from now on are only in memory."));
                true
            }
            Err(e @ (SaveToError::Project(_) | SaveToError::Code(_))) => {
                self.alert("Could not save", &e.to_string());
                false
            }
        };
        if saved {
            eprintln!("saved to {}", dir.display());
            carry_trust(from.as_deref(), dir);
            self.sync_add_game_code();
            // A build, or its report, is of the code in the old folder.
            if from.as_deref() != Some(dir) {
                self.stop_build();
                self.close_build_report();
                // The Library lists the code in the new one.
                self.refresh_panels();
            }
            if let Some(then) = then {
                self.proceed(then, false, sender);
            }
        }
        let step = self.smoke.as_mut().and_then(|s| s.saved(saved));
        self.run_smoke_step(step, sender);
    }

    /// File → Publish: the movie goes where the publish settings say, or,
    /// for an untitled project, where the user picks. A project with game
    /// code becomes a game instead.
    fn publish(&mut self, sender: &ComponentSender<Self>) {
        let Some(copy) = self.document.copy() else { return };
        if let Some(dir) = copy.path().filter(|dir| game_build::has_code(dir)).map(Path::to_owned) {
            return self.publish_game(&dir, sender);
        }
        if let Some(path) = backstage_core::movie_path(copy.path(), &copy.document().project().publish) {
            return self.publish_to(&path);
        }
        let dialog = gtk::FileDialog::builder()
            .title("Publish Game")
            .initial_name(format!("{}.{}", copy.display_name(), backstage_core::MOVIE_EXTENSION))
            .modal(true)
            .build();
        let s = sender.clone();
        dialog.save(Some(&self.window), None::<&gio::Cancellable>, move |picked| {
            if let Some(path) = picked.ok().and_then(|f| f.path()) {
                s.input(AppMsg::PublishTo(path));
            }
        });
    }

    /// Publishes the project in `dir`, unsaved edits included, as a game: a
    /// folder with its program and its movie. Builds the program first, once
    /// the user has said its code may run. [`Self::game_built`] carries on.
    fn publish_game(&mut self, dir: &Path, sender: &ComponentSender<Self>) {
        self.stop_build();
        let Some(copy) = self.document.copy() else { return };
        if !Trust::open().is_ok_and(|trust| trust.is_trusted(dir)) {
            return self.ask_to_trust(dir.to_owned(), Purpose::Publish, sender);
        }
        // Now, not after a build of some minutes: this is what was asked for.
        let project = copy.document().project();
        let movie = match backstage_core::publish(project, copy.assets()) {
            Ok(movie) => movie,
            Err(e) => return self.alert("Could not publish", &e.to_string()),
        };
        // The command line's path may be relative, and have no name (`.`).
        let to = std::path::absolute(dir).ok().and_then(|dir| Destination::of(&dir, &project.publish));
        let Some(to) = to else {
            return self.alert("Could not publish", "The project's folder has no name to give the game.");
        };
        if let Err(e) = to.check() {
            return self.alert("Could not publish", &e.to_string());
        }
        self.close_build_report();
        self.build_game(dir, Some(Publishing { to, movie }), sender);
    }

    /// Writes the game that was built to publish it.
    fn write_game(&mut self, game: &BuiltGame, publishing: &Publishing, sender: &ComponentSender<Self>) {
        let Publishing { to, movie } = publishing;
        if let Err(e) = to.write(&game.program, movie) {
            self.status = "The game wasn't published".into();
            return self.alert("Could not publish", &e.to_string());
        }
        eprintln!("published the game {}", to.folder.display());
        let name = to.folder.file_name().unwrap_or(to.folder.as_os_str()).to_string_lossy();
        self.status = format!("Published {name}");
        let step = self.smoke.as_mut().and_then(SmokeTest::game_published);
        self.run_smoke_step(step, sender);
    }

    /// Play: publishes the editor's copy, unsaved edits included, to a
    /// temporary movie and runs the player on it, replacing any running
    /// one. A project with game code is built first and run in its own game,
    /// once the user has said its code may run. Needs no stage.
    fn play(&mut self, sender: &ComponentSender<Self>) {
        // Stop the old player before overwriting the movie it plays, and
        // the old build before it starts a player.
        self.stop_build();
        let Some(copy) = self.document.copy() else { return };
        self.player.stop();
        let project = copy.document().project();
        let code = copy.path().filter(|dir| game_build::has_code(dir)).map(Path::to_owned);
        if let Some(dir) = &code
            && !Trust::open().is_ok_and(|trust| trust.is_trusted(dir))
        {
            return self.ask_to_trust(dir.clone(), Purpose::Play, sender);
        }
        let movie = match backstage_protocol::runtime_dir() {
            Ok(dir) => crate::play::movie_path(&dir, std::process::id()),
            Err(e) => return self.alert("Could not play", &e.to_string()),
        };
        if let Err(e) = backstage_core::publish_to(project, copy.assets(), &movie) {
            return self.alert("Could not play", &e.to_string());
        }
        self.close_build_report();
        match code {
            Some(dir) => self.build_game(&dir, None, sender),
            None => self.start_player(None, &movie, sender),
        }
    }

    /// File → Add Game Code: a game that does nothing yet, in the project's
    /// folder, for the user to go on from. An untitled project is saved
    /// first.
    fn add_game_code(&mut self, sender: &ComponentSender<Self>) {
        let Some(copy) = self.document.copy() else { return };
        let Some(dir) = copy.path().map(Path::to_owned) else {
            return self.save_as(Some(Then::AddGameCode), sender);
        };
        let added = Engine::of_this_editor().and_then(|engine| starter::add_code(&dir, &engine));
        self.sync_add_game_code();
        if let Err(e) = added {
            return self.alert("Could not add game code", &e.to_string());
        }
        copy.write_names();
        eprintln!("added game code to {}", dir.display());
        self.status = format!("Added game code: {}", starter::GAME_FILE);
        // The code is ours, so Play needn't ask. If this fails, it does.
        if let Err(e) = Trust::open().and_then(|trust| trust_unasked(&trust, &dir)) {
            eprintln!("trusted projects: {e}");
        }
        let step = self.smoke.as_mut().and_then(SmokeTest::code_added);
        self.run_smoke_step(step, sender);
    }

    /// Add Game Code is for a project without any.
    fn sync_add_game_code(&self) {
        let without = |copy: &WorkingCopy| !copy.path().is_some_and(game_build::has_code);
        let action = self.window.lookup_action(AddGameCodeAction::NAME);
        if let Some(action) = action.and_then(|a| a.downcast::<gio::SimpleAction>().ok()) {
            action.set_enabled(self.document.copy().is_some_and(without));
        }
    }

    /// Stops the build Play or Publish is waiting for, if any, and stops saying that
    /// it's building.
    fn stop_build(&mut self) {
        if self.builds.current().is_some() {
            self.builds.stop();
            self.publishing = None;
            self.build_strip.hide();
            self.status = "Build stopped".into();
        }
    }

    fn close_build_report(&mut self) {
        if let Some(window) = self.build_report.take() {
            window.destroy();
        }
    }

    /// Building needs Rust, and there's none: says how to get it.
    fn rust_is_missing(&mut self, purpose: Purpose, sender: &ComponentSender<Self>) {
        eprintln!("cargo wasn't found");
        let dialog = gtk::AlertDialog::builder()
            .message("This project needs Rust")
            .detail(build_view::missing_rust(std::env::consts::OS))
            .buttons(["Cancel", "Get Rust", "Try Again"])
            .cancel_button(0)
            .default_button(1)
            .modal(true)
            .build();
        let s = sender.clone();
        let window = self.window.clone();
        dialog.choose(Some(&self.window), None::<&gio::Cancellable>, move |answer| match answer {
            Ok(1) => gtk::UriLauncher::new(build_view::GET_RUST).launch(
                Some(&window),
                None::<&gio::Cancellable>,
                |opened| {
                    if let Err(e) = opened {
                        eprintln!("opening {}: {e}", build_view::GET_RUST);
                    }
                },
            ),
            Ok(2) => s.input(asked_for(purpose)),
            _ => {}
        });
        let step = self.smoke.as_mut().and_then(SmokeTest::rust_missing);
        self.run_smoke_step(step, sender);
    }

    /// Asks whether Play and Publish may build and run the code of the
    /// project in `dir`.
    fn ask_to_trust(&mut self, dir: PathBuf, purpose: Purpose, sender: &ComponentSender<Self>) {
        // The command line's path may be relative: say which folder it is.
        let full = std::path::absolute(&dir).unwrap_or_else(|_| dir.clone());
        let (message, does, button) = match purpose {
            Purpose::Play => (
                "Build and run this project's code?",
                "Playing this project builds and runs the Rust code in its folder, which can do anything your \
                 account can.",
                "Build and Run",
            ),
            Purpose::Publish => (
                "Build this project's code?",
                "Publishing this project builds the Rust code in its folder. Code can run while it's built, \
                 and can do anything your account can. Play will run it without asking again.",
                "Build and Publish",
            ),
        };
        let dialog = gtk::AlertDialog::builder()
            .message(message)
            .detail(format!("{does} Go on only if you wrote it or trust who did.\n\n{}", full.display()))
            .buttons(["Cancel", button])
            .cancel_button(0)
            .default_button(0)
            .modal(true)
            .build();
        let s = sender.clone();
        dialog.choose(Some(&self.window), None::<&gio::Cancellable>, move |answer| {
            if matches!(answer, Ok(1)) {
                s.input(AppMsg::TrustCode(dir, purpose));
            }
        });
    }

    /// The user trusts the project in `dir`: remembers it, and plays or
    /// publishes.
    fn trust_code(&mut self, dir: &Path, purpose: Purpose, sender: &ComponentSender<Self>) {
        if self.document.copy().and_then(|c| c.path()) != Some(dir) {
            return; // Another project opened meanwhile.
        }
        match Trust::open().and_then(|trust| trust.set(dir, true)) {
            Ok(()) => sender.input(asked_for(purpose)),
            Err(e) => self
                .alert("Could not build the game", &format!("remembering that you trust this project: {e}")),
        }
    }

    /// Builds the game of the project in `dir`: to publish it, or to play
    /// the movie that's written. [`Self::game_built`] carries on.
    fn build_game(&mut self, dir: &Path, publishing: Option<Publishing>, sender: &ComponentSender<Self>) {
        let purpose = if publishing.is_some() { Purpose::Publish } else { Purpose::Play };
        let Some(cargo) = game_build::find_cargo() else {
            return self.rust_is_missing(purpose, sender);
        };
        let folders =
            backstage_protocol::dirs::cache_dir().and_then(|cache| Ok((cache, dir.canonicalize()?)));
        let target = match folders {
            Ok((cache, full)) => game_build::target_dir(&cache, &full),
            Err(e) => return self.alert("Could not build the game", &e.to_string()),
        };
        let s = sender.input_sender().clone();
        let started = self.builds.start(&cargo, dir, &target, purpose, move |build, event| {
            // The window may have closed meanwhile.
            let _ = s.send(AppMsg::Build { build, event });
        });
        match started {
            Ok(build) => {
                eprintln!("building {} (build {build}) in {}", dir.display(), target.display());
                self.publishing = publishing;
                self.status = "Building the game…".into();
                self.build_strip.show();
            }
            Err(e) => self.alert("Could not build the game", &e.to_string()),
        }
    }

    fn game_built(
        &mut self,
        build: u64,
        result: Result<BuiltGame, BuildFailure>,
        sender: &ComponentSender<Self>,
    ) {
        if !self.builds.finish(build) {
            return; // Stopped or replaced.
        }
        self.build_strip.hide();
        let publishing = self.publishing.take();
        let purpose = if publishing.is_some() { Purpose::Publish } else { Purpose::Play };
        match result {
            Ok(game) => match (publishing, backstage_protocol::runtime_dir()) {
                (Some(publishing), _) => self.write_game(&game, &publishing, sender),
                (None, Ok(dir)) => {
                    let movie = crate::play::movie_path(&dir, std::process::id());
                    self.start_player(Some(&game), &movie, sender);
                }
                (None, Err(e)) => self.alert("Could not play", &e.to_string()),
            },
            Err(why) => {
                self.status = "The game didn't build".into();
                // The folder that was built: Save As and opening another
                // project stop the build.
                let folder = self.document.copy().and_then(|c| c.path()).unwrap_or(Path::new(""));
                let folder = std::path::absolute(folder).unwrap_or_else(|_| folder.to_owned());
                let (open, again) = (sender.clone(), sender.clone());
                let report = Report::new(folder, purpose, why);
                self.close_build_report();
                self.build_report = Some(build_view::show_report(
                    &self.window,
                    report,
                    move |file, line| open.input(AppMsg::OpenCodeAt(file.to_owned(), line)),
                    move || again.input(asked_for(purpose)),
                ));
                let step = self.smoke.as_mut().and_then(SmokeTest::build_failed);
                self.run_smoke_step(step, sender);
            }
        }
    }

    /// Starts `game`, or the plain player, on `movie`.
    fn start_player(&mut self, game: Option<&BuiltGame>, movie: &Path, sender: &ComponentSender<Self>) {
        let Some(copy) = self.document.copy() else { return };
        let project = copy.document().project();
        let name = copy.display_name();
        let movie_ok = self.smoke.is_some().then(|| {
            let read = std::fs::read(movie).ok().and_then(|bytes| backstage_core::read_movie(&bytes).ok());
            read.is_some_and(|read| read.project == backstage_core::movie::strip_for_publishing(project))
        });
        let s = sender.clone();
        let emit = move |run, event| s.input(AppMsg::Player { run, event });
        let started = match (game, copy.path()) {
            (Some(game), Some(folder)) => self.player.start_game(game, folder, movie, emit),
            _ => self.player.start(movie, emit),
        };
        match started {
            Ok(run) => {
                eprintln!("playing {} (run {run})", movie.display());
                self.status = format!("Playing {name}");
                let step = self.smoke.as_mut().and_then(|s| s.played(run, movie_ok.unwrap_or(false)));
                self.run_smoke_step(step, sender);
            }
            Err(e) => self.alert("Could not play", &format!("starting the player: {e}")),
        }
    }

    /// Publishes the editor's copy, unsaved edits included, to `path`.
    fn publish_to(&mut self, path: &Path) {
        let Some(copy) = self.document.copy() else { return };
        match backstage_core::publish_to(copy.document().project(), copy.assets(), path) {
            Ok(()) => {
                eprintln!("published {}", path.display());
                let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
                self.status = format!("Published {name}");
            }
            Err(e) => self.alert("Could not publish", &e.to_string()),
        }
    }

    /// File → Publish for Web…: goes on at once, or, since the web version of
    /// a project with game code plays without it, once the user agrees.
    fn publish_web(&mut self, sender: &ComponentSender<Self>) {
        let Some(copy) = self.document.copy() else { return };
        if !copy.path().is_some_and(game_build::has_code) {
            return self.choose_web_folder(sender);
        }
        let dialog = gtk::AlertDialog::builder()
            .message("Publish without the game code?")
            .detail(
                "Publish for Web can't include a project's game code yet. The web version will show its \
                 scenes and animations, but nothing the code does.",
            )
            .buttons(["Cancel", "Publish Without Code"])
            .cancel_button(0)
            .default_button(0)
            .modal(true)
            .build();
        let s = sender.clone();
        dialog.choose(Some(&self.window), None::<&gio::Cancellable>, move |answer| {
            if matches!(answer, Ok(1)) {
                s.input(AppMsg::PublishWebWithoutCode);
            }
        });
    }

    /// Verifies the prebuilt web player runtime exists,
    /// then asks where to write the static WebGPU/WASM bundle folder.
    fn choose_web_folder(&mut self, sender: &ComponentSender<Self>) {
        let Some(copy) = self.document.copy() else { return };
        let exe = std::env::current_exe().unwrap_or_default();
        let env_dir = std::env::var_os(web_publish::RUNTIME_ENV).map(PathBuf::from);
        let runtime = match web_publish::find_runtime_dir(&exe, env_dir.as_deref()) {
            Ok(dir) => dir,
            Err(e) => return self.alert("Could not publish for Web", &e.to_string()),
        };
        let mut builder = gtk::FileDialog::builder()
            .title("Publish for Web")
            .initial_name(web_publish::default_folder_name(&copy.display_name()))
            .modal(true);
        if let Some(parent) = copy.path().and_then(Path::parent) {
            builder = builder.initial_folder(&gio::File::for_path(parent));
        }
        let dialog = builder.build();
        let s = sender.clone();
        dialog.save(Some(&self.window), None::<&gio::Cancellable>, move |picked| {
            if let Some(output) = picked.ok().and_then(|f| f.path()) {
                s.input(AppMsg::PublishWebTo { runtime: runtime.clone(), output });
            }
        });
    }

    /// Writes a self-contained WebGPU/WASM bundle (runtime + `movie.bs2m`)
    /// into `output`.
    fn publish_web_to(&mut self, runtime: &Path, output: &Path) {
        let Some(copy) = self.document.copy() else { return };
        match web_publish::publish_web(copy.document().project(), copy.assets(), runtime, output) {
            Ok(()) => {
                eprintln!("published web bundle {}", output.display());
                let name = output.file_name().unwrap_or(output.as_os_str()).to_string_lossy();
                self.status = format!("Published web bundle {name}");
            }
            Err(e) => self.alert("Could not publish for Web", &e.to_string()),
        }
    }

    /// Whether an edit can be sent now, and `f` allows it.
    fn can_edit(&self, f: impl Fn(&WorkingCopy) -> bool) -> bool {
        self.document.is_ready() && self.document.copy().is_some_and(f)
    }

    /// Asks the stage to apply `entry`. The copy changes when it's committed.
    fn submit(&mut self, entry: Entry) {
        self.request(entry);
    }

    /// `submit`, giving the request's number if it was sent.
    fn request(&mut self, entry: Entry) -> Option<u64> {
        // Asking to save twice while there's no stage is still one edit.
        if self.committing && !self.typed.contains(&entry) {
            self.typed.push(entry.clone());
        }
        let (request, message) = self.document.submit(entry)?;
        self.send_edit(&message);
        Some(request)
    }

    fn run_smoke_step(&mut self, step: Option<SmokeStep>, sender: &ComponentSender<Self>) {
        match step {
            None => {}
            // The stage hasn't answered the last fit yet: the framing that
            // does runs it (the test's own timeout covers one that never
            // comes).
            Some(step @ SmokeStep::StageInput { .. }) if self.zoom.framing().is_none() => {
                self.smoke_waiting = Some(step);
            }
            Some(SmokeStep::StageInput { target, drag_to, shift }) => {
                let result = self.smoke_input(target, drag_to, shift);
                if let Err(why) = result {
                    self.run_smoke_step(Some(SmokeStep::Fail(why)), sender);
                }
            }
            Some(SmokeStep::Nudge) => {
                // Without real input: what Shift+Right does to the first node.
                let first = self.document.copy().and_then(|c| {
                    let comp = c.document().project().compositions.get(&self.edited()?)?;
                    comp.root_node()?.children.first().copied()
                });
                self.selection = first.into_iter().collect();
                self.refresh_panels();
                self.update_nudge(10.0, 0.0);
            }
            Some(SmokeStep::Scrub(t)) => {
                // The same path as dragging on the timeline.
                self.on_timeline(TimelineOutput::Scrub(t));
                let step = self.smoke.as_mut().and_then(SmokeTest::scrubbed);
                self.run_smoke_step(step, sender);
            }
            Some(SmokeStep::Select) => {
                // The same path as clicking the last row in the outliner.
                let first = self.document.copy().and_then(|c| {
                    let comp = c.document().project().home_composition()?;
                    comp.root_node()?.children.first().copied()
                });
                self.on_layers(LayersOutput::Select(first.into_iter().collect(), PickMode::Replace));
                let step = self.smoke.as_mut().and_then(|s| s.selected(!self.selection.is_empty()));
                self.run_smoke_step(step, sender);
            }
            Some(SmokeStep::Enter) => {
                // Into the first instance's composition, as a double-click in
                // the Library does, and back out with the root crumb.
                let target = self.document.copy().and_then(|c| {
                    let comp = c.document().project().home_composition()?;
                    comp.root_node()?.children.iter().find_map(|n| match &comp.nodes.get(n)?.kind {
                        NodeKind::Instance(i) => Some(i.comp),
                        _ => None,
                    })
                });
                let entered = target.is_some_and(|comp| {
                    self.on_library(LibraryOutput::Edit(comp));
                    self.edited() == Some(comp) && self.path.len() == 2
                });
                self.edit_path(path::go_to(&self.path, 0));
                let back = self.path.len() == 1;
                let step = self.smoke.as_mut().and_then(|s| s.entered(entered && back));
                // The way back out fits: a click waits for its answer.
                self.run_smoke_step(step, sender);
            }
            // Through the menus' action, which reaches the document when no
            // text field has focus.
            Some(SmokeStep::Undo) => {
                if gtk::prelude::WidgetExt::activate_action(&self.window, "win.undo", None).is_err() {
                    self.run_smoke_step(Some(SmokeStep::Fail("no win.undo action".into())), sender);
                }
            }
            // Carried out by `offer_restore`, which has the candidate.
            Some(SmokeStep::Restore) => {}
            Some(SmokeStep::Save) => match self.document.copy().and_then(|c| c.path().map(Path::to_owned)) {
                Some(dir) => self.save_to(&dir, None, sender),
                None => self.run_smoke_step(Some(SmokeStep::Fail("the project has no path".into())), sender),
            },
            Some(SmokeStep::New) => self.smoke_shortcut("n", AppMsg::New, sender),
            Some(SmokeStep::Close) => self.smoke_shortcut("w", AppMsg::Close, sender),
            Some(SmokeStep::Play) => self.smoke_shortcut("enter", AppMsg::Play, sender),
            Some(SmokeStep::Publish) => sender.input(AppMsg::Publish),
            Some(SmokeStep::AddGameCode) => {
                // As its menu item does, if that's enabled.
                if gtk::prelude::WidgetExt::activate_action(&self.window, "win.add-game-code", None).is_err()
                {
                    let why = "File → Add Game Code is disabled".into();
                    self.run_smoke_step(Some(SmokeStep::Fail(why)), sender);
                }
            }
            Some(SmokeStep::PlayAgain) => sender.input(AppMsg::Play),
            Some(SmokeStep::CheckPlaying) => {
                let s = sender.clone();
                glib::timeout_add_local_once(Duration::from_millis(1500), move || {
                    s.input(AppMsg::SmokeCheckPlaying)
                });
            }
            // Long enough for the strip to show the time, and for the test
            // project's build script to start.
            Some(SmokeStep::StopBuild) => {
                let s = sender.clone();
                glib::timeout_add_local_once(Duration::from_millis(2500), move || {
                    s.input(AppMsg::SmokeStopBuild)
                });
            }
            Some(SmokeStep::CopyErrors) => {
                let s = sender.clone();
                glib::timeout_add_local_once(Duration::from_millis(2000), move || {
                    s.input(AppMsg::SmokeCopyErrors)
                });
            }
            Some(SmokeStep::OpenError) => {
                if let Err(why) = self.smoke_click_error() {
                    self.run_smoke_step(Some(SmokeStep::Fail(why)), sender);
                }
            }
            Some(SmokeStep::SaveAs) => {
                let report = self.build_report.as_ref().map(|w| w.downgrade());
                let Some(dir) =
                    self.document.copy().and_then(|c| c.path()).map(|p| p.with_extension("copy.bs2d"))
                else {
                    return self
                        .run_smoke_step(Some(SmokeStep::Fail("the project has no path".into())), sender);
                };
                self.save_to(&dir, None, sender);
                // What GTK still has queued for the window may hold it.
                let s = sender.clone();
                glib::timeout_add_local_once(Duration::from_millis(500), move || {
                    let gone = report.is_some_and(|w| w.upgrade().is_none());
                    s.input(AppMsg::SmokeReportGone(gone));
                });
            }
            Some(SmokeStep::OpenCode) => {
                // The code comes last in the Library.
                let rows = self.document.copy().zip(self.edited()).map(|(copy, comp)| {
                    let model = LibraryModel::build(copy.document().project(), comp, None);
                    model.with_code(self.code.files()).rows.len()
                });
                self.library.emit(LibraryMsg::DoubleClicked(rows.unwrap_or(0).saturating_sub(1)));
            }
            Some(SmokeStep::ShowCode) => {
                let s = sender.clone();
                glib::timeout_add_local_once(Duration::from_millis(500), move || {
                    s.input(AppMsg::SmokeShot("code", Some(SmokeStep::Pass)))
                });
            }
            Some(SmokeStep::ShowMissingRust) => {
                let s = sender.clone();
                glib::timeout_add_local_once(Duration::from_millis(700), move || {
                    s.input(AppMsg::SmokeShot("no-rust", Some(SmokeStep::Pass)))
                });
            }
            Some(SmokeStep::Reopen) => {
                // Long enough for the stopped stage's exit to arrive, and
                // for a wrongly scheduled restart (750 ms) to start.
                let s = sender.clone();
                glib::timeout_add_local_once(Duration::from_millis(1500), move || {
                    s.input(AppMsg::SmokeReopen)
                });
            }
            Some(SmokeStep::OpenSample) => {
                // Long enough for the window to be laid out, and for a stage
                // that shouldn't have started to start.
                let s = sender.clone();
                glib::timeout_add_local_once(Duration::from_millis(1500), move || {
                    s.input(AppMsg::SmokeOpenSample)
                });
            }
            Some(SmokeStep::PressNew) => {
                // Long enough for the welcome screen to be back.
                let s = sender.clone();
                glib::timeout_add_local_once(Duration::from_millis(500), move || {
                    s.input(AppMsg::SmokePressNew)
                });
            }
            Some(SmokeStep::CheckSample) => {
                let project = self.document.copy().map(|c| c.document().project());
                let step = if project != Some(&backstage_core::sample::bounce()) {
                    Some(SmokeStep::Fail("Open Sample opened something else".to_owned()))
                } else if self.welcome.widget().is_visible() {
                    Some(SmokeStep::Fail("the welcome screen covers the sample".to_owned()))
                } else {
                    self.smoke.as_mut().and_then(SmokeTest::sample_checked)
                };
                // Give the stage and GTK time to show it first.
                let input = self.input.clone();
                glib::timeout_add_local_once(Duration::from_millis(500), move || {
                    input.emit(AppMsg::SmokeShot("sample", step));
                });
            }
            Some(SmokeStep::Import) => match std::env::var_os(smoke::SMOKE_IMPORT_ENV) {
                // The same path as picking the file in File → Import….
                Some(path) => self.import_path(Path::new(&path)),
                None => self.run_smoke_step(
                    Some(SmokeStep::Fail(format!("{} is not set", smoke::SMOKE_IMPORT_ENV))),
                    sender,
                ),
            },
            Some(SmokeStep::CheckImport) => {
                let result = self.check_import();
                let step = self.smoke.as_mut().and_then(|s| s.import_checked(result));
                // Give the stage and GTK time to show it first.
                let input = self.input.clone();
                glib::timeout_add_local_once(Duration::from_millis(300), move || {
                    input.emit(AppMsg::SmokeShot("import", step));
                });
            }
            Some(SmokeStep::Field(input)) => {
                if input == FieldInput::Down {
                    self.supervisor.kill();
                }
                if let Err(why) = self.smoke_field(input) {
                    return self.run_smoke_step(Some(SmokeStep::Fail(why)), sender);
                }
                // Long enough for the stage to commit, and for an edit that
                // shouldn't have been sent to arrive too.
                // A stage that was stopped has to start again first.
                let wait = if input == FieldInput::Down { 5000 } else { 500 };
                let s = sender.clone();
                glib::timeout_add_local_once(Duration::from_millis(wait), move || {
                    s.input(AppMsg::SmokeCheckField(input))
                });
            }
            Some(SmokeStep::MenuBar(step)) => {
                if let Err(why) = self.smoke_menubar(step) {
                    return self.run_smoke_step(Some(SmokeStep::Fail(why)), sender);
                }
                let s = sender.clone();
                glib::timeout_add_local_once(Duration::from_millis(400), move || {
                    s.input(AppMsg::SmokeCheckMenuBar(step))
                });
            }
            Some(SmokeStep::Kill) => self.supervisor.kill(),
            Some(SmokeStep::Pass) => {
                self.player.stop();
                self.supervisor.stop();
                std::process::exit(0);
            }
            Some(SmokeStep::Fail(why)) => {
                eprintln!("smoke: failed: {why}");
                self.player.stop();
                std::process::exit(1);
            }
        }
    }

    /// Smoke test: after an import, the edited composition's selection is
    /// one new instance, of a composition imported from a source asset.
    fn check_import(&self) -> Result<(), String> {
        let copy = self.document.copy().ok_or("no project")?;
        let project = copy.document().project();
        let edited =
            project.compositions.get(&self.edited().ok_or("nothing edited")?).ok_or("no composition")?;
        let [node] = self.selection[..] else { return Err(format!("selection {:?}", self.selection)) };
        let NodeKind::Instance(instance) = &edited.nodes.get(&node).ok_or("selected node missing")?.kind
        else {
            return Err("the selection isn't an instance".into());
        };
        let comp = project.compositions.get(&instance.comp).ok_or("the instance's composition is missing")?;
        let source = comp.source.and_then(|id| project.assets.get(&id)).ok_or("no source asset")?;
        if !copy.assets().contains(comp.source.unwrap()) {
            return Err(format!("no bytes for {}", source.name));
        }
        eprintln!("smoke: imported {} ({} nodes) from {}", comp.name, comp.nodes.len(), source.name);
        Ok(())
    }

    /// Presses Ctrl+`key` through the UI driver, or without one sends `msg`,
    /// as the File menu does.
    fn smoke_shortcut(&mut self, key: &str, msg: AppMsg, sender: &ComponentSender<Self>) {
        let Some(driver) = self.ui_driver.as_mut() else { return sender.input(msg) };
        let pressed = [
            "key ctrl down".to_owned(),
            format!("key {key} down"),
            format!("key {key} up"),
            "key ctrl up".into(),
        ]
        .iter()
        .try_for_each(|command| driver.send(command));
        if let Err(why) = pressed {
            self.run_smoke_step(Some(SmokeStep::Fail(why)), sender);
        }
    }

    /// After File → Close: nothing open, no stage, and the stage section
    /// says so. Then opens the startup project again.
    fn smoke_reopen(&mut self, sender: &ComponentSender<Self>) {
        self.smoke_shot("closed");
        if let Err(why) = self.smoke_check_welcome() {
            return self.run_smoke_step(Some(SmokeStep::Fail(why)), sender);
        }
        match std::env::var_os(PROJECT_ENV) {
            Some(dir) => self.open_path(Path::new(&dir), false, sender),
            None => self.run_smoke_step(Some(SmokeStep::Fail(format!("{PROJECT_ENV} is not set"))), sender),
        }
    }

    /// Nothing is open, no stage runs, and the welcome screen is shown.
    fn smoke_check_welcome(&self) -> Result<(), String> {
        if self.document.is_open() {
            Err("a project is open".to_owned())
        } else if self.supervisor.is_running() {
            Err("a stage is running with no project".to_owned())
        } else if !self.welcome.widget().is_mapped() {
            Err("the welcome screen isn't shown".to_owned())
        } else {
            Ok(())
        }
    }

    /// After a start with no project: the welcome screen. Then clicks its
    /// Open Sample.
    fn smoke_open_sample(&mut self, sender: &ComponentSender<Self>) {
        self.smoke_shot("welcome");
        let clicked = self.smoke_check_welcome().and_then(|()| {
            let button = self.welcome.button(Start::Sample).cloned().ok_or("no Open Sample")?;
            self.smoke_click(&button)
        });
        if let Err(why) = clicked {
            self.run_smoke_step(Some(SmokeStep::Fail(why)), sender);
        }
    }

    /// After File → Close: Enter goes to New, which has the focus.
    fn smoke_press_new(&mut self, sender: &ComponentSender<Self>) {
        let pressed = self.smoke_check_welcome().and_then(|()| {
            let driver = self.ui_driver.as_mut().ok_or("no UI driver")?;
            ["key enter down", "key enter up"].iter().try_for_each(|key| driver.send(key))
        });
        if let Err(why) = pressed {
            self.run_smoke_step(Some(SmokeStep::Fail(why)), sender);
        }
    }

    /// Real input to a field of the document's properties.
    fn smoke_field(&mut self, input: FieldInput) -> Result<(), String> {
        let panel = self.properties.widget();
        let field: gtk::Widget = match input {
            FieldInput::Tags => {
                shown_inside::<gtk::Entry>(self.tool_options.widget().upcast_ref()).map(|w| w.upcast())
            }
            FieldInput::Title | FieldInput::Save | FieldInput::Down => {
                shown_inside::<gtk::Entry>(panel.upcast_ref()).map(|w| w.upcast())
            }
            _ => shown_inside::<gtk::SpinButton>(panel.upcast_ref()).map(|w| w.upcast()),
        }
        .ok_or("no such field is shown")?;
        // Near its left end: a spin button's right end has its buttons.
        let at = gtk::graphene::Point::new(20.0, field.height() as f32 / 2.0);
        let native = field.native().ok_or("Properties isn't shown")?;
        let at = field.compute_point(&native, &at).ok_or("the field has no position")?;
        let (sx, sy) = native.surface_transform();
        let (x, y) = (sx + at.x() as f64, sy + at.y() as f64);
        let driver = self.ui_driver.as_mut().ok_or("no UI driver")?;
        if input == FieldInput::Wheel {
            driver.send(&format!("move {x:.1} {y:.1}"))?;
            return driver.send("scroll 1");
        }
        driver.send(&format!("click {x:.1} {y:.1}"))?;
        if input == FieldInput::FocusedWheel {
            return driver.send("scroll -1");
        }
        for command in ["key ctrl down", "key a down", "key a up", "key ctrl up"] {
            driver.send(command)?;
        }
        driver.send(&format!("type {}", input.text()))?;
        if input == FieldInput::Tags {
            // Clear of the tool's bar.
            return self.smoke_input(smoke::ClickTarget::Stage(Vec2::new(600.0, 300.0)), None, false);
        }
        if input == FieldInput::Title {
            // The text's own select all, cut, and paste, not the stage's.
            driver.send("key ctrl down")?;
            for key in ["a", "x", "v"] {
                driver.send(&format!("key {key} down"))?;
                driver.send(&format!("key {key} up"))?;
            }
            driver.send("key ctrl up")?;
        }
        if matches!(input, FieldInput::Save | FieldInput::Down) {
            for command in ["key ctrl down", "key s down", "key s up", "key ctrl up"] {
                driver.send(command)?;
            }
            return Ok(());
        }
        let leave = if input == FieldInput::Escape { "escape" } else { "enter" };
        driver.send(&format!("key {leave} down"))?;
        driver.send(&format!("key {leave} up"))?;
        let tool = input.tool_key();
        driver.send(&format!("key {tool} down"))?;
        driver.send(&format!("key {tool} up"))
    }

    /// Clicks Stop in the strip that shows a build.
    fn smoke_click_stop(&mut self) -> Result<(), String> {
        let button = shown_inside::<gtk::Button>(self.build_strip.widget().upcast_ref())
            .ok_or("no Stop button while building")?;
        self.smoke_click(&button)
    }

    /// Clicks the middle of `button`.
    fn smoke_click(&mut self, button: &gtk::Button) -> Result<(), String> {
        let middle = gtk::graphene::Point::new(button.width() as f32 / 2.0, button.height() as f32 / 2.0);
        let native = button.native().ok_or("the button isn't shown")?;
        let at = button.compute_point(&native, &middle).ok_or("the button has no position")?;
        let (sx, sy) = native.surface_transform();
        let driver = self.ui_driver.as_mut().ok_or("no UI driver")?;
        driver.send(&format!("click {:.1} {:.1}", sx + at.x() as f64, sy + at.y() as f64))
    }

    /// Clicks the place in the code that the first error points to.
    fn smoke_click_error(&mut self) -> Result<(), String> {
        let window = self.build_report.as_ref().ok_or("no report")?;
        let text = shown_inside::<gtk::TextView>(window.upcast_ref()).ok_or("the report has no text")?;
        let link = text.buffer().iter_at_line_offset(smoke::FIRST_ERROR_LINE + 1, 10);
        let place = text.iter_location(&link.ok_or("the first error points nowhere")?);
        let (x, y) = text.buffer_to_window_coords(
            gtk::TextWindowType::Widget,
            place.x(),
            place.y() + place.height() / 2,
        );
        let at = text
            .compute_point(window, &gtk::graphene::Point::new(x as f32, y as f32))
            .ok_or("the text has no position")?;
        // cage puts a second window in the middle of its 1280 × 720, but for
        // the shadow, which moves it on.
        let (sx, sy) = window.surface_transform();
        let (left, top) = ((1280 - window.width()) / 2, (720 - window.height()) / 2);
        let (left, top) = (left as f32 + sx as f32, top as f32 + sy as f32);
        let driver = self.ui_driver.as_mut().ok_or("no UI driver")?;
        driver.send(&format!("click {:.1} {:.1}", left + at.x(), top + at.y()))
    }

    /// Presses Copy All, next after the text, which has the focus in a new
    /// report, and reads the clipboard a moment later.
    fn smoke_copy_errors(&mut self, sender: &ComponentSender<Self>) {
        self.smoke_shot("build-errors");
        let problem =
            match self.build_report.as_ref().map(|w| (w, shown_inside::<gtk::TextView>(w.upcast_ref()))) {
                Some((window, Some(text))) => {
                    let seen = text.visible_rect();
                    let error =
                        text.buffer().iter_at_line(smoke::FIRST_ERROR_LINE).map(|at| text.iter_location(&at));
                    if !error.is_some_and(|e| e.y() >= seen.y() && e.y() < seen.y() + seen.height() / 2) {
                        Some("the report didn't scroll to the first error")
                    } else if gtk::prelude::GtkWindowExt::focus(window) != Some(text.upcast()) {
                        Some("the report's text doesn't have the focus")
                    } else {
                        None
                    }
                }
                _ => Some("no report is open"),
            };
        if let Some(why) = problem {
            return self.run_smoke_step(Some(SmokeStep::Fail(why.into())), sender);
        }
        let pressed = match self.ui_driver.as_mut() {
            Some(driver) => ["key tab down", "key tab up", "key space down", "key space up"]
                .iter()
                .try_for_each(|command| driver.send(command)),
            None => Err("no UI driver".into()),
        };
        if let Err(why) = pressed {
            return self.run_smoke_step(Some(SmokeStep::Fail(why)), sender);
        }
        let s = sender.clone();
        let clipboard = self.window.clipboard();
        glib::timeout_add_local_once(Duration::from_millis(500), move || {
            clipboard.read_text_async(None::<&gio::Cancellable>, move |text| {
                let text = text.ok().flatten().map(String::from).unwrap_or_default();
                s.input(AppMsg::SmokeErrorsCopied(text));
            });
        });
    }

    /// What `input` should have done: one edit (none for the wheel without
    /// the focus), and the focus and keys back with the stage.
    fn smoke_check_field(&self, input: FieldInput) -> Result<(), String> {
        let document = self.document.copy().ok_or("no project")?.document();
        let project = document.project();
        if document.seq() != input.edits() {
            return Err(format!("{input:?}: {} edits so far, expected {}", document.seq(), input.edits()));
        }
        let shown = match input {
            FieldInput::Wheel => {
                let scroller = shown_inside::<gtk::ScrolledWindow>(self.properties.widget().upcast_ref())
                    .ok_or("Properties has no scroller")?;
                let adjustment = scroller.vadjustment();
                if adjustment.value() <= 0.0 {
                    return Err("the wheel over a field didn't scroll the panel".into());
                }
                adjustment.set_value(0.0); // The next field is near the top.
                return Ok(());
            }
            FieldInput::FocusedWheel | FieldInput::Enter | FieldInput::Escape => {
                project.settings.stage_width.to_string()
            }
            FieldInput::Title => project.publish.title.clone(),
            FieldInput::Tags => project.used_tags().join(", "),
            FieldInput::Save | FieldInput::Down => {
                let dir = self.document.copy().and_then(|c| c.path()).ok_or("the project has no folder")?;
                backstage_core::load(dir).map_err(|e| e.to_string())?.publish.title
            }
        };
        if shown != input.text() {
            return Err(format!("{input:?}: the project has {shown:?}, expected {:?}", input.text()));
        }
        if !self.selection.is_empty() {
            return Err(format!("{input:?}: Select All in the field selected nodes"));
        }
        if input == FieldInput::FocusedWheel {
            return Ok(()); // The field keeps the focus.
        }
        if matches!(input, FieldInput::Save | FieldInput::Down) {
            let field = focused_text(&self.window).ok_or(format!("{input:?}: the field lost the focus"))?;
            let end = input.text().len() as i32;
            if (field.position(), field.selection_bounds()) != (end, None) {
                return Err(format!("{input:?}: the cursor moved to {}", field.position()));
            }
            return Ok(());
        }
        if !self.stage_view.has_focus() {
            return Err(format!("{input:?}: the field kept the focus"));
        }
        let key = crate::tools::info(self.tools.tool()).key;
        if !key.eq_ignore_ascii_case(input.tool_key()) {
            return Err(format!("{input:?}: the tool is {key}, not {}", input.tool_key()));
        }
        Ok(())
    }

    /// Drives the top menu bar with F10, arrows, Enter, Escape, and mouse
    /// clicks through the UI driver, with a node selected on the stage.
    fn smoke_menubar(&mut self, step: MenuBarStep) -> Result<(), String> {
        if step == MenuBarStep::Drive {
            let first = self.document.copy().and_then(|c| {
                let comp = c.document().project().home_composition()?;
                comp.root_node()?.children.first().copied()
            });
            self.on_layers(LayersOutput::Select(first.into_iter().collect(), PickMode::Replace));
            self.stage_view.grab_focus();
        }
        match step {
            MenuBarStep::MouseOpenEdit => {
                let edit = self
                    .popover_menubar
                    .first_child()
                    .and_then(|file| file.next_sibling())
                    .ok_or("menu bar has no Edit item")?;
                let (x, y) = widget_screen_centre(&edit)?;
                let driver = self.ui_driver.as_mut().ok_or("no UI driver")?;
                return driver.send(&format!("click {x:.1} {y:.1}"));
            }
            MenuBarStep::MouseSelectAll => {
                let edit = self
                    .popover_menubar
                    .first_child()
                    .and_then(|file| file.next_sibling())
                    .ok_or("menu bar has no Edit item")?;
                let popover = open_popover_in(&self.popover_menubar).ok_or("Edit menu popover isn't open")?;
                let item = find_label_widget(popover.upcast_ref(), "Select All")
                    .ok_or("Select All not found in Edit popover")?;
                let (x, y) = popover_child_screen_centre(&edit, &popover, &item)?;
                let driver = self.ui_driver.as_mut().ok_or("no UI driver")?;
                return driver.send(&format!("click {x:.1} {y:.1}"));
            }
            _ => {}
        }
        let driver = self.ui_driver.as_mut().ok_or("no UI driver")?;
        let keys: &[&str] = match step {
            MenuBarStep::Drive => &["f10", "right", "enter"],
            MenuBarStep::Leave => &["escape"],
            MenuBarStep::EscapeBar => &["f10", "right", "escape"],
            MenuBarStep::KeysAfterMouse => &["r", "right"],
            MenuBarStep::MouseOpenEdit | MenuBarStep::MouseSelectAll => unreachable!(),
        };
        for key in keys {
            driver.send(&format!("key {key} down"))?;
            driver.send(&format!("key {key} up"))?;
        }
        Ok(())
    }

    /// Checks each step of the `menubar` smoke test: F10 + arrows + Enter
    /// opens a menu without editing or playing, Escape returns focus to the
    /// stage without deselecting, choosing Edit → Select All with the mouse
    /// returns focus to the stage, and tool + arrow shortcuts work afterwards.
    fn smoke_check_menubar(&self, step: MenuBarStep) -> Result<(), String> {
        let document = self.document.copy().ok_or("no project")?.document();
        match step {
            MenuBarStep::Drive => {
                if !self.resolved_menu().show_menu_bar {
                    return Err("top menu bar is not enabled".into());
                }
                if !any_popover_open(&self.popover_menubar) {
                    return Err("Enter in the menu bar did not open a menu popover".into());
                }
                if document.seq() != 0 {
                    return Err(format!("arrow after F10 edited the document (seq {})", document.seq()));
                }
                if self.playhead.is_playing() {
                    return Err("Enter in the menu bar toggled playback".into());
                }
                if self.selection.is_empty() {
                    return Err("selection was lost while navigating the menu bar".into());
                }
                if !keys_belong_to_focus(self.window.upcast_ref()) {
                    return Err("focus did not stay in the menu bar / popover".into());
                }
                Ok(())
            }
            MenuBarStep::Leave | MenuBarStep::EscapeBar => {
                if any_popover_open(&self.popover_menubar) {
                    return Err(format!("{step:?}: Escape did not close the menu popover"));
                }
                if document.seq() != 0 {
                    return Err(format!("{step:?}: unexpected edit (seq {})", document.seq()));
                }
                if self.selection.is_empty() {
                    return Err(format!("{step:?}: Escape in the menu bar cleared the stage selection"));
                }
                if !self.stage_view.has_focus() {
                    return Err(format!("{step:?}: Escape did not return focus to the stage"));
                }
                Ok(())
            }
            MenuBarStep::MouseOpenEdit => {
                if !any_popover_open(&self.popover_menubar) {
                    return Err("clicking Edit in the menu bar did not open its popover".into());
                }
                Ok(())
            }
            MenuBarStep::MouseSelectAll => {
                if any_popover_open(&self.popover_menubar) {
                    return Err("clicking Select All did not close the Edit popover".into());
                }
                if self.selection.len() <= 1 {
                    return Err(format!(
                        "Edit → Select All selected {} node(s), expected several",
                        self.selection.len()
                    ));
                }
                if !self.stage_view.has_focus() {
                    return Err("clicking Edit → Select All left focus off the stage".into());
                }
                Ok(())
            }
            MenuBarStep::KeysAfterMouse => {
                let tool_key = crate::tools::info(self.tools.tool()).key;
                if !tool_key.eq_ignore_ascii_case("r") {
                    return Err(format!(
                        "pressing R after Edit → Select All left tool {tool_key}, expected R"
                    ));
                }
                if document.seq() != 1 {
                    return Err(format!(
                        "pressing Right after Edit → Select All gave seq {}, expected 1",
                        document.seq()
                    ));
                }
                Ok(())
            }
        }
    }

    /// Clicks on the stage with real input, through the UI driver, or drags
    /// from `target` to `drag_to`. Stage points are mapped through the
    /// stage's framing into the stage section, and the section into the
    /// window (which fills the headless output).
    fn smoke_input(
        &mut self,
        target: smoke::ClickTarget,
        drag_to: Option<smoke::ClickTarget>,
        shift: bool,
    ) -> Result<(), String> {
        let from = self.smoke_screen_point(target)?;
        let to = drag_to.map(|t| self.smoke_screen_point(t)).transpose()?;
        let driver = self.ui_driver.as_mut().ok_or("no UI driver")?;
        let Some(to) = to else {
            return driver.send(&format!(
                "click {:.1} {:.1}{}",
                from.0,
                from.1,
                if shift { " shift" } else { "" }
            ));
        };
        if shift {
            driver.send("key shift down")?;
        }
        driver.send(&format!("move {:.1} {:.1}", from.0, from.1))?;
        driver.send("down")?;
        // GTK's drag gesture needs motion between the press and release.
        for t in [0.1, 0.5, 0.9, 1.0] {
            let (x, y) = (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
            driver.send(&format!("move {x:.1} {y:.1}"))?;
        }
        driver.send("up")?;
        if shift {
            driver.send("key shift up")?;
        }
        Ok(())
    }

    /// Where `target` is on the screen.
    fn smoke_screen_point(&self, target: smoke::ClickTarget) -> Result<(f64, f64), String> {
        let (Some(copy), Some(Framing { origin, scale }), Some(comp)) =
            (self.document.copy(), self.zoom.framing(), self.edited())
        else {
            return Err("no document or stage framing to click on".into());
        };
        let time = self.playhead.clock(Instant::now());
        let p = smoke::stage_point(copy.document().project(), comp, time, target)
            .ok_or_else(|| format!("nothing to click for {target:?}"))?;
        let native = self.stage_view.native().ok_or("the stage section isn't shown")?;
        let section = self
            .stage_view
            .compute_point(&native, &gtk::graphene::Point::zero())
            .ok_or("the stage section has no position")?;
        let (sx, sy) = native.surface_transform();
        Ok((
            sx + section.x() as f64 + (origin.x + p.x * scale) as f64,
            sy + section.y() as f64 + (origin.y + p.y * scale) as f64,
        ))
    }

    /// Saves a numbered screenshot, if the smoke test was asked for them.
    fn smoke_shot(&mut self, name: &str) {
        let (Some(driver), Some((dir, n))) = (self.ui_driver.as_mut(), self.shots.as_mut()) else { return };
        *n += 1;
        let path = dir.join(format!("{n:02}-{name}.png"));
        if let Err(e) = driver.send(&format!("shot {}", path.display())) {
            eprintln!("smoke: {e}");
        }
    }

    /// The arrow keys: moves the selection by (dx, dy) stage pixels, as a
    /// drag on the stage would (keying what's animated, ADR 0006).
    fn update_nudge(&mut self, dx: f32, dy: f32) {
        if self.points_action(PointsAction::Nudge(dx, dy)) {
            return;
        }
        let (Some(copy), Some(comp)) = (self.document.copy(), self.edited()) else { return };
        let at = self.at();
        let project = copy.document().project();
        if let Some(command) = edit::move_nodes(project, comp, &at, &self.selection, Vec2::new(dx, dy)) {
            self.submit(Entry::Do(command));
        }
    }

    fn start_stage(&mut self, sender: &ComponentSender<Self>, manual: bool) {
        self.document.stage_gone();
        self.stage_over = false;
        self.forget_requests();
        self.points = PointsState::default();
        self.set_pen(PenState::default());
        self.health.started(Instant::now(), manual);
        self.status = "Stage starting…".into();
        let input = sender.input_sender().clone();
        let result =
            self.supervisor.start(move |session, event| input.emit(AppMsg::Stage { session, event }));
        self.document.started(self.supervisor.session());
        if let Err(e) = result {
            self.document.stage_gone();
            self.stage_over = true;
            self.status = "Stage failed to start".into();
            self.banner = Some(format!("Could not start stage: {e}"));
        }
    }

    /// Shared textures don't work here: the stage goes on through the ring,
    /// which draws the frame again.
    fn copy_frames(&mut self, why: &str) {
        // Frames already on their way can fail too: say it once.
        if self.supervisor.stop_sharing() {
            eprintln!("copying frames: {why}");
        }
    }

    fn handle_stage_event(&mut self, event: StageEvent, sender: &ComponentSender<Self>) {
        match event {
            StageEvent::Connected { pid, adapter } => {
                self.health.connected(Instant::now());
                self.banner = None;
                self.status = format!("Stage pid {pid} · {adapter}");
                // The new stage knows nothing yet: send it the document and
                // the current view state.
                if let Some(load) = self.document.connected() {
                    self.supervisor.send(&load);
                }
                if let Some(copy) = self.document.copy() {
                    self.supervisor.send(&copy.prefs_message());
                }
                self.supervisor.send(&self.tools.message());
                self.supervisor.send(&self.paint.message());
                self.supervisor.send(&ToStage::DrawMode(self.draw_mode));
                self.update_stamp();
                self.supervisor.send(&ToStage::Stamp(self.stamp_shown.clone()));
                let zoom = self.zoom.message();
                self.supervisor.send(&zoom);
                self.send_transport();
                // The selection too: the next refresh sends it again.
                self.selection_sync.reset();
                self.refresh_panels();
                if let Some((width, height, scale)) = self.stage_view.stage_size() {
                    self.supervisor.send(&ToStage::Resize { width, height, scale });
                }
            }
            StageEvent::FrameAvailable => {
                if let Some(frame) = self.supervisor.take_frame() {
                    let check = !self.checked_sharing && !matches!(frame, Frame::Copied { .. });
                    let shown = crate::frames::texture(frame, &self.stage_view.display());
                    let shown = shown.and_then(|texture| {
                        if check {
                            crate::frames::check(&texture, self.window.renderer().as_ref())?;
                            self.checked_sharing = true;
                        }
                        Ok(texture)
                    });
                    match shown {
                        Ok(texture) => self.stage_view.set_frame(texture),
                        Err(why) => {
                            self.copy_frames(&why);
                            return;
                        }
                    }
                    self.frames_this_second += 1;
                    if self.playhead.is_playing() {
                        self.show_playhead();
                    }
                    let step = self.smoke.as_mut().and_then(|s| s.frame(self.supervisor.session()));
                    self.run_smoke_step(step, sender);
                }
            }
            StageEvent::CannotShare(why) => self.copy_frames(&why),
            StageEvent::Alive => {}
            StageEvent::Notice(text) => self.status = text,
            StageEvent::Listening(sound) => {
                self.heard = sound;
                let song = sound.and_then(|id| self.song_model(id));
                self.song_editor.emit(SongMsg::Heard(song.as_ref().map(Playing::now)));
            }
            StageEvent::Synced(id) if self.syncing && id == self.sync => {
                self.syncing = false;
                self.run_waiting(sender);
            }
            StageEvent::Synced(_) => {} // more was sent since
            StageEvent::Log(line) => eprintln!("stage: {line}"),
            StageEvent::Loaded { seq, hash } => {
                let check = self.document.loaded(seq, hash);
                if let Err(e) = &check {
                    // Replaying again would give the same result, so warn
                    // instead of restarting, and take no edits. The
                    // editor's copy stays the reference.
                    eprintln!("stage document differs from the editor's: {e}");
                    self.banner = Some(format!("The stage's document differs from the editor's.\n{e}"));
                    self.stage_over = true;
                } else {
                    self.send_typed(sender);
                }
                let Some(copy) = self.document.copy() else { return };
                let loaded = smoke::Loaded {
                    seq,
                    matches: check.is_ok(),
                    dirty: copy.is_dirty(),
                    can_redo: copy.document().can_redo(),
                    untitled: copy.path().is_none(),
                };
                let step = self.smoke.as_mut().and_then(|s| s.loaded(self.supervisor.session(), loaded));
                self.run_smoke_step(step, sender);
            }
            StageEvent::Committed { seq, entry, request } => {
                let Some(copy) = self.document.copy() else { return };
                let stepped = matches!(*entry, Entry::Undo | Entry::Redo);
                let tracks = self.picked_keys.tracks(copy.document().project()).filter(|_| stepped);
                let tracks = tracks.map(<[_]>::to_vec);
                let command = copy.document().command(&entry);
                let renamed = command.and_then(|c| renamed(copy.document().project(), c));
                let was = self.inspected_scenes();
                match self.document.committed(seq, &entry) {
                    Ok(false) => {} // for the document before an Open
                    Ok(true) => {
                        if let Some((_, comp, nodes)) =
                            self.pending_select.take_if(|(pending, ..)| request == Some(*pending))
                            && self.edited() == Some(comp)
                        {
                            self.selection = nodes;
                        }
                        if let Some((_, keys)) =
                            self.pending_keys.take_if(|(pending, _)| request == Some(*pending))
                        {
                            self.picked_keys = keys;
                        }
                        if let Some((_, comp, anim)) =
                            self.pending_animation.take_if(|(pending, ..)| request == Some(*pending))
                            && self.edited() == Some(comp)
                        {
                            self.playhead.pick(Some(anim));
                            self.send_transport();
                        }
                        if let (Some(before), Some(copy)) = (tracks, self.document.copy()) {
                            self.picked_keys.stepped(&before, copy.document().project());
                        }
                        if let Some((name, to)) = renamed {
                            self.follow_rename(name, to);
                        }
                        let shown = was.zip(self.inspected_scenes()).zip(self.document.copy());
                        let path = shown.and_then(|((was, now), copy)| {
                            path::reshown(&self.path, was, now, copy.document().project())
                        });
                        if let Some(path) = path {
                            self.change_path(path);
                        }
                        self.refresh_panels();
                        if self.pending_words.take_if(|pending| request == Some(*pending)).is_some() {
                            self.properties.emit(PropertiesMsg::EditWords);
                        }
                        if let Some((_, open)) =
                            self.pending_enter.take_if(|(pending, _)| request == Some(*pending))
                        {
                            self.on_library(open);
                        }
                        let step = self.smoke.as_mut().and_then(|s| s.committed(seq));
                        self.run_smoke_step(step, sender);
                    }
                    Err(CommitError::AutosaveFailed(e)) => {
                        eprintln!("autosave failed: {e}");
                        self.banner =
                            Some(format!("Autosave failed: {e}\nEdits since then are only in memory."));
                    }
                    Err(e @ CommitError::OutOfSync(_)) => {
                        // Restart the stage; it replays the editor's log.
                        eprintln!("{e}");
                        self.supervisor.kill();
                    }
                }
            }
            StageEvent::Rejected { request, reason } => {
                self.pending_select.take_if(|(pending, ..)| *pending == request);
                self.pending_words.take_if(|pending| *pending == request);
                self.pending_animation.take_if(|(pending, ..)| *pending == request);
                self.pending_enter.take_if(|(pending, _)| *pending == request);
                if self.pending_keys.take_if(|(pending, _)| *pending == request).is_some() {
                    self.timeline.emit(TimelineMsg::CancelDrag);
                }
                eprintln!("stage rejected request {request}: {reason}");
                self.status = format!("Edit rejected: {reason}");
            }
            StageEvent::Enter { comp, node } => {
                if self.edited() != Some(comp) {
                    return;
                }
                if let Some(shown) = self.shown_by(comp, node) {
                    self.on_layers(LayersOutput::Enter(shown));
                }
            }
            StageEvent::AddText { comp, x, y } => self.add_text(comp, Vec2::new(x, y)),
            // Once the edit the press took the focus from is in (`waits`): its
            // refresh would drop the words' selection.
            StageEvent::EditText { comp, node } => sender.input(AppMsg::EditWords(comp, node)),
            StageEvent::Menu { comp, x, y, instance } => {
                if self.edited() == Some(comp) {
                    let enters = instance.and_then(|node| self.shown_by(comp, node));
                    self.open_menu(enters, context_menu::in_window(&self.stage_view, x.into(), y.into()));
                }
            }
            StageEvent::Picked { comp, nodes, mode } => {
                let Some(edited) = self.edited() else { return };
                let picked = selection::apply_pick(&self.selection, edited, comp, &nodes, mode);
                let changed = picked.is_some();
                // Any pick, even of what was already selected, leaves a
                // Library material for the selection.
                let inspected = self.inspected.take().is_some();
                if let Some(selection) = picked {
                    // The refresh echoes it back to the stage, which already shows it.
                    self.selection = selection;
                }
                if changed || inspected {
                    self.refresh_panels();
                }
                if self.smoke.is_some() {
                    let focused = self.stage_view.has_focus();
                    let step = self.smoke.as_mut().and_then(|s| s.picked(&self.selection, focused));
                    if self.shots.is_some() {
                        // Give the stage and GTK time to show the pick first.
                        let input = self.input.clone();
                        glib::timeout_add_local_once(Duration::from_millis(200), move || {
                            input.emit(AppMsg::SmokeShot("pick", step));
                        });
                    } else {
                        self.run_smoke_step(step, sender);
                    }
                }
            }
            StageEvent::Framing { origin, scale, zoom } => {
                if self.zoom.framed(Framing { origin: origin.into(), scale }, zoom)
                    && let Some(step) = self.smoke_waiting.take()
                {
                    self.run_smoke_step(Some(step), sender);
                }
            }
            StageEvent::Points(points) => {
                self.points = points;
                self.show_tool_options();
            }
            StageEvent::Pen(pen) => self.set_pen(pen),
            StageEvent::Cursor(cursor) => {
                self.cursor = cursor;
                self.show_cursor();
            }
            StageEvent::Exited(reason) => {
                self.document.stage_gone();
                self.forget_requests();
                // The path went with it.
                self.set_pen(PenState::default());
                self.supervisor.reap();
                self.stage_view.clear_frame();
                if self.health.exited(Instant::now()) == AfterExit::GiveUp {
                    self.stage_over = true;
                    self.status = "Stage stopped".into();
                    self.banner =
                        Some(format!("Stage keeps crashing:\n{reason}\nUse Restart Stage to retry."));
                    return;
                }
                self.status = format!("Stage down: {}", reason.lines().next().unwrap_or_default());
                self.banner = Some(format!("Restarting stage…\n({reason})"));
                let s = sender.clone();
                glib::timeout_add_local_once(Duration::from_millis(750), move || {
                    s.input(AppMsg::AutoRestartStage);
                });
            }
        }
    }
}

/// Ctrl+Z / Ctrl+Shift+Z, Enter to play or pause, Escape to cancel a stage
/// drag or deselect, Ctrl+' for grid snapping, Ctrl+= / Ctrl+- / Ctrl+0 /
/// Ctrl+1 to zoom, the clipboard's and the stacking order's keys
/// (`arrange::items`), the tools' keys (V, A, R, O, N, P, L), and the arrow keys to nudge
/// the selection (1 px, or 10 px with Shift). Capture
/// phase, so focused buttons don't swallow the arrows; but a text field or
/// spin button being typed in, or an open popover (a dropdown's list),
/// keeps its keys.
fn shortcuts(window: &gtk::ApplicationWindow, sender: &ComponentSender<App>) -> gtk::ShortcutController {
    #[derive(Clone, Copy)]
    enum Action {
        Undo,
        Redo,
        Nudge(f32, f32),
        TogglePlay,
        Escape,
        ToggleGridSnap,
        NextView,
        TogglePreviewLight,
        Tool(Tool),
        Zoom(ZoomBy),
        ZoomFit,
        Arrange(Arrange),
    }
    let mut bindings =
        vec![(primary_accel(false, "z"), Action::Undo), (primary_accel(true, "z"), Action::Redo)];
    for key in ["Return", "KP_Enter"] {
        bindings.push((key.to_owned(), Action::TogglePlay));
    }
    bindings.push(("Escape".to_owned(), Action::Escape));
    bindings.push((primary_accel(false, "apostrophe"), Action::ToggleGridSnap));
    bindings.push((primary_accel(false, "l"), Action::NextView));
    bindings.push((primary_accel(true, "l"), Action::TogglePreviewLight));
    // Ctrl++ is Shift+= on many layouts, and a key of its own on others.
    for key in ["equal", "plus", "KP_Add"] {
        bindings.push((primary_accel(false, key), Action::Zoom(ZoomBy::Step(true))));
    }
    for key in ["minus", "KP_Subtract"] {
        bindings.push((primary_accel(false, key), Action::Zoom(ZoomBy::Step(false))));
    }
    for key in ["0", "KP_0"] {
        bindings.push((primary_accel(false, key), Action::ZoomFit));
    }
    for key in ["1", "KP_1"] {
        bindings.push((primary_accel(false, key), Action::Zoom(ZoomBy::Actual)));
    }
    for item in arrange::items() {
        for key in [Some(item.key), item.shifted].into_iter().flatten() {
            bindings.push((item.accel(key), Action::Arrange(item.what)));
        }
    }
    for info in tools::strip() {
        bindings.push((info.key.to_owned(), Action::Tool(info.tool)));
    }
    for (key, dx, dy) in [("Left", -1.0, 0.0), ("Right", 1.0, 0.0), ("Up", 0.0, -1.0), ("Down", 0.0, 1.0)] {
        bindings.push((key.to_owned(), Action::Nudge(dx, dy)));
        bindings.push((format!("<Shift>{key}"), Action::Nudge(dx * 10.0, dy * 10.0)));
    }

    // Held down, Group and Make Composition would wrap what they just made.
    // GTK doesn't say which presses are repeats: they're the ones with no
    // release since the last.
    let held = Rc::new(Cell::new(false));
    let released = gtk::EventControllerKey::new();
    released.set_propagation_phase(gtk::PropagationPhase::Capture);
    let up = held.clone();
    released.connect_key_released(move |_, _, _, _| up.set(false));
    window.add_controller(released);
    // A window left while the key was down never hears it go up.
    let up = held.clone();
    window.connect_is_active_notify(move |_| up.set(false));

    let controller = gtk::ShortcutController::new();
    controller.set_propagation_phase(gtk::PropagationPhase::Capture);
    for (trigger, action) in bindings {
        let s = sender.clone();
        let held = held.clone();
        let callback = gtk::CallbackAction::new(move |widget, _| {
            if keys_belong_to_focus(widget) {
                return glib::Propagation::Proceed;
            }
            if matches!(action, Action::Arrange(Arrange::Group | Arrange::MakeComposition))
                && held.replace(true)
            {
                return glib::Propagation::Stop;
            }
            s.input(match action {
                Action::Undo => AppMsg::Undo,
                Action::Redo => AppMsg::Redo,
                Action::Nudge(dx, dy) => AppMsg::Nudge(dx, dy),
                Action::TogglePlay => AppMsg::TogglePlay,
                Action::Escape => AppMsg::Escape,
                Action::ToggleGridSnap => AppMsg::ToggleGridSnap,
                Action::NextView => AppMsg::NextView,
                Action::TogglePreviewLight => AppMsg::TogglePreviewLight,
                Action::Tool(tool) => AppMsg::SetTool(tool),
                Action::Zoom(by) => AppMsg::Zoom(by),
                Action::ZoomFit => AppMsg::ZoomFit,
                Action::Arrange(what) => AppMsg::Arrange(what),
            });
            glib::Propagation::Stop
        });
        controller
            .add_shortcut(gtk::Shortcut::new(gtk::ShortcutTrigger::parse_string(&trigger), Some(callback)));
    }
    controller
}

/// Space held over the stage turns a drag into a pan. Elsewhere, and while
/// typing, Space keeps its meaning (a button's press, a space).
/// Where a gesture's touches are centred, in logical pixels.
fn centre_of(g: &gtk::GestureZoom) -> Option<Vec2> {
    g.bounding_box_center().map(|(x, y)| Vec2::new(x as f32, y as f32))
}

/// Buttons whose drag gestures report the pointer's moves themselves.
const HELD: gdk::ModifierType = gdk::ModifierType::BUTTON1_MASK.union(gdk::ModifierType::BUTTON2_MASK);

fn space_pans(window: &gtk::ApplicationWindow, sender: &ComponentSender<App>, stage: &StageView) {
    let controller = gtk::EventControllerKey::new();
    controller.set_propagation_phase(gtk::PropagationPhase::Capture);
    let held = Rc::new(Cell::new(false));
    let (s, down, stage) = (sender.clone(), held.clone(), stage.clone());
    // Ctrl+Space, Alt+Space and the like belong to input methods and the
    // window manager.
    let chord = gdk::ModifierType::CONTROL_MASK
        | gdk::ModifierType::ALT_MASK
        | gdk::ModifierType::META_MASK
        | gdk::ModifierType::SUPER_MASK;
    controller.connect_key_pressed(move |c, key, _, state| {
        let over = stage.state_flags().contains(gtk::StateFlags::PRELIGHT);
        if key != gdk::Key::space
            || state.intersects(chord)
            || !(over || down.get())
            || c.widget().is_some_and(|w| keys_belong_to_focus(&w))
        {
            return glib::Propagation::Proceed;
        }
        // Held, the key repeats.
        if !down.replace(true) {
            s.input(AppMsg::Space(true));
        }
        glib::Propagation::Stop
    });
    let s = sender.clone();
    let let_go = move || {
        if held.replace(false) {
            s.input(AppMsg::Space(false));
        }
    };
    // A window left while Space was down never hears it go up.
    let left = let_go.clone();
    window.connect_is_active_notify(move |_| left());
    controller.connect_key_released(move |_, key, _, _| {
        if key == gdk::Key::space {
            let_go();
        }
    });
    window.add_controller(controller);
}

const NOT_READY: &str = "The stage isn't ready yet";

/// Why nothing can be placed now, for the status line: the stage isn't
/// `ready`, a path is being drawn, the stage is `held`, or the composition
/// it was for isn't `shown` any more.
fn cant_place(ready: bool, drawing: bool, held: bool, shown: bool) -> Option<&'static str> {
    match (ready, drawing, held, shown) {
        (false, ..) => Some(NOT_READY),
        (_, true, ..) => Some("Finish the path first"),
        (_, _, true, _) => Some("Not placed: the stage was being used"),
        (.., false) => Some("Not placed: another composition was opened"),
        _ => None,
    }
}

/// The point of `comp`'s space the stage shows at `shown`, snapped to `grid`.
fn point_in(project: &Project, comp: CompId, shown: Vec2, grid: Option<f32>) -> Vec2 {
    let to = shown - edit::shown_origin(project, comp).unwrap_or_default();
    grid.map_or(to, |grid| edit::snap(to, grid))
}

/// The desktop's double-click time and distance.
fn double_click() -> (Duration, f32) {
    let settings = gtk::Settings::default();
    let get = |read: fn(&gtk::Settings) -> i32, or| settings.as_ref().map_or(or, read).max(0);
    let time = get(|s| s.gtk_double_click_time(), 400);
    let distance = get(|s| s.gtk_double_click_distance(), 5);
    (Duration::from_millis(time as u64), distance as f32)
}

/// Whether `msg` acts on the document or the selection as they are, so that
/// it must wait while the stage may still change them. Escape during a drag
/// (`held`, on the stage or of keys) is for the drag.
fn waits(msg: &AppMsg, held: bool) -> bool {
    match msg {
        AppMsg::Escape => !held,
        AppMsg::Arrange(_)
        | AppMsg::Keys(_)
        | AppMsg::Undo
        | AppMsg::Redo
        | AppMsg::Delete { .. }
        | AppMsg::Carve
        | AppMsg::Combine(_)
        | AppMsg::Nudge(..)
        | AppMsg::Points(_)
        | AppMsg::Pen(_)
        | AppMsg::RightClick(_)
        | AppMsg::EditWords(..)
        | AppMsg::Menu(_)
        | AppMsg::Place { .. }
        | AppMsg::Enter(_)
        | AppMsg::GoTo(_)
        | AppMsg::Timeline(
            TimelineOutput::Layers(_)
            | TimelineOutput::PickKeys(..)
            | TimelineOutput::MoveKeys { .. }
            | TimelineOutput::DeleteKeys
            | TimelineOutput::PickAnimation(_)
            | TimelineOutput::Animation(_)
            | TimelineOutput::Animate
            | TimelineOutput::KeysMenu { .. },
        ) => true,
        // A row was clicked: at once, or an edit committed first would show the
        // old material again.
        AppMsg::Library(out) => !matches!(out, LibraryOutput::Inspect(_)),
        AppMsg::Song(out) => {
            matches!(out, SongOutput::Edit(..) | SongOutput::Menu { .. } | SongOutput::RowMenu { .. })
        }
        // Neither the grid nor stopping playback changes the document.
        AppMsg::Properties(out) => !matches!(out, PropertiesOutput::EditGrid(_) | PropertiesOutput::Hold(_)),
        _ => false,
    }
}

/// A message that waits for the stage, and whether it's from a field that
/// was left for a save or the like (`App::committing`).
struct Waiting {
    msg: AppMsg,
    typed: bool,
}

/// Whether `msg` saves, plays, publishes, or leaves the document, and so
/// needs what's still being typed in a field to be in it.
fn commits_first(msg: &AppMsg) -> bool {
    matches!(
        msg,
        AppMsg::New
            | AppMsg::Open
            | AppMsg::OpenSample
            | AppMsg::Close
            | AppMsg::CloseRequested
            | AppMsg::Save
            | AppMsg::SaveAs
            | AppMsg::AddGameCode
            | AppMsg::Play
            | AppMsg::Publish
            | AppMsg::PublishWeb
    )
}

/// Whether `msg`, one that `commits_first`, leaves the document.
fn leaves(msg: &AppMsg) -> bool {
    matches!(msg, AppMsg::New | AppMsg::Open | AppMsg::OpenSample | AppMsg::Close | AppMsg::CloseRequested)
}

/// Whether `msg` asks for a right-click menu, or for something else that a
/// menu asked for earlier mustn't open over. `None` for the rest, a menu's own
/// commands among them.
fn asks_for_menu(msg: &AppMsg) -> Option<bool> {
    match msg {
        AppMsg::RightClick(_)
        | AppMsg::Properties(PropertiesOutput::KeyMenu { .. })
        | AppMsg::Library(LibraryOutput::Menu(..))
        | AppMsg::Song(SongOutput::Menu { .. } | SongOutput::RowMenu { .. })
        | AppMsg::Timeline(
            TimelineOutput::Layers(LayersOutput::Menu { .. }) | TimelineOutput::KeysMenu { .. },
        ) => Some(true),
        AppMsg::Menu(_) => None,
        AppMsg::Press(PointerEvent::Down(_), _) => Some(false),
        AppMsg::Properties(PropertiesOutput::SetKeyed { .. })
        | AppMsg::Library(LibraryOutput::Inspect(_)) => Some(false),
        // A click elsewhere ends a rename, or commits a field, and what it
        // asked for came first.
        AppMsg::Properties(_) | AppMsg::Song(_) => None,
        AppMsg::Timeline(
            TimelineOutput::Layers(LayersOutput::Rename { .. }) | TimelineOutput::Animation(_),
        )
        | AppMsg::Library(LibraryOutput::RenameComposition(..)) => None,
        // What the user does to the document or the selection.
        msg => waits(msg, false).then_some(false),
    }
}

/// The window's focused text field, if one has focus. A spin button's or
/// entry's focus is the `gtk::Text` inside it.
fn focused_text(window: &gtk::ApplicationWindow) -> Option<gtk::Text> {
    gtk::prelude::GtkWindowExt::focus(window).and_then(|w| w.downcast::<gtk::Text>().ok())
}

/// The menus' Undo or Redo: the focused text field's own (`text.undo`,
/// `text.redo`) when one has focus, else the document's, as the keyboard
/// shortcuts do (`keys_belong_to_focus`). On macOS the native menu bar
/// leaves focus where it was; a popover menu has taken it, so the
/// hamburger's always reaches the document.
fn undo_action(
    window: &gtk::ApplicationWindow,
    sender: &ComponentSender<App>,
    redo: bool,
) -> gio::SimpleAction {
    let (win, s) = (window.clone(), sender.clone());
    let activate = move || match focused_text(&win) {
        Some(text) => {
            let _ = text.activate_action(if redo { "text.redo" } else { "text.undo" }, None);
        }
        None => s.input(if redo { AppMsg::Redo } else { AppMsg::Undo }),
    };
    if redo {
        RelmAction::<RedoAction>::new_stateless(move |_| activate()).into()
    } else {
        RelmAction::<UndoAction>::new_stateless(move |_| activate()).into()
    }
}

/// The Edit menu's Cut Out. On macOS the native menu bar may take the
/// shortcut it shows whatever has the focus, so in a text field this does
/// what Shift+Delete does there.
fn cut_out_action(window: &gtk::ApplicationWindow, sender: &ComponentSender<App>) -> gio::SimpleAction {
    let (win, s) = (window.clone(), sender.clone());
    RelmAction::<CutOutAction>::new_stateless(move |_| match focused_text(&win) {
        Some(text) => text.emit_delete_from_cursor(gtk::DeleteType::Chars, 1),
        None => s.input(AppMsg::Combine(Combine::CutOut)),
    })
    .into()
}

/// An Edit menu command of `arrange`. As with Undo, a focused text field has
/// its own cut, copy, paste, and select all.
fn arrange_action(
    window: &gtk::ApplicationWindow,
    sender: &ComponentSender<App>,
    item: &'static arrange::Item,
) -> gio::SimpleAction {
    let (win, s) = (window.clone(), sender.clone());
    let action = gio::SimpleAction::new(item.action.trim_start_matches("win."), None);
    action.connect_activate(move |_, _| match (focused_text(&win), item.in_text) {
        (Some(text), Some(own)) => {
            let _ = text.activate_action(own, None);
        }
        _ => s.input(AppMsg::Arrange(item.what)),
    });
    action
}

/// The first `T` shown under `widget`, for the smoke test to aim at.
fn shown_inside<T: IsA<gtk::Widget>>(widget: &gtk::Widget) -> Option<T> {
    let mut child = widget.first_child();
    while let Some(w) = child {
        if w.is_mapped() {
            if let Some(found) = w.downcast_ref::<T>() {
                return Some(found.clone());
            }
            if let Some(found) = shown_inside(&w) {
                return Some(found);
            }
        }
        child = w.next_sibling();
    }
    None
}

/// Walks every `gtk::Popover` descendant under `root`.
fn for_each_popover(root: &gtk::Widget, f: &mut impl FnMut(&gtk::Popover)) {
    if let Some(popover) = root.downcast_ref::<gtk::Popover>() {
        f(popover);
        return;
    }
    let mut child = root.first_child();
    while let Some(w) = child {
        for_each_popover(&w, f);
        child = w.next_sibling();
    }
}

/// The currently visible popover inside `bar`, if any.
fn open_popover_in(bar: &gtk::PopoverMenuBar) -> Option<gtk::Popover> {
    let mut open = None;
    for_each_popover(bar.upcast_ref(), &mut |popover| {
        if open.is_none() && popover.is_visible() {
            open = Some(popover.clone());
        }
    });
    open
}

/// Whether any submenu popover of `bar` is currently open.
fn any_popover_open(bar: &gtk::PopoverMenuBar) -> bool {
    open_popover_in(bar).is_some()
}

/// Whether the window's focused widget is `gtk::PopoverMenuBar` or inside it.
fn focus_is_in_menubar(window: &gtk::ApplicationWindow) -> bool {
    gtk::prelude::GtkWindowExt::focus(window).is_some_and(|focus| {
        focus.is::<gtk::PopoverMenuBar>() || focus.ancestor(gtk::PopoverMenuBar::static_type()).is_some()
    })
}

/// Returns focus from `bar` to `stage` once a submenu popover closes without
/// switching to another menu (e.g. after choosing a menu item or pressing
/// Escape), and on Escape when a top-level item is focused with no popover open.
fn wire_menubar_focus(bar: &gtk::PopoverMenuBar, window: &gtk::ApplicationWindow, stage: &StageView) {
    for_each_popover(bar.upcast_ref(), &mut |popover| {
        let (bar, win, stage) = (bar.clone(), window.clone(), stage.clone());
        popover.connect_closed(move |_| {
            let (bar, win, stage) = (bar.clone(), win.clone(), stage.clone());
            // Idle so a Right/Left switch between menus opens its sibling
            // popover first, and clicking an entry in Properties claims focus
            // before we check whether focus was stranded on the menu bar.
            glib::idle_add_local_once(move || {
                if !any_popover_open(&bar)
                    && (focus_is_in_menubar(&win) || gtk::prelude::GtkWindowExt::focus(&win).is_none())
                {
                    stage.grab_focus();
                }
            });
        });
    });

    // Bubble phase: an open submenu popover handles Escape itself; once no
    // popover is open, Escape leaves the menu bar back to the stage.
    let menu_esc = gtk::EventControllerKey::new();
    let stage = stage.clone();
    menu_esc.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape {
            stage.grab_focus();
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    bar.add_controller(menu_esc);
}

/// Finds a mapped `gtk::Label` with text `wanted` under `root`, for smoke tests.
fn find_label_widget(root: &gtk::Widget, wanted: &str) -> Option<gtk::Widget> {
    if let Some(label) = root.downcast_ref::<gtk::Label>()
        && label.is_mapped()
        && label.text() == wanted
    {
        return Some(label.clone().upcast());
    }
    let mut child = root.first_child();
    while let Some(w) = child {
        if let Some(found) = find_label_widget(&w, wanted) {
            return Some(found);
        }
        child = w.next_sibling();
    }
    None
}

/// The centre of `widget` in headless output coordinates, for `backstage_uidriver`.
fn widget_screen_centre(widget: &gtk::Widget) -> Result<(f64, f64), String> {
    let at = gtk::graphene::Point::new(widget.width() as f32 / 2.0, widget.height() as f32 / 2.0);
    let native = widget.native().ok_or("widget isn't shown")?;
    let at = widget.compute_point(&native, &at).ok_or("widget has no position")?;
    let (sx, sy) = native.surface_transform();
    Ok((sx + at.x() as f64, sy + at.y() as f64))
}

/// The centre of `item` inside a menu bar `popover` anchored under `anchor`,
/// in headless output coordinates (`GtkPopover` is its own Wayland surface).
fn popover_child_screen_centre(
    anchor: &gtk::Widget,
    popover: &gtk::Popover,
    item: &gtk::Widget,
) -> Result<(f64, f64), String> {
    let win = anchor.native().ok_or("anchor isn't shown")?;
    let origin = anchor
        .compute_point(&win, &gtk::graphene::Point::new(0.0, anchor.height() as f32))
        .ok_or("anchor has no position")?;
    let (sx, sy) = win.surface_transform();
    let local = item
        .compute_point(
            popover,
            &gtk::graphene::Point::new(item.width() as f32 / 2.0, item.height() as f32 / 2.0),
        )
        .ok_or("popover item has no position")?;
    Ok((sx + origin.x() as f64 + local.x() as f64, sy + origin.y() as f64 + local.y() as f64))
}

/// Whether the focused widget needs plain keys itself: something you type
/// into, a popover, the in-window menu bar, or a button on the welcome screen.
fn keys_belong_to_focus(window: &gtk::Widget) -> bool {
    let Some(focus) = window.downcast_ref::<gtk::Window>().and_then(gtk::prelude::GtkWindowExt::focus) else {
        return false;
    };
    focus.is::<gtk::Text>()
        || focus.is::<gtk::PopoverMenuBar>()
        || focus.ancestor(gtk::SpinButton::static_type()).is_some()
        || focus.ancestor(gtk::Popover::static_type()).is_some()
        || focus.ancestor(gtk::PopoverMenuBar::static_type()).is_some()
        || welcome::holds(&focus)
}

/// Whether the editor uses the OS menu bar instead of the header bar's
/// hamburger button.
fn uses_native_menubar(macos: bool) -> bool {
    macos
}

/// The File menu's sections as `(label, action)` pairs. On macOS, Quit lives
/// in GTK's built-in Application menu (`app.quit`) rather than under File.
fn file_menu_sections(macos: bool) -> Vec<Vec<(&'static str, &'static str)>> {
    let mut sections = vec![
        vec![("New", "win.new"), ("Open…", "win.open"), ("Import…", "win.import")],
        vec![("Save", "win.save"), ("Save As…", "win.save-as")],
        vec![("Play", "win.play"), ("Publish", "win.publish"), ("Publish for Web…", "win.publish-web")],
        vec![("Add Game Code", "win.add-game-code")],
        vec![("Preferences…", "app.preferences")],
    ];
    let mut closing = vec![("Close", "win.close")];
    if !macos {
        closing.push(("Quit", "app.quit"));
    }
    sections.push(closing);
    sections
}

/// The Edit menu's items that make one shape of several.
const COMBINE_ITEMS: [(&str, &str); 5] = [
    ("Cut Out", "win.cut-out"),
    ("Union", "win.union"),
    ("Subtract", "win.subtract"),
    ("Intersect", "win.intersect"),
    ("Carve Lines into Shape", "win.carve"),
];

/// The Edit menu's submenu for the keys picked on the timeline (`keys`): its
/// label, and what stands for it in `edit_menu_sections`.
const KEYS_MENU: (&str, &str) = ("Keys", "");

/// The Edit menu's sections. Undo and Redo are `win.undo` and `win.redo`
/// everywhere: they act on a focused text field, else on the document
/// (`undo_action`), and so do Cut, Copy, Paste, and Select All
/// (`arrange_action`). On macOS the Delete of GTK's default Edit menu
/// follows, since `set_menubar` replaces that menu; it acts only on a focused
/// text field, which a popover menu can't reach, so the hamburger leaves it
/// out.
fn edit_menu_sections(macos: bool) -> Vec<Vec<(&'static str, &'static str)>> {
    let listed = |items: &[arrange::Item]| items.iter().map(|i| (i.label, i.action)).collect::<Vec<_>>();
    let mut sections = vec![
        vec![("Undo", "win.undo"), ("Redo", "win.redo")],
        listed(&arrange::CLIPBOARD),
        listed(&arrange::STACKING),
        listed(&arrange::GROUPING),
        COMBINE_ITEMS.to_vec(),
        vec![KEYS_MENU],
    ];
    if macos {
        sections.push(vec![("Delete", "selection.delete")]);
    }
    sections
}

/// The status line after a view key: the view, or (`light`) the preview
/// light, and why it shows no light when the composition is unlit.
fn view_status(prefs: &EditorPrefs, lit: bool, light: bool) -> String {
    let said = if light {
        format!("Preview light {}", if prefs.preview_light { "on" } else { "off" })
    } else {
        format!("View: {}", prefs.view.label())
    };
    let matters = if light { prefs.preview_light } else { prefs.view != ViewMode::Lit };
    if lit || !matters { said } else { format!("{said} (this composition isn't lit, so it shows its art)") }
}

/// The status line after switching to `tool`: what a press does now.
fn tool_status(tool: Tool) -> &'static str {
    match tool {
        Tool::Select => "Select: click to pick, drag to move",
        Tool::Points => "Points: click a shape, then drag its points and edges",
        Tool::Rectangle => "Rectangle: drag (Shift square, Alt centre)",
        Tool::Ellipse => "Ellipse: drag (Shift circle, Alt centre)",
        Tool::Line => "Line: drag (Shift 45° steps, Alt centre)",
        Tool::Pen => "Pen: click or drag, Enter to finish",
        Tool::Bucket => "Bucket: click a path to fill it",
        Tool::Text => "Text: click to add a text, or a text to edit its words",
        Tool::Light => "Light: click to place a light, or drag to set its radius",
        Tool::Grid => "Grid Paint (G) — drag to stamp instances on the level grid; Alt to erase",
    }
}

/// The View menu's sections. macOS appends its native full-screen item to a
/// top-level View menu by itself; elsewhere we add our own (F11).
fn view_menu_sections(macos: bool) -> Vec<Vec<(&'static str, &'static str)>> {
    let mut sections = vec![
        vec![("Snap to Grid", "win.toggle-grid-snap")],
        vec![("Next View", "win.next-view"), ("Preview Light", "win.toggle-preview-light")],
        vec![
            ("Zoom In", "win.zoom-in"),
            ("Zoom Out", "win.zoom-out"),
            ("Zoom to 100%", "win.zoom-actual"),
            ("Zoom to Fit", "win.zoom-fit"),
        ],
    ];
    if !macos {
        sections.push(vec![("Full Screen", "win.fullscreen")]);
    }
    sections
}

/// The Help menu's sections. `app.help` is intentionally unregistered
/// (disabled stub) until a Help system is added; macOS still attaches its
/// native Help search bar to a top-level Help menu.
fn help_menu_sections() -> Vec<Vec<(&'static str, &'static str)>> {
    vec![vec![("Backstage2D Help", "app.help")]]
}

/// Builds a `gio::Menu` from `(label, action)` sections. Undo, Redo, Cut Out,
/// `arrange`'s commands, and the zooms show their shortcuts, which key handlers own (so text fields
/// keep theirs), rather than registering them as accelerators.
fn menu_from_sections(sections: Vec<Vec<(&'static str, &'static str)>>) -> gio::Menu {
    let menu = gio::Menu::new();
    for items in sections {
        let section = gio::Menu::new();
        for (label, action) in items {
            if (label, action) == KEYS_MENU {
                let listed = |i: &keys::Item| (i.label, i.action);
                let keys = vec![keys::EASES.iter().map(listed).collect(), vec![listed(&keys::DELETE)]];
                section.append_submenu(Some(label), &menu_from_sections(keys));
                continue;
            }
            let item = gio::MenuItem::new(Some(label), Some(action));
            let shown = match action {
                "win.undo" => Some(primary_accel(false, "z")),
                "win.redo" => Some(primary_accel(true, "z")),
                "win.cut-out" => Some("<Shift>Delete".into()),
                "win.zoom-in" => Some(primary_accel(false, "equal")),
                "win.zoom-out" => Some(primary_accel(false, "minus")),
                "win.zoom-actual" => Some(primary_accel(false, "1")),
                "win.zoom-fit" => Some(primary_accel(false, "0")),
                _ => arrange::items().find(|item| item.action == action).map(|item| item.accel(item.key)),
            };
            if let Some(accel) = shown {
                item.set_attribute_value("accel", Some(&accel.to_variant()));
            }
            section.append_item(&item);
        }
        menu.append_section(None, &section);
    }
    menu
}

/// The File menu: New and Open, Save and Save As, Play and Publish, Close
/// (and Quit on platforms without a native Application menu).
fn file_menu(macos: bool) -> gio::Menu {
    menu_from_sections(file_menu_sections(macos))
}

/// The editor's menus: File, Edit, View, and Help. On macOS this is the
/// native menu bar, following Apple's Human Interface Guidelines, beside
/// GTK's built-in Application menu; calling `set_menubar` replaces GTK's
/// `default-menu`, so Edit and Window (`window-submenu`) are included
/// explicitly. Elsewhere it is the header bar's hamburger menu (or the
/// in-window top menu bar, with Alt mnemonics), with the same top-level
/// menus less Window (a macOS convention).
fn menubar_with_mnemonics(macos: bool, mnemonics: bool) -> gio::Menu {
    let label = |plain: &'static str, mnemonic: &'static str| if mnemonics { mnemonic } else { plain };
    let bar = gio::Menu::new();
    bar.append_submenu(Some(label("File", "_File")), &file_menu(macos));
    bar.append_submenu(Some(label("Edit", "_Edit")), &menu_from_sections(edit_menu_sections(macos)));
    bar.append_submenu(Some(label("View", "_View")), &menu_from_sections(view_menu_sections(macos)));
    if macos {
        let window_menu = gio::MenuItem::new_submenu(Some("Window"), &gio::Menu::new());
        window_menu.set_attribute_value("gtk-macos-special", Some(&"window-submenu".to_variant()));
        bar.append_item(&window_menu);
    }
    bar.append_submenu(Some(label("Help", "_Help")), &menu_from_sections(help_menu_sections()));
    bar
}

fn menubar(macos: bool) -> gio::Menu {
    menubar_with_mnemonics(macos, false)
}

/// The Windows/KDE-style in-window top menu bar, with Alt mnemonics on the
/// top-level submenus.
fn top_menubar() -> gio::Menu {
    menubar_with_mnemonics(false, true)
}

/// Builds the CSD `HeaderBar` and its buttons for header-bar mode (and for
/// Linux Wayland's plain title bar when menu-bar mode hides the buttons).
fn build_header_controls(hamburger_model: &gio::Menu, sender: &ComponentSender<App>) -> HeaderControls {
    let bar = gtk::HeaderBar::new();

    let hamburger = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .tooltip_text("Menu")
        .menu_model(hamburger_model)
        .build();
    bar.pack_start(&hamburger);

    let undo = gtk::Button::builder()
        .icon_name("edit-undo-symbolic")
        .tooltip_text(format!("Undo ({})", primary_shortcut(false, "Z")))
        .build();
    let s = sender.clone();
    undo.connect_clicked(move |_| s.input(AppMsg::Undo));
    bar.pack_start(&undo);

    let redo = gtk::Button::builder()
        .icon_name("edit-redo-symbolic")
        .tooltip_text(format!("Redo ({})", primary_shortcut(true, "Z")))
        .build();
    let s = sender.clone();
    redo.connect_clicked(move |_| s.input(AppMsg::Redo));
    bar.pack_start(&redo);

    let kill = gtk::Button::builder()
        .label("Kill Stage")
        .tooltip_text("SIGKILL the stage process to test crash recovery")
        .build();
    let s = sender.clone();
    kill.connect_clicked(move |_| s.input(AppMsg::KillStage));
    bar.pack_end(&kill);

    let restart = gtk::Button::builder().label("Restart Stage").build();
    let s = sender.clone();
    restart.connect_clicked(move |_| s.input(AppMsg::RestartStage));
    bar.pack_end(&restart);

    HeaderControls { bar, hamburger, undo, redo, restart, kill }
}

/// Registers a stateless action directly on a `gio::ActionMap` (`Application`
/// for `app.*`, `ApplicationWindow` for `win.*`) so both in-window popovers
/// and the native macOS menu bar can resolve it.
fn add_stateless<A: ActionName<State = (), Target = ()>>(
    map: &impl gio::prelude::ActionMapExt,
    sender: &ComponentSender<App>,
    msg: impl Fn() -> AppMsg + 'static,
) {
    let s = sender.clone();
    let action: gio::SimpleAction = RelmAction::<A>::new_stateless(move |_| s.input(msg())).into();
    map.add_action(&action);
}

/// The menus' actions, with their accelerators.
fn register_file_actions(window: &gtk::ApplicationWindow, sender: &ComponentSender<App>) {
    let app = relm4::main_application();
    // Register `win.*` actions on the window's own ActionMap (not only via
    // `insert_action_group`) so GTK's macOS menubar muxer sees them, and
    // `app.quit` on the application so the native Application menu's Quit
    // item routes through the unsaved-changes check.
    add_stateless::<NewAction>(window, sender, || AppMsg::New);
    add_stateless::<OpenAction>(window, sender, || AppMsg::Open);
    add_stateless::<ImportAction>(window, sender, || AppMsg::Import);
    add_stateless::<SaveAction>(window, sender, || AppMsg::Save);
    add_stateless::<SaveAsAction>(window, sender, || AppMsg::SaveAs);
    add_stateless::<PlayAction>(window, sender, || AppMsg::Play);
    add_stateless::<AddGameCodeAction>(window, sender, || AppMsg::AddGameCode);
    add_stateless::<PublishAction>(window, sender, || AppMsg::Publish);
    add_stateless::<PublishWebAction>(window, sender, || AppMsg::PublishWeb);
    add_stateless::<CloseAction>(window, sender, || AppMsg::Close);
    add_stateless::<ToggleGridSnapAction>(window, sender, || AppMsg::ToggleGridSnap);
    add_stateless::<NextViewAction>(window, sender, || AppMsg::NextView);
    add_stateless::<TogglePreviewLightAction>(window, sender, || AppMsg::TogglePreviewLight);
    add_stateless::<ZoomInAction>(window, sender, || AppMsg::Zoom(ZoomBy::Step(true)));
    add_stateless::<ZoomOutAction>(window, sender, || AppMsg::Zoom(ZoomBy::Step(false)));
    add_stateless::<ZoomActualAction>(window, sender, || AppMsg::Zoom(ZoomBy::Actual));
    add_stateless::<ZoomFitAction>(window, sender, || AppMsg::ZoomFit);
    add_stateless::<CarveAction>(window, sender, || AppMsg::Carve);
    window.add_action(&cut_out_action(window, sender));
    add_stateless::<UnionAction>(window, sender, || AppMsg::Combine(Combine::Union));
    add_stateless::<SubtractAction>(window, sender, || AppMsg::Combine(Combine::Subtract));
    add_stateless::<IntersectAction>(window, sender, || AppMsg::Combine(Combine::Intersect));
    for item in arrange::items() {
        window.add_action(&arrange_action(window, sender, item));
    }
    for item in keys::items() {
        let (s, what) = (sender.clone(), item.what);
        let action = gio::SimpleAction::new(item.action.trim_start_matches("win."), None);
        action.connect_activate(move |_, _| s.input(AppMsg::Keys(what)));
        window.add_action(&action);
    }
    window.add_action(&undo_action(window, sender, false));
    window.add_action(&undo_action(window, sender, true));
    // Undo and Redo follow the focus into and out of text fields.
    let s = sender.clone();
    window.connect_focus_widget_notify(move |_| s.input(AppMsg::FocusMoved));
    let win = window.clone();
    let fullscreen: gio::SimpleAction = RelmAction::<FullscreenAction>::new_stateless(move |_| {
        if win.is_fullscreen() {
            win.unfullscreen();
        } else {
            win.fullscreen();
        }
    })
    .into();
    window.add_action(&fullscreen);
    add_stateless::<PreferencesAction>(&app, sender, || AppMsg::OpenPreferences);
    add_stateless::<QuitAction>(&app, sender, || AppMsg::CloseRequested);

    let new_accel = primary_accel(false, "n");
    let open_accel = primary_accel(false, "o");
    let import_accel = primary_accel(false, "r");
    let save_accel = primary_accel(false, "s");
    let save_as_accel = primary_accel(true, "s");
    let play_return = primary_accel(false, "Return");
    let play_kp_enter = primary_accel(false, "KP_Enter");
    let close_accel = primary_accel(false, "w");
    let prefs_accel = primary_accel(false, "comma");
    let quit_accel = primary_accel(false, "q");
    app.set_accelerators_for_action::<NewAction>(&[&new_accel]);
    app.set_accelerators_for_action::<OpenAction>(&[&open_accel]);
    app.set_accelerators_for_action::<ImportAction>(&[&import_accel]);
    app.set_accelerators_for_action::<SaveAction>(&[&save_accel]);
    app.set_accelerators_for_action::<SaveAsAction>(&[&save_as_accel]);
    app.set_accelerators_for_action::<PlayAction>(&[&play_return, &play_kp_enter]);
    app.set_accelerators_for_action::<PublishAction>(&["<Shift>F12"]);
    app.set_accelerators_for_action::<CloseAction>(&[&close_accel]);
    app.set_accelerators_for_action::<PreferencesAction>(&[&prefs_accel]);
    app.set_accelerators_for_action::<QuitAction>(&[&quit_accel]);
    if !uses_native_menubar(cfg!(target_os = "macos")) {
        app.set_accelerators_for_action::<FullscreenAction>(&["F11"]);
    }
}

/// Opens the project in `dir`.
fn open_copy(dir: &Path) -> anyhow::Result<WorkingCopy> {
    use anyhow::Context;
    let project = backstage_core::load(dir).with_context(|| format!("{}", dir.display()))?;
    let assets =
        backstage_core::load_asset_files(&project, dir).with_context(|| format!("{}", dir.display()))?;
    new_copy(project, assets, Some(dir))
}

/// What game code finds by name that `command` renames, and to what: a scene,
/// an input action, a sound, or a clock. `project` is from before it.
fn renamed(project: &Project, command: &edit::Command) -> Option<(String, String)> {
    use edit::Command;
    let (name, to) = match command {
        // An undo's runs backwards, so it can be any of them.
        Command::Batch(commands) => return commands.iter().find_map(|c| renamed(project, c)),
        Command::RenameAction { name, to } => (name, to),
        Command::SetScene { id, scene: Some(scene) } => (&project.director.states.get(id)?.name, &scene.name),
        Command::SetSound { id, sound: Some(sound) } => (&project.sounds.get(id)?.name, &sound.name),
        Command::SetClock { id, clock: Some(clock) } => (&project.clocks.get(id)?.name, &clock.name),
        _ => return None,
    };
    (name != to).then(|| (name.clone(), to.clone()))
}

/// A working copy of `project` and its asset files, saved at `dir` if it
/// has a path, with autosave to a fresh recovery directory if one can be
/// made.
fn new_copy(project: Project, assets: AssetFiles, dir: Option<&Path>) -> anyhow::Result<WorkingCopy> {
    let recovery = Recovery::default_dir().and_then(|rdir| Recovery::create(rdir, &project, dir));
    let recovery = match recovery {
        Ok(recovery) => Some(recovery),
        Err(e) => {
            eprintln!("autosave is off: cannot create a recovery directory: {e}");
            None
        }
    };
    let copy = WorkingCopy::new(project, assets, dir.map(Path::to_owned), recovery)?;
    if let Some(dir) = copy.recovery_dir() {
        eprintln!("autosaving edits to {}", dir.display());
    }
    Ok(copy)
}

/// The timeline's starting height.
const TIMELINE_H: i32 = 240;

const CSS: &str = "
.backstage-menubar {
    padding: 2px 6px;
    border-bottom: 1px solid alpha(currentColor, 0.14);
}
.backstage-menubar button {
    min-height: 24px;
    padding: 0 6px;
}
headerbar.backstage-plain-titlebar {
    min-height: 34px;
    padding-top: 2px;
    padding-bottom: 2px;
}
.backstage-layers row {
    min-height: 0;
    padding: 0;
}
.backstage-layers entry {
    min-height: 0;
    padding-top: 0;
    padding-bottom: 0;
}
.backstage-flag {
    min-height: 0;
    min-width: 0;
    padding: 1px 3px;
}
.backstage-key {
    min-height: 0;
    min-width: 0;
    padding: 1px 5px;
}
.backstage-property-row {
    font-size: 0.9em;
    opacity: 0.75;
}
.backstage-panel-title {
    font-weight: bold;
    padding: 6px 8px;
    opacity: 0.8;
}
/* The theme pads its separators, to be easier to grab, over the first keys. */
/* The song editor's instruments line up with the rows drawn beside them. */
button.backstage-song-row {
    min-height: 26px;
    padding: 0 10px;
    border: none;
    border-radius: 0;
}
button.backstage-song-picked {
    background: @theme_selected_bg_color;
    color: @theme_selected_fg_color;
}
paned.backstage-timeline-split > separator {
    margin: 0;
    padding: 0;
}
.backstage-stage-status {
    background: rgba(0, 0, 0, 0.55);
    color: white;
    font-family: monospace;
    font-size: 0.85em;
    padding: 3px 8px;
    border-radius: 4px;
}
.backstage-build-strip {
    background: rgba(0, 0, 0, 0.7);
    color: white;
    padding: 3px 4px 3px 10px;
    border-radius: 6px;
}
.backstage-view-bar {
    background: @theme_bg_color;
    padding: 2px;
    border-radius: 6px;
}
.backstage-view-bar button {
    min-height: 24px;
    min-width: 24px;
    padding: 0 4px;
}
.backstage-view-bar button.backstage-tag-chip,
button.backstage-tag-chip {
    min-height: 0;
    min-width: 0;
    padding: 1px 6px;
    font-size: 0.85em;
}
.backstage-welcome {
    background: @theme_bg_color;
    padding: 16px;
}
.backstage-welcome button {
    padding: 8px 14px;
    min-width: 340px;
}
.backstage-stage-banner {
    background: rgba(20, 20, 24, 0.85);
    color: white;
    font-size: 1.2em;
    padding: 16px 24px;
    border-radius: 8px;
}
";

/// For windows without transparency, which GTK's are when it draws with
/// Vulkan or OpenGL on Windows: what a shadow, a rounded corner, or a menu's
/// arrow would leave see-through is black. A dialog still has the 12 px GTK
/// keeps around a window it draws the title bar of, for resizing, so that gets
/// a frame.
const OPAQUE_CSS: &str = "
popover.background {
    margin: 0;
    padding: 0;
}
popover > contents {
    border-radius: 0;
    box-shadow: none;
    margin: 0;
}
popover > arrow {
    background: none;
    border: none;
    min-height: 0;
    min-width: 0;
}
tooltip {
    border-radius: 0;
    box-shadow: none;
    margin: 0;
}
dnd {
    background: @theme_bg_color;
}
window.csd {
    border-radius: 0;
    box-shadow: 0 0 0 12px @theme_bg_color;
}
window.csd > .titlebar {
    border-radius: 0;
}
";

#[cfg(test)]
mod tests {
    use super::{
        AppMsg, Arrange, At, COMBINE_ITEMS, Do, LayersOutput, PointerAt, PointerEvent, PropertiesOutput,
        TimelineOutput, asks_for_menu, cant_place, commits_first, cursor_name, file_menu, file_menu_sections,
        frame_rate, leaves, menubar, point_in, primary_accel, primary_accel_for, primary_shortcut_for,
        top_menubar, uses_native_menubar, view_status, waits,
    };
    use crate::song_editor::SongOutput;
    use crate::songs::{Row, SongEdit};
    use backstage_core::SoundId;
    use backstage_core::{EditorPrefs, Vec2, ViewMode};
    use backstage_protocol::CursorKind;
    use gtk::gio::prelude::MenuModelExt;

    fn collect_sections(menu: &gtk::gio::MenuModel) -> Vec<Vec<(String, String)>> {
        (0..menu.n_items())
            .map(|i| {
                let section = menu.item_link(i, "section").expect("menu section");
                (0..section.n_items())
                    .map(|j| {
                        let label = section
                            .item_attribute_value(j, "label", None)
                            .and_then(|v| v.get::<String>())
                            .unwrap_or_default();
                        let action = section
                            .item_attribute_value(j, "action", None)
                            .and_then(|v| v.get::<String>())
                            .unwrap_or_default();
                        (label, action)
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn every_cursor_has_a_css_name() {
        assert_eq!(cursor_name(CursorKind::Default), "default");
        assert_eq!(cursor_name(CursorKind::ResizeNwse), "nwse-resize");
        assert_eq!(cursor_name(CursorKind::Rotate), "crosshair");
        assert_eq!(cursor_name(CursorKind::Text), "text");
        assert_eq!(cursor_name(CursorKind::Move), "move");
    }

    const START: At = At { anim: None, clock: backstage_core::Time::ZERO };

    fn edited() -> PropertiesOutput {
        let (node, property) = (backstage_core::NodeId::from_raw(1), backstage_core::Property::X);
        PropertiesOutput::EditValue { node, property, value: backstage_core::Value::Number(1.0), at: START }
    }

    fn keyed() -> PropertiesOutput {
        let (node, property) = (backstage_core::NodeId::from_raw(1), backstage_core::Property::X);
        PropertiesOutput::SetKeyed { node, property, on: true, at: START }
    }

    #[test]
    fn placing_nothing_says_why() {
        assert_eq!(cant_place(true, false, false, true), None);
        assert_eq!(cant_place(true, true, false, true), Some("Finish the path first"));
        let others = [(false, false, false, true), (true, false, true, true), (true, false, false, false)];
        for (ready, drawing, held, shown) in others {
            assert!(cant_place(ready, drawing, held, shown).is_some(), "{ready} {drawing} {held} {shown}");
        }
    }

    #[test]
    fn a_drop_lands_where_the_composition_is_shown() {
        use backstage_core::sample::{self, ids::*};
        let p = sample::bounce(); // 550 x 400
        let shown = Vec2::new(278.0, 203.0);
        assert_eq!(point_in(&p, STAGE, shown, None), shown);
        assert_eq!(point_in(&p, BALL, shown, None), Vec2::new(3.0, 3.0), "its origin is at the centre");
        assert_eq!(point_in(&p, BALL, shown, Some(10.0)), Vec2::ZERO, "on its own grid");
    }

    #[test]
    fn what_acts_on_the_selection_waits_for_the_stage() {
        let delete = AppMsg::Delete { repeat: false, cut: false };
        let dropped = backstage_core::CompId::from_raw(1);
        let place = AppMsg::Place { placed: dropped, into: dropped, to: Vec2::ZERO };
        assert!(!waits(&AppMsg::Drop(dropped, Vec2::ZERO), false), "the view can move meanwhile");
        for msg in [
            AppMsg::Arrange(Arrange::Cut),
            AppMsg::Undo,
            AppMsg::Redo,
            AppMsg::Nudge(1.0, 0.0),
            AppMsg::EditWords(dropped, backstage_core::NodeId::from_raw(1)),
            delete,
            place,
        ] {
            assert!(waits(&msg, false), "{msg:?}");
        }
        assert!(waits(&AppMsg::Escape, false));
        assert!(!waits(&AppMsg::Escape, true), "it cancels the drag at once");
        let moved = TimelineOutput::MoveKeys {
            anim: backstage_core::AnimId::from_raw(1),
            keys: Default::default(),
            by: backstage_core::Time::ZERO,
        };
        let picked = TimelineOutput::PickKeys(backstage_core::AnimId::from_raw(1), Default::default());
        let new = TimelineOutput::Animation(crate::animation_menu::AnimationAsk::New);
        for out in [moved, TimelineOutput::DeleteKeys, picked, new] {
            assert!(waits(&AppMsg::Timeline(out), false), "in the order they were asked for");
        }
        assert!(!waits(&AppMsg::Timeline(TimelineOutput::KeysHeld(true)), false), "Escape needs it");
        let node = backstage_core::NodeId::from_raw(1);
        for out in [
            edited(),
            keyed(),
            PropertiesOutput::SetTags { node, tags: vec!["solid".into()] },
            PropertiesOutput::ToggleTag { node, tag: "solid".into() },
        ] {
            assert!(waits(&AppMsg::Properties(out), false), "each is for the document the last one left");
        }
        assert!(!waits(&AppMsg::Properties(PropertiesOutput::Hold(START)), false), "playback stops at once");
        assert!(waits(&AppMsg::Song(SongOutput::Edit(SoundId::from_raw(1), SongEdit::AddInstrument)), false));
        assert!(!waits(&AppMsg::Song(SongOutput::Held(true)), false), "Escape needs it");
        assert!(!waits(&AppMsg::RestartStage, false), "a stage that never answers can be restarted");
        assert!(!waits(&AppMsg::CloseRequested, false));
    }

    #[test]
    fn what_needs_the_whole_document_commits_the_field_being_typed_in() {
        for msg in [AppMsg::Save, AppMsg::SaveAs, AppMsg::CloseRequested, AppMsg::Play, AppMsg::Publish] {
            assert!(commits_first(&msg), "{msg:?}");
            // Waiting there would lose it with a stage that stops.
            assert!(!waits(&msg, false), "{msg:?}");
        }
        assert!(!commits_first(&AppMsg::Undo), "it's the field's own, there");
        assert!(leaves(&AppMsg::CloseRequested) && !leaves(&AppMsg::Save));
    }

    #[test]
    fn a_menu_opens_only_for_the_last_thing_asked() {
        let at = PointerAt::new(1.0, 2.0);
        let row = LayersOutput::Menu { node: None, enters: None, at: (1.0, 2.0) };
        let song = AppMsg::Song(SongOutput::Menu { row: Row::default(), block: None, at: (1.0, 2.0) });
        for msg in [AppMsg::RightClick(at), AppMsg::Timeline(TimelineOutput::Layers(row)), song] {
            assert_eq!(asks_for_menu(&msg), Some(true), "{msg:?}");
        }
        let click = AppMsg::Timeline(TimelineOutput::Layers(LayersOutput::Select(
            Vec::new(),
            backstage_protocol::PickMode::Replace,
        )));
        let key = AppMsg::Properties(keyed());
        let row = AppMsg::Library(crate::library::LibraryOutput::Inspect(None));
        assert!(!waits(&row, false), "it changes no document");
        for msg in [AppMsg::Press(PointerEvent::Down(at), false), click, key, row, AppMsg::Undo] {
            assert_eq!(asks_for_menu(&msg), Some(false), "{msg:?}");
        }
        // The pointer moving on, the clock, and what the menu itself does.
        for msg in [
            AppMsg::Pointer(PointerEvent::Move(at)),
            AppMsg::Press(PointerEvent::Up(at), false),
            AppMsg::Tick,
            AppMsg::Menu(Do::Delete),
            // The right-click that ended it asked for the menu first.
            AppMsg::Timeline(TimelineOutput::Layers(LayersOutput::Rename {
                node: backstage_core::NodeId::from_raw(1),
                name: "n".into(),
            })),
            // So did the one that committed a number being typed.
            AppMsg::Properties(edited()),
            AppMsg::Song(SongOutput::Edit(SoundId::from_raw(1), SongEdit::Tempo(90.0))),
        ] {
            assert_eq!(asks_for_menu(&msg), None, "{msg:?}");
        }
    }

    #[test]
    fn no_frames_reads_as_idle() {
        assert_eq!(frame_rate(0), "idle");
        assert_eq!(frame_rate(60), "60 fps");
    }

    #[test]
    fn primary_shortcut_formats_per_platform() {
        assert_eq!(primary_shortcut_for(false, "Z", false), "Ctrl+Z");
        assert_eq!(primary_shortcut_for(true, "Z", false), "Ctrl+Shift+Z");
        assert_eq!(primary_shortcut_for(false, "Z", true), "⌘Z");
        assert_eq!(primary_shortcut_for(true, "Z", true), "⇧⌘Z");
    }

    #[test]
    fn view_keys_say_what_they_changed_and_when_nothing_shows() {
        let prefs = EditorPrefs { view: ViewMode::Height, preview_light: true, ..Default::default() };
        assert_eq!(view_status(&prefs, true, false), "View: Height");
        assert_eq!(view_status(&prefs, true, true), "Preview light on");
        assert!(view_status(&prefs, false, false).contains("isn't lit"));
        assert!(view_status(&prefs, false, true).contains("isn't lit"));
        let plain = EditorPrefs::default();
        assert_eq!(view_status(&plain, false, false), "View: Lit", "lit is the art anyway");
        assert_eq!(view_status(&plain, false, true), "Preview light off");
    }

    #[test]
    fn primary_accel_uses_meta_on_macos_and_control_elsewhere() {
        assert_eq!(primary_accel_for(false, "q", false), "<Control>q");
        assert_eq!(primary_accel_for(true, "s", false), "<Control><Shift>s");
        assert_eq!(primary_accel_for(false, "q", true), "<Meta>q");
        assert_eq!(primary_accel_for(true, "s", true), "<Meta><Shift>s");
    }

    #[test]
    fn native_menubar_is_macos_only() {
        assert!(uses_native_menubar(true));
        assert!(!uses_native_menubar(false));
    }

    #[test]
    fn hamburger_file_menu_includes_quit_on_non_macos() {
        let menu: gtk::gio::MenuModel = file_menu(false).into();
        let expected: Vec<Vec<(String, String)>> = file_menu_sections(false)
            .into_iter()
            .map(|s| s.into_iter().map(|(l, a)| (l.into(), a.into())).collect())
            .collect();
        assert_eq!(collect_sections(&menu), expected);
        let last = expected.last().expect("closing section");
        assert_eq!(last, &[("Close".into(), "win.close".into()), ("Quit".into(), "app.quit".into())]);
    }

    #[test]
    fn macos_menubar_has_apple_hig_submenus() {
        let bar: gtk::gio::MenuModel = menubar(true).into();
        assert_eq!(bar.n_items(), 5);
        let titles: Vec<Option<String>> = (0..bar.n_items())
            .map(|i| bar.item_attribute_value(i, "label", None).and_then(|v| v.get::<String>()))
            .collect();
        assert_eq!(
            titles,
            vec![
                Some("File".into()),
                Some("Edit".into()),
                Some("View".into()),
                Some("Window".into()),
                Some("Help".into()),
            ]
        );

        let file = bar.item_link(0, "submenu").expect("File submenu");
        assert_eq!(
            collect_sections(&file),
            vec![
                vec![
                    ("New".into(), "win.new".into()),
                    ("Open…".into(), "win.open".into()),
                    ("Import…".into(), "win.import".into())
                ],
                vec![("Save".into(), "win.save".into()), ("Save As…".into(), "win.save-as".into())],
                vec![
                    ("Play".into(), "win.play".into()),
                    ("Publish".into(), "win.publish".into()),
                    ("Publish for Web…".into(), "win.publish-web".into()),
                ],
                vec![("Add Game Code".into(), "win.add-game-code".into())],
                vec![("Preferences…".into(), "app.preferences".into())],
                vec![("Close".into(), "win.close".into())],
            ]
        );

        let edit = bar.item_link(1, "submenu").expect("Edit submenu");
        assert_eq!(
            collect_sections(&edit),
            vec![
                vec![("Undo".into(), "win.undo".into()), ("Redo".into(), "win.redo".into())],
                vec![
                    ("Cut".into(), "win.cut".into()),
                    ("Copy".into(), "win.copy".into()),
                    ("Paste".into(), "win.paste".into()),
                    ("Duplicate".into(), "win.duplicate".into()),
                    ("Select All".into(), "win.select-all".into()),
                ],
                vec![
                    ("Bring to Front".into(), "win.bring-to-front".into()),
                    ("Bring Forward".into(), "win.bring-forward".into()),
                    ("Send Backward".into(), "win.send-backward".into()),
                    ("Send to Back".into(), "win.send-to-back".into()),
                ],
                vec![
                    ("Group".into(), "win.group".into()),
                    ("Ungroup".into(), "win.ungroup".into()),
                    ("Make Composition".into(), "win.make-composition".into()),
                ],
                COMBINE_ITEMS.map(|(l, a)| (l.into(), a.into())).to_vec(),
                vec![("Keys".into(), String::new())],
                vec![("Delete".into(), "selection.delete".into())],
            ]
        );

        let view = bar.item_link(2, "submenu").expect("View submenu");
        assert_eq!(
            collect_sections(&view),
            vec![
                vec![("Snap to Grid".into(), "win.toggle-grid-snap".into())],
                vec![
                    ("Next View".into(), "win.next-view".into()),
                    ("Preview Light".into(), "win.toggle-preview-light".into())
                ],
                vec![
                    ("Zoom In".into(), "win.zoom-in".into()),
                    ("Zoom Out".into(), "win.zoom-out".into()),
                    ("Zoom to 100%".into(), "win.zoom-actual".into()),
                    ("Zoom to Fit".into(), "win.zoom-fit".into())
                ]
            ]
        );

        assert!(bar.item_link(3, "submenu").is_some());
        let special = bar.item_attribute_value(3, "gtk-macos-special", None).and_then(|v| v.get::<String>());
        assert_eq!(special.as_deref(), Some("window-submenu"));

        let help = bar.item_link(4, "submenu").expect("Help submenu");
        assert_eq!(collect_sections(&help), vec![vec![("Backstage2D Help".into(), "app.help".into())]]);
    }

    fn titles(bar: &gtk::gio::MenuModel) -> Vec<String> {
        (0..bar.n_items())
            .map(|i| bar.item_attribute_value(i, "label", None).and_then(|v| v.get::<String>()).unwrap())
            .collect()
    }

    fn strings(sections: &[Vec<(&str, &str)>]) -> Vec<Vec<(String, String)>> {
        sections.iter().map(|s| s.iter().map(|(l, a)| ((*l).into(), (*a).into())).collect()).collect()
    }

    /// The hamburger has the macOS bar's top-level menus, less Window, with
    /// the document's Undo and Redo, Full Screen, and Quit under File.
    #[test]
    fn hamburger_matches_the_macos_menus() {
        let bar: gtk::gio::MenuModel = menubar(false).into();
        assert_eq!(titles(&bar), ["File", "Edit", "View", "Help"]);
        let mac: gtk::gio::MenuModel = menubar(true).into();
        let mac_titles: Vec<String> = titles(&mac).into_iter().filter(|t| t != "Window").collect();
        assert_eq!(titles(&bar), mac_titles);

        let file = bar.item_link(0, "submenu").expect("File submenu");
        assert_eq!(collect_sections(&file), strings(&file_menu_sections(false)));
        let edit = bar.item_link(1, "submenu").expect("Edit submenu");
        let mac_edit = mac.item_link(1, "submenu").expect("Edit submenu");
        let mac_sections = collect_sections(&mac_edit);
        let expected: Vec<_> = mac_sections
            .into_iter()
            .filter(|s| s != &[("Delete".into(), "selection.delete".into())])
            .collect();
        assert_eq!(collect_sections(&edit), expected, "all but the text fields' Delete");
        let accel = |section: i32, item: i32| {
            edit.item_link(section, "section")
                .and_then(|s| s.item_attribute_value(item, "accel", None))
                .and_then(|v| v.get::<String>())
        };
        assert_eq!(accel(0, 0), Some(primary_accel(false, "z")));
        assert_eq!(accel(1, 3), Some(primary_accel(false, "d")), "Duplicate");
        assert_eq!(accel(2, 0), Some(primary_accel(true, "bracketright")), "Bring to Front");
        assert_eq!(accel(3, 1), Some(primary_accel(true, "g")), "Ungroup");
        assert_eq!(accel(4, 0).as_deref(), Some("<Shift>Delete"), "Cut Out");
        let keys =
            edit.item_link(5, "section").and_then(|s| s.item_link(0, "submenu")).expect("Keys submenu");
        let listed: Vec<String> = collect_sections(&keys).into_iter().flatten().map(|(_, a)| a).collect();
        assert_eq!(listed, crate::keys::items().map(|i| i.action).collect::<Vec<_>>());
        let view = bar.item_link(2, "submenu").expect("View submenu");
        assert_eq!(
            collect_sections(&view),
            strings(&[
                vec![("Snap to Grid", "win.toggle-grid-snap")],
                vec![("Next View", "win.next-view"), ("Preview Light", "win.toggle-preview-light")],
                vec![
                    ("Zoom In", "win.zoom-in"),
                    ("Zoom Out", "win.zoom-out"),
                    ("Zoom to 100%", "win.zoom-actual"),
                    ("Zoom to Fit", "win.zoom-fit")
                ],
                vec![("Full Screen", "win.fullscreen")]
            ])
        );
        let help = bar.item_link(3, "submenu").expect("Help submenu");
        assert_eq!(collect_sections(&help), strings(&[vec![("Backstage2D Help", "app.help")]]));
    }

    #[test]
    fn top_menubar_matches_the_hamburger_menus_with_mnemonics() {
        let top: gtk::gio::MenuModel = top_menubar().into();
        let hamburger: gtk::gio::MenuModel = menubar(false).into();
        assert_eq!(titles(&top), ["_File", "_Edit", "_View", "_Help"]);
        assert_eq!(top.n_items(), hamburger.n_items());
        for i in 0..top.n_items() {
            let a = top.item_link(i, "submenu").expect("top submenu");
            let b = hamburger.item_link(i, "submenu").expect("hamburger submenu");
            assert_eq!(collect_sections(&a), collect_sections(&b), "submenu {i}");
        }
    }
}

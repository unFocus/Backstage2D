//! Self-driving smoke test for headless UI runs. See `tests/ui_smoke.rs`.
//!
//! - `BACKSTAGE_SMOKE=1` runs the editing loop in the real editor, through
//!   the same paths as the user: wait for frames, click on the stage (only
//!   under `backstage_uidriver`, which gives it real input: click the
//!   ground, Shift-click a ball, click empty stage), scrub the timeline,
//!   select the first node, nudge, kill the stage once
//!   the edit is committed, check the restarted stage replayed it, save, then
//!   undo and exit 0 without cleaning up, like a crash. That leaves unsaved
//!   edits (the undo) in the recovery directory.
//! - `BACKSTAGE_SMOKE=restore`, run next with the same state directory,
//!   answers the restore prompt with Restore and passes once the stage has
//!   loaded the restored document, history included.
//! - `BACKSTAGE_SMOKE=files` checks the File menu's project lifecycle: once
//!   the startup project has loaded, File → New (Ctrl+N) loads a blank,
//!   untitled project, File → Close (Ctrl+W) leaves no project and no stage,
//!   and opening the startup project again loads it on a new stage.
//! - `BACKSTAGE_SMOKE=play` checks Play: once the startup project has
//!   loaded, Ctrl+Enter starts a player on a movie of the edited project,
//!   and Play again (from the menu's action: the player's window has the
//!   keyboard) replaces it. The first player's exit is not
//!   reported as a failure, and the second one keeps running. A project with
//!   game code is built and run in its own game both times.
//!
//! - `BACKSTAGE_SMOKE=build` (only under `backstage_uidriver`) checks what a
//!   build of game code shows: Play, a click on Stop in the strip over the
//!   stage, then Play again on code that doesn't compile, whose errors open
//!   in a window and are copied whole. A click on the first one's place in the
//!   code opens it in the code editor. Save As then closes the window.
//! - `BACKSTAGE_SMOKE=publish` publishes a project with game code, and passes
//!   once the game is written.
//! - `BACKSTAGE_SMOKE=norust` plays a project with game code where there's no
//!   cargo, and passes once the editor says that it's missing.
//! - `BACKSTAGE_SMOKE=editcode` double-clicks a code file in the Library,
//!   and passes once the code editor from the preferences has started.
//! - `BACKSTAGE_SMOKE=import` checks File → Import: once the startup
//!   project has loaded, it imports the SVG at `BACKSTAGE_SMOKE_IMPORT`
//!   (as picking it in the dialog does), checks the commit added the
//!   composition and selected the placed instance, then kills the stage:
//!   the restarted one must replay the import (its asset's bytes included)
//!   into a matching document.
//!
//! - `BACKSTAGE_SMOKE=fields` (only under `backstage_uidriver`) checks the
//!   keys and wheel of Properties' fields: the wheel over a number scrolls
//!   the panel and edits nothing until the field has the focus, and Enter or
//!   Escape commits a field once and gives the stage the keys back. Saving
//!   commits the one being typed in and leaves the cursor there, also when
//!   the stage has just stopped. Tags typed for Grid Paint are on the cell
//!   clicked next.
//! - `BACKSTAGE_SMOKE=menubar` (only under `backstage_uidriver`, with the top
//!   menu bar shown) checks that after F10, arrow keys and Enter drive the
//!   menu bar instead of nudging or playing, Escape returns focus to the
//!   stage without deselecting, and arrow keys nudge again afterwards.
//!
//! The app calls the hooks below and carries out the [`SmokeStep`]s they
//! return.

use backstage_core::sample::ids::{EYES, FREE_BALL, GROUND, SYNCED_BALL};
use backstage_core::{CompId, NodeId, Project, Time, Vec2, World, evaluate_from};
use std::time::Duration;

pub const SMOKE_ENV: &str = "BACKSTAGE_SMOKE";
/// The file `BACKSTAGE_SMOKE=import` imports.
pub const SMOKE_IMPORT_ENV: &str = "BACKSTAGE_SMOKE_IMPORT";
/// Where build mode's report has its first error: after cargo's own line and
/// the warnings that the test project's build script prints.
pub const FIRST_ERROR_LINE: i32 = 1001;
pub const SMOKE_TIMEOUT: Duration = Duration::from_secs(40);
/// The editor's stage starts paused and draws only when something changes,
/// so a phase sees just a frame or two; one proves the stage draws.
const FRAMES_PER_PHASE: u32 = 1;

/// Where a smoke click on the stage lands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ClickTarget {
    /// The middle of what this node of the edited composition draws.
    Node(NodeId),
    /// A point in stage coordinates.
    Stage(Vec2),
}

/// One click or drag on the stage, and the selection it should leave.
struct Pick {
    what: &'static str,
    target: ClickTarget,
    /// Drag from `target` to here instead of clicking.
    drag_to: Option<ClickTarget>,
    shift: bool,
    expected: &'static [NodeId],
}

/// The sample's stage, clicked and dragged on through the real GUI.
const PICKS: [Pick; 4] = [
    Pick {
        what: "clicked the ground",
        target: ClickTarget::Node(GROUND),
        drag_to: None,
        shift: false,
        expected: &[GROUND],
    },
    Pick {
        what: "shift-clicked the free ball",
        target: ClickTarget::Node(FREE_BALL),
        drag_to: None,
        shift: true,
        expected: &[GROUND, FREE_BALL],
    },
    Pick {
        what: "clicked empty stage",
        target: ClickTarget::Stage(Vec2::new(10.0, 10.0)),
        drag_to: None,
        shift: false,
        expected: &[],
    },
    // Everything above the ground (stage y 340..400), bottom to top.
    Pick {
        what: "marquee-selected the eyes and both balls",
        target: ClickTarget::Stage(Vec2::new(10.0, 10.0)),
        drag_to: Some(ClickTarget::Stage(Vec2::new(540.0, 330.0))),
        shift: false,
        expected: &[EYES, FREE_BALL, SYNCED_BALL],
    },
];

/// Where the smoke test drags the ground's middle (stage 275, 370) to: 40
/// stage units right.
pub const GROUND_DRAGGED_TO: Vec2 = Vec2::new(315.0, 370.0);

/// Real input to one field of the document's properties, or of Grid Paint's
/// bar, in the order the fields test goes. All but the wheels type a value, and
/// all but them, `Tags`, and `Save` leave the field and press a tool's key.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FieldInput {
    /// The wheel over the stage's width.
    Wheel,
    /// The same once the field has the focus: one notch up.
    FocusedWheel,
    /// The stage's width, left with Enter.
    Enter,
    /// The stage's width, left with Escape.
    Escape,
    /// The game's title, cut and pasted back in its field, left with Enter.
    Title,
    /// The Grid Paint brush's tags, left by painting a cell, which has them.
    Tags,
    /// The game's title, not left: Ctrl+S saves it all the same.
    Save,
    /// The same with the stage just stopped: the save waits for the next one.
    Down,
}

impl FieldInput {
    fn next(self) -> Option<Self> {
        match self {
            Self::Wheel => Some(Self::FocusedWheel),
            Self::FocusedWheel => Some(Self::Enter),
            Self::Enter => Some(Self::Escape),
            Self::Escape => Some(Self::Title),
            Self::Title => Some(Self::Tags),
            Self::Tags => Some(Self::Save),
            Self::Save => Some(Self::Down),
            Self::Down => None,
        }
    }

    /// What the field holds after it: what it types, or the sample's 550
    /// one step up.
    pub fn text(self) -> &'static str {
        match self {
            Self::Wheel => "",
            Self::FocusedWheel => "551",
            Self::Enter => "640",
            Self::Escape => "700",
            Self::Title => "fields",
            Self::Tags => "typed",
            Self::Save => "saved",
            Self::Down => "down",
        }
    }

    /// The tool key pressed after leaving: never the tool already chosen.
    pub fn tool_key(self) -> &'static str {
        match self {
            Self::Wheel | Self::FocusedWheel | Self::Escape => "v",
            Self::Enter => "a",
            Self::Title | Self::Tags => "g",
            Self::Save | Self::Down => "l",
        }
    }

    /// How many edits the document has had after it.
    pub fn edits(self) -> u64 {
        match self {
            Self::Wheel => 0,
            Self::FocusedWheel => 1,
            Self::Enter => 2,
            Self::Escape => 3,
            Self::Title => 4,
            Self::Tags => 5,
            Self::Save => 6,
            Self::Down => 7,
        }
    }
}

/// One step of the `menubar` smoke test: drive the top menu bar with F10,
/// leave it with Escape (from a popover and from the bar), choose an item with
/// the mouse, then verify tool and arrow shortcuts still reach the stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuBarStep {
    Drive,
    Leave,
    EscapeBar,
    MouseOpenEdit,
    MouseSelectAll,
    KeysAfterMouse,
}

impl MenuBarStep {
    fn next(self) -> Option<Self> {
        match self {
            Self::Drive => Some(Self::Leave),
            Self::Leave => Some(Self::EscapeBar),
            Self::EscapeBar => Some(Self::MouseOpenEdit),
            Self::MouseOpenEdit => Some(Self::MouseSelectAll),
            Self::MouseSelectAll => Some(Self::KeysAfterMouse),
            Self::KeysAfterMouse => None,
        }
    }
}

/// What the app should do next.
#[derive(Debug, PartialEq)]
pub enum SmokeStep {
    /// Click on the stage through the UI driver, or drag to `drag_to`.
    StageInput {
        target: ClickTarget,
        drag_to: Option<ClickTarget>,
        shift: bool,
    },
    /// Scrub the timeline to this time.
    Scrub(Time),
    /// Select the first node, as a click on its timeline row does.
    Select,
    /// Enter the first instance's composition and come back out.
    Enter,
    /// Nudge the selection (without the UI driver to drag with).
    Nudge,
    Save,
    Restore,
    Undo,
    /// File → New.
    New,
    /// File → Close.
    Close,
    /// Play (Ctrl+Enter).
    Play,
    /// File → Publish.
    Publish,
    /// File → Add Game Code.
    AddGameCode,
    /// Play again, as the File menu does: the player's window has the
    /// keyboard now.
    PlayAgain,
    /// Wait a moment, then check that a player still runs.
    CheckPlaying,
    /// Wait a moment, then click Stop in the build's strip.
    StopBuild,
    /// Wait a moment, then press Copy All in the window with the errors.
    CopyErrors,
    /// Click the place in the code that the first error points to.
    OpenError,
    /// Save the project in another folder, wait a moment, then check that
    /// the window with the errors is gone.
    SaveAs,
    /// Wait a moment for the dialog, take a screenshot, and pass.
    ShowMissingRust,
    /// Double-click the last code file in the Library.
    OpenCode,
    /// Take a screenshot, and pass.
    ShowCode,
    /// Import the file `BACKSTAGE_SMOKE_IMPORT` names.
    Import,
    /// Check what the import's commit left: the composition, and the
    /// placed instance selected.
    CheckImport,
    /// Wait a moment, then check that nothing is open (no stage either,
    /// nor one restarting) and open the startup project again.
    Reopen,
    /// Wait a moment, then check the welcome screen and click its Open
    /// Sample.
    OpenSample,
    /// Check that the sample is open, and take a screenshot.
    CheckSample,
    /// Wait a moment, then press Enter on the welcome screen.
    PressNew,
    /// Give a field this input, wait a moment, then check what it did.
    Field(FieldInput),
    /// Drive or leave the top menu bar, wait a moment, then check what it did.
    MenuBar(MenuBarStep),
    Kill,
    Pass,
    Fail(String),
}

#[derive(Debug, PartialEq)]
enum Phase {
    /// Frames from the first stage.
    FirstFrames(u32),
    /// Clicked `PICKS[i]` on the stage; waiting for the pick.
    AwaitPick(usize),
    /// Asked to scrub.
    AwaitScrub,
    /// Asked to select.
    AwaitSelect,
    /// Asked to enter a composition and come back.
    AwaitEnter,
    /// Nudged; waiting for the commit.
    AwaitNudge,
    /// Killed; waiting for a new stage to replay the log.
    AwaitReplay,
    /// Frames from the restarted stage.
    SecondFrames(u32),
    /// Asked to save.
    AwaitSave,
    /// Undid; waiting for the commit.
    AwaitUndo,
    /// Restore mode: waiting for the restore prompt.
    AwaitOffer,
    /// Restored; waiting for the stage to load it.
    AwaitRestoredLoad,
    /// Files mode: waiting for the startup project to load.
    FilesStartup,
    /// Asked for File → New; waiting for the blank project to load.
    AwaitBlank,
    /// Asked for File → Close.
    AwaitClose,
    /// Asked to open the startup project again; waiting for it to load.
    AwaitReopen,
    /// Welcome mode: waiting for the welcome screen.
    WelcomeStartup,
    /// Clicked Open Sample; waiting for it to load.
    AwaitSample,
    /// Asked for File → Close, with the sample open.
    AwaitSampleClose,
    /// Pressed Enter on the welcome screen; waiting for a blank project.
    AwaitPressedNew,
    /// Code mode: waiting for the startup project to load.
    CodeStartup,
    /// Asked for game code; waiting for it.
    AwaitCode,
    /// Build mode: waiting for the startup project to load.
    BuildStartup,
    /// Pressed Play; waiting for cargo to compile something.
    AwaitCompiling,
    /// Waiting for the click on Stop to stop it.
    AwaitStopped,
    /// Pressed Play again; waiting for the build to fail.
    AwaitBuildErrors,
    /// Pressed Copy All; waiting for the clipboard.
    AwaitCopied,
    /// Clicked an error's place in the code; waiting for the code editor.
    AwaitErrorOpened,
    /// Saved in another folder; waiting for the errors' window to go.
    AwaitReportGone,
    /// Publish mode: waiting for the startup project to load.
    PublishStartup,
    /// Asked for File → Publish; waiting for the game.
    AwaitPublished,
    /// No Rust mode: waiting for the startup project to load.
    NoRustStartup,
    /// Pressed Play; waiting to be told that Rust is missing.
    AwaitNoRust,
    /// Edit code mode: waiting for the startup project to load.
    EditCodeStartup,
    /// Double-clicked a code file; waiting for the code editor.
    AwaitCodeEditor,
    /// Play mode: waiting for the startup project to load.
    PlayStartup,
    /// Pressed Play; waiting for a player to start.
    AwaitPlayer,
    /// Pressed Play again; waiting for a second player.
    AwaitReplacement {
        first: u64,
        /// Its exit arrived: game code is built between stopping the first
        /// player and starting the second.
        first_gone: bool,
    },
    /// The second player started; waiting for the first one's exit.
    AwaitReplacedExit {
        first: u64,
        second: u64,
    },
    /// Import mode: waiting for the startup project to load.
    ImportStartup,
    /// Imported; waiting for the commit.
    AwaitImport,
    /// Checking the import's result.
    AwaitImportCheck,
    /// Killed after the import; waiting for a new stage to replay it.
    AwaitImportReplay,
    /// Fields mode: waiting for the startup project to load.
    FieldsStartup,
    /// Gave a field this input; waiting for the check.
    AwaitField(FieldInput),
    /// Menu bar mode: waiting for the startup project to load.
    MenuBarStartup,
    /// Drove the menu bar; waiting for the check.
    AwaitMenuBar(MenuBarStep),
    /// Checking the second player still runs a moment later.
    AwaitStillPlaying {
        second: u64,
    },
    Done,
}

/// A stage finished loading.
#[derive(Debug, Clone, Copy)]
pub struct Loaded {
    pub seq: u64,
    /// The editor's hash check passed.
    pub matches: bool,
    /// The editor's copy has unsaved changes.
    pub dirty: bool,
    pub can_redo: bool,
    /// The editor's copy has no path yet (a new project).
    pub untitled: bool,
}

#[derive(Debug)]
pub struct SmokeTest {
    first_session: Option<u64>,
    phase: Phase,
    /// Real input is available (`backstage_uidriver`): click on the stage.
    stage_clicks: bool,
}

impl SmokeTest {
    fn new(stage_clicks: bool) -> Self {
        Self { first_session: None, phase: Phase::FirstFrames(0), stage_clicks }
    }

    fn restore() -> Self {
        Self { first_session: None, phase: Phase::AwaitOffer, stage_clicks: false }
    }

    fn files() -> Self {
        Self { first_session: None, phase: Phase::FilesStartup, stage_clicks: false }
    }

    /// Starts with no project.
    fn welcome() -> Self {
        Self { first_session: None, phase: Phase::WelcomeStartup, stage_clicks: false }
    }

    fn play() -> Self {
        Self { first_session: None, phase: Phase::PlayStartup, stage_clicks: false }
    }

    /// Adds game code, then goes on as [`play`](Self::play).
    fn code() -> Self {
        Self { first_session: None, phase: Phase::CodeStartup, stage_clicks: false }
    }

    fn build() -> Self {
        Self { first_session: None, phase: Phase::BuildStartup, stage_clicks: false }
    }

    fn publish() -> Self {
        Self { first_session: None, phase: Phase::PublishStartup, stage_clicks: false }
    }

    fn no_rust() -> Self {
        Self { first_session: None, phase: Phase::NoRustStartup, stage_clicks: false }
    }

    fn edit_code() -> Self {
        Self { first_session: None, phase: Phase::EditCodeStartup, stage_clicks: false }
    }

    fn import() -> Self {
        Self { first_session: None, phase: Phase::ImportStartup, stage_clicks: false }
    }

    fn fields() -> Self {
        Self { first_session: None, phase: Phase::FieldsStartup, stage_clicks: false }
    }

    fn menubar() -> Self {
        Self { first_session: None, phase: Phase::MenuBarStartup, stage_clicks: false }
    }

    /// The smoke test the environment asks for; `stage_clicks` when the
    /// editor runs under the UI driver.
    pub fn from_env(stage_clicks: bool) -> Option<Self> {
        match std::env::var(SMOKE_ENV).ok()?.as_str() {
            "1" => Some(Self::new(stage_clicks)),
            "restore" => Some(Self::restore()),
            "files" => Some(Self::files()),
            "welcome" => Some(Self::welcome()),
            "play" => Some(Self::play()),
            "code" => Some(Self::code()),
            "build" => Some(Self::build()),
            "publish" => Some(Self::publish()),
            "norust" => Some(Self::no_rust()),
            "editcode" => Some(Self::edit_code()),
            "import" => Some(Self::import()),
            "fields" => Some(Self::fields()),
            "menubar" => Some(Self::menubar()),
            _ => None,
        }
    }

    fn click(i: usize) -> SmokeStep {
        let Pick { target, drag_to, shift, .. } = PICKS[i];
        SmokeStep::StageInput { target, drag_to, shift }
    }

    /// A pick on the stage was applied; `selection` is the editor's now,
    /// and `focused` whether the press gave the stage the focus.
    pub fn picked(&mut self, selection: &[NodeId], focused: bool) -> Option<SmokeStep> {
        if self.phase == Phase::AwaitNudge {
            return None; // The drag's press selects what it drags.
        }
        let Phase::AwaitPick(i) = self.phase else {
            return Some(SmokeStep::Fail(format!("unexpected pick in phase {:?}", self.phase)));
        };
        let pick = &PICKS[i];
        if selection != pick.expected {
            return Some(SmokeStep::Fail(format!(
                "{}: selection {selection:?}, expected {:?}",
                pick.what, pick.expected
            )));
        }
        if !focused {
            return Some(SmokeStep::Fail(format!("{}: the stage didn't take the focus", pick.what)));
        }
        eprintln!("smoke: {} on stage", pick.what);
        if i + 1 < PICKS.len() {
            self.phase = Phase::AwaitPick(i + 1);
            return Some(Self::click(i + 1));
        }
        eprintln!("smoke: stage clicks done, scrubbing");
        self.phase = Phase::AwaitScrub;
        Some(SmokeStep::Scrub(Time::from_secs(1)))
    }

    /// The editor started with no project; `failed` if it couldn't open one.
    pub fn welcomed(&mut self, failed: bool) -> Option<SmokeStep> {
        if failed || self.phase != Phase::WelcomeStartup {
            return Some(SmokeStep::Fail(format!(
                "started with no project (couldn't open one: {failed}) in phase {:?}",
                self.phase
            )));
        }
        eprintln!("smoke: started with no project, opening the sample");
        self.phase = Phase::AwaitSample;
        Some(SmokeStep::OpenSample)
    }

    /// Open Sample opened the sample.
    pub fn sample_checked(&mut self) -> Option<SmokeStep> {
        self.phase = Phase::AwaitSampleClose;
        Some(SmokeStep::Close)
    }

    /// File → Close closed the project.
    pub fn closed(&mut self) -> Option<SmokeStep> {
        if self.phase == Phase::AwaitSampleClose {
            eprintln!("smoke: closed the sample, pressing Enter");
            self.phase = Phase::AwaitPressedNew;
            return Some(SmokeStep::PressNew);
        }
        if self.phase != Phase::AwaitClose {
            return Some(SmokeStep::Fail(format!("unexpected close in phase {:?}", self.phase)));
        }
        eprintln!("smoke: closed, opening the project again");
        self.phase = Phase::AwaitReopen;
        Some(SmokeStep::Reopen)
    }

    /// Play started player `run`; `movie_ok` if the movie it was given reads
    /// back as the edited project, published.
    pub fn played(&mut self, run: u64, movie_ok: bool) -> Option<SmokeStep> {
        if !movie_ok {
            return Some(SmokeStep::Fail("the played movie isn't the edited project".into()));
        }
        match self.phase {
            Phase::AwaitPlayer => {
                eprintln!("smoke: a player started on the edited project, playing again");
                self.phase = Phase::AwaitReplacement { first: run, first_gone: false };
                Some(SmokeStep::PlayAgain)
            }
            Phase::AwaitReplacement { first, first_gone } if run != first => {
                eprintln!("smoke: a second player replaced the first");
                if first_gone {
                    self.phase = Phase::AwaitStillPlaying { second: run };
                    return Some(SmokeStep::CheckPlaying);
                }
                self.phase = Phase::AwaitReplacedExit { first, second: run };
                None
            }
            _ => Some(SmokeStep::Fail(format!("unexpected player {run} in phase {:?}", self.phase))),
        }
    }

    /// File → Add Game Code added it.
    pub fn code_added(&mut self) -> Option<SmokeStep> {
        if self.phase != Phase::AwaitCode {
            return Some(SmokeStep::Fail(format!("unexpected game code in phase {:?}", self.phase)));
        }
        eprintln!("smoke: game code added, Play");
        self.phase = Phase::AwaitPlayer;
        Some(SmokeStep::Play)
    }

    /// Player `run` exited; `report` is what the user would be told.
    pub fn player_exited(&mut self, run: u64, report: Option<&str>) -> Option<SmokeStep> {
        match (&mut self.phase, report) {
            (Phase::AwaitReplacement { first, first_gone }, None) if run == *first => {
                eprintln!("smoke: the replaced player stopped quietly");
                *first_gone = true;
                None
            }
            // Play stops the first player before starting the second, and
            // its exit arrives through the main loop, after `played`.
            (Phase::AwaitReplacedExit { first, second }, None) if run == *first => {
                eprintln!("smoke: the replaced player stopped quietly");
                self.phase = Phase::AwaitStillPlaying { second: *second };
                Some(SmokeStep::CheckPlaying)
            }
            (phase, report) => {
                Some(SmokeStep::Fail(format!("player {run} exited in phase {phase:?}: {report:?}")))
            }
        }
    }

    /// A moment after the replacement: `running` is the player running now.
    pub fn still_playing(&mut self, running: Option<u64>) -> Option<SmokeStep> {
        match self.phase {
            Phase::AwaitStillPlaying { second } if running == Some(second) => {
                eprintln!("smoke: the second player is still playing, passed");
                self.phase = Phase::Done;
                Some(SmokeStep::Pass)
            }
            _ => Some(SmokeStep::Fail(format!("player {running:?} running in phase {:?}", self.phase))),
        }
    }

    /// A build started compiling a crate.
    pub fn compiling(&mut self) -> Option<SmokeStep> {
        if self.phase != Phase::AwaitCompiling {
            return None; // Any other build's progress.
        }
        eprintln!("smoke: building, stopping it");
        self.phase = Phase::AwaitStopped;
        Some(SmokeStep::StopBuild)
    }

    /// The strip's Stop was clicked; `shown` if the strip still is.
    pub fn build_stopped(&mut self, shown: bool) -> Option<SmokeStep> {
        if self.phase != Phase::AwaitStopped || shown {
            return Some(SmokeStep::Fail(format!("stopped in {:?}, strip shown: {shown}", self.phase)));
        }
        eprintln!("smoke: the build stopped, playing again");
        self.phase = Phase::AwaitBuildErrors;
        Some(SmokeStep::PlayAgain)
    }

    /// A build failed, and the window with its errors is open.
    pub fn build_failed(&mut self) -> Option<SmokeStep> {
        if self.phase != Phase::AwaitBuildErrors {
            return Some(SmokeStep::Fail(format!("the game didn't build, in phase {:?}", self.phase)));
        }
        eprintln!("smoke: the errors are shown, copying them");
        self.phase = Phase::AwaitCopied;
        Some(SmokeStep::CopyErrors)
    }

    /// Copy All left `text` on the clipboard, for the project in `folder`.
    pub fn errors_copied(&mut self, text: &str, folder: &str) -> Option<SmokeStep> {
        let whole = ["no_such_function_0`", "no_such_function_39`", folder].iter().all(|p| text.contains(p));
        if self.phase != Phase::AwaitCopied || !whole {
            return Some(SmokeStep::Fail(format!("copied in phase {:?}: {text:?}", self.phase)));
        }
        eprintln!("smoke: the errors were copied whole, opening the first");
        self.phase = Phase::AwaitErrorOpened;
        Some(SmokeStep::OpenError)
    }

    /// A moment after Save As: `gone` if the errors' window is closed and
    /// freed.
    pub fn report_gone(&mut self, gone: bool) -> Option<SmokeStep> {
        if self.phase != Phase::AwaitReportGone || !gone {
            return Some(SmokeStep::Fail(format!("report gone: {gone}, in phase {:?}", self.phase)));
        }
        eprintln!("smoke: Save As closed the errors' window, passed");
        self.phase = Phase::Done;
        Some(SmokeStep::Pass)
    }

    /// Publish wrote a game.
    pub fn game_published(&mut self) -> Option<SmokeStep> {
        if self.phase != Phase::AwaitPublished {
            return Some(SmokeStep::Fail(format!("a game was published in phase {:?}", self.phase)));
        }
        eprintln!("smoke: the game is published, passed");
        self.phase = Phase::Done;
        Some(SmokeStep::Pass)
    }

    /// Play found no cargo, and says so.
    pub fn rust_missing(&mut self) -> Option<SmokeStep> {
        if self.phase != Phase::AwaitNoRust {
            return Some(SmokeStep::Fail(format!("no cargo, in phase {:?}", self.phase)));
        }
        eprintln!("smoke: told that Rust is missing, passed");
        self.phase = Phase::Done;
        Some(SmokeStep::ShowMissingRust)
    }

    /// The user's code editor started.
    pub fn code_opened(&mut self) -> Option<SmokeStep> {
        if self.phase == Phase::AwaitErrorOpened {
            eprintln!("smoke: the first error opened, saving elsewhere");
            self.phase = Phase::AwaitReportGone;
            return Some(SmokeStep::SaveAs);
        }
        if self.phase != Phase::AwaitCodeEditor {
            return Some(SmokeStep::Fail(format!("a code editor started in phase {:?}", self.phase)));
        }
        eprintln!("smoke: the code editor started, passed");
        self.phase = Phase::Done;
        Some(SmokeStep::ShowCode)
    }

    /// The editor found unsaved edits from a crashed run.
    pub fn restore_offered(&mut self) -> Option<SmokeStep> {
        if self.phase != Phase::AwaitOffer {
            return Some(SmokeStep::Fail(format!("unexpected restore offer in phase {:?}", self.phase)));
        }
        eprintln!("smoke: restore offered, restoring");
        self.phase = Phase::AwaitRestoredLoad;
        Some(SmokeStep::Restore)
    }

    /// A frame was shown.
    pub fn frame(&mut self, session: u64) -> Option<SmokeStep> {
        let first = *self.first_session.get_or_insert(session);
        match &mut self.phase {
            Phase::FirstFrames(n) if session == first => {
                *n += 1;
                if *n < FRAMES_PER_PHASE {
                    return None;
                }
                if self.stage_clicks {
                    eprintln!("smoke: {n} frames from session {session}, clicking on the stage");
                    self.phase = Phase::AwaitPick(0);
                    return Some(Self::click(0));
                }
                eprintln!("smoke: {n} frames from session {session}, scrubbing");
                self.phase = Phase::AwaitScrub;
                Some(SmokeStep::Scrub(Time::from_secs(1)))
            }
            Phase::SecondFrames(n) if session != first => {
                *n += 1;
                if *n < FRAMES_PER_PHASE {
                    return None;
                }
                eprintln!("smoke: {n} frames from restarted session {session}, saving");
                self.phase = Phase::AwaitSave;
                Some(SmokeStep::Save)
            }
            _ => None,
        }
    }

    /// The editor's copy applied committed entry `seq`.
    pub fn committed(&mut self, seq: u64) -> Option<SmokeStep> {
        match (&self.phase, seq) {
            // The check counts them.
            (Phase::AwaitField(_) | Phase::AwaitMenuBar(_), _) => None,
            (Phase::AwaitImport, 1) => {
                eprintln!("smoke: the import committed, checking it");
                self.phase = Phase::AwaitImportCheck;
                Some(SmokeStep::CheckImport)
            }
            (Phase::AwaitNudge, 1) => {
                eprintln!("smoke: the edit committed, killing stage");
                self.phase = Phase::AwaitReplay;
                Some(SmokeStep::Kill)
            }
            (Phase::AwaitUndo, 2) => {
                eprintln!("smoke: undo committed on the restarted stage, passed");
                self.phase = Phase::Done;
                Some(SmokeStep::Pass)
            }
            (phase, seq) => Some(SmokeStep::Fail(format!("unexpected commit {seq} in phase {phase:?}"))),
        }
    }

    /// The import's result was checked: `Err` says what's wrong.
    pub fn import_checked(&mut self, result: Result<(), String>) -> Option<SmokeStep> {
        match (&self.phase, result) {
            (Phase::AwaitImportCheck, Ok(())) => {
                eprintln!("smoke: imported a composition and selected its instance, killing stage");
                self.phase = Phase::AwaitImportReplay;
                Some(SmokeStep::Kill)
            }
            (Phase::AwaitImportCheck, Err(why)) => Some(SmokeStep::Fail(format!("the import: {why}"))),
            (phase, _) => Some(SmokeStep::Fail(format!("unexpected import check in phase {phase:?}"))),
        }
    }

    /// A field's input was checked: `Err` says what's wrong.
    pub fn field_checked(&mut self, result: Result<(), String>) -> Option<SmokeStep> {
        match (&self.phase, result) {
            (&Phase::AwaitField(input), Ok(())) => {
                eprintln!("smoke: field input {input:?} did what it should");
                let Some(next) = input.next() else {
                    eprintln!("smoke: fields passed");
                    self.phase = Phase::Done;
                    return Some(SmokeStep::Pass);
                };
                self.phase = Phase::AwaitField(next);
                Some(SmokeStep::Field(next))
            }
            (Phase::AwaitField(_), Err(why)) => Some(SmokeStep::Fail(why)),
            (phase, _) => Some(SmokeStep::Fail(format!("unexpected field check in phase {phase:?}"))),
        }
    }

    /// A menu-bar step was checked: `Err` says what's wrong.
    pub fn menubar_checked(&mut self, result: Result<(), String>) -> Option<SmokeStep> {
        match (&self.phase, result) {
            (&Phase::AwaitMenuBar(step), Ok(())) => {
                eprintln!("smoke: menubar step {step:?} did what it should");
                let Some(next) = step.next() else {
                    eprintln!("smoke: menubar passed");
                    self.phase = Phase::Done;
                    return Some(SmokeStep::Pass);
                };
                self.phase = Phase::AwaitMenuBar(next);
                Some(SmokeStep::MenuBar(next))
            }
            (Phase::AwaitMenuBar(_), Err(why)) => Some(SmokeStep::Fail(why)),
            (phase, _) => Some(SmokeStep::Fail(format!("unexpected menubar check in phase {phase:?}"))),
        }
    }

    /// The scrub was carried out.
    pub fn scrubbed(&mut self) -> Option<SmokeStep> {
        if self.phase != Phase::AwaitScrub {
            return Some(SmokeStep::Fail(format!("unexpected scrub in phase {:?}", self.phase)));
        }
        eprintln!("smoke: scrubbed, selecting");
        self.phase = Phase::AwaitSelect;
        Some(SmokeStep::Select)
    }

    /// The selection was made; `ok` if a node is selected.
    pub fn selected(&mut self, ok: bool) -> Option<SmokeStep> {
        match (&self.phase, ok) {
            (Phase::AwaitSelect, true) => {
                eprintln!("smoke: selected, entering a composition");
                self.phase = Phase::AwaitEnter;
                Some(SmokeStep::Enter)
            }
            (phase, ok) => {
                Some(SmokeStep::Fail(format!("unexpected selection (ok: {ok}) in phase {phase:?}")))
            }
        }
    }

    /// Entered a composition and came back; `ok` if both worked.
    pub fn entered(&mut self, ok: bool) -> Option<SmokeStep> {
        match (&self.phase, ok) {
            (Phase::AwaitEnter, true) if self.stage_clicks => {
                eprintln!("smoke: entered a composition and came back, dragging the ground");
                self.phase = Phase::AwaitNudge;
                Some(SmokeStep::StageInput {
                    target: ClickTarget::Node(GROUND),
                    drag_to: Some(ClickTarget::Stage(GROUND_DRAGGED_TO)),
                    shift: false,
                })
            }
            (Phase::AwaitEnter, true) => {
                eprintln!("smoke: entered a composition and came back, nudging");
                self.phase = Phase::AwaitNudge;
                Some(SmokeStep::Nudge)
            }
            (phase, ok) => Some(SmokeStep::Fail(format!("unexpected enter (ok: {ok}) in phase {phase:?}"))),
        }
    }

    /// A save finished; `ok` if the project was written.
    pub fn saved(&mut self, ok: bool) -> Option<SmokeStep> {
        match (&self.phase, ok) {
            (Phase::AwaitSave, true) => {
                eprintln!("smoke: saved, undoing");
                self.phase = Phase::AwaitUndo;
                Some(SmokeStep::Undo)
            }
            (Phase::AwaitReportGone | Phase::AwaitField(FieldInput::Save | FieldInput::Down), true) => None,
            (phase, ok) => Some(SmokeStep::Fail(format!("unexpected save (ok: {ok}) in phase {phase:?}"))),
        }
    }

    /// A stage finished loading; `matches` is the editor's hash check.
    pub fn loaded(&mut self, session: u64, loaded: Loaded) -> Option<SmokeStep> {
        let Loaded { seq, matches, dirty, can_redo, untitled } = loaded;
        if !matches {
            return Some(SmokeStep::Fail(format!("session {session}: replayed document differs")));
        }
        let fresh = seq == 0 && !dirty && !can_redo;
        match self.phase {
            Phase::FilesStartup if fresh && !untitled => {
                eprintln!("smoke: the startup project loaded, File → New");
                self.phase = Phase::AwaitBlank;
                return Some(SmokeStep::New);
            }
            Phase::AwaitBlank if fresh && untitled => {
                eprintln!("smoke: a blank, untitled project loaded, File → Close");
                self.phase = Phase::AwaitClose;
                return Some(SmokeStep::Close);
            }
            Phase::AwaitReopen if fresh && !untitled => {
                eprintln!("smoke: the project opened again after Close, passed");
                self.phase = Phase::Done;
                return Some(SmokeStep::Pass);
            }
            Phase::AwaitSample if fresh && untitled => {
                eprintln!("smoke: an untitled project loaded from Open Sample");
                return Some(SmokeStep::CheckSample);
            }
            Phase::AwaitPressedNew if fresh && untitled => {
                eprintln!("smoke: Enter on the welcome screen made a project, passed");
                self.phase = Phase::Done;
                return Some(SmokeStep::Pass);
            }
            Phase::ImportStartup if fresh && !untitled => {
                eprintln!("smoke: the startup project loaded, importing");
                self.first_session = Some(session);
                self.phase = Phase::AwaitImport;
                return Some(SmokeStep::Import);
            }
            Phase::AwaitImportReplay if Some(session) != self.first_session => {
                if seq != 1 {
                    return Some(SmokeStep::Fail(format!(
                        "restarted stage replayed {seq} entries, expected 1"
                    )));
                }
                eprintln!("smoke: the restarted stage replayed the import and matches the editor, passed");
                self.phase = Phase::Done;
                return Some(SmokeStep::Pass);
            }
            Phase::FieldsStartup if fresh && !untitled => {
                eprintln!("smoke: the startup project loaded, scrolling over a field");
                self.phase = Phase::AwaitField(FieldInput::Wheel);
                return Some(SmokeStep::Field(FieldInput::Wheel));
            }
            Phase::MenuBarStartup if fresh && !untitled => {
                eprintln!("smoke: the startup project loaded, testing F10 menu bar focus");
                self.phase = Phase::AwaitMenuBar(MenuBarStep::Drive);
                return Some(SmokeStep::MenuBar(MenuBarStep::Drive));
            }
            Phase::PlayStartup if fresh && !untitled => {
                eprintln!("smoke: the startup project loaded, Play");
                self.phase = Phase::AwaitPlayer;
                return Some(SmokeStep::Play);
            }
            Phase::CodeStartup if fresh && !untitled => {
                eprintln!("smoke: the startup project loaded, adding game code");
                self.phase = Phase::AwaitCode;
                return Some(SmokeStep::AddGameCode);
            }
            Phase::BuildStartup if fresh && !untitled => {
                self.phase = Phase::AwaitCompiling;
                return Some(SmokeStep::Play);
            }
            Phase::PublishStartup if fresh && !untitled => {
                self.phase = Phase::AwaitPublished;
                return Some(SmokeStep::Publish);
            }
            Phase::NoRustStartup if fresh && !untitled => {
                self.phase = Phase::AwaitNoRust;
                return Some(SmokeStep::Play);
            }
            Phase::EditCodeStartup if fresh && !untitled => {
                eprintln!("smoke: the startup project loaded, opening its code");
                self.phase = Phase::AwaitCodeEditor;
                return Some(SmokeStep::OpenCode);
            }
            Phase::FilesStartup
            | Phase::CodeStartup
            | Phase::EditCodeStartup
            | Phase::BuildStartup
            | Phase::PublishStartup
            | Phase::NoRustStartup
            | Phase::AwaitBlank
            | Phase::AwaitReopen
            | Phase::WelcomeStartup
            | Phase::AwaitSample
            | Phase::AwaitPressedNew
            | Phase::PlayStartup
            | Phase::FieldsStartup
            | Phase::MenuBarStartup
            | Phase::ImportStartup => {
                return Some(SmokeStep::Fail(format!(
                    "unexpected load {loaded:?} in phase {:?}",
                    self.phase
                )));
            }
            _ => {}
        }
        if self.phase == Phase::AwaitRestoredLoad {
            // The first run left [nudge, undo], saved after the nudge.
            if (seq, dirty, can_redo) != (2, true, true) {
                return Some(SmokeStep::Fail(format!(
                    "restored document: seq {seq}, dirty {dirty}, can redo {can_redo}; expected 2, true, true"
                )));
            }
            eprintln!("smoke: restored 2 entries, and the stage matches the editor");
            self.phase = Phase::Done;
            return Some(SmokeStep::Pass);
        }
        if self.phase == Phase::AwaitReplay && Some(session) != self.first_session {
            if seq != 1 {
                return Some(SmokeStep::Fail(format!("restarted stage replayed {seq} entries, expected 1")));
            }
            eprintln!("smoke: stage replayed 1 entry and matches the editor");
            self.phase = Phase::SecondFrames(0);
        }
        None
    }
}

/// Where to click for `target` in composition `comp` at `time` (the
/// default animation, as the editor's stage shows it unpaused), in stage
/// coordinates: for a node, the middle of the first shape it draws.
pub fn stage_point(project: &Project, comp: CompId, time: Time, target: ClickTarget) -> Option<Vec2> {
    let node = match target {
        ClickTarget::Stage(p) => return Some(p),
        ClickTarget::Node(node) => node,
    };
    let scene = evaluate_from(project, &World::default(), comp, time);
    let item = scene.items.iter().find(|i| i.top == node)?;
    let &backstage_core::DrawContent::Shape(shape) = &item.content else { return None };
    let ends = shape.paths.first()?.path.iter().filter_map(|cmd| match *cmd {
        backstage_core::PathCmd::MoveTo(p)
        | backstage_core::PathCmd::LineTo(p)
        | backstage_core::PathCmd::QuadTo(_, p)
        | backstage_core::PathCmd::CubicTo(_, _, p) => Some(p),
        backstage_core::PathCmd::Close => None,
    });
    let (min, max) = ends.fold((Vec2::INFINITY, Vec2::NEG_INFINITY), |(lo, hi), p| (lo.min(p), hi.max(p)));
    min.is_finite().then(|| item.transform.transform_point2((min + max) / 2.0))
}

#[cfg(test)]
mod tests {
    use super::{
        ClickTarget, FRAMES_PER_PHASE, FieldInput, Loaded, MenuBarStep, PICKS, SmokeStep, SmokeTest, Time,
        stage_point,
    };
    use backstage_core::sample::{self, ids::*};
    use backstage_core::{NodeId, Vec2};

    #[test]
    fn stage_clicks_run_before_the_scrub_and_check_each_selection() {
        let mut smoke = SmokeTest::new(true);
        let clicks = frames(&mut smoke, 1, FRAMES_PER_PHASE);
        let ground = SmokeStep::StageInput { target: ClickTarget::Node(GROUND), drag_to: None, shift: false };
        assert_eq!(clicks, [ground]);
        assert!(matches!(smoke.picked(&[GROUND], true), Some(SmokeStep::StageInput { shift: true, .. })));
        assert!(matches!(
            smoke.picked(&[GROUND, FREE_BALL], true),
            Some(SmokeStep::StageInput { shift: false, drag_to: None, .. })
        ));
        assert!(
            matches!(smoke.picked(&[], true), Some(SmokeStep::StageInput { drag_to: Some(_), .. })),
            "a marquee"
        );
        assert_eq!(
            smoke.picked(&[EYES, FREE_BALL, SYNCED_BALL], true),
            Some(SmokeStep::Scrub(Time::from_secs(1)))
        );
        assert_eq!(smoke.scrubbed(), Some(SmokeStep::Select));

        let mut smoke = SmokeTest::new(true);
        frames(&mut smoke, 1, FRAMES_PER_PHASE);
        assert!(matches!(smoke.picked(&[FREE_BALL], true), Some(SmokeStep::Fail(_))), "the wrong node");
        let mut smoke = SmokeTest::new(true);
        frames(&mut smoke, 1, FRAMES_PER_PHASE);
        assert!(matches!(smoke.picked(&[GROUND], false), Some(SmokeStep::Fail(_))), "focus left elsewhere");
        assert!(
            matches!(SmokeTest::new(true).picked(&[], true), Some(SmokeStep::Fail(_))),
            "before any click"
        );
    }

    #[test]
    fn click_targets_land_inside_what_they_name() {
        let project = sample::bounce();
        let at = |target| stage_point(&project, STAGE, Time::ZERO, target).unwrap();
        assert_eq!(at(ClickTarget::Node(GROUND)), Vec2::new(275.0, 370.0), "the strip's middle");
        assert_eq!(at(ClickTarget::Stage(Vec2::ONE)), Vec2::ONE);
        // The free ball's body is a circle around the instance's origin.
        let ball = at(ClickTarget::Node(FREE_BALL));
        let scene = backstage_core::evaluate(&project, &backstage_core::World::default(), Time::ZERO);
        let body = scene.items.iter().find(|i| i.top == FREE_BALL).unwrap();
        assert!(ball.distance(body.transform.translation) < 30.0, "{ball} vs {}", body.transform.translation);
        assert_eq!(stage_point(&project, STAGE, Time::ZERO, ClickTarget::Node(NodeId::from_raw(1))), None);
        assert!(PICKS.iter().all(|p| stage_point(&project, STAGE, Time::ZERO, p.target).is_some()));
    }

    fn ok(seq: u64) -> Loaded {
        Loaded { seq, matches: true, dirty: false, can_redo: false, untitled: false }
    }

    #[test]
    fn files_mode_goes_new_close_reopen() {
        let mut smoke = SmokeTest::files();
        assert_eq!(smoke.loaded(1, ok(0)), Some(SmokeStep::New));
        assert_eq!(smoke.loaded(1, Loaded { untitled: true, ..ok(0) }), Some(SmokeStep::Close));
        assert_eq!(smoke.closed(), Some(SmokeStep::Reopen));
        assert_eq!(smoke.loaded(2, ok(0)), Some(SmokeStep::Pass));
    }

    #[test]
    fn files_mode_fails_on_the_wrong_document_or_order() {
        let fails = |step: Option<SmokeStep>| matches!(step, Some(SmokeStep::Fail(_)));
        assert!(fails(SmokeTest::files().loaded(1, Loaded { untitled: true, ..ok(0) })), "startup untitled");
        assert!(fails(SmokeTest::files().closed()), "closed before New");
        let mut smoke = SmokeTest::files();
        smoke.loaded(1, ok(0));
        assert!(fails(smoke.loaded(1, ok(0))), "New kept the old project's path");
        let mut smoke = SmokeTest::files();
        smoke.loaded(1, ok(0));
        assert!(fails(smoke.loaded(1, Loaded { untitled: true, dirty: true, ..ok(1) })), "not blank");
        let mut smoke = SmokeTest::new(false);
        assert!(fails(smoke.closed()), "outside files mode");
    }

    #[test]
    fn welcome_mode_starts_with_nothing_and_opens_the_sample() {
        let fails = |step: Option<SmokeStep>| matches!(step, Some(SmokeStep::Fail(_)));
        let mut smoke = SmokeTest::welcome();
        assert_eq!(smoke.welcomed(false), Some(SmokeStep::OpenSample));
        assert_eq!(smoke.loaded(1, Loaded { untitled: true, ..ok(0) }), Some(SmokeStep::CheckSample));
        assert_eq!(smoke.sample_checked(), Some(SmokeStep::Close));
        assert_eq!(smoke.closed(), Some(SmokeStep::PressNew));
        assert_eq!(smoke.loaded(2, Loaded { untitled: true, ..ok(0) }), Some(SmokeStep::Pass));
        assert!(fails(SmokeTest::welcome().loaded(1, ok(0))), "a project opened at startup");
        assert!(fails(SmokeTest::welcome().welcomed(true)), "a project failed to open");
        assert!(fails(SmokeTest::files().welcomed(false)), "the startup project wasn't opened");
    }

    fn frames(smoke: &mut SmokeTest, session: u64, n: u32) -> Vec<SmokeStep> {
        (0..n).filter_map(|_| smoke.frame(session)).collect()
    }

    #[test]
    fn runs_edit_kill_replay_undo_in_order() {
        let mut smoke = SmokeTest::new(false);
        assert_eq!(smoke.loaded(1, ok(0)), None);
        assert_eq!(frames(&mut smoke, 1, FRAMES_PER_PHASE), [SmokeStep::Scrub(Time::from_secs(1))]);
        assert_eq!(smoke.scrubbed(), Some(SmokeStep::Select));
        assert_eq!(smoke.selected(true), Some(SmokeStep::Enter));
        assert_eq!(smoke.entered(true), Some(SmokeStep::Nudge));
        assert_eq!(smoke.picked(&[GROUND], true), None, "a drag's press may pick");
        assert_eq!(smoke.committed(1), Some(SmokeStep::Kill));
        // Frames still in flight from the killed stage don't count.
        assert_eq!(frames(&mut smoke, 1, FRAMES_PER_PHASE), []);
        // Nor do frames from the new stage before its replay checked out.
        assert_eq!(frames(&mut smoke, 2, FRAMES_PER_PHASE), []);
        assert_eq!(smoke.loaded(2, ok(1)), None);
        assert_eq!(frames(&mut smoke, 2, FRAMES_PER_PHASE), [SmokeStep::Save]);
        assert_eq!(smoke.saved(true), Some(SmokeStep::Undo));
        assert_eq!(smoke.committed(2), Some(SmokeStep::Pass));
    }

    #[test]
    fn a_mismatched_or_empty_replay_fails() {
        let mut smoke = SmokeTest::new(false);
        assert!(matches!(smoke.loaded(1, Loaded { matches: false, ..ok(0) }), Some(SmokeStep::Fail(_))));

        let mut smoke = SmokeTest::new(false);
        frames(&mut smoke, 1, FRAMES_PER_PHASE);
        smoke.scrubbed();
        smoke.selected(true);
        smoke.entered(true);
        smoke.committed(1);
        assert!(matches!(smoke.loaded(2, ok(0)), Some(SmokeStep::Fail(_))), "the edit was lost");
    }

    #[test]
    fn unexpected_commits_or_saves_fail() {
        let mut smoke = SmokeTest::new(false);
        assert!(matches!(smoke.committed(1), Some(SmokeStep::Fail(_))));
        assert!(matches!(smoke.saved(true), Some(SmokeStep::Fail(_))));
    }

    #[test]
    fn restore_mode_restores_and_checks_the_history() {
        let mut smoke = SmokeTest::restore();
        assert_eq!(smoke.restore_offered(), Some(SmokeStep::Restore));
        assert!(matches!(smoke.loaded(1, ok(2)), Some(SmokeStep::Fail(_))), "not dirty, no redo");
        let mut smoke = SmokeTest::restore();
        smoke.restore_offered();
        let restored = Loaded { dirty: true, can_redo: true, ..ok(2) };
        assert_eq!(smoke.loaded(1, restored), Some(SmokeStep::Pass));
    }

    #[test]
    fn an_offer_outside_restore_mode_fails() {
        let mut smoke = SmokeTest::new(false);
        assert!(matches!(smoke.restore_offered(), Some(SmokeStep::Fail(_))));
    }

    #[test]
    fn fields_mode_gives_each_input_and_stops_at_a_failed_check() {
        let mut smoke = SmokeTest::fields();
        assert_eq!(smoke.loaded(1, ok(0)), Some(SmokeStep::Field(FieldInput::Wheel)));
        assert_eq!(smoke.field_checked(Ok(())), Some(SmokeStep::Field(FieldInput::FocusedWheel)));
        assert_eq!(smoke.field_checked(Ok(())), Some(SmokeStep::Field(FieldInput::Enter)));
        assert_eq!(smoke.committed(1), None, "the check counts commits");
        assert_eq!(smoke.field_checked(Ok(())), Some(SmokeStep::Field(FieldInput::Escape)));
        assert_eq!(smoke.field_checked(Ok(())), Some(SmokeStep::Field(FieldInput::Title)));
        assert_eq!(smoke.field_checked(Ok(())), Some(SmokeStep::Field(FieldInput::Tags)));
        assert_eq!(smoke.field_checked(Ok(())), Some(SmokeStep::Field(FieldInput::Save)));
        assert_eq!(smoke.saved(true), None, "the check reads the file");
        assert_eq!(smoke.field_checked(Ok(())), Some(SmokeStep::Field(FieldInput::Down)));
        assert_eq!(smoke.loaded(2, ok(6)), None, "the next stage gets what was typed");
        assert_eq!(smoke.saved(true), None);
        assert_eq!(smoke.field_checked(Ok(())), Some(SmokeStep::Pass));

        let mut smoke = SmokeTest::fields();
        smoke.loaded(1, ok(0));
        assert!(matches!(smoke.field_checked(Err("kept".into())), Some(SmokeStep::Fail(_))));
        assert!(matches!(SmokeTest::new(false).field_checked(Ok(())), Some(SmokeStep::Fail(_))));
    }

    #[test]
    fn menubar_mode_drives_leaves_and_nudges() {
        let mut smoke = SmokeTest::menubar();
        assert_eq!(smoke.loaded(1, ok(0)), Some(SmokeStep::MenuBar(MenuBarStep::Drive)));
        assert_eq!(smoke.menubar_checked(Ok(())), Some(SmokeStep::MenuBar(MenuBarStep::Leave)));
        assert_eq!(smoke.menubar_checked(Ok(())), Some(SmokeStep::MenuBar(MenuBarStep::EscapeBar)));
        assert_eq!(smoke.menubar_checked(Ok(())), Some(SmokeStep::MenuBar(MenuBarStep::MouseOpenEdit)));
        assert_eq!(smoke.menubar_checked(Ok(())), Some(SmokeStep::MenuBar(MenuBarStep::MouseSelectAll)));
        assert_eq!(smoke.menubar_checked(Ok(())), Some(SmokeStep::MenuBar(MenuBarStep::KeysAfterMouse)));
        assert_eq!(smoke.committed(1), None, "the check counts commits");
        assert_eq!(smoke.menubar_checked(Ok(())), Some(SmokeStep::Pass));
    }

    #[test]
    fn play_mode_plays_twice_and_checks_the_replacement() {
        let mut smoke = SmokeTest::play();
        assert_eq!(smoke.loaded(1, ok(0)), Some(SmokeStep::Play));
        assert_eq!(smoke.played(7, true), Some(SmokeStep::PlayAgain));
        assert_eq!(smoke.played(8, true), None);
        assert_eq!(smoke.player_exited(7, None), Some(SmokeStep::CheckPlaying));
        assert_eq!(smoke.still_playing(Some(8)), Some(SmokeStep::Pass));
    }

    #[test]
    fn code_mode_adds_code_before_it_plays() {
        let mut smoke = SmokeTest::code();
        assert_eq!(smoke.loaded(1, ok(0)), Some(SmokeStep::AddGameCode));
        assert_eq!(smoke.code_added(), Some(SmokeStep::Play));
        assert_eq!(smoke.played(7, true), Some(SmokeStep::PlayAgain));
        assert!(matches!(SmokeTest::play().code_added(), Some(SmokeStep::Fail(_))), "outside code mode");
    }

    #[test]
    fn edit_code_mode_waits_for_the_code_editor() {
        let mut smoke = SmokeTest::edit_code();
        assert_eq!(smoke.loaded(1, ok(0)), Some(SmokeStep::OpenCode));
        assert_eq!(smoke.code_opened(), Some(SmokeStep::ShowCode));
        assert!(matches!(SmokeTest::play().code_opened(), Some(SmokeStep::Fail(_))));
    }

    #[test]
    fn build_mode_stops_one_build_and_copies_the_next_ones_errors() {
        let mut smoke = SmokeTest::build();
        assert_eq!(smoke.loaded(1, ok(0)), Some(SmokeStep::Play));
        assert_eq!(smoke.compiling(), Some(SmokeStep::StopBuild));
        assert_eq!(smoke.compiling(), None, "another crate");
        assert_eq!(smoke.build_stopped(false), Some(SmokeStep::PlayAgain));
        assert_eq!(smoke.build_failed(), Some(SmokeStep::CopyErrors));
        let errors = "/a/b no_such_function_0` no_such_function_39`";
        assert!(matches!(smoke.errors_copied("no_such_function_39`", "/a/b"), Some(SmokeStep::Fail(_))));
        assert_eq!(smoke.errors_copied(errors, "/a/b"), Some(SmokeStep::OpenError));
        assert_eq!(smoke.code_opened(), Some(SmokeStep::SaveAs));
        assert_eq!(smoke.report_gone(true), Some(SmokeStep::Pass));
        assert!(matches!(SmokeTest::play().build_failed(), Some(SmokeStep::Fail(_))), "outside build mode");
    }

    #[test]
    fn publish_mode_waits_for_the_game() {
        let mut smoke = SmokeTest::publish();
        assert_eq!(smoke.loaded(1, ok(0)), Some(SmokeStep::Publish));
        assert_eq!(smoke.game_published(), Some(SmokeStep::Pass));
        assert!(matches!(SmokeTest::play().game_published(), Some(SmokeStep::Fail(_))));
    }

    #[test]
    fn play_mode_fails_on_a_wrong_movie_a_report_or_no_player() {
        let started = || {
            let mut smoke = SmokeTest::play();
            smoke.loaded(1, ok(0));
            smoke
        };
        assert!(matches!(started().played(7, false), Some(SmokeStep::Fail(_))), "the wrong movie");
        let mut smoke = started();
        smoke.played(7, true);
        assert!(matches!(smoke.player_exited(7, Some("crashed")), Some(SmokeStep::Fail(_))), "a report");
        let mut smoke = started();
        smoke.played(7, true);
        smoke.played(8, true);
        assert!(matches!(smoke.player_exited(8, None), Some(SmokeStep::Fail(_))), "the new one exited");
        let mut smoke = started();
        smoke.played(7, true);
        smoke.played(8, true);
        smoke.player_exited(7, None);
        assert!(matches!(smoke.still_playing(None), Some(SmokeStep::Fail(_))), "nothing running");
        assert!(
            matches!(SmokeTest::new(false).played(1, true), Some(SmokeStep::Fail(_))),
            "outside play mode"
        );
    }
}

//! Crashes and restarts never lose an edit (`docs/verification.md`, step 3).
//!
//! Random steps drive the editor's and the stage's real documents
//! (`OpenDocument`, `WorkingCopy`, `Recovery`, `DocumentHost`) with only the
//! processes and the socket between them left out: [`Editor`] does what
//! `app.rs` and `supervisor.rs` do with them, and messages wait in queues, in
//! their wire form, until a step handles them. A [`Model`] written without
//! any of those types says what the document has to be.
//!
//! It's a test binary of its own because a process another test starts can
//! hold a copy of a recovery directory's lock for a moment.

use backstage_core::sample::{self, ids::*};
use backstage_core::{Asset, AssetFiles, AssetId, AssetKind, Project};
use backstage_edit::test_util::{Seed, pick, seed};
use backstage_edit::{Command, Document, Entry};
use backstage_protocol::{DocumentHost, ToStage, ToTools, read_message, write_message};
use backstage_tools::open_document::{Handover, OpenDocument};
use backstage_tools::recovery::{self, Recovery};
use backstage_tools::working_copy::WorkingCopy;
use proptest::prelude::*;
use proptest::test_runner::{FileFailurePersistence, TestRunner};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// Cases in an ordinary run; `PROPTEST_CASES` overrides it.
const CASES: u32 = 96;

#[derive(Debug, Clone)]
enum Step {
    Submit(Edit),
    /// Asset bytes whose entry never follows.
    PutAssets(u8),
    /// The stage commits an edit of its own.
    Gesture(Edit),
    /// The current stage's link comes up, and it says so.
    Connect,
    /// A stage handles its next message. Mostly the current stage.
    Handle(u8),
    /// The editor gets a stage's next message.
    Deliver(u8),
    /// The current stage dies, and the last `lost` of its messages with it.
    /// `give_up`: the editor won't restart it by itself.
    StageCrash {
        lost: u8,
        give_up: bool,
    },
    /// The timer set when a stage exited runs out.
    RestartTimer,
    RestartStage,
    Save,
    SaveAs(u8),
    Open {
        discard: bool,
        untitled: bool,
    },
    Close {
        discard: bool,
    },
    /// The editor dies, perhaps while writing this much of a line to the
    /// log. The next one restores one of the documents found, if `restore`.
    EditorCrash {
        torn: Option<(Edit, u16)>,
        restore: Option<u8>,
    },
    /// Everything on its way arrives.
    Settle,
}

#[derive(Debug, Clone)]
enum Edit {
    Undo,
    Redo,
    Any(Seed),
    Rename(u8),
    AddAsset(u8, u8),
    RemoveAsset(u8),
    /// Another asset takes this one's place, file name included.
    SwapAsset(u8),
}

fn edit() -> impl Strategy<Value = Edit> {
    prop_oneof![
        3 => Just(Edit::Undo),
        2 => Just(Edit::Redo),
        6 => seed().prop_map(Edit::Any),
        1 => any::<u8>().prop_map(Edit::Rename),
        2 => any::<(u8, u8)>().prop_map(|(id, path)| Edit::AddAsset(id, path)),
        2 => any::<u8>().prop_map(Edit::RemoveAsset),
        2 => any::<u8>().prop_map(Edit::SwapAsset),
    ]
}

fn step() -> impl Strategy<Value = Step> {
    // Half the lines cut short have characters of several bytes to cut.
    let line = prop_oneof![edit(), any::<u8>().prop_map(Edit::Rename)];
    let torn = proptest::option::of((line, any::<u16>()));
    // Mostly editing, so there's something to lose when things go wrong.
    prop_oneof![
        160 => edit().prop_map(Step::Submit),
        4 => any::<u8>().prop_map(Step::PutAssets),
        25 => edit().prop_map(Step::Gesture),
        50 => Just(Step::Connect),
        130 => any::<u8>().prop_map(Step::Handle),
        130 => any::<u8>().prop_map(Step::Deliver),
        6 => (0u8..4, prop::bool::weighted(0.3))
            .prop_map(|(lost, give_up)| Step::StageCrash { lost, give_up }),
        10 => Just(Step::RestartTimer),
        3 => Just(Step::RestartStage),
        6 => Just(Step::Save),
        4 => (0u8..3).prop_map(Step::SaveAs),
        6 => any::<(bool, bool)>().prop_map(|(discard, untitled)| Step::Open { discard, untitled }),
        2 => any::<bool>().prop_map(|discard| Step::Close { discard }),
        7 => (torn, proptest::option::weighted(0.8, any::<u8>()))
            .prop_map(|(torn, restore)| Step::EditorCrash { torn, restore }),
        40 => Just(Step::Settle),
    ]
}

/// The IDs [`pick`] gives assets, so its edits and ours meet.
fn asset_id(n: u8) -> AssetId {
    AssetId::from_raw(0x00a5_0000 + u64::from(n % 4))
}

/// What an asset's file holds. Another document's asset of the same ID has
/// other bytes, so one that gets through from there is noticed.
fn bytes_of(document: u32, id: AssetId) -> Vec<u8> {
    format!("{document}/{id}").into_bytes()
}

fn files_of(document: u32, ids: impl IntoIterator<Item = AssetId>) -> AssetFiles {
    ids.into_iter().map(|id| (id, bytes_of(document, id))).collect()
}

/// The entry `edit` stands for in `project`. Some are invalid, and rejected.
fn entry_of(edit: &Edit, project: &Project) -> Entry {
    Entry::Do(match edit {
        Edit::Undo => return Entry::Undo,
        Edit::Redo => return Entry::Redo,
        Edit::Any(seed) => pick(project, seed),
        Edit::Rename(n) => {
            Command::RenameNode { comp: STAGE, node: GROUND, name: format!("{n}{}", "é漢字".repeat(8)) }
        }
        Edit::AddAsset(id, path) => {
            let path = format!("assets/a{}.bin", path % 4);
            let asset = Asset { name: path.clone(), path: path.into(), kind: AssetKind::Bitmap };
            Command::AddAsset { id: asset_id(*id), asset }
        }
        Edit::RemoveAsset(id) => Command::RemoveAsset(asset_id(*id)),
        Edit::SwapAsset(n) => {
            let (id, other) = (asset_id(*n), asset_id(n.wrapping_add(1 + n / 4 % 3)));
            let asset = project.assets.get(&id).cloned();
            let add = asset.map(|asset| Command::AddAsset { id: other, asset });
            Command::batch([Command::RemoveAsset(id)].into_iter().chain(add).collect())
        }
    })
}

/// What a document has to be, from the entries the editor accepted.
struct Model {
    /// Which document this is; see [`bytes_of`].
    id: u32,
    base: Project,
    log: Vec<Entry>,
    doc: Document,
    saved: Project,
    path: Option<PathBuf>,
    recovery: PathBuf,
}

impl Model {
    fn is_dirty(&self) -> bool {
        self.doc.project() != &self.saved
    }

    /// Every asset the base or the log names.
    fn assets(&self) -> BTreeSet<AssetId> {
        let added = self.log.iter().filter_map(|entry| match entry {
            Entry::Do(command) => Some(command.added_assets()),
            _ => None,
        });
        self.base.assets.keys().copied().chain(added.flatten()).collect()
    }
}

/// A message on its way, with the document it's about.
struct Sent {
    document: u32,
    wire: Vec<u8>,
}

impl Sent {
    fn new(document: u32, message: &impl serde::Serialize) -> Self {
        let mut wire = Vec::new();
        write_message(&mut wire, message).unwrap();
        Self { document, wire }
    }

    fn read<T: serde::de::DeserializeOwned>(&self) -> T {
        read_message(&mut &self.wire[..]).unwrap()
    }
}

enum Event {
    Connected,
    Message(Sent),
    Exited { give_up: bool },
}

/// One stage process and its link.
struct Stage {
    session: u64,
    /// Whether the editor can write to it.
    up: bool,
    /// `None` once it crashed.
    host: Option<DocumentHost>,
    /// The document it has loaded.
    document: u32,
    inbox: VecDeque<Sent>,
    outbox: VecDeque<Event>,
}

/// The editor process, with its stages and its disk.
struct Editor<'a> {
    root: PathBuf,
    document: OpenDocument,
    /// What `document` has to be, while one is open.
    model: Option<Model>,
    /// Closed documents whose unsaved edits were kept.
    kept: Vec<Model>,
    /// The last is the current one; the others were replaced.
    stages: Vec<Stage>,
    sessions: u64,
    documents: u32,
    /// Restarts scheduled by stages that exited.
    timers: u32,
    /// The stage crashed too often to be restarted by itself.
    gave_up: bool,
    /// How often each thing worth testing happened.
    counts: &'a RefCell<BTreeMap<&'static str, u32>>,
}

impl Drop for Editor<'_> {
    fn drop(&mut self) {
        // Windows can't delete a folder with a file open in it.
        self.document = OpenDocument::new(None);
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl<'a> Editor<'a> {
    /// An editor with a project open, and its first stage starting.
    fn new(counts: &'a RefCell<BTreeMap<&'static str, u32>>) -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("backstage-tools-crash-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("recovery")).unwrap();
        let mut editor = Self {
            root,
            document: OpenDocument::new(None),
            model: None,
            kept: Vec::new(),
            stages: Vec::new(),
            sessions: 0,
            documents: 0,
            timers: 0,
            gave_up: false,
            counts,
        };
        editor.open(false, false);
        editor
    }

    fn count(&self, what: &'static str) {
        *self.counts.borrow_mut().entry(what).or_default() += 1;
    }

    fn step(&mut self, step: &Step) {
        match step {
            Step::Submit(edit) => self.submit(edit),
            Step::PutAssets(id) => self.put_assets([asset_id(*id)]),
            Step::Gesture(edit) => self.gesture(edit),
            Step::Connect => self.connect(),
            Step::Handle(n) => {
                if let Some(at) = self.nth_stage(*n) {
                    self.handle(at);
                }
            }
            Step::Deliver(n) => {
                if let Some(at) = self.nth_stage(*n) {
                    self.deliver(at);
                }
            }
            Step::StageCrash { lost, give_up } => self.stage_crash(*lost, *give_up),
            Step::RestartTimer => self.restart_timer(),
            Step::RestartStage => {
                if self.document.is_open() {
                    self.start_stage();
                }
            }
            Step::Save => self.save(None),
            Step::SaveAs(n) => self.save(Some(*n)),
            Step::Open { discard, untitled } => self.open(*discard, *untitled),
            Step::Close { discard } => {
                assert_eq!(self.document.close(*discard), self.model.is_some());
                self.let_go(*discard);
            }
            Step::EditorCrash { torn, restore } => self.crash(torn.as_ref(), *restore),
            Step::Settle => self.settle(),
        }
        self.check();
    }

    /// The editor's document is what the model says.
    fn check(&self) {
        let Some(model) = &self.model else { return assert!(!self.document.is_open()) };
        let copy = self.document.copy().expect("open");
        assert!(copy.document() == &model.doc, "the editor's document isn't what it accepted");
        assert_eq!(copy.is_dirty(), model.is_dirty());
        assert_eq!(copy.path(), model.path.as_deref());
    }

    /// Mostly the current stage, sometimes one it replaced.
    fn nth_stage(&self, n: u8) -> Option<usize> {
        let last = self.stages.len().checked_sub(1)?;
        Some(if n.is_multiple_of(4) { usize::from(n / 4) % (last + 1) } else { last })
    }

    /// `Supervisor::send`: dropped unless the current stage's link is up.
    fn send(&mut self, message: &ToStage) {
        let document = self.model.as_ref().expect("a document to send about").id;
        if let Some(stage) = self.stages.last_mut().filter(|stage| stage.up) {
            stage.inbox.push_back(Sent::new(document, message));
        }
    }

    /// `App::start_stage`. The stage replaced may still finish its work.
    fn start_stage(&mut self) {
        self.document.stage_gone();
        self.gave_up = false;
        self.sessions += 1;
        self.stages.push(Stage {
            session: self.sessions,
            up: false,
            host: Some(DocumentHost::default()),
            document: 0,
            inbox: VecDeque::new(),
            outbox: VecDeque::new(),
        });
        self.document.started(self.sessions);
    }

    fn connect(&mut self) {
        if let Some(stage) = self.stages.last_mut().filter(|stage| !stage.up && stage.host.is_some()) {
            stage.up = true;
            stage.outbox.push_back(Event::Connected);
        }
    }

    /// The stage's side: what `backstage_stage`'s main loop does.
    fn handle(&mut self, at: usize) {
        let stage = &mut self.stages[at];
        let Some(host) = &mut stage.host else { return };
        let Some(sent) = stage.inbox.pop_front() else { return };
        let reply = match sent.read() {
            ToStage::Load { base, assets, log } => {
                stage.document = sent.document;
                host.load(&base, &assets, &log).unwrap()
            }
            ToStage::PutAssets(bytes) => return host.put_assets(&bytes).unwrap(),
            ToStage::Submit { request, entry } => host.submit(request, &entry),
            other => panic!("{other:?} isn't for the document"),
        };
        stage.outbox.push_back(Event::Message(Sent::new(stage.document, &reply)));
    }

    fn gesture(&mut self, edit: &Edit) {
        let Some(stage) = self.stages.last_mut() else { return };
        let Some(host) = &mut stage.host else { return };
        let Some(project) = host.project() else { return };
        let Entry::Do(command) = entry_of(edit, project) else { return };
        // Only the editor adds assets.
        if !command.added_assets().is_empty() {
            return;
        }
        if let Ok(reply) = host.commit(&Entry::Do(command)) {
            stage.outbox.push_back(Event::Message(Sent::new(stage.document, &reply)));
            self.count("gesture");
        }
    }

    /// `App::update` for a `StageEvent`.
    fn deliver(&mut self, at: usize) {
        let stage = &mut self.stages[at];
        let session = stage.session;
        let Some(event) = stage.outbox.pop_front() else { return };
        if !self.document.accepts(session) {
            return self.count("event from a stage replaced or closed");
        }
        assert_eq!(session, self.sessions, "an event from an old stage");
        match event {
            Event::Connected => {
                let load = self.document.connected().expect("open");
                self.send(&load);
            }
            Event::Message(sent) => self.receive(&sent),
            Event::Exited { give_up } => {
                self.document.stage_gone();
                if give_up {
                    self.gave_up = true;
                } else {
                    self.timers += 1;
                }
            }
        }
    }

    fn receive(&mut self, sent: &Sent) {
        let model = self.model.as_mut().expect("open");
        let ours = sent.document == model.id;
        match sent.read() {
            ToTools::Loaded { seq, hash } => {
                assert!(ours, "a `Loaded` for document {} was taken for {}'s", sent.document, model.id);
                self.document.loaded(seq, hash).unwrap();
                self.count("loaded");
            }
            ToTools::Committed { seq, entry, .. } => {
                let taken = self.document.committed(seq, &entry).unwrap();
                assert_eq!(taken, ours, "a commit for {}, with {} open", sent.document, model.id);
                if !taken {
                    return self.count("commit for the document before");
                }
                model.doc.apply(&entry).unwrap();
                model.log.push(entry);
                self.count("commit");
            }
            ToTools::Rejected { reason, .. } => {
                assert!(!reason.contains("no bytes") && !reason.contains("no document"), "{reason}");
            }
            other => panic!("{other:?}"),
        }
    }

    /// As an import does: asset bytes first, then their entry.
    fn submit(&mut self, edit: &Edit) {
        if !self.document.is_ready() {
            assert_eq!(self.document.submit(Entry::Undo), None);
            return;
        }
        let entry = entry_of(edit, self.document.copy().expect("ready").document().project());
        if let Entry::Do(command) = &entry {
            self.put_assets(command.added_assets());
        }
        let (_, message) = self.document.submit(entry).expect("ready");
        self.send(&message);
    }

    fn put_assets(&mut self, ids: impl IntoIterator<Item = AssetId>) {
        let ids: Vec<_> = ids.into_iter().collect();
        if ids.is_empty() || !self.document.is_ready() {
            return;
        }
        let files = files_of(self.model.as_ref().expect("ready").id, ids);
        let message = self.document.copy_mut().expect("ready").put_assets(&files).unwrap();
        self.send(&message);
    }

    fn stage_crash(&mut self, lost: u8, give_up: bool) {
        // Only one that connected: a stage that fails earlier just exits.
        let Some(stage) = self.stages.last_mut().filter(|stage| stage.host.is_some()) else { return };
        stage.host = None;
        let left = stage.outbox.len().saturating_sub(lost.into());
        let unhandled = !stage.inbox.is_empty() || left < stage.outbox.len();
        stage.outbox.truncate(left);
        stage.outbox.push_back(Event::Exited { give_up });
        self.count(if unhandled { "stage crash, losing messages" } else { "stage crash" });
    }

    fn restart_timer(&mut self) {
        if self.timers == 0 {
            return;
        }
        self.timers -= 1;
        if self.document.is_open() && self.document.is_stage_gone() {
            self.start_stage();
        }
    }

    /// Saves to the document's path, or as its `n`th copy.
    fn save(&mut self, n: Option<u8>) {
        let Some(model) = &mut self.model else { return };
        let named = n.map(|n| self.root.join(format!("{}-{n}.bs2d", model.id)));
        let Some(path) = named.or_else(|| model.path.clone()) else { return };
        self.document.copy_mut().expect("open").save_to(&path).unwrap();
        model.saved = model.doc.project().clone();
        let left_out = model.base.assets.iter().any(|(id, a)| model.saved.assets.get(id) != Some(a));
        model.path = Some(path);
        self.count(if left_out { "save without an opened asset" } else { "save" });
    }

    /// Opens a document never seen before, from a folder unless `untitled`.
    fn open(&mut self, discard: bool, untitled: bool) {
        self.documents += 1;
        let id = self.documents;
        let mut base = sample::bounce();
        let mut path = None;
        if !untitled {
            for n in 0..2 {
                let path = PathBuf::from(format!("assets/a{n}.bin"));
                base.assets.insert(asset_id(n), Asset { name: "a".into(), path, kind: AssetKind::Bitmap });
            }
            let dir = self.root.join(format!("{id}.bs2d"));
            backstage_core::save(&base, &dir).unwrap();
            let files = files_of(id, base.assets.keys().copied());
            backstage_core::save_asset_files(&base, &files, &dir).unwrap();
            path = Some(dir);
        }
        let dir = self.root.join("recovery").join(id.to_string());
        let recovery = Recovery::create(dir.clone(), &base, path.as_deref()).unwrap();
        let files = files_of(id, base.assets.keys().copied());
        let copy = WorkingCopy::new(base.clone(), files, path.clone(), Some(recovery)).unwrap();
        let doc = Document::new(base.clone());
        let model = Model { id, saved: base.clone(), base, log: Vec::new(), doc, path, recovery: dir };
        self.replace(copy, model, discard);
    }

    /// `App::replace_copy`.
    fn replace(&mut self, copy: WorkingCopy, model: Model, discard: bool) {
        let handover = self.document.replace(copy, discard);
        self.let_go(discard);
        self.model = Some(model);
        // Opening a project is a fresh start: see `settle`.
        self.gave_up = false;
        match handover {
            Handover::Send(load) => {
                self.send(&load);
                self.count("opened on the running stage");
            }
            Handover::WaitForStage => self.count("opened while the stage was starting"),
            Handover::StartStage => self.start_stage(),
        }
    }

    /// The document was closed: its recovery directory is kept only for
    /// unsaved edits the user didn't discard.
    fn let_go(&mut self, discard: bool) {
        let Some(model) = self.model.take() else { return };
        let keep = !discard && model.is_dirty();
        assert_eq!(model.recovery.exists(), keep, "document {}'s recovery directory", model.id);
        if keep {
            self.kept.push(model);
        }
    }

    fn crash(&mut self, torn: Option<&(Edit, u16)>, restore: Option<u8>) {
        // Nothing is closed or cleaned up, and the stages go too.
        self.document = OpenDocument::new(None);
        self.stages.clear();
        self.timers = 0;
        self.gave_up = false;
        if let Some(model) = self.model.take() {
            if let Some((edit, len)) = torn {
                let line = entry_of(edit, model.doc.project()).to_line();
                self.tear(&model.recovery, &line.as_bytes()[..usize::from(*len) % (line.len() + 1)]);
            }
            self.kept.push(model);
        }

        // The next editor finds every document with unsaved edits, and only
        // those: the others are saved, or as they were opened.
        let found: BTreeSet<_> =
            recovery::scan(&self.root.join("recovery")).into_iter().map(|c| c.dir).collect();
        let (dirty, clean): (Vec<_>, Vec<_>) = self.kept.drain(..).partition(Model::is_dirty);
        assert_eq!(found, dirty.iter().map(|m| m.recovery.clone()).collect());
        for model in clean {
            if let Some(path) = &model.path {
                assert!(backstage_core::load(path).unwrap() == *model.doc.project(), "saved");
            }
        }
        self.kept = dirty;
        for model in &self.kept {
            let recovered = recovery::read_recovery(&model.recovery).unwrap();
            assert!(recovered.log == model.log, "document {}'s log", model.id);
            let (doc, saved) = recovered.replay().unwrap();
            assert!(doc == model.doc, "document {} isn't what the editor had", model.id);
            assert!(saved == model.saved, "document {}'s saved state", model.id);
        }

        let Some(n) = restore.filter(|_| !self.kept.is_empty()) else { return };
        let model = self.kept.remove(usize::from(n) % self.kept.len());
        let copy = WorkingCopy::restore(&model.recovery).unwrap();
        for id in model.assets() {
            assert_eq!(
                copy.assets().get(id).map(String::from_utf8_lossy),
                Some(String::from_utf8_lossy(&bytes_of(model.id, id))),
                "asset {id} of document {}",
                model.id
            );
        }
        self.replace(copy, model, false);
        self.count("restored");
    }

    /// Leaves part of a line at the end of the log.
    fn tear(&self, dir: &Path, part: &[u8]) {
        let mut log = fs::OpenOptions::new().append(true).open(dir.join("log.ron")).unwrap();
        log.write_all(part).unwrap();
        self.count(if std::str::from_utf8(part).is_err() { "log cut inside a character" } else { "log cut" });
    }

    /// Runs until nothing is on its way. Then the stage has the editor's
    /// document and assets, and takes edits.
    fn settle(&mut self) {
        loop {
            self.connect();
            for at in 0..self.stages.len() {
                while !self.stages[at].inbox.is_empty() && self.stages[at].host.is_some() {
                    self.handle(at);
                }
                while !self.stages[at].outbox.is_empty() {
                    self.deliver(at);
                    self.check();
                }
            }
            if self.timers > 0 {
                self.restart_timer();
            } else if self.gave_up && self.document.is_open() {
                // Only the user can start one now.
                self.start_stage();
            } else if self.stages.iter().all(|s| {
                (s.inbox.is_empty() || s.host.is_none())
                    && s.outbox.is_empty()
                    && (s.up || s.host.is_none() || s.session != self.sessions)
            }) {
                break;
            }
        }
        let Some(copy) = self.document.copy() else { return };
        assert!(self.document.is_ready(), "the stage never got the document");
        let host = self.stages.last().and_then(|stage| stage.host.as_ref()).expect("ready");
        let stage = host.document().expect("loaded");
        assert_eq!((stage.seq(), stage.hash()), (copy.document().seq(), copy.document().hash()));
        assert_eq!(host.assets(), copy.assets());
        self.count("settled with a document");
    }
}

#[test]
fn no_order_of_crashes_and_restarts_loses_an_edit() {
    let cases = std::env::var("PROPTEST_CASES").ok().and_then(|n| n.parse().ok()).unwrap_or(CASES);
    let mut runner = TestRunner::new(ProptestConfig {
        cases,
        failure_persistence: Some(Box::new(FileFailurePersistence::WithSource("proptest-regressions"))),
        source_file: Some(file!()),
        ..ProptestConfig::default()
    });
    let counts = RefCell::default();
    let result = runner.run(&prop::collection::vec(step(), 1..400), |steps| {
        let mut editor = Editor::new(&counts);
        for step in &steps {
            editor.step(step);
        }
        editor.step(&Step::Settle);
        Ok(())
    });
    if let Err(e) = result {
        panic!("{e}");
    }
    let counts = counts.into_inner();
    println!("{counts:#?}");
    // It proves nothing about what never happened.
    if cases >= CASES {
        for what in [
            "commit",
            "commit for the document before",
            "event from a stage replaced or closed",
            "gesture",
            "log cut",
            "log cut inside a character",
            "opened on the running stage",
            "opened while the stage was starting",
            "restored",
            "save",
            "save without an opened asset",
            "settled with a document",
            "stage crash",
            "stage crash, losing messages",
        ] {
            assert!(counts.contains_key(what), "never happened: {what}");
        }
    }
}

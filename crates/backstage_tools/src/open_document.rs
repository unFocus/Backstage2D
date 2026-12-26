//! The open project and the stage session it's edited through: which of
//! the stage's messages count, when edits may be sent, and what a swapped
//! document needs. `app.rs` asks here and does what it's told, so these
//! rules can be tested without GTK or a stage process. The order of commits
//! is [`WorkingCopy`]'s own rule. See
//! `docs/adr/0004-commands-and-document-authority.md`.

use crate::working_copy::{CommitError, WorkingCopy};
use backstage_edit::Entry;
use backstage_protocol::ToStage;

/// How the stage gets a document that was just opened.
#[derive(Debug, PartialEq)]
pub enum Handover {
    /// Send this `Load` to the running stage.
    Send(ToStage),
    /// Send nothing: the stage is starting, and is sent the document once
    /// it connects.
    WaitForStage,
    /// Start a fresh stage; it's sent the document once it connects.
    StartStage,
}

/// How far the current stage has come.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Stage {
    /// None was started, or it exited or was stopped.
    Gone,
    /// Started; `Connected` hasn't been handled yet. Its link may be up
    /// already, but it must be sent nothing it will be sent then.
    Starting,
    Connected,
}

pub struct OpenDocument {
    /// The editor's copy of the document; `None` when no project is open
    /// (closed, or the startup project didn't open). No stage runs then.
    copy: Option<WorkingCopy>,
    /// The current stage's session (`Supervisor::session`); 0, which is
    /// never one, before the first.
    session: u64,
    stage: Stage,
    /// The current stage has replayed the log and matches the copy, so it
    /// can take edits.
    ready: bool,
}

impl OpenDocument {
    pub fn new(copy: Option<WorkingCopy>) -> Self {
        Self { copy, session: 0, stage: Stage::Gone, ready: false }
    }

    pub fn copy(&self) -> Option<&WorkingCopy> {
        self.copy.as_ref()
    }

    pub fn copy_mut(&mut self) -> Option<&mut WorkingCopy> {
        self.copy.as_mut()
    }

    pub fn is_open(&self) -> bool {
        self.copy.is_some()
    }

    /// Whether the stage can take edits.
    pub fn is_ready(&self) -> bool {
        self.ready
    }

    /// Whether no stage is running or starting, so one has to be started.
    pub fn is_stage_gone(&self) -> bool {
        self.stage == Stage::Gone
    }

    /// Whether an event from the stage of `session` counts. One from a
    /// stage already replaced doesn't. With no project open none does:
    /// File → Close stopped the stage, but its last frames and its exit may
    /// still arrive, and drawing or restarting it would be wrong.
    pub fn accepts(&self, session: u64) -> bool {
        self.copy.is_some() && session == self.session
    }

    /// A stage was started as `session`: only its events count from now on.
    pub fn started(&mut self, session: u64) {
        self.session = session;
        self.stage = Stage::Starting;
        self.ready = false;
    }

    /// The stage exited, failed to start, or is being replaced: no edits
    /// until the next one has loaded the document.
    pub fn stage_gone(&mut self) {
        self.stage = Stage::Gone;
        self.ready = false;
    }

    /// The stage connected, knowing nothing yet: the `Load` to send it.
    pub fn connected(&mut self) -> Option<ToStage> {
        self.stage = Stage::Connected;
        self.copy.as_mut().map(WorkingCopy::load_message)
    }

    /// The stage finished a `Load`. Edits may be sent if its document
    /// matches the copy; the error says how it differs.
    pub fn loaded(&mut self, seq: u64, hash: u64) -> Result<(), String> {
        self.copy.as_mut().ok_or("no project is open")?.check_loaded(seq, hash)?;
        self.ready = true;
        Ok(())
    }

    /// Applies an entry the stage committed: see [`WorkingCopy::committed`].
    /// `false` if it was ignored.
    pub fn committed(&mut self, seq: u64, entry: &Entry) -> Result<bool, CommitError> {
        self.copy.as_mut().map_or(Ok(false), |copy| copy.committed(seq, entry))
    }

    /// The request to apply `entry`, with its number, or `None` while the
    /// stage can't take edits. The copy changes when it's committed.
    pub fn submit(&mut self, entry: Entry) -> Option<(u64, ToStage)> {
        let message = self.copy.as_mut().filter(|_| self.ready)?.submit(entry);
        let ToStage::Submit { request, .. } = message else { return None };
        Some((request, message))
    }

    /// Makes `copy` the document, keeping the running stage if it can.
    /// `discard` drops the old copy's unsaved edits.
    pub fn replace(&mut self, mut copy: WorkingCopy, discard: bool) -> Handover {
        self.ready = false;
        // The next `Loaded` must answer the new copy's load, so a stage only
        // ever has one to answer. If it's still loading the old document,
        // start a fresh one.
        let handover = match self.stage {
            Stage::Starting => Handover::WaitForStage,
            Stage::Connected if !self.copy.as_ref().is_some_and(WorkingCopy::awaiting_load) => {
                // Commits for the old document may still arrive; the new copy
                // ignores them from here until the stage reports this load.
                Handover::Send(copy.load_message())
            }
            Stage::Connected | Stage::Gone => Handover::StartStage,
        };
        if let Some(old) = self.copy.replace(copy) {
            let_go(old, discard);
        }
        handover
    }

    /// Closes the document, if one is open: whether it was. `discard` drops
    /// its unsaved edits; otherwise they stay in the recovery directory. The
    /// caller stops the stage.
    pub fn close(&mut self, discard: bool) -> bool {
        self.stage = Stage::Gone;
        self.ready = false;
        self.copy.take().map(|old| let_go(old, discard)).is_some()
    }
}

fn let_go(copy: WorkingCopy, discard: bool) {
    if discard {
        copy.discard();
    } else {
        copy.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recovery::Recovery;
    use backstage_core::sample::{self, ids::*};
    use backstage_core::{Asset, AssetFiles, AssetId, AssetKind, Project, Props};
    use backstage_edit::Command;
    use backstage_protocol::{DocumentHost, ToTools};
    use std::path::PathBuf;

    fn nudge(x: f32) -> Entry {
        Entry::Do(Command::SetRest { comp: STAGE, node: GROUND, rest: Props::at(x, 0.0) })
    }

    /// Another project than the sample: its ground is somewhere else.
    fn other_project() -> Project {
        let mut project = sample::bounce();
        let Entry::Do(moved) = nudge(99.0) else { unreachable!() };
        moved.apply(&mut project).unwrap();
        project
    }

    fn copy_of(project: Project) -> WorkingCopy {
        WorkingCopy::new(project, AssetFiles::new(), None, None).unwrap()
    }

    /// A copy autosaving to a directory of its own.
    fn autosaved(name: &str) -> (WorkingCopy, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("backstage-tools-document-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let recovery = Recovery::create(dir.clone(), &sample::bounce(), None).unwrap();
        (WorkingCopy::new(sample::bounce(), AssetFiles::new(), None, Some(recovery)).unwrap(), dir)
    }

    fn opened() -> OpenDocument {
        OpenDocument::new(Some(copy_of(sample::bounce())))
    }

    /// The stage's side of the link, answering as the stage process does.
    fn answer(host: &mut DocumentHost, message: &ToStage) -> Option<ToTools> {
        match message {
            ToStage::Load { base, assets, log } => Some(host.load(base, assets, log).unwrap()),
            ToStage::Submit { request, entry } => Some(host.submit(*request, entry)),
            ToStage::PutAssets(bytes) => {
                host.put_assets(bytes).unwrap();
                None
            }
            other => panic!("{other:?} isn't for the document"),
        }
    }

    /// Hands `reply` to the editor's side: whether it was taken.
    fn deliver(document: &mut OpenDocument, reply: ToTools) -> bool {
        match reply {
            ToTools::Loaded { seq, hash } => document.loaded(seq, hash).map(|()| true).unwrap(),
            ToTools::Committed { seq, entry, .. } => document.committed(seq, &entry).unwrap(),
            other => panic!("{other:?}"),
        }
    }

    /// Starts a stage as `session` and loads the document on it.
    fn start(document: &mut OpenDocument, session: u64) -> DocumentHost {
        let mut host = DocumentHost::default();
        document.started(session);
        let load = document.connected().unwrap();
        let reply = answer(&mut host, &load).unwrap();
        assert!(deliver(document, reply));
        host
    }

    fn edit(document: &mut OpenDocument, host: &mut DocumentHost, entry: Entry) {
        let (_, message) = document.submit(entry).expect("ready");
        let reply = answer(host, &message).unwrap();
        assert!(deliver(document, reply));
    }

    #[test]
    fn only_the_current_stages_events_count() {
        let mut document = opened();
        document.started(4);
        assert!(document.accepts(4));
        document.started(5);
        assert!(!document.accepts(4), "the stage already replaced");
        assert!(document.accepts(5));
    }

    #[test]
    fn nothing_counts_after_a_close() {
        let mut document = opened();
        let mut host = start(&mut document, 1);
        let (_, message) = document.submit(nudge(1.0)).unwrap();
        let late = answer(&mut host, &message).unwrap();
        assert!(document.close(true));
        assert!(!document.accepts(1), "its exit mustn't restart it");
        assert!(!document.is_open() && !document.is_ready());
        assert!(!deliver(&mut document, late));
        assert!(document.loaded(0, 0).is_err());
        assert!(!document.is_ready());
        assert_eq!(document.connected(), None);
        assert_eq!(document.submit(nudge(2.0)), None);
        assert!(!document.close(true), "nothing left to close");
    }

    #[test]
    fn edits_wait_for_a_stage_that_matches() {
        let mut document = opened();
        assert_eq!(document.submit(nudge(1.0)), None, "no stage");
        document.started(1);
        document.connected().unwrap();
        assert_eq!(document.submit(nudge(1.0)), None, "still loading");
        let (seq, hash) = {
            let doc = document.copy().unwrap().document();
            (doc.seq(), doc.hash())
        };
        assert!(document.loaded(seq, hash ^ 1).is_err());
        assert_eq!(document.submit(nudge(1.0)), None, "the documents differ");
        document.loaded(seq, hash).unwrap();
        assert!(document.submit(nudge(1.0)).is_some());
        document.stage_gone();
        assert_eq!(document.submit(nudge(1.0)), None, "the stage is gone");
        start(&mut document, 2);
        assert!(document.is_ready());
        document.started(3);
        assert!(!document.is_ready(), "a new stage has loaded nothing");
    }

    #[test]
    fn a_document_replaced_on_a_running_stage_ignores_the_old_ones_commits() {
        let mut document = opened();
        let mut host = start(&mut document, 1);
        let (_, message) = document.submit(nudge(1.0)).unwrap();
        let late = answer(&mut host, &message).unwrap();
        let Handover::Send(load) = document.replace(copy_of(other_project()), true) else {
            panic!("the stage can be kept")
        };
        assert!(!document.is_ready() && document.accepts(1));
        assert!(!deliver(&mut document, late), "the old document's commit");
        let reply = answer(&mut host, &load).unwrap();
        assert!(deliver(&mut document, reply));
        assert!(document.is_ready());
        assert_eq!(document.copy().unwrap().document().project(), &other_project());
        edit(&mut document, &mut host, nudge(5.0));
        assert_eq!(host.project(), Some(document.copy().unwrap().document().project()));
    }

    #[test]
    fn a_load_still_unanswered_needs_a_fresh_stage() {
        let mut document = opened();
        document.started(1);
        document.connected().unwrap();
        assert_eq!(document.replace(copy_of(other_project()), true), Handover::StartStage);
        start(&mut document, 2);
        assert!(!document.accepts(1), "the old document's `Loaded`");
        // Once answered, the stage can be kept again.
        assert!(matches!(document.replace(copy_of(sample::bounce()), true), Handover::Send(_)));
    }

    #[test]
    fn a_stage_that_is_starting_is_sent_only_the_last_document_opened() {
        let mut document = opened();
        document.started(1);
        // Its link may be up by now, so anything sent would arrive.
        assert_eq!(document.replace(copy_of(other_project()), true), Handover::WaitForStage);
        let mut host = DocumentHost::default();
        let load = document.connected().unwrap();
        let reply = answer(&mut host, &load).unwrap();
        assert!(deliver(&mut document, reply));
        assert_eq!(host.project(), Some(&other_project()));
    }

    #[test]
    fn opening_after_the_stage_is_gone_starts_another() {
        let mut document = opened();
        start(&mut document, 1);
        // It keeps crashing, so the editor stopped restarting it.
        document.stage_gone();
        assert!(document.is_stage_gone());
        assert_eq!(document.replace(copy_of(other_project()), true), Handover::StartStage);
        document.started(2);
        assert!(!document.is_stage_gone(), "a late restart isn't needed");
    }

    #[test]
    fn opening_with_nothing_open_starts_a_stage() {
        let mut document = OpenDocument::new(None);
        assert!(!document.is_open() && !document.accepts(0));
        assert_eq!(document.replace(copy_of(sample::bounce()), false), Handover::StartStage);
        assert!(document.is_open());
    }

    #[test]
    fn unsaved_edits_are_dropped_only_when_asked() {
        for discard in [false, true] {
            for close in [false, true] {
                let (copy, dir) = autosaved(&format!("{discard}-{close}"));
                let mut document = OpenDocument::new(Some(copy));
                let mut host = start(&mut document, 1);
                edit(&mut document, &mut host, nudge(1.0));
                if close {
                    document.close(discard);
                } else {
                    document.replace(copy_of(other_project()), discard);
                }
                assert_eq!(dir.exists(), !discard, "discard {discard}, close {close}");
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
    }

    /// The editor's and the stage's real documents, with only the processes
    /// between them left out: what one does, the other ends up with, before
    /// and after a stage crash.
    #[test]
    fn the_editor_and_the_stage_agree_through_a_crash() {
        let mut document = opened();
        let mut host = start(&mut document, 1);
        edit(&mut document, &mut host, nudge(1.0));
        edit(&mut document, &mut host, nudge(2.0));
        edit(&mut document, &mut host, Entry::Undo);
        // A drag on the stage, which nobody asked for.
        let gesture = host.commit(&nudge(3.0)).unwrap();
        assert!(deliver(&mut document, gesture));
        // An import: the bytes, then the entry that declares them.
        let id = AssetId::from_raw(3);
        let mut files = AssetFiles::new();
        files.insert(id, &b"glyphs"[..]);
        let put = document.copy_mut().unwrap().put_assets(&files).unwrap();
        assert_eq!(answer(&mut host, &put), None);
        let asset = Asset { name: "f".into(), path: "assets/f.ttf".into(), kind: AssetKind::Font };
        edit(&mut document, &mut host, Entry::Do(Command::AddAsset { id, asset }));
        // The crash loses an edit the stage never committed, and only that.
        document.submit(nudge(4.0)).unwrap();
        document.stage_gone();
        drop(host);

        let mut host = start(&mut document, 2); // checks `seq` and the hash
        assert_eq!(document.copy().unwrap().document().seq(), 5);
        assert_eq!(host.project(), Some(document.copy().unwrap().document().project()));
        assert_eq!(host.assets().get(id), Some(&b"glyphs"[..]));
        // The history came through too.
        edit(&mut document, &mut host, Entry::Undo);
        edit(&mut document, &mut host, Entry::Redo);
        assert_eq!(host.project(), Some(document.copy().unwrap().document().project()));
    }
}

//! The editor's copy of the document.
//!
//! The stage is the only writer: the editor submits entries and applies
//! only what the stage reports as committed, in sequence order. The copy
//! keeps every committed entry, sends them all with `Load` when a stage
//! (re)starts, and appends each one to a recovery log on disk. Saving writes
//! the project and marks the recovery log as saved. See
//! `docs/adr/0004-commands-and-document-authority.md`.

use crate::fonts;
use crate::game_build::has_code;
use crate::imports::human_size;
use crate::names;
use crate::project_code::{CodeCopy, CopyCodeError};
use crate::recovery::{self, Recovery, RecoveryMeta};
use backstage_core::{AssetFiles, EditorPrefs, Project, SaveError};
use backstage_edit::{Document, Entry};
use backstage_protocol::{AssetBytes, MAX_ASSET_BYTES, Snapshot, ToStage};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
/// A project directory's extension.
pub const PROJECT_EXTENSION: &str = "bs2d";

#[derive(Debug, thiserror::Error)]
pub enum CommitError {
    /// The copy no longer matches the stage. Nothing was applied; restart
    /// the stage so it replays the copy's log.
    #[error("out of sync with the stage: {0}")]
    OutOfSync(String),
    /// The entry *was* applied, but writing it to disk failed. Autosave is
    /// off from here on; the copy in memory still covers stage crashes.
    #[error("autosave failed: {0}")]
    AutosaveFailed(io::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum PutError {
    /// The copy already has other bytes for this asset: nothing was put.
    /// An id always names the same bytes.
    #[error("asset {0} already has other bytes")]
    Conflict(backstage_core::AssetId),
    /// More than the stage can be sent when it starts: nothing was put.
    #[error(
        "the file's {} are too much for this project, whose files (and any removed since it was opened) take {} of the {} it can hold",
        human_size(*added), human_size(*held), human_size(MAX_ASSET_BYTES)
    )]
    TooLarge { added: usize, held: usize },
    /// The bytes *were* put, but keeping them for recovery failed. Autosave
    /// is off from here on; `message` still has to go to the stage.
    #[error("autosave failed: {error}")]
    AutosaveFailed { message: ToStage, error: io::Error },
}

#[derive(Debug, thiserror::Error)]
pub enum SaveToError {
    /// Nothing was saved; the copy still counts as unsaved.
    #[error(transparent)]
    Project(#[from] SaveError),
    /// The project's game code couldn't go along, so nothing was saved.
    #[error(transparent)]
    Code(#[from] CopyCodeError),
    /// The project *was* saved, but marking the recovery log failed.
    /// Autosave is off from here on.
    #[error("saved, but autosave failed: {0}")]
    AutosaveFailed(io::Error),
}

pub struct WorkingCopy {
    /// The project as opened, sent with every `Load`.
    base: Snapshot,
    /// Asset bytes, sent with every `Load`; those the project declares are
    /// written on save and published with the movie. A store that only
    /// grows ([`put_assets`](Self::put_assets)): it keeps the bytes of an
    /// asset whose adding was undone, for redo.
    assets: AssetFiles,
    /// Always `Document::replay(base, log)`.
    doc: Document,
    log: Vec<Entry>,
    /// Where the project is saved; `None` until the first Save As.
    path: Option<PathBuf>,
    /// The project as last opened or saved.
    saved: Project,
    /// Editor view state saved beside the project (ADR 0005): never logged,
    /// never undone, and no part of [`is_dirty`](Self::is_dirty).
    prefs: EditorPrefs,
    /// A `Load` was sent and its `Loaded` hasn't been checked yet. Commits
    /// arriving meanwhile belong to the stage's previous document.
    awaiting_load: bool,
    next_request: u64,
    recovery: Option<Recovery>,
}

impl WorkingCopy {
    /// `path` is where `project` (with its asset files) was loaded from, if
    /// anywhere; the editor prefs saved there come with it.
    pub fn new(
        project: Project,
        assets: AssetFiles,
        path: Option<PathBuf>,
        recovery: Option<Recovery>,
    ) -> Result<Self, SaveError> {
        Ok(Self {
            base: Snapshot::of(&project)?,
            assets,
            saved: project.clone(),
            prefs: saved_prefs(path.as_deref()),
            doc: Document::new(project),
            log: Vec::new(),
            path,
            awaiting_load: false,
            next_request: 1,
            recovery,
        })
    }

    /// Takes over an orphaned recovery directory (see
    /// [`recovery::scan`]): the document comes back with its undo history,
    /// its path, and its saved state, and new edits go on being appended
    /// to the same directory. Asset bytes kept in the recovery directory
    /// come from there; the others the base declares are read again from the
    /// project's directory, and any that can't be read are left out (saving
    /// and publishing will then say which is missing).
    pub fn restore(dir: &Path) -> Result<Self, String> {
        let (recovery, recovered) = Recovery::resume(dir)?;
        let (doc, saved) = recovered.replay()?;
        let mut assets = recovery::read_assets(dir)?;
        if let Some(source) = &recovered.meta.source {
            read_other_assets(&recovered.base, source, &mut assets);
        }
        Ok(Self {
            base: Snapshot::of(&recovered.base).map_err(|e| e.to_string())?,
            assets,
            doc,
            log: recovered.log,
            prefs: saved_prefs(recovered.meta.source.as_deref()),
            path: recovered.meta.source,
            saved,
            awaiting_load: false,
            next_request: 1,
            recovery: Some(recovery),
        })
    }

    pub fn document(&self) -> &Document {
        &self.doc
    }

    pub fn assets(&self) -> &AssetFiles {
        &self.assets
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// The project directory's name without its extension, or "Untitled".
    pub fn display_name(&self) -> String {
        recovery::project_name(self.path.as_deref())
    }

    /// The project differs from the one last opened or saved. Undoing back
    /// to the saved state makes it clean again.
    pub fn is_dirty(&self) -> bool {
        self.doc.project() != &self.saved
    }

    /// The editor prefs: the time and spatial grids, snapping, hidden keys.
    pub fn prefs(&self) -> &EditorPrefs {
        &self.prefs
    }

    /// Changes the editor prefs, which aren't an edit: no entry, no undo,
    /// and the project doesn't become dirty (they're saved with the next
    /// Save). Returns the message that tells the stage, or `None` if
    /// nothing changed.
    pub fn set_prefs(&mut self, prefs: EditorPrefs) -> Option<ToStage> {
        (prefs != self.prefs).then(|| {
            self.prefs = prefs;
            self.prefs_message()
        })
    }

    /// The prefs as the stage mirrors them, sent after every `Load`.
    pub fn prefs_message(&self) -> ToStage {
        ToStage::Prefs { prefs: self.prefs.clone() }
    }

    /// The directory the log is autosaved to, if autosave is on.
    pub fn recovery_dir(&self) -> Option<&Path> {
        self.recovery.as_ref().map(Recovery::dir)
    }

    /// What to send a stage that just connected: the base and every
    /// committed entry, so it rebuilds this exact document. Commits are
    /// ignored until [`check_loaded`](Self::check_loaded) accepts the reply.
    pub fn load_message(&mut self) -> ToStage {
        self.awaiting_load = true;
        ToStage::Load { base: self.base.clone(), assets: AssetBytes::of(&self.assets), log: self.log.clone() }
    }

    /// Adds asset bytes for an entry about to be submitted, and returns the
    /// `PutAssets` to send the stage first (ADR 0004's addendum: entries
    /// never carry bytes). They're kept for recovery before anything is
    /// sent, so a logged entry never names bytes a crash lost.
    pub fn put_assets(&mut self, files: &AssetFiles) -> Result<ToStage, PutError> {
        let added: usize =
            files.iter().filter(|(id, _)| !self.assets.contains(*id)).map(|(_, b)| b.len()).sum();
        let held: usize = self.assets.iter().map(|(_, b)| b.len()).sum();
        if added > 0 && held + added > MAX_ASSET_BYTES {
            return Err(PutError::TooLarge { added, held });
        }
        self.assets.put(files).map_err(PutError::Conflict)?;
        let message = ToStage::PutAssets(AssetBytes::of(files));
        if let Some(recovery) = &self.recovery
            && let Err(error) = recovery.put_assets(files)
        {
            // An entry logged without its bytes couldn't be restored.
            self.recovery = None;
            return Err(PutError::AutosaveFailed { message, error });
        }
        Ok(message)
    }

    /// A request to apply `entry`. The copy changes only when the stage
    /// commits it.
    pub fn submit(&mut self, entry: Entry) -> ToStage {
        let request = self.next_request;
        self.next_request += 1;
        ToStage::Submit { request, entry }
    }

    /// Applies an entry the stage committed as `seq`. Returns `false` if it
    /// was ignored because it belongs to the document the stage had before
    /// the last `Load` (after Open, on the same stage).
    pub fn committed(&mut self, seq: u64, entry: &Entry) -> Result<bool, CommitError> {
        if self.awaiting_load {
            return Ok(false);
        }
        let expected = self.doc.seq() + 1;
        if seq != expected {
            return Err(CommitError::OutOfSync(format!("got entry {seq}, expected {expected}")));
        }
        self.doc
            .apply(entry)
            .map_err(|e| CommitError::OutOfSync(format!("entry {seq} doesn't apply here: {e}")))?;
        self.log.push(entry.clone());
        if let Some(recovery) = self.recovery.as_mut()
            && let Err(e) = recovery.append(entry)
        {
            // A log with a hole in it can't be replayed; stop writing.
            self.recovery = None;
            return Err(CommitError::AutosaveFailed(e));
        }
        Ok(true)
    }

    /// A `Load` from [`load_message`](Self::load_message) hasn't been
    /// answered yet. The next `Loaded` from the stage is its answer.
    pub fn awaiting_load(&self) -> bool {
        self.awaiting_load
    }

    /// Checks a (re)started stage's `Loaded` against the copy. Commits are
    /// taken again once it has been checked.
    pub fn check_loaded(&mut self, seq: u64, hash: u64) -> Result<(), String> {
        self.awaiting_load = false;
        let (want_seq, want_hash) = (self.doc.seq(), self.doc.hash());
        if (seq, hash) == (want_seq, want_hash) {
            Ok(())
        } else {
            Err(format!(
                "stage has entry {seq} (hash {hash:016x}), editor has {want_seq} (hash {want_hash:016x})"
            ))
        }
    }

    /// Saves the project and its asset files into `dir`, which becomes its
    /// path, and marks the recovery log as saved up to here. In a new folder
    /// the other files of a project with game code go along, as they are on
    /// disk; saving where it already is never touches them.
    pub fn save_to(&mut self, dir: &Path) -> Result<(), SaveToError> {
        let kept = self.keep_left_out_assets();
        // The save writes the asset files, and leaves out those of assets
        // removed since the last one.
        let assets = [&self.saved, self.doc.project()].into_iter().flat_map(|p| p.assets.values());
        let assets: Vec<_> = assets.map(|asset| asset.path.as_path()).collect();
        let code = CodeCopy::start(self.path.as_deref(), dir, &assets)?;
        // The asset files first: `project.ron`, written last, never names a
        // file that isn't there yet.
        backstage_core::save_asset_files(self.doc.project(), &self.assets, dir)?;
        backstage_core::save_with_prefs(self.doc.project(), &self.prefs, dir)?;
        if let Err(e) = fonts::write_licences(self.doc.project(), &self.assets, dir) {
            eprintln!("writing the font's licence in {}: {e}", dir.display());
        }
        code.keep();
        self.path = Some(dir.to_owned());
        self.saved = self.doc.project().clone();
        self.write_names();
        let meta = RecoveryMeta { source: self.path.clone(), saved_seq: self.doc.seq() };
        if let Some(recovery) = &self.recovery
            && let Err(e) = kept.and_then(|()| recovery.write_meta(&meta))
        {
            self.recovery = None;
            return Err(SaveToError::AutosaveFailed(e));
        }
        Ok(())
    }

    /// Writes the names game code can use beside the project as saved, if it
    /// has code. They're only for reading, so failing isn't the save's.
    pub fn write_names(&self) {
        if let Some(dir) = self.path().filter(|dir| has_code(dir))
            && let Err(e) = names::write(dir, &self.saved)
        {
            eprintln!("writing {}: {e}", dir.join(names::NAMES_FILE).display());
        }
    }

    /// Keeps for recovery the bytes of the base's assets that a save now
    /// wouldn't write where the base has them, since restoring reads them
    /// from the saved project: it may be a new folder, or another asset may
    /// have taken the path.
    fn keep_left_out_assets(&self) -> io::Result<()> {
        let Some(recovery) = &self.recovery else { return Ok(()) };
        let base = self.base.project().map_err(io::Error::other)?;
        let now = &self.doc.project().assets;
        let left_out: AssetFiles = base
            .assets
            .iter()
            .filter(|(id, asset)| now.get(id).is_none_or(|a| a.path != asset.path))
            .filter_map(|(&id, _)| Some((id, self.assets.get(id)?.to_vec())))
            .collect();
        if left_out.is_empty() { Ok(()) } else { recovery.put_assets(&left_out) }
    }

    /// Clean exit. The recovery directory is removed unless it holds
    /// unsaved edits, which it keeps for the restore prompt.
    pub fn finish(self) {
        if !self.is_dirty() {
            self.discard();
        }
    }

    /// Closes the copy and removes its recovery directory, unsaved edits
    /// included (the user chose not to save them).
    pub fn discard(self) {
        if let Some(recovery) = self.recovery {
            recovery.remove();
        }
    }
}

/// Adds the asset files of `project` that `files` doesn't have and can still
/// be read from `dir`, one by one, so one missing file doesn't lose the
/// others.
fn read_other_assets(project: &Project, dir: &Path, files: &mut AssetFiles) {
    for (&id, asset) in &project.assets {
        if files.contains(id) {
            continue;
        }
        let mut one = project.clone();
        one.assets.retain(|&other, _| other == id);
        match backstage_core::load_asset_files(&one, dir) {
            Ok(read) => files.insert(id, read.get(id).unwrap_or_default()),
            Err(e) => eprintln!("restoring {}: {e}", asset.name),
        }
    }
}

/// The editor prefs saved in the project at `path`, or the defaults if
/// there's none or it can't be read (the project itself was read already).
fn saved_prefs(path: Option<&Path>) -> EditorPrefs {
    path.and_then(|dir| backstage_core::load_editor_prefs(dir).ok()).unwrap_or_default()
}

/// Where Save As should write, given the path the user picked: `.bs2d` is
/// added if it's missing. The target must not exist yet, or be a project
/// (or empty) directory the user chose to replace. A name that only exists
/// once `.bs2d` is added is refused, since the dialog never asked about
/// replacing it.
pub fn save_target(picked: &Path) -> Result<PathBuf, String> {
    let has_extension = picked.extension().is_some_and(|e| e == PROJECT_EXTENSION);
    let target = if has_extension {
        picked.to_owned()
    } else {
        let mut name = picked.file_name().ok_or("no file name given")?.to_owned();
        name.push(format!(".{PROJECT_EXTENSION}"));
        picked.with_file_name(name)
    };
    match fs::symlink_metadata(&target) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(target),
        Err(e) => Err(format!("{}: {e}", target.display())),
        Ok(_) if !has_extension => Err(format!("{} already exists", target.display())),
        Ok(meta) if meta.is_dir() => {
            let is_project = target.join("project.ron").is_file();
            let is_empty = fs::read_dir(&target).map_err(|e| e.to_string())?.next().is_none();
            if is_project || is_empty {
                Ok(target)
            } else {
                Err(format!("{} is a folder that isn't a Backstage2D project", target.display()))
            }
        }
        Ok(_) => Err(format!("{} is a file, not a project folder", target.display())),
    }
}

/// Where Publish should write when the user picked a movie file: `.bs2m` is
/// added if it's missing. A name that only exists once `.bs2m` is added is
/// refused, since the dialog never asked about replacing it; so is a folder.
pub fn publish_target(picked: &Path) -> Result<PathBuf, String> {
    let ext = backstage_core::MOVIE_EXTENSION;
    let has_extension = picked.extension().is_some_and(|e| e == ext);
    let target = if has_extension {
        picked.to_owned()
    } else {
        let mut name = picked.file_name().ok_or("no file name given")?.to_owned();
        name.push(format!(".{ext}"));
        picked.with_file_name(name)
    };
    match fs::symlink_metadata(&target) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(target),
        Err(e) => Err(format!("{}: {e}", target.display())),
        Ok(meta) if meta.is_dir() => Err(format!("{} is a folder", target.display())),
        Ok(_) if !has_extension => Err(format!("{} already exists", target.display())),
        Ok(_) => Ok(target),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recovery::{LOG_FILE, META_FILE, read_recovery};
    use backstage_core::AssetId;
    use backstage_core::Props;
    use backstage_core::sample::{self, ids::*};
    use backstage_edit::Command;
    use std::io::Write;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn tempdir() -> PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "backstage-tools-copy-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn nudge(x: f32) -> Entry {
        Entry::Do(Command::SetRest { comp: STAGE, node: GROUND, rest: Props::at(x, 0.0) })
    }

    fn with_recovery() -> (WorkingCopy, PathBuf) {
        let dir = tempdir();
        let recovery = Recovery::create(dir.clone(), &sample::bounce(), None).unwrap();
        (WorkingCopy::new(sample::bounce(), AssetFiles::new(), None, Some(recovery)).unwrap(), dir)
    }

    fn log_text(dir: &Path) -> String {
        fs::read_to_string(dir.join(LOG_FILE)).unwrap()
    }

    #[test]
    fn commits_apply_in_order_and_are_autosaved() {
        let (mut copy, dir) = with_recovery();
        let log = [nudge(1.0), nudge(2.0), Entry::Undo];
        for (i, entry) in log.iter().enumerate() {
            copy.committed(i as u64 + 1, entry).unwrap();
        }
        assert_eq!(copy.document(), &Document::replay(sample::bounce(), &log).unwrap());
        assert_eq!(log_text(&dir).lines().count(), 3);
        let recovered = read_recovery(&dir).unwrap();
        assert_eq!(&Document::replay(recovered.base, &recovered.log).unwrap(), copy.document());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn out_of_order_or_unappliable_commits_change_nothing() {
        let (mut copy, dir) = with_recovery();
        copy.committed(1, &nudge(1.0)).unwrap();
        let before = (copy.document().clone(), copy.log.clone(), log_text(&dir));
        for (seq, entry) in [(3, nudge(2.0)), (1, nudge(2.0)), (2, Entry::Redo)] {
            let err = copy.committed(seq, &entry).unwrap_err();
            assert!(matches!(err, CommitError::OutOfSync(_)), "{err}");
        }
        assert_eq!((copy.document().clone(), copy.log.clone(), log_text(&dir)), before);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn load_carries_the_base_and_every_commit() {
        let mut copy = WorkingCopy::new(sample::bounce(), AssetFiles::new(), None, None).unwrap();
        copy.committed(1, &nudge(1.0)).unwrap();
        copy.committed(2, &Entry::Undo).unwrap();
        let ToStage::Load { base, assets, log } = copy.load_message() else { panic!() };
        assert_eq!(base.project().unwrap(), sample::bounce());
        assert!(assets.files.is_empty());
        assert_eq!(log, vec![nudge(1.0), Entry::Undo]);
    }

    #[test]
    fn check_loaded_compares_seq_and_hash() {
        let mut copy = WorkingCopy::new(sample::bounce(), AssetFiles::new(), None, None).unwrap();
        copy.committed(1, &nudge(1.0)).unwrap();
        let hash = copy.document().hash();
        assert_eq!(copy.check_loaded(1, hash), Ok(()));
        assert!(copy.check_loaded(0, hash).is_err());
        assert!(copy.check_loaded(1, hash ^ 1).unwrap_err().contains("hash"));
    }

    #[test]
    fn requests_get_increasing_ids() {
        let mut copy = WorkingCopy::new(sample::bounce(), AssetFiles::new(), None, None).unwrap();
        let ids: Vec<_> = (0..3)
            .map(|_| match copy.submit(Entry::Undo) {
                ToStage::Submit { request, .. } => request,
                _ => panic!(),
            })
            .collect();
        assert_eq!(ids, [1, 2, 3]);
        assert_eq!(copy.document().seq(), 0, "submitting doesn't change the copy");
    }

    #[test]
    fn a_cut_off_last_line_is_ignored_but_a_bad_line_is_an_error() {
        let (mut copy, dir) = with_recovery();
        copy.committed(1, &nudge(1.0)).unwrap();
        let path = dir.join(LOG_FILE);
        let good = log_text(&dir);

        fs::write(&path, format!("{good}Do(SetRest(comp:")).unwrap();
        assert_eq!(read_recovery(&dir).unwrap().log, vec![nudge(1.0)]);

        fs::write(&path, format!("{good}Nonsense\n")).unwrap();
        let err = read_recovery(&dir).unwrap_err();
        assert!(err.contains("log.ron:2"), "{err}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn finish_keeps_the_directory_only_if_it_holds_unsaved_edits() {
        let (copy, dir) = with_recovery();
        copy.finish();
        assert!(!dir.exists());

        let (mut copy, dir) = with_recovery();
        copy.committed(1, &nudge(1.0)).unwrap();
        copy.finish();
        assert!(dir.join(LOG_FILE).exists());
        fs::remove_dir_all(dir).unwrap();

        // Undone back to the saved state: nothing to keep.
        let (mut copy, dir) = with_recovery();
        copy.committed(1, &nudge(1.0)).unwrap();
        copy.committed(2, &Entry::Undo).unwrap();
        copy.finish();
        assert!(!dir.exists());

        let (mut copy, dir) = with_recovery();
        copy.committed(1, &nudge(1.0)).unwrap();
        copy.discard();
        assert!(!dir.exists(), "discard drops unsaved edits");
    }

    #[test]
    fn prefs_are_saved_with_the_project_but_are_never_edits() {
        let (mut copy, dir) = with_recovery();
        let snap = EditorPrefs { spatial_snap: true, hide_keys: true, ..Default::default() };
        assert_eq!(copy.set_prefs(copy.prefs().clone()), None, "unchanged: nothing to tell the stage");
        assert_eq!(copy.set_prefs(snap.clone()), Some(ToStage::Prefs { prefs: snap.clone() }));
        assert!(!copy.is_dirty(), "a view change isn't an edit");
        assert!(!copy.document().can_undo(), "nothing to undo");
        assert_eq!(copy.document().seq(), 0);
        assert_eq!(log_text(&dir), "", "nothing logged");

        let target = tempdir().join("prefs.bs2d");
        copy.save_to(&target).unwrap();
        assert_eq!(backstage_core::load_editor_prefs(&target).unwrap(), snap);
        let project = backstage_core::load(&target).unwrap();
        let reopened = WorkingCopy::new(project, AssetFiles::new(), Some(target.clone()), None).unwrap();
        assert_eq!(reopened.prefs(), &snap, "opening reads them back");
        copy.discard();
        fs::remove_dir_all(target).unwrap();
    }

    #[test]
    fn saving_writes_the_project_and_marks_the_log() {
        let (mut copy, dir) = with_recovery();
        let target = tempdir().join("saved.bs2d");
        assert_eq!(copy.display_name(), "Untitled");
        copy.committed(1, &nudge(1.0)).unwrap();
        assert!(copy.is_dirty());

        copy.save_to(&target).unwrap();
        assert!(!copy.is_dirty());
        assert_eq!(copy.path(), Some(target.as_path()));
        assert_eq!(copy.display_name(), "saved");
        assert_eq!(&backstage_core::load(&target).unwrap(), copy.document().project());
        let meta = read_recovery(&dir).unwrap().meta;
        assert_eq!(meta, RecoveryMeta { source: Some(target.clone()), saved_seq: 1 });

        // Undo is still possible after a save, and makes the copy dirty.
        copy.committed(2, &Entry::Undo).unwrap();
        assert!(copy.is_dirty());
        let recovered = read_recovery(&dir).unwrap();
        assert_eq!(&Document::replay(recovered.base, &recovered.log).unwrap(), copy.document());
        copy.committed(3, &Entry::Redo).unwrap();
        assert!(!copy.is_dirty(), "back at the saved state");

        // Saved with no later edits: nothing left to recover.
        copy.finish();
        assert!(!dir.exists());
        fs::remove_dir_all(target.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_new_recovery_directory_records_its_source() {
        let dir = tempdir();
        let source = PathBuf::from("/somewhere/x.bs2d");
        Recovery::create(dir.clone(), &sample::bounce(), Some(&source)).unwrap();
        assert_eq!(read_recovery(&dir).unwrap().meta, RecoveryMeta { source: Some(source), saved_seq: 0 });

        // Directories from before meta.ron read as never saved.
        fs::remove_file(dir.join(META_FILE)).unwrap();
        assert_eq!(read_recovery(&dir).unwrap().meta, RecoveryMeta::default());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn commits_wait_for_the_loaded_check_after_a_load() {
        let mut copy = WorkingCopy::new(sample::bounce(), AssetFiles::new(), None, None).unwrap();
        copy.load_message();
        // A commit for the stage's previous document, still in flight.
        assert!(!copy.committed(7, &nudge(1.0)).unwrap());
        assert_eq!(copy.document().seq(), 0);
        let hash = copy.document().hash();
        copy.check_loaded(0, hash).unwrap();
        assert!(copy.committed(1, &nudge(1.0)).unwrap());
        assert_eq!(copy.document().seq(), 1);
    }

    #[test]
    fn save_target_adds_the_extension_and_refuses_other_things() {
        let dir = tempdir();
        fs::create_dir_all(&dir).unwrap();
        let ext = |name: &str| dir.join(name);

        assert_eq!(save_target(&ext("new")), Ok(ext("new.bs2d")));
        assert_eq!(save_target(&ext("new.bs2d")), Ok(ext("new.bs2d")));

        backstage_core::save(&sample::bounce(), &ext("old.bs2d")).unwrap();
        assert_eq!(save_target(&ext("old.bs2d")), Ok(ext("old.bs2d")), "replacing a project");
        assert!(save_target(&ext("old")).unwrap_err().contains("already exists"), "never asked to replace");

        fs::create_dir(ext("empty.bs2d")).unwrap();
        assert_eq!(save_target(&ext("empty.bs2d")), Ok(ext("empty.bs2d")));

        fs::create_dir(ext("photos.bs2d")).unwrap();
        fs::write(ext("photos.bs2d/cat.jpg"), "").unwrap();
        assert!(save_target(&ext("photos.bs2d")).unwrap_err().contains("isn't a Backstage2D project"));

        fs::write(ext("file.bs2d"), "").unwrap();
        assert!(save_target(&ext("file.bs2d")).unwrap_err().contains("is a file"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn publish_target_adds_the_extension_and_refuses_other_things() {
        let dir = tempdir();
        fs::create_dir_all(&dir).unwrap();
        let ext = |name: &str| dir.join(name);
        assert_eq!(publish_target(&ext("new")), Ok(ext("new.bs2m")));
        assert_eq!(publish_target(&ext("new.bs2m")), Ok(ext("new.bs2m")));
        fs::write(ext("old.bs2m"), "").unwrap();
        assert_eq!(publish_target(&ext("old.bs2m")), Ok(ext("old.bs2m")), "replacing a movie");
        assert!(
            publish_target(&ext("old")).unwrap_err().contains("already exists"),
            "never asked to replace"
        );
        fs::create_dir(ext("dir.bs2m")).unwrap();
        assert!(publish_target(&ext("dir.bs2m")).unwrap_err().contains("is a folder"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn restore_carries_on_where_the_crashed_editor_stopped() {
        let (mut copy, dir) = with_recovery();
        let target = tempdir().join("restored.bs2d");
        copy.committed(1, &nudge(1.0)).unwrap();
        copy.save_to(&target).unwrap();
        copy.committed(2, &nudge(2.0)).unwrap();
        let before = copy.document().clone();
        // The crash: no finish, and a line cut off mid-write.
        drop(copy);
        let mut log = fs::OpenOptions::new().append(true).open(dir.join(LOG_FILE)).unwrap();
        log.write_all(b"Do(SetRest(comp:").unwrap();
        drop(log);

        let mut copy = WorkingCopy::restore(&dir).unwrap();
        assert_eq!(copy.document(), &before, "history included");
        assert_eq!(copy.document().hash(), before.hash());
        assert_eq!(copy.path(), Some(target.as_path()));
        assert!(copy.is_dirty());
        assert_eq!(copy.recovery_dir(), Some(dir.as_path()));

        // New edits append after the recovered ones, cleanly.
        copy.committed(3, &Entry::Undo).unwrap();
        assert!(!copy.is_dirty(), "back at the saved state");
        let recovered = read_recovery(&dir).unwrap();
        assert_eq!(recovered.log, [nudge(1.0), nudge(2.0), Entry::Undo]);
        assert_eq!(&Document::replay(recovered.base, &recovered.log).unwrap(), copy.document());

        assert!(WorkingCopy::restore(&dir).is_err(), "still in use by `copy`");
        copy.finish();
        assert!(!dir.exists());
        fs::remove_dir_all(target.parent().unwrap()).unwrap();
    }

    /// The sample with a font, saved with its file in a fresh directory.
    fn with_font() -> (Project, AssetFiles, PathBuf) {
        let mut project = sample::bounce();
        let id = backstage_core::AssetId::from_raw(8);
        let kind = backstage_core::AssetKind::Font;
        let path = PathBuf::from("assets/fonts/f.ttf");
        project.assets.insert(id, backstage_core::Asset { name: "F".into(), path, kind });
        let mut files = AssetFiles::new();
        files.insert(id, &b"outlines"[..]);
        let dir = tempdir().join("font.bs2d");
        backstage_core::save(&project, &dir).unwrap();
        backstage_core::save_asset_files(&project, &files, &dir).unwrap();
        (project, files, dir)
    }

    #[test]
    fn asset_files_go_to_the_stage_and_save_as_copies_them() {
        let (project, files, opened) = with_font();
        let mut copy = WorkingCopy::new(project, files.clone(), Some(opened.clone()), None).unwrap();
        let ToStage::Load { assets, .. } = copy.load_message() else { panic!() };
        assert_eq!(assets.files(), files);

        let target = tempdir().join("copy.bs2d");
        copy.save_to(&target).unwrap();
        assert_eq!(fs::read(target.join("assets/fonts/f.ttf")).unwrap(), b"outlines");
        let saved = backstage_core::load(&target).unwrap();
        assert_eq!(backstage_core::load_asset_files(&saved, &target).unwrap(), files);
        fs::remove_dir_all(opened.parent().unwrap()).unwrap();
        fs::remove_dir_all(target.parent().unwrap()).unwrap();
    }

    #[test]
    fn save_as_copies_the_code_and_save_leaves_it_alone() {
        let root = tempdir();
        let opened = root.join("opened.bs2d");
        backstage_core::save(&sample::bounce(), &opened).unwrap();
        fs::create_dir_all(opened.join("src")).unwrap();
        fs::write(opened.join("Cargo.toml"), "[package]").unwrap();
        fs::write(opened.join("src/main.rs"), "one").unwrap();
        fs::write(opened.join("levels.json"), "[]").unwrap();
        let mut copy =
            WorkingCopy::new(sample::bounce(), AssetFiles::new(), Some(opened.clone()), None).unwrap();
        // Another editor changes a file; saving neither minds nor undoes it.
        fs::write(opened.join("src/main.rs"), "two").unwrap();
        copy.save_to(&opened).unwrap();
        assert_eq!(fs::read_to_string(opened.join("src/main.rs")).unwrap(), "two");
        let names = |dir: &Path| fs::read_to_string(dir.join(names::NAMES_FILE)).unwrap();
        assert!(names(&opened).contains("\"free ball\""));

        let target = root.join("copy.bs2d");
        copy.save_to(&target).unwrap();
        assert_eq!(fs::read_to_string(target.join("src/main.rs")).unwrap(), "two");
        assert_eq!(fs::read_to_string(target.join("Cargo.toml")).unwrap(), "[package]");
        assert_eq!(fs::read_to_string(target.join("levels.json")).unwrap(), "[]");
        assert_eq!(names(&target), names(&opened));
        copy.save_to(&target).unwrap();

        // Onto a project with code of its own: refused, and nothing changes.
        fs::write(opened.join("src/main.rs"), "theirs").unwrap();
        copy.committed(1, &nudge(1.0)).unwrap();
        assert!(matches!(copy.save_to(&opened), Err(SaveToError::Code(_))));
        assert_eq!(fs::read_to_string(opened.join("src/main.rs")).unwrap(), "theirs");
        assert_eq!(backstage_core::load(&opened).unwrap(), sample::bounce());
        assert_eq!(copy.path(), Some(target.as_path()));
        assert!(copy.is_dirty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn restore_reads_the_asset_files_again() {
        let (project, files, opened) = with_font();
        let snap = EditorPrefs { spatial_snap: true, ..Default::default() };
        backstage_core::save_with_prefs(&project, &snap, &opened).unwrap();
        let rdir = tempdir();
        let recovery = Recovery::create(rdir.clone(), &project, Some(&opened)).unwrap();
        let mut copy =
            WorkingCopy::new(project, files.clone(), Some(opened.clone()), Some(recovery)).unwrap();
        copy.committed(1, &nudge(1.0)).unwrap();
        drop(copy);
        let restored = WorkingCopy::restore(&rdir).unwrap();
        assert_eq!(restored.assets(), &files);
        assert_eq!(restored.prefs(), &snap, "the saved prefs come back too");
        drop(restored);

        // A file gone since is left out; the rest of the document comes back.
        fs::remove_file(opened.join("assets/fonts/f.ttf")).unwrap();
        let restored = WorkingCopy::restore(&rdir).unwrap();
        assert!(restored.assets().is_empty());
        assert!(restored.is_dirty());
        restored.discard();
        fs::remove_dir_all(opened.parent().unwrap()).unwrap();
    }

    #[test]
    fn restore_finds_an_opened_asset_that_a_save_left_out() {
        for same_folder in [true, false] {
            let (project, files, opened) = with_font();
            let (&font, asset) = project.assets.iter().next().unwrap();
            let rdir = tempdir();
            let recovery = Recovery::create(rdir.clone(), &project, Some(&opened)).unwrap();
            let mut copy =
                WorkingCopy::new(project.clone(), files, Some(opened.clone()), Some(recovery)).unwrap();
            // Another font takes its path, and that's saved.
            let other = backstage_core::AssetId::from_raw(9);
            let mut bytes = AssetFiles::new();
            bytes.insert(other, &b"other outlines"[..]);
            copy.put_assets(&bytes).unwrap();
            copy.committed(1, &Entry::Do(Command::RemoveAsset(font))).unwrap();
            let add = Command::AddAsset { id: other, asset: asset.clone() };
            copy.committed(2, &Entry::Do(add)).unwrap();
            let target = if same_folder { opened.clone() } else { opened.with_file_name("other.bs2d") };
            copy.save_to(&target).unwrap();
            copy.committed(3, &Entry::Undo).unwrap();
            drop(copy);

            // The crash, then undoing until the first font is back.
            let mut restored = WorkingCopy::restore(&rdir).unwrap();
            restored.committed(4, &Entry::Undo).unwrap();
            assert_eq!(restored.document().project(), &project);
            assert_eq!(restored.assets().get(font), Some(&b"outlines"[..]), "same folder: {same_folder}");
            restored.discard();
            fs::remove_dir_all(opened.parent().unwrap()).unwrap();
        }
    }

    /// An entry declaring a font, and the font's bytes.
    fn add_font() -> (Entry, AssetFiles) {
        let id = backstage_core::AssetId::from_raw(9);
        let kind = backstage_core::AssetKind::Font;
        let asset = backstage_core::Asset { name: "G".into(), path: "assets/g.ttf".into(), kind };
        let mut files = AssetFiles::new();
        files.insert(id, &b"glyphs"[..]);
        (Entry::Do(Command::AddAsset { id, asset }), files)
    }

    #[test]
    fn put_assets_come_back_after_a_crash() {
        let (mut copy, dir) = with_recovery();
        let (entry, files) = add_font();
        let ToStage::PutAssets(bytes) = copy.put_assets(&files).unwrap() else { panic!() };
        assert_eq!(bytes.files(), files);
        copy.committed(1, &entry).unwrap();
        let ToStage::Load { assets, .. } = copy.load_message() else { panic!() };
        assert_eq!(assets.files(), files, "a restarted stage gets them too");
        drop(copy);

        let restored = WorkingCopy::restore(&dir).unwrap();
        assert_eq!(restored.assets(), &files);
        assert!(restored.document().project().assets.contains_key(&files.iter().next().unwrap().0));
        restored.discard();
    }

    #[test]
    fn assets_past_what_a_load_can_carry_are_refused() {
        let (mut copy, _) = with_recovery();
        let one = |raw, len: usize| {
            let mut files = AssetFiles::new();
            files.insert(AssetId::from_raw(raw), vec![0u8; len]);
            files
        };
        let most = one(1, MAX_ASSET_BYTES);
        copy.put_assets(&most).unwrap();
        copy.put_assets(&most).expect("the same bytes again add nothing");
        let refused = copy.put_assets(&one(2, 1));
        assert!(matches!(refused, Err(PutError::TooLarge { added: 1, held: MAX_ASSET_BYTES })));
        assert_eq!(copy.assets(), &most, "and nothing is kept");
        // The most it can hold still reaches a restarted stage.
        backstage_protocol::write_message(&mut std::io::sink(), &copy.load_message()).unwrap();
        copy.discard();
    }

    #[test]
    fn put_assets_never_changes_bytes() {
        let (mut copy, dir) = with_recovery();
        let (_, files) = add_font();
        copy.put_assets(&files).unwrap();
        copy.put_assets(&files).expect("the same bytes again are fine");
        let mut other = AssetFiles::new();
        let id = files.iter().next().unwrap().0;
        other.insert(id, &b"other glyphs"[..]);
        assert!(matches!(copy.put_assets(&other), Err(PutError::Conflict(got)) if got == id));
        assert_eq!(copy.assets(), &files);
        assert_eq!(fs::read(dir.join("assets").join(id.to_string())).unwrap(), b"glyphs");
        copy.discard();
    }

    #[test]
    fn save_writes_only_the_assets_the_project_declares() {
        let (mut copy, _) = with_recovery();
        let (entry, files) = add_font();
        copy.put_assets(&files).unwrap();
        copy.committed(1, &entry).unwrap();
        let target = tempdir().join("added.bs2d");
        copy.save_to(&target).unwrap();
        assert_eq!(fs::read(target.join("assets/g.ttf")).unwrap(), b"glyphs");

        // Undone, the asset isn't the project's any more: Save As elsewhere
        // leaves it out, though the copy keeps its bytes for redo.
        copy.committed(2, &Entry::Undo).unwrap();
        let elsewhere = tempdir().join("undone.bs2d");
        copy.save_to(&elsewhere).unwrap();
        assert!(!elsewhere.join("assets/g.ttf").exists());
        assert_eq!(copy.assets(), &files);
        copy.discard();
        fs::remove_dir_all(target.parent().unwrap()).unwrap();
        fs::remove_dir_all(elsewhere.parent().unwrap()).unwrap();
    }

    #[test]
    fn the_default_fonts_licence_is_saved_beside_it_once() {
        let (mut copy, _) = with_recovery();
        let (Entry::Do(Command::AddAsset { id, asset }), other) = add_font() else { panic!() };
        copy.put_assets(&other).unwrap();
        copy.committed(1, &Entry::Do(Command::AddAsset { id, asset: asset.clone() })).unwrap();
        let dir = tempdir().join("licensed.bs2d");
        copy.save_to(&dir).unwrap();
        assert!(!dir.join("assets/g-OFL.txt").exists(), "another font's licence isn't ours to say");

        let id = AssetId::from_raw(0xa7);
        let mut files = AssetFiles::new();
        files.insert(id, fonts::DEFAULT);
        copy.put_assets(&files).unwrap();
        let asset = backstage_core::Asset { path: "assets/fonts/next.ttf".into(), ..asset };
        copy.committed(2, &Entry::Do(Command::AddAsset { id, asset })).unwrap();
        copy.save_to(&dir).unwrap();
        let licence = dir.join("assets/fonts/next-OFL.txt");
        assert!(fs::read_to_string(&licence).unwrap().contains("SIL OPEN FONT LICENSE"));
        fs::write(&licence, "mine").unwrap();
        copy.save_to(&dir).unwrap();
        assert_eq!(fs::read_to_string(&licence).unwrap(), "mine", "what's there stays");
        copy.discard();
        fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn default_dir_is_under_the_state_home() {
        let dir = Recovery::default_dir().unwrap();
        assert_eq!(dir.parent(), Some(Recovery::root().unwrap().as_path()), "{}", dir.display());
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with(&format!("{}-", std::process::id())), "{name}");
    }
}

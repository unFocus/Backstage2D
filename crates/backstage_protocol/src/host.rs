//! The stage's document: the single writer. The editor loads it with
//! `Load` and asks for changes with `Submit`; the stage applies each entry,
//! numbers it, and reports it with `Committed`, which the editor copies.
//! See `docs/adr/0002-stage-process-isolation.md`.
//!
//! Only the stage runs one. It's here, not in the stage's crate, so the
//! editor's tests can run the real thing without the renderer.

use crate::{AssetBytes, Snapshot, ToTools};
use backstage_core::{AssetFiles, Project};
use backstage_edit::{Document, Entry};

#[derive(Default)]
pub struct DocumentHost {
    doc: Option<Document>,
    /// The asset bytes of the latest `Load`, and those put since.
    assets: AssetFiles,
}

impl DocumentHost {
    /// Replaces the document with `base` plus `log` replayed onto it, and
    /// the asset files with `assets`, and returns the `Loaded` reply. After
    /// an error, both are as they were.
    pub fn load(&mut self, base: &Snapshot, assets: &AssetBytes, log: &[Entry]) -> Result<ToTools, String> {
        let project = base.project().map_err(|e| format!("loading the project: {e}"))?;
        let doc = Document::replay(project, log).map_err(|e| format!("replaying the log: {e}"))?;
        let reply = ToTools::Loaded { seq: doc.seq(), hash: doc.hash() };
        self.doc = Some(doc);
        self.assets = assets.files();
        Ok(reply)
    }

    /// Adds the bytes of assets that entries are about to declare. An error
    /// if one already has other bytes, with nothing added.
    pub fn put_assets(&mut self, assets: &AssetBytes) -> Result<(), String> {
        self.assets
            .put(&assets.files())
            .map_err(|id| format!("PutAssets: asset {id} already has other bytes"))
    }

    /// Applies an entry and returns `Committed`, or `Rejected` with the
    /// document unchanged. An entry that declares assets needs their bytes
    /// here already (see [`put_assets`](Self::put_assets)).
    pub fn submit(&mut self, request: u64, entry: &Entry) -> ToTools {
        let Some(doc) = self.doc.as_mut() else {
            return ToTools::Rejected { request, reason: "no document loaded".into() };
        };
        if let Entry::Do(command) = entry
            && let Some(id) = command.added_assets().into_iter().find(|&id| !self.assets.contains(id))
        {
            return ToTools::Rejected { request, reason: format!("no bytes for asset {id}") };
        }
        match doc.apply(entry) {
            Ok(seq) => ToTools::Committed { seq, request: Some(request), entry: entry.clone() },
            Err(e) => ToTools::Rejected { request, reason: e.to_string() },
        }
    }

    /// Applies an entry the stage made itself (an on-stage drag) and
    /// returns its `Committed`, with no request to answer.
    pub fn commit(&mut self, entry: &Entry) -> Result<ToTools, String> {
        let doc = self.doc.as_mut().ok_or("no document loaded")?;
        let seq = doc.apply(entry).map_err(|e| e.to_string())?;
        Ok(ToTools::Committed { seq, request: None, entry: entry.clone() })
    }

    /// The document with its history, for tests to compare.
    pub fn document(&self) -> Option<&Document> {
        self.doc.as_ref()
    }

    pub fn project(&self) -> Option<&Project> {
        self.doc.as_ref().map(Document::project)
    }

    pub fn assets(&self) -> &AssetFiles {
        &self.assets
    }
}

#[cfg(test)]
mod tests {
    use super::DocumentHost;
    use crate::{AssetBytes, Snapshot, ToTools};
    use backstage_core::sample::{self, ids::*};
    use backstage_core::{Asset, AssetFiles, AssetId, AssetKind, Props};
    use backstage_edit::{Command, Document, Entry};

    fn sample_snapshot() -> Snapshot {
        Snapshot::of(&sample::bounce()).unwrap()
    }

    fn nudge(x: f32) -> Entry {
        Entry::Do(Command::SetRest { comp: STAGE, node: GROUND, rest: Props::at(x, 0.0) })
    }

    #[test]
    fn the_stages_own_commits_answer_no_request() {
        let mut host = DocumentHost::default();
        assert!(host.commit(&nudge(1.0)).is_err(), "nothing loaded");
        host.load(&sample_snapshot(), &AssetBytes::default(), &[]).unwrap();
        assert_eq!(
            host.commit(&nudge(1.0)),
            Ok(ToTools::Committed { seq: 1, request: None, entry: nudge(1.0) })
        );
        assert!(host.commit(&Entry::Redo).is_err(), "nothing to redo");
        assert_eq!(
            host.submit(5, &Entry::Undo),
            ToTools::Committed { seq: 2, request: Some(5), entry: Entry::Undo }
        );
    }

    #[test]
    fn submit_before_load_is_rejected() {
        let mut host = DocumentHost::default();
        assert!(host.project().is_none());
        assert_eq!(
            host.submit(1, &nudge(1.0)),
            ToTools::Rejected { request: 1, reason: "no document loaded".into() }
        );
    }

    #[test]
    fn load_replays_the_log_and_reports_its_hash() {
        let log = [nudge(1.0), nudge(2.0), Entry::Undo];
        let mut host = DocumentHost::default();
        let expected = Document::replay(sample::bounce(), &log).unwrap();
        assert_eq!(
            host.load(&sample_snapshot(), &AssetBytes::default(), &log),
            Ok(ToTools::Loaded { seq: 3, hash: expected.hash() })
        );
        assert_eq!(host.project(), Some(expected.project()));
    }

    #[test]
    fn bad_loads_are_errors() {
        let mut host = DocumentHost::default();
        let err = host.load(&Snapshot { files: vec![] }, &AssetBytes::default(), &[]).unwrap_err();
        assert!(err.starts_with("loading the project"), "{err}");
        let err = host.load(&sample_snapshot(), &AssetBytes::default(), &[Entry::Undo]).unwrap_err();
        assert_eq!(err, "replaying the log: log entry 0: nothing to undo");
        assert!(host.project().is_none(), "a failed load keeps the old document (none)");
    }

    #[test]
    fn commits_are_numbered_and_rejections_are_not() {
        let mut host = DocumentHost::default();
        host.load(&sample_snapshot(), &AssetBytes::default(), &[]).unwrap();
        assert_eq!(
            host.submit(10, &nudge(1.0)),
            ToTools::Committed { seq: 1, request: Some(10), entry: nudge(1.0) }
        );
        let ToTools::Rejected { request: 11, reason } = host.submit(11, &Entry::Redo) else { panic!() };
        assert_eq!(reason, "nothing to redo");
        assert_eq!(
            host.submit(12, &Entry::Undo),
            ToTools::Committed { seq: 2, request: Some(12), entry: Entry::Undo }
        );
        assert_eq!(
            host.submit(13, &Entry::Redo),
            ToTools::Committed { seq: 3, request: Some(13), entry: Entry::Redo }
        );
    }

    #[test]
    fn a_new_load_replaces_the_document() {
        let mut host = DocumentHost::default();
        host.load(&sample_snapshot(), &AssetBytes::default(), &[nudge(5.0)]).unwrap();
        assert_eq!(
            host.load(&sample_snapshot(), &AssetBytes::default(), &[]),
            Ok(ToTools::Loaded { seq: 0, hash: Document::new(sample::bounce()).hash() })
        );
        assert_eq!(host.project(), Some(&sample::bounce()));
    }

    /// The bytes of one asset file.
    fn bytes(id: AssetId, bytes: &[u8]) -> AssetBytes {
        let mut files = AssetFiles::new();
        files.insert(id, bytes);
        AssetBytes::of(&files)
    }

    #[test]
    fn an_entry_that_adds_an_asset_needs_its_bytes() {
        let id = AssetId::from_raw(3);
        let asset = Asset { name: "f".into(), path: "assets/f.ttf".into(), kind: AssetKind::Font };
        let add = Entry::Do(Command::Batch(vec![Command::AddAsset { id, asset }]));
        let mut host = DocumentHost::default();
        host.load(&sample_snapshot(), &AssetBytes::default(), &[]).unwrap();
        let ToTools::Rejected { reason, .. } = host.submit(1, &add) else { panic!() };
        assert!(reason.contains(&id.to_string()), "{reason}");
        host.put_assets(&bytes(id, b"glyphs")).unwrap();
        assert!(matches!(host.submit(2, &add), ToTools::Committed { seq: 1, .. }));
        // Undo and redo need nothing sent again.
        assert!(matches!(host.submit(3, &Entry::Undo), ToTools::Committed { .. }));
        assert!(matches!(host.submit(4, &Entry::Redo), ToTools::Committed { .. }));
    }

    #[test]
    fn an_asset_never_gets_other_bytes() {
        let id = AssetId::from_raw(3);
        let mut host = DocumentHost::default();
        host.put_assets(&bytes(id, b"glyphs")).unwrap();
        host.put_assets(&bytes(id, b"glyphs")).unwrap();
        let err = host.put_assets(&bytes(id, b"others")).unwrap_err();
        assert_eq!(err, format!("PutAssets: asset {id} already has other bytes"));
        assert_eq!(host.assets().get(id), Some(&b"glyphs"[..]));
    }

    #[test]
    fn a_load_replaces_the_assets_unless_it_fails() {
        let (old, new) = (AssetId::from_raw(3), AssetId::from_raw(4));
        let mut host = DocumentHost::default();
        host.load(&sample_snapshot(), &bytes(old, b"old"), &[]).unwrap();
        host.load(&sample_snapshot(), &bytes(new, b"new"), &[Entry::Undo]).unwrap_err();
        assert!(host.assets().contains(old) && !host.assets().contains(new), "kept with the document");
        host.load(&sample_snapshot(), &bytes(new, b"new"), &[]).unwrap();
        assert!(!host.assets().contains(old) && host.assets().contains(new));
    }
}

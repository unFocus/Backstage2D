//! The bytes of a project's assets (fonts, bitmaps, sounds), by asset id.
//!
//! A [`Project`](crate::Project) only declares its assets (name, path,
//! kind); it stays plain text data. The files themselves travel beside it as
//! an [`AssetFiles`]: read from the project folder
//! ([`load_asset_files`](crate::io::load_asset_files)), carried in movies,
//! sent to the stage with each `Load`, and built into game binaries.

use crate::id::AssetId;
use std::collections::BTreeMap;
use std::sync::Arc;

/// Asset bytes by id. Cloning shares the bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AssetFiles {
    files: BTreeMap<AssetId, Arc<[u8]>>,
}

impl AssetFiles {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, id: AssetId) -> Option<&[u8]> {
        self.files.get(&id).map(|bytes| &**bytes)
    }

    /// Sets the bytes of `id`, replacing any it had.
    pub fn insert(&mut self, id: AssetId, bytes: impl Into<Arc<[u8]>>) {
        self.files.insert(id, bytes.into());
    }

    pub fn remove(&mut self, id: AssetId) -> Option<Arc<[u8]>> {
        self.files.remove(&id)
    }

    pub fn contains(&self, id: AssetId) -> bool {
        self.files.contains_key(&id)
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// In id order.
    pub fn iter(&self) -> impl Iterator<Item = (AssetId, &[u8])> {
        self.files.iter().map(|(id, bytes)| (*id, &**bytes))
    }

    /// Whether `self` and `other` share the same allocation for every file,
    /// a cheap "nothing changed" check for caches keyed on these files.
    pub fn same_as(&self, other: &AssetFiles) -> bool {
        self.files.len() == other.files.len()
            && self.files.iter().zip(&other.files).all(|((a, x), (b, y))| a == b && Arc::ptr_eq(x, y))
    }
}

impl FromIterator<(AssetId, Vec<u8>)> for AssetFiles {
    fn from_iter<I: IntoIterator<Item = (AssetId, Vec<u8>)>>(iter: I) -> Self {
        Self { files: iter.into_iter().map(|(id, bytes)| (id, bytes.into())).collect() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clones_share_bytes_and_compare_by_content() {
        let mut files = AssetFiles::new();
        files.insert(AssetId::from_raw(2), vec![1, 2, 3]);
        files.insert(AssetId::from_raw(1), &b"font"[..]);
        let copy = files.clone();
        assert!(copy.same_as(&files));
        assert_eq!(copy.get(AssetId::from_raw(2)), Some(&[1u8, 2, 3][..]));
        assert_eq!(files.iter().map(|(id, _)| id.raw()).collect::<Vec<_>>(), [1, 2]);

        let rebuilt: AssetFiles = files.iter().map(|(id, b)| (id, b.to_vec())).collect();
        assert_eq!(rebuilt, files);
        assert!(!rebuilt.same_as(&files), "equal bytes, but not the same allocation");
        assert_eq!(files.get(AssetId::from_raw(9)), None);
    }
}

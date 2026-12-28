//! Which projects' code the user lets Play build and run (ADR 0009's
//! addendum). Game code can do anything the user's account can, and starts
//! doing it while it's built, so Play asks once for each project folder.
//!
//! The answers are the editor's, kept in its configuration folder by the
//! project's full path. They're never in the project, which could otherwise
//! vouch for itself.

use backstage_protocol::dirs;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::{fs, io};

const TRUST_FILE: &str = "trusted_projects.ron";

/// The list of trusted projects, read again for each question: another
/// editor may have changed it.
pub struct Trust {
    file: PathBuf,
}

impl Trust {
    /// The user's list.
    pub fn open() -> io::Result<Self> {
        Ok(Self::at(dirs::config_dir()?.join(TRUST_FILE)))
    }

    pub fn at(file: PathBuf) -> Self {
        Self { file }
    }

    /// Whether the user said yes to the project in `dir`. A list or folder
    /// that can't be read is a no.
    pub fn is_trusted(&self, dir: &Path) -> bool {
        fs::canonicalize(dir).is_ok_and(|dir| self.read().contains(&dir))
    }

    /// Keeps the answer for the project in `dir`, which must exist.
    pub fn set(&self, dir: &Path, trusted: bool) -> io::Result<()> {
        let dir = fs::canonicalize(dir)?;
        let mut list = self.read();
        let changed = if trusted { list.insert(dir) } else { list.remove(&dir) };
        if !changed {
            return Ok(());
        }
        if let Some(parent) = self.file.parent() {
            fs::create_dir_all(parent)?;
        }
        let pretty = ron::ser::PrettyConfig::new().new_line("\n".to_owned());
        let mut text = ron::ser::to_string_pretty(&list, pretty).map_err(io::Error::other)?;
        text.push('\n');
        let tmp = self.file.with_extension(format!("{}.tmp", std::process::id()));
        fs::write(&tmp, text)?;
        fs::rename(&tmp, &self.file)
    }

    fn read(&self) -> BTreeSet<PathBuf> {
        let text = match fs::read_to_string(&self.file) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return BTreeSet::new(),
            Err(e) => {
                eprintln!("trusted projects: could not read {}: {e}", self.file.display());
                return BTreeSet::new();
            }
        };
        ron::from_str(&text).unwrap_or_else(|e| {
            eprintln!("trusted projects: could not parse {}: {e}", self.file.display());
            BTreeSet::new()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> (PathBuf, Trust) {
        let root = std::env::temp_dir().join(format!("backstage-trust-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for project in ["a.bs2d", "b.bs2d"] {
            fs::create_dir_all(root.join(project)).unwrap();
        }
        let trust = Trust::at(root.join("config").join(TRUST_FILE));
        (root, trust)
    }

    #[test]
    fn a_yes_is_kept_for_that_folder_only() {
        let (root, trust) = scratch("kept");
        let (a, b) = (root.join("a.bs2d"), root.join("b.bs2d"));
        assert!(!trust.is_trusted(&a));
        trust.set(&a, true).unwrap();
        assert!(trust.is_trusted(&a));
        assert!(trust.is_trusted(&b.join("../a.bs2d")), "the same folder by another path");
        assert!(!trust.is_trusted(&b));

        // Moved, it's asked about again.
        fs::rename(&a, root.join("moved.bs2d")).unwrap();
        assert!(!trust.is_trusted(&root.join("moved.bs2d")));
        assert!(!trust.is_trusted(&a), "gone");
        trust.set(&b, true).unwrap();
        trust.set(&b, false).unwrap();
        assert!(!trust.is_trusted(&b));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_damaged_list_trusts_nobody_and_can_be_replaced() {
        let (root, trust) = scratch("damaged");
        let a = root.join("a.bs2d");
        trust.set(&a, true).unwrap();
        fs::write(&trust.file, "[\"/a").unwrap();
        assert!(!trust.is_trusted(&a));
        trust.set(&a, true).unwrap();
        assert!(trust.is_trusted(&a));
        fs::remove_dir_all(root).unwrap();
    }
}

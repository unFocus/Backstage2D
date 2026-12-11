//! Paths in saved files, written the Linux and macOS way whatever the OS.
//!
//! Project files, movies, and everything else written to disk use `/` as
//! the separator (AGENTS.md: Linux and macOS conventions are canonical, and
//! Windows converts at its edges). A relative path is written as its parts
//! joined with `/`, so a project saved on Windows is byte for byte what
//! Linux would save. Reading needs nothing: every OS accepts `/`.
//!
//! Use with `#[serde(with = "crate::portable_path")]` on a `PathBuf`, or
//! `crate::portable_path::option` on an `Option<PathBuf>`.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::path::{Component, Path, PathBuf};

/// `path` as saved: a relative path's parts joined with `/` (`.` dropped);
/// an absolute one, which only means something on the machine that wrote
/// it, as it is. `None` if it isn't valid UTF-8.
pub fn to_portable(path: &Path) -> Option<String> {
    if path.has_root() || matches!(path.components().next(), Some(Component::Prefix(_))) {
        return path.to_str().map(str::to_owned);
    }
    let mut parts = Vec::new();
    for part in path.components() {
        match part {
            Component::Normal(name) => parts.push(name.to_str()?),
            Component::ParentDir => parts.push(".."),
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
        }
    }
    Some(parts.join("/"))
}

pub fn serialize<S: Serializer>(path: &Path, s: S) -> Result<S::Ok, S::Error> {
    to_portable(path).ok_or_else(|| serde::ser::Error::custom("path is not valid UTF-8"))?.serialize(s)
}

pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<PathBuf, D::Error> {
    PathBuf::deserialize(d)
}

/// The same for an `Option<PathBuf>`.
pub mod option {
    use super::*;

    pub fn serialize<S: Serializer>(path: &Option<PathBuf>, s: S) -> Result<S::Ok, S::Error> {
        match path {
            Some(path) => s.serialize_some(
                &to_portable(path).ok_or_else(|| serde::ser::Error::custom("path is not valid UTF-8"))?,
            ),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<PathBuf>, D::Error> {
        Option::<PathBuf>::deserialize(d)
    }
}

#[cfg(test)]
mod tests {
    use super::to_portable;
    use std::path::{Path, PathBuf};

    /// On Windows, `join` puts a `\` between the parts: the case this
    /// module exists for (the Windows CI runner runs core's tests).
    #[test]
    fn joined_paths_are_written_with_slashes() {
        let path = PathBuf::from("sources").join("x.svg");
        assert_eq!(to_portable(&path).as_deref(), Some("sources/x.svg"));
        let deep = PathBuf::from("assets").join("fonts").join("a b").join("c.ttf");
        assert_eq!(to_portable(&deep).as_deref(), Some("assets/fonts/a b/c.ttf"));
    }

    #[test]
    fn relative_paths_are_tidied() {
        assert_eq!(to_portable(Path::new("./a//b/")).as_deref(), Some("a/b"));
        assert_eq!(to_portable(Path::new("../out/m.bs2m")).as_deref(), Some("../out/m.bs2m"));
        assert_eq!(to_portable(Path::new("")).as_deref(), Some(""));
    }

    #[test]
    fn absolute_paths_are_kept() {
        assert_eq!(to_portable(Path::new("/tmp/m.bs2m")).as_deref(), Some("/tmp/m.bs2m"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_separators_become_slashes() {
        assert_eq!(to_portable(Path::new(r"sources\x.svg")).as_deref(), Some("sources/x.svg"));
        assert_eq!(to_portable(Path::new(r"C:\out\m.bs2m")).as_deref(), Some(r"C:\out\m.bs2m"));
    }
}

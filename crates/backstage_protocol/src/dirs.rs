//! Where Backstage2D keeps its files on each platform, side by side: the
//! runtime folder (frame rings, Play's movie; see [`crate::runtime_dir`]),
//! the editor's recovery folder, its configuration folder, and its cache.
//!
//! `XDG_RUNTIME_DIR`, `XDG_STATE_HOME`, `XDG_CONFIG_HOME`, and `XDG_CACHE_HOME` win on every
//! platform when set, which is how tests (and Windows CI) point them at
//! scratch folders. Otherwise each platform has its own default. The rules
//! are pure functions of a [`Platform`] and the environment, so every
//! platform's are tested on any host.

use std::ffi::OsString;
use std::io;
use std::path::PathBuf;

/// The platforms whose folder conventions differ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    /// Linux and other XDG systems.
    Xdg,
    Macos,
    Windows,
}

impl Platform {
    pub const CURRENT: Self = if cfg!(target_os = "macos") {
        Self::Macos
    } else if cfg!(windows) {
        Self::Windows
    } else {
        Self::Xdg
    };
}

/// The runtime folder's path (not created): `$XDG_RUNTIME_DIR/backstage2d`
/// when set; otherwise `<temp>/bs2d` on macOS (short: its temp folder is
/// long already), `<temp>/backstage2d` on Windows, and an error elsewhere.
pub fn runtime_dir() -> io::Result<PathBuf> {
    runtime_dir_from(Platform::CURRENT, std::env::var_os("XDG_RUNTIME_DIR"), std::env::temp_dir())
}

fn runtime_dir_from(platform: Platform, xdg: Option<OsString>, temp: PathBuf) -> io::Result<PathBuf> {
    if let Some(base) = set(xdg) {
        return Ok(PathBuf::from(base).join("backstage2d"));
    }
    match platform {
        Platform::Xdg => Err(io::Error::new(io::ErrorKind::NotFound, "XDG_RUNTIME_DIR is not set")),
        Platform::Macos => Ok(temp.join("bs2d")),
        Platform::Windows => Ok(temp.join("backstage2d")),
    }
}

/// The editor's recovery folder (not created):
/// `$XDG_STATE_HOME/backstage2d/recovery` when set; otherwise
/// `~/.local/state/backstage2d/recovery` on XDG systems,
/// `~/Library/Application Support/Backstage2D/recovery` on macOS, and
/// `%LOCALAPPDATA%\Backstage2D\recovery` on Windows.
pub fn recovery_root() -> io::Result<PathBuf> {
    let platform = Platform::CURRENT;
    let home_var = if platform == Platform::Windows { "LOCALAPPDATA" } else { "HOME" };
    recovery_root_from(platform, std::env::var_os("XDG_STATE_HOME"), std::env::var_os(home_var))
}

/// `home` is `HOME`, or on Windows `LOCALAPPDATA`.
fn recovery_root_from(
    platform: Platform,
    xdg: Option<OsString>,
    home: Option<OsString>,
) -> io::Result<PathBuf> {
    if let Some(base) = set(xdg) {
        return Ok(PathBuf::from(base).join("backstage2d").join("recovery"));
    }
    let missing = if platform == Platform::Windows { "LOCALAPPDATA" } else { "HOME" };
    let home = PathBuf::from(set(home).ok_or_else(|| io::Error::other(format!("{missing} is not set")))?);
    Ok(match platform {
        Platform::Xdg => home.join(".local/state/backstage2d/recovery"),
        // Application Support uses the app's display name (XDG, lowercase).
        Platform::Macos => home.join("Library/Application Support/Backstage2D/recovery"),
        Platform::Windows => home.join("Backstage2D").join("recovery"),
    })
}

/// The editor's configuration folder (not created):
/// `$XDG_CONFIG_HOME/backstage2d` when set; otherwise
/// `~/.config/backstage2d` on XDG systems,
/// `~/Library/Application Support/Backstage2D` on macOS, and
/// `%APPDATA%\Backstage2D` on Windows.
pub fn config_dir() -> io::Result<PathBuf> {
    let platform = Platform::CURRENT;
    let home_var = if platform == Platform::Windows { "APPDATA" } else { "HOME" };
    config_dir_from(platform, std::env::var_os("XDG_CONFIG_HOME"), std::env::var_os(home_var))
}

/// `home` is `HOME`, or on Windows `APPDATA`.
fn config_dir_from(platform: Platform, xdg: Option<OsString>, home: Option<OsString>) -> io::Result<PathBuf> {
    if let Some(base) = set(xdg) {
        return Ok(PathBuf::from(base).join("backstage2d"));
    }
    let missing = if platform == Platform::Windows { "APPDATA" } else { "HOME" };
    let home = PathBuf::from(set(home).ok_or_else(|| io::Error::other(format!("{missing} is not set")))?);
    Ok(match platform {
        Platform::Xdg => home.join(".config/backstage2d"),
        Platform::Macos => home.join("Library/Application Support/Backstage2D"),
        Platform::Windows => home.join("Backstage2D"),
    })
}

/// The editor's cache folder (not created), for what can be made again:
/// `$XDG_CACHE_HOME/backstage2d` when set; otherwise
/// `~/.cache/backstage2d` on XDG systems,
/// `~/Library/Caches/Backstage2D` on macOS, and
/// `%LOCALAPPDATA%\Backstage2D\cache` on Windows.
pub fn cache_dir() -> io::Result<PathBuf> {
    let platform = Platform::CURRENT;
    let home_var = if platform == Platform::Windows { "LOCALAPPDATA" } else { "HOME" };
    cache_dir_from(platform, std::env::var_os("XDG_CACHE_HOME"), std::env::var_os(home_var))
}

/// `home` is `HOME`, or on Windows `LOCALAPPDATA`.
fn cache_dir_from(platform: Platform, xdg: Option<OsString>, home: Option<OsString>) -> io::Result<PathBuf> {
    if let Some(base) = set(xdg) {
        return Ok(PathBuf::from(base).join("backstage2d"));
    }
    let missing = if platform == Platform::Windows { "LOCALAPPDATA" } else { "HOME" };
    let home = PathBuf::from(set(home).ok_or_else(|| io::Error::other(format!("{missing} is not set")))?);
    Ok(match platform {
        Platform::Xdg => home.join(".cache/backstage2d"),
        Platform::Macos => home.join("Library/Caches/Backstage2D"),
        Platform::Windows => home.join("Backstage2D").join("cache"),
    })
}

/// A variable's value, unless it's unset or empty.
fn set(var: Option<OsString>) -> Option<OsString> {
    var.filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Platform; 3] = [Platform::Xdg, Platform::Macos, Platform::Windows];

    #[test]
    fn xdg_variables_win_on_every_platform() {
        for platform in ALL {
            let runtime = runtime_dir_from(platform, Some("/run/user/1000".into()), "/tmp".into()).unwrap();
            assert_eq!(runtime, PathBuf::from("/run/user/1000").join("backstage2d"));
            let recovery = recovery_root_from(platform, Some("/s".into()), Some("/h".into())).unwrap();
            assert_eq!(recovery, PathBuf::from("/s").join("backstage2d").join("recovery"));
            let config = config_dir_from(platform, Some("/c".into()), Some("/h".into())).unwrap();
            assert_eq!(config, PathBuf::from("/c").join("backstage2d"));
            let cache = cache_dir_from(platform, Some("/k".into()), Some("/h".into())).unwrap();
            assert_eq!(cache, PathBuf::from("/k").join("backstage2d"));
        }
    }

    #[test]
    fn runtime_dir_falls_back_to_temp_on_macos_and_windows_only() {
        for empty in [None, Some(OsString::new())] {
            let mac = runtime_dir_from(Platform::Macos, empty.clone(), "/tmp".into()).unwrap();
            assert_eq!(mac, PathBuf::from("/tmp").join("bs2d"));
            let win = runtime_dir_from(Platform::Windows, empty.clone(), "C:/Temp".into()).unwrap();
            assert_eq!(win, PathBuf::from("C:/Temp").join("backstage2d"));
            let xdg = runtime_dir_from(Platform::Xdg, empty, "/tmp".into()).unwrap_err();
            assert_eq!(xdg.kind(), io::ErrorKind::NotFound);
        }
    }

    #[test]
    fn recovery_root_defaults_per_platform() {
        let xdg = recovery_root_from(Platform::Xdg, None, Some("/home/u".into())).unwrap();
        assert_eq!(xdg, PathBuf::from("/home/u/.local/state/backstage2d/recovery"));
        let mac = recovery_root_from(Platform::Macos, None, Some("/Users/u".into())).unwrap();
        assert_eq!(mac, PathBuf::from("/Users/u/Library/Application Support/Backstage2D/recovery"));
        let win = recovery_root_from(Platform::Windows, Some("".into()), Some("C:/L".into())).unwrap();
        assert_eq!(win, PathBuf::from("C:/L").join("Backstage2D").join("recovery"));
    }

    #[test]
    fn recovery_root_needs_its_home_variable() {
        for platform in ALL {
            for home in [None, Some(OsString::new())] {
                let err = recovery_root_from(platform, None, home).unwrap_err();
                let wanted = if platform == Platform::Windows { "LOCALAPPDATA" } else { "HOME" };
                assert!(err.to_string().contains(wanted), "{platform:?}: {err}");
            }
        }
    }

    #[test]
    fn config_dir_defaults_per_platform() {
        let xdg = config_dir_from(Platform::Xdg, None, Some("/home/u".into())).unwrap();
        assert_eq!(xdg, PathBuf::from("/home/u/.config/backstage2d"));
        let mac = config_dir_from(Platform::Macos, None, Some("/Users/u".into())).unwrap();
        assert_eq!(mac, PathBuf::from("/Users/u/Library/Application Support/Backstage2D"));
        let win = config_dir_from(Platform::Windows, Some("".into()), Some("C:/R".into())).unwrap();
        assert_eq!(win, PathBuf::from("C:/R").join("Backstage2D"));
    }

    #[test]
    fn config_dir_needs_its_home_variable() {
        for platform in ALL {
            for home in [None, Some(OsString::new())] {
                let err = config_dir_from(platform, None, home).unwrap_err();
                let wanted = if platform == Platform::Windows { "APPDATA" } else { "HOME" };
                assert!(err.to_string().contains(wanted), "{platform:?}: {err}");
            }
        }
    }

    #[test]
    fn cache_dir_defaults_per_platform() {
        let xdg = cache_dir_from(Platform::Xdg, None, Some("/home/u".into())).unwrap();
        assert_eq!(xdg, PathBuf::from("/home/u/.cache/backstage2d"));
        let mac = cache_dir_from(Platform::Macos, None, Some("/Users/u".into())).unwrap();
        assert_eq!(mac, PathBuf::from("/Users/u/Library/Caches/Backstage2D"));
        let win = cache_dir_from(Platform::Windows, Some("".into()), Some("C:/L".into())).unwrap();
        assert_eq!(win, PathBuf::from("C:/L").join("Backstage2D").join("cache"));
        for platform in ALL {
            assert!(cache_dir_from(platform, None, None).is_err());
        }
    }

    #[test]
    fn the_host_platform_is_the_one_built_for() {
        let host = runtime_dir_from(Platform::CURRENT, None, std::env::temp_dir());
        assert_eq!(host.is_ok(), cfg!(any(target_os = "macos", windows)));
    }
}

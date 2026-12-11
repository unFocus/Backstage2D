//! Shared helpers for tools integration tests.

#![allow(dead_code)] // each test binary uses a different subset

use std::path::PathBuf;
use std::sync::OnceLock;

/// `backstage_stage` from the same target directory as this test. It's
/// always (re)built first, which is a no-op when it's current: under
/// `cargo test -p backstage_tools` cargo doesn't rebuild another package's
/// binary, and a stale stage speaking an older protocol just crash-loops.
pub fn stage_binary() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| built("backstage_stage")).clone()
}

/// `backstage_uidriver` (real input and screenshots in headless cage),
/// built the same way.
pub fn uidriver_binary() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| built("backstage_uidriver")).clone()
}

/// `backstage_player`, which Play runs, built the same way.
pub fn player_binary() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| built("backstage_player")).clone()
}

/// Builds `package` and returns its binary's path as cargo reports it.
/// The path isn't derived from this test's own location: test binaries
/// moved under `target/<profile>/build/` in Rust 1.100, while the binaries
/// stayed in `target/<profile>/`.
fn built(package: &str) -> PathBuf {
    let output = std::process::Command::new(env!("CARGO"))
        .args(["build", "-p", package, "--message-format=json-render-diagnostics"])
        .stderr(std::process::Stdio::inherit())
        .output()
        .expect("running cargo build");
    assert!(output.status.success(), "building {package} failed");
    let path = executable(&String::from_utf8_lossy(&output.stdout), package)
        .unwrap_or_else(|| panic!("cargo reported no executable for {package}"));
    assert!(path.exists(), "{} missing", path.display());
    path
}

/// The executable of `package`'s binary target in cargo's JSON messages.
fn executable(messages: &str, package: &str) -> Option<PathBuf> {
    messages
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|m| m["reason"] == "compiler-artifact" && m["target"]["name"] == package)
        .find_map(|m| m["executable"].as_str().map(PathBuf::from))
}

#[test]
fn finds_the_executable_in_cargos_messages() {
    let messages = r#"{"reason":"compiler-artifact","target":{"name":"backstage_protocol"},"executable":null}
{"reason":"compiler-artifact","target":{"name":"backstage_stage"},"executable":"/t/debug/backstage_stage"}
{"reason":"build-finished","success":true}"#;
    assert_eq!(executable(messages, "backstage_stage"), Some(PathBuf::from("/t/debug/backstage_stage")));
    assert_eq!(executable(messages, "backstage_player"), None);
}

/// Whether `pid` is a live process: for tests that check one is gone.
#[cfg(unix)]
pub fn pid_alive(pid: u32) -> bool {
    let Ok(pid) = i32::try_from(pid) else { return false };
    if pid <= 0 {
        return false;
    }
    // SAFETY: signal 0 only checks that the process exists.
    let alive = unsafe { libc::kill(pid, 0) } == 0;
    alive || std::io::Error::last_os_error().kind() == std::io::ErrorKind::PermissionDenied
}

/// Whether `pid` is a live process: for tests that check one is gone.
/// (Not yet run on Windows.)
#[cfg(windows)]
pub fn pid_alive(pid: u32) -> bool {
    let out = std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
        .output()
        .expect("running tasklist");
    String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\""))
}

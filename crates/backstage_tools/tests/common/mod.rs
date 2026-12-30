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

/// When set to `1` (by `scripts/check.sh` and CI after building all binaries
/// in one workspace pass), use the companion binaries already sitting beside
/// `backstage_tools` instead of spawning a per-package `cargo build` that
/// resolves a different feature set and recompiles `wgpu`.
pub const PREBUILT_ENV: &str = "BACKSTAGE_PREBUILT_COMPANIONS";

/// Builds `package` and returns its binary's path as cargo reports it.
/// The path isn't derived from this test's own location: test binaries
/// moved under `target/<profile>/build/` in Rust 1.100, while the binaries
/// stayed in `target/<profile>/`.
fn built(package: &str) -> PathBuf {
    let tools_exe = std::path::Path::new(env!("CARGO_BIN_EXE_backstage_tools"));
    if std::env::var_os(PREBUILT_ENV).is_some_and(|v| v == "1") {
        let path = backstage_tools::cli::sibling_binary(tools_exe, package);
        assert!(path.exists(), "{} missing (build {package} first or unset {PREBUILT_ENV})", path.display());
        return path;
    }
    let profile = backstage_tools::cli::cargo_profile(tools_exe);
    let output = std::process::Command::new(env!("CARGO"))
        .args([
            "build",
            "--locked",
            "--profile",
            &profile,
            "-p",
            package,
            "--message-format=json-render-diagnostics",
        ])
        .stderr(std::process::Stdio::inherit())
        .output()
        .expect("running cargo build");
    assert!(output.status.success(), "building {package} failed");
    let path = backstage_tools::cli::cargo_executable(&String::from_utf8_lossy(&output.stdout), package)
        .unwrap_or_else(|| panic!("cargo reported no executable for {package}"));
    assert!(path.exists(), "{} missing", path.display());
    path
}

/// Whether software drawing can share textures here: lavapipe needs
/// `/dev/udmabuf`, which a container may not have. CI must.
#[cfg(target_os = "linux")]
pub fn can_share() -> bool {
    let there = std::fs::File::options().read(true).write(true).open("/dev/udmabuf");
    if let Err(e) = &there {
        assert!(std::env::var_os("CI").is_none(), "/dev/udmabuf: {e}");
        eprintln!("skipped: /dev/udmabuf: {e}");
    }
    there.is_ok()
}

/// Makes `dir` a Rust project with no dependencies, `main` its `main.rs`.
pub fn write_tiny_game(dir: &std::path::Path, main: &str) {
    std::fs::create_dir_all(dir.join("src")).unwrap();
    // A workspace of its own, wherever the scratch folder is.
    let manifest =
        "[package]\nname = \"tiny_game\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[workspace]\n";
    std::fs::write(dir.join("Cargo.toml"), manifest).unwrap();
    std::fs::write(dir.join("src/main.rs"), main).unwrap();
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
#[cfg(windows)]
pub fn pid_alive(pid: u32) -> bool {
    let out = std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
        .output()
        .expect("running tasklist");
    String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\""))
}

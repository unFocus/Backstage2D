//! Headless smoke test of the brick breaker sample, copied, built, and
//! published. Not in `ui_smoke.rs`: building the engine takes every core, and
//! cargo runs test files one after another, so here it doesn't slow the
//! editor's tests, which wait for fixed times.
//!
//! `cargo test -p backstage_tools --test smoke -- --ignored`

use backstage_tools::game_build::{BuildEvent, GameBuilds, Purpose};
use backstage_tools::game_publish::Destination;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// A copy of the brick breaker sample outside this repository is a whole
/// project, even in the folder of another Rust project: it builds, and what's published from it plays with the copy gone.
/// The editor's own part is `ui_smoke.rs`'s
/// `a_published_game_runs_without_its_project`.
/// Here the build is Play's, which shares the tests' build folder, since a
/// release build of the engine would take minutes.
#[test]
#[ignore = "needs cage; run with --ignored"]
fn a_copy_of_the_brick_breaker_publishes() {
    if Command::new("cage").arg("-v").output().is_err() {
        eprintln!("skipping: cage is not installed");
        return;
    }
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    let state = std::env::temp_dir().join(format!("backstage-brick-breaker-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state);
    let copy = state.join("My Bricks.bs2d");
    copy_folder(&repo.join("samples/brick_breaker.bs2d"), &copy);
    // The copy as it is, but with this checkout's engine for GitHub's, and
    // the crates it's tested with. Cargo reads the folders above a project's.
    let manifest = std::fs::read_to_string(copy.join("Cargo.toml")).unwrap();
    assert!(
        !manifest.contains("path =") && !manifest.contains("workspace = true"),
        "tied to this repository"
    );
    let patch = |name: &str| format!("{name} = {{ path = {:?} }}\n", repo.join("crates").join(name));
    let config = format!(
        "[patch.{:?}]\n{}{}",
        env!("CARGO_PKG_REPOSITORY"),
        patch("backstage_core"),
        patch("backstage_player")
    );
    std::fs::write(state.join("Cargo.toml"), "[workspace]\n").unwrap();
    std::fs::create_dir(state.join(".cargo")).unwrap();
    std::fs::write(state.join(".cargo/config.toml"), config).unwrap();
    std::fs::copy(repo.join("Cargo.lock"), copy.join("Cargo.lock")).unwrap();

    let target = Path::new(env!("CARGO_TARGET_TMPDIR")).parent().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let ended = move |_, event| {
        if let BuildEvent::Ended(result) = event {
            drop(tx.send(result));
        }
    };
    let mut builds = GameBuilds::default();
    builds.start(Path::new(env!("CARGO")), &copy, target, Purpose::Play, ended).unwrap();
    let game = rx.recv_timeout(Duration::from_secs(900)).unwrap().unwrap();

    let project = backstage_core::load(&copy).unwrap();
    let files = backstage_core::load_asset_files(&project, &copy).unwrap();
    let to = Destination::of(&copy, &project.publish).unwrap();
    to.write(&game.program, &backstage_core::publish(&project, &files).unwrap()).unwrap();
    std::fs::remove_dir_all(&copy).unwrap();

    let output = Command::new("timeout")
        .args(["-k5", "60", "cage", "--"])
        .arg(to.folder.join("My Bricks"))
        .args(["--frames", "30"])
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .env("WLR_BACKENDS", "headless")
        .env("WLR_RENDERER", "pixman")
        .env("WLR_LIBINPUT_NO_DEVICES", "1")
        .env("BACKSTAGE_WGPU_FALLBACK", "1")
        .env("BACKSTAGE_AUDIO", "off")
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&state);
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "the game failed ({}):\n{log}", output.status);
    assert!(log.contains("backstage_player: using"), "no adapter line:\n{log}");
}

fn copy_folder(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let (path, to) = (entry.path(), to.join(entry.file_name()));
        if path.is_dir() {
            copy_folder(&path, &to);
        } else {
            std::fs::copy(&path, &to).unwrap();
        }
    }
}

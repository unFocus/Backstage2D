//! The editor's command line: `backstage_tools [project.bs2d]`.

use std::io;
use std::path::{Path, PathBuf};

pub const USAGE: &str = "usage: backstage_tools [--version] [project.bs2d]";

/// What the command line asks for.
#[derive(Debug, PartialEq)]
pub enum Args {
    /// Open this project at startup, if one was given.
    Run {
        project: Option<PathBuf>,
    },
    Help,
    Version,
}

/// This editor's version, and the engine commit it gives new games, if it was
/// built to go to other machines.
pub fn version() -> String {
    let version = env!("CARGO_PKG_VERSION");
    match crate::starter::engine_rev() {
        Some(rev) => format!("Backstage2D {version} ({rev})"),
        None => format!("Backstage2D {version}"),
    }
}

/// Parses the arguments after the program name.
pub fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut project = None;
    for arg in args {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Args::Help),
            "-V" | "--version" => return Ok(Args::Version),
            flag if flag.starts_with('-') => return Err(format!("unknown option {flag}; {USAGE}")),
            _ if project.is_some() => return Err(format!("more than one project given; {USAGE}")),
            path => project = Some(PathBuf::from(path)),
        }
    }
    Ok(Args::Run { project })
}

/// The project to open at startup: the command line's, or else
/// `BACKSTAGE_PROJECT`'s. `None` opens the built-in sample.
pub fn startup_project(given: Option<PathBuf>, env: Option<PathBuf>) -> Option<PathBuf> {
    given.or(env)
}

/// Path to a companion binary (`backstage_stage`, `backstage_player`) sitting
/// beside the editor's own executable `exe`, keeping the platform's executable
/// suffix (`.exe` on Windows).
pub fn sibling_binary(exe: &Path, name: &str) -> PathBuf {
    sibling_binary_for(exe, name, std::env::consts::EXE_SUFFIX)
}

fn sibling_binary_for(exe: &Path, name: &str, suffix: &str) -> PathBuf {
    exe.with_file_name(format!("{name}{suffix}"))
}

/// The companion binaries the editor starts: `(backstage_stage,
/// backstage_player)`.
///
/// `cargo run -p backstage_tools` builds only the editor, so the stage beside
/// it may be missing or out of date (an older stage speaks an older protocol
/// and can't connect). When cargo started the editor (`CARGO` is set), this
/// builds both first, with the editor's own profile, and uses the
/// executables cargo reports. Otherwise (a bundle, a direct launch), they
/// are the binaries beside `exe`.
pub fn companions(exe: &Path) -> (PathBuf, PathBuf) {
    let siblings = (sibling_binary(exe, "backstage_stage"), sibling_binary(exe, "backstage_player"));
    let Some(cargo) = std::env::var_os("CARGO") else { return siblings };
    match build_companions(&cargo, exe) {
        Ok((Some(stage), Some(player))) => (stage, player),
        Ok(_) => {
            eprintln!("cargo reported no stage or player executable; using the ones beside the editor");
            siblings
        }
        Err(e) => {
            eprintln!("building the stage and player failed ({e}); using the ones beside the editor");
            siblings
        }
    }
}

fn build_companions(cargo: &std::ffi::OsStr, exe: &Path) -> io::Result<(Option<PathBuf>, Option<PathBuf>)> {
    let mut build = std::process::Command::new(cargo);
    build.args(["build", "-p", "backstage_stage", "-p", "backstage_player"]);
    build.args(["--message-format=json-render-diagnostics", "--profile", &cargo_profile(exe)]);
    if let Some(dir) = std::env::var_os("CARGO_MANIFEST_DIR") {
        build.current_dir(dir);
    }
    let output = build.stderr(std::process::Stdio::inherit()).output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!("cargo build exited with {}", output.status)));
    }
    let messages = String::from_utf8_lossy(&output.stdout);
    Ok((cargo_executable(&messages, "backstage_stage"), cargo_executable(&messages, "backstage_player")))
}

/// The cargo profile that built `exe`, from its directory's name: cargo puts
/// the `dev` profile's output in `debug/`, and every other profile's in a
/// directory named after it.
pub fn cargo_profile(exe: &Path) -> String {
    match exe.parent().and_then(Path::file_name).and_then(|n| n.to_str()) {
        Some("debug") | None => "dev".to_owned(),
        Some(profile) => profile.to_owned(),
    }
}

/// The executable of `package`'s binary target in cargo's JSON messages
/// (`--message-format=json…`).
pub fn cargo_executable(messages: &str, package: &str) -> Option<PathBuf> {
    messages
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|m| m["reason"] == "compiler-artifact" && m["target"]["name"] == package)
        .find_map(|m| m["executable"].as_str().map(PathBuf::from))
}

/// Wraps a failure to spawn a companion binary (`backstage_stage` or
/// `backstage_player`) with its path and, when missing, how to build it,
/// keeping the original [`io::ErrorKind`].
pub fn spawn_error(binary: &Path, package: &str, err: io::Error) -> io::Error {
    let detail = if err.kind() == io::ErrorKind::NotFound {
        format!("{} not found ({err}); build it first with `cargo build -p {package}`", binary.display())
    } else {
        format!("{}: {err}", binary.display())
    };
    io::Error::new(err.kind(), detail)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args, String> {
        parse_args(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn a_project_path_or_nothing() {
        assert_eq!(parse(&[]), Ok(Args::Run { project: None }));
        assert_eq!(parse(&["a.bs2d"]), Ok(Args::Run { project: Some("a.bs2d".into()) }));
        assert_eq!(parse(&["--help"]), Ok(Args::Help));
        assert_eq!(parse(&["a.bs2d", "-h"]), Ok(Args::Help));
        assert_eq!(parse(&["--version"]), Ok(Args::Version));
    }

    #[test]
    fn bad_arguments_are_refused() {
        assert!(parse(&["a.bs2d", "b.bs2d"]).unwrap_err().contains("more than one"));
        assert!(parse(&["--frames"]).unwrap_err().contains("unknown option --frames"));
    }

    #[test]
    fn the_command_line_wins_over_the_environment() {
        let (arg, env) = (Some(PathBuf::from("arg.bs2d")), Some(PathBuf::from("env.bs2d")));
        assert_eq!(startup_project(arg.clone(), env.clone()), arg);
        assert_eq!(startup_project(None, env.clone()), env);
        assert_eq!(startup_project(None, None), None);
    }

    #[test]
    fn sibling_binary_keeps_the_platform_executable_suffix() {
        assert_eq!(
            sibling_binary_for(Path::new("/out/debug/backstage_tools"), "backstage_stage", ""),
            PathBuf::from("/out/debug/backstage_stage")
        );
        assert_eq!(
            sibling_binary_for(Path::new("C:/out/debug/backstage_tools.exe"), "backstage_stage", ".exe"),
            PathBuf::from("C:/out/debug/backstage_stage.exe")
        );
        let host = sibling_binary(Path::new("/out/backstage_tools"), "backstage_player");
        assert_eq!(
            host.file_name().and_then(|n| n.to_str()),
            Some(format!("backstage_player{}", std::env::consts::EXE_SUFFIX).as_str())
        );
    }

    #[test]
    fn cargo_profile_comes_from_the_executables_directory() {
        assert_eq!(cargo_profile(Path::new("/r/target/debug/backstage_tools")), "dev");
        assert_eq!(cargo_profile(Path::new("/r/target/release/backstage_tools")), "release");
        assert_eq!(
            cargo_profile(Path::new("/r/target/x86_64-unknown-linux-gnu/debug/backstage_tools")),
            "dev"
        );
        assert_eq!(cargo_profile(Path::new("C:/r/target/profiling/backstage_tools.exe")), "profiling");
    }

    #[test]
    fn finds_the_executable_in_cargos_messages() {
        let messages = r#"{"reason":"compiler-artifact","target":{"name":"backstage_protocol"},"executable":null}
{"reason":"compiler-artifact","target":{"name":"backstage_stage"},"executable":"/t/debug/backstage_stage"}
not json
{"reason":"build-finished","success":true}"#;
        assert_eq!(
            cargo_executable(messages, "backstage_stage"),
            Some(PathBuf::from("/t/debug/backstage_stage"))
        );
        assert_eq!(cargo_executable(messages, "backstage_player"), None);
        assert_eq!(cargo_executable(messages, "backstage_protocol"), None);
    }

    #[test]
    fn spawn_error_names_the_missing_binary_and_keeps_error_kind() {
        let missing = spawn_error(
            Path::new("target/debug/backstage_stage.exe"),
            "backstage_stage",
            io::Error::new(io::ErrorKind::NotFound, "os error 2"),
        );
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        let msg = missing.to_string();
        assert!(msg.contains("target/debug/backstage_stage.exe"), "{msg}");
        assert!(msg.contains("cargo build -p backstage_stage"), "{msg}");

        let busy = spawn_error(
            Path::new("/tmp/player"),
            "backstage_player",
            io::Error::new(io::ErrorKind::PermissionDenied, "denied"),
        );
        assert_eq!(busy.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(busy.to_string(), "/tmp/player: denied");
    }
}

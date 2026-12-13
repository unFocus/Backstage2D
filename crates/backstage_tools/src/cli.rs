//! The editor's command line: `backstage_tools [project.bs2d]`.

use std::io;
use std::path::{Path, PathBuf};

pub const USAGE: &str = "usage: backstage_tools [project.bs2d]";

/// What the command line asks for.
#[derive(Debug, PartialEq)]
pub enum Args {
    /// Open this project at startup, if one was given.
    Run {
        project: Option<PathBuf>,
    },
    Help,
}

/// Parses the arguments after the program name.
pub fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut project = None;
    for arg in args {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Args::Help),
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

//! The editor's command line: `backstage_tools [project.bs2d]`.

use std::path::PathBuf;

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
}

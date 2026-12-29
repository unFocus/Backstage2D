//! File → Add Game Code: makes the project's folder a Rust project with a
//! game that does nothing yet (ADR 0009's addendum, PB-14).
//!
//! The game's code is the `starter` crate's (`games/starter`), copied. The
//! manifest is written here, since it names the engine: the one this editor
//! is of.

use crate::game_build::MANIFEST;
use crate::project_code::CODE;
use crate::working_copy::PROJECT_EXTENSION;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Where games get the engine from, when it's not a folder.
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

/// The commit an editor for other machines is built from, set for its build
/// (`scripts/bundle-windows.ps1`). Without it, the editor's games use the
/// engine in the checkout it was built in.
const ENGINE_REV: Option<&str> = option_env!("BACKSTAGE_ENGINE_REV");

/// The engine commit that new games name, or `None` for a checkout.
pub fn engine_rev() -> Option<&'static str> {
    ENGINE_REV.filter(|rev| !rev.is_empty())
}

/// The versions the engine is tested with. Cargo drops what a game doesn't
/// use the first time it builds.
const LOCK: &str = include_str!("../../../Cargo.lock");

const MAIN: &str = include_str!("../../../games/starter/src/main.rs");
/// For coding agents, by the names they look for: Claude Code reads its own.
const GUIDES: [(&str, &str); 2] =
    [("AGENTS.md", include_str!("../../../games/starter/guide.md")), ("CLAUDE.md", "@AGENTS.md\n")];
const GAME: &str = include_str!("../../../games/starter/src/game.rs");

/// The file to start writing the game in.
pub const GAME_FILE: &str = "src/game.rs";

/// The engine a game is built with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Engine {
    /// A commit of the public repository.
    Commit(String),
    /// A checkout on this machine.
    Checkout(PathBuf),
}

impl Engine {
    /// The engine this editor was built with. Fails if that's a checkout
    /// which is gone.
    pub fn of_this_editor() -> Result<Self, AddCodeError> {
        if let Some(rev) = engine_rev() {
            return Ok(Self::Commit(rev.to_owned()));
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap_or(Path::new(""));
        if root.join("crates/backstage_player").join(MANIFEST).is_file() {
            Ok(Self::Checkout(root.to_owned()))
        } else {
            Err(AddCodeError::NoEngine(root.to_owned()))
        }
    }

    /// The manifest's line for the engine's crate `name`.
    fn dependency(&self, name: &str) -> String {
        match self {
            Self::Commit(rev) => {
                format!("{name} = {{ git = {}, rev = {} }}", quoted(REPOSITORY), quoted(rev))
            }
            Self::Checkout(root) => {
                // Cargo takes `/` on Windows too.
                let root = root.to_string_lossy();
                let root = if cfg!(windows) { root.replace('\\', "/") } else { root.into_owned() };
                format!("{name} = {{ path = {} }}", quoted(&format!("{root}/crates/{name}")))
            }
        }
    }

    fn comment(&self) -> String {
        match self {
            Self::Commit(_) => {
                "# The engine, at the version of the editor that added this code. Both lines\n\
                 # need the same `rev`.\n"
                    .into()
            }
            Self::Checkout(_) => format!(
                "# The engine, in the checkout the editor was built from, so this builds only\n\
                 # on this machine. To build it elsewhere, name a commit in both lines:\n\
                 #   {{ git = {}, rev = \"…\" }}\n",
                quoted(REPOSITORY)
            ),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AddCodeError {
    #[error("{0} is already there. Only a project without game code can be given some.")]
    InTheWay(PathBuf),
    #[error("The engine's code isn't in {0} any more, where this editor was built.")]
    NoEngine(PathBuf),
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: io::Error },
}

/// Gives the saved project in `dir` game code built with `engine`. Never
/// changes a file that's there, and leaves nothing behind if it fails.
pub fn add_code(dir: &Path, engine: &Engine) -> Result<(), AddCodeError> {
    if let Some(name) = CODE.iter().find(|name| fs::symlink_metadata(dir.join(name)).is_ok()) {
        return Err(AddCodeError::InTheWay(dir.join(name)));
    }
    write_all(dir, engine)
}

/// Writes the files, or none of them.
fn write_all(dir: &Path, engine: &Engine) -> Result<(), AddCodeError> {
    let mut made = Vec::new();
    let result = write_each(dir, engine, &mut made);
    if result.is_err() {
        for path in made.iter().rev() {
            let _ = if path.is_dir() { fs::remove_dir(path) } else { fs::remove_file(path) };
        }
    }
    result
}

/// Writes the files, each added to `made` once it's there.
fn write_each(dir: &Path, engine: &Engine, made: &mut Vec<PathBuf>) -> Result<(), AddCodeError> {
    // The project's own, if it has them, stay as they are.
    for (name, text) in [(".gitignore", "/target\n")].into_iter().chain(GUIDES) {
        let path = dir.join(name);
        if fs::symlink_metadata(&path).is_err() {
            write_new(path, text, made)?;
        }
    }
    let src = dir.join("src");
    fs::create_dir(&src).map_err(|source| AddCodeError::Io { path: src.clone(), source })?;
    made.push(src);
    write_new(dir.join("src/main.rs"), MAIN, made)?;
    write_new(dir.join(GAME_FILE), GAME, made)?;
    write_new(dir.join("Cargo.lock"), LOCK, made)?;
    // Last: it's what makes the folder a project with code.
    write_new(dir.join(MANIFEST), &manifest(&crate_name(dir), engine), made)
}

fn write_new(path: PathBuf, text: &str, made: &mut Vec<PathBuf>) -> Result<(), AddCodeError> {
    let failed = |source| AddCodeError::Io { path: path.clone(), source };
    let mut file = fs::File::create_new(&path).map_err(failed)?;
    made.push(path.clone());
    file.write_all(text.as_bytes()).map_err(failed)
}

fn manifest(name: &str, engine: &Engine) -> String {
    format!(
        "[package]\n\
         name = {name}\n\
         version = \"0.1.0\"\n\
         edition = \"2024\"\n\
         publish = false\n\
         \n\
         [dependencies]\n\
         {comment}{core}\n\
         {player}\n\
         anyhow = \"1\"\n\
         serde = {{ version = \"1\", features = [\"derive\"] }}\n\
         \n\
         # Decoding Opus sounds is slow without this.\n\
         [profile.dev.package.symphonia-opus]\n\
         opt-level = 2\n\
         \n\
         # What Publish builds: a smaller program, without its debug symbols.\n\
         [profile.release]\n\
         strip = true\n\
         \n\
         # Not part of a Rust project in a folder above.\n\
         [workspace]\n",
        name = quoted(name),
        comment = engine.comment(),
        core = engine.dependency("backstage_core"),
        player = engine.dependency("backstage_player"),
    )
}

/// `text` as a TOML string.
fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_control() => out += &format!("\\u{:04X}", c as u32),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Names cargo refuses for a program, or that would hide a part of Rust:
/// keywords, its own crates and build folders, and Windows' devices.
const RESERVED: &str = "abstract alloc as async aux await become box break build con const continue core crate \
     deps do dyn else enum examples extern false final fn for gen if impl in incremental let loop macro match \
     mod move mut nul override priv prn proc_macro pub ref return self static std struct super test trait true \
     try type typeof unsafe unsized use virtual where while yield";

/// A crate name for the project in `dir`, from its folder's name.
fn crate_name(dir: &Path) -> String {
    let full = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_owned());
    let file_name = full.file_name().unwrap_or_default().to_string_lossy();
    let title = file_name.strip_suffix(&format!(".{PROJECT_EXTENSION}")).unwrap_or(&file_name);
    let words = title.split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty());
    let name = words.collect::<Vec<_>>().join("_").to_ascii_lowercase();
    // Another crate's name would make `use` and cargo's messages ambiguous.
    let is_taken = |name: &str| {
        LOCK.lines()
            .filter_map(|line| line.strip_prefix("name = \"")?.strip_suffix('"'))
            .any(|other| other.replace('-', "_") == name)
    };
    if name.is_empty() {
        "game".into()
    } else if name.starts_with(|c: char| c.is_ascii_digit()) {
        format!("game_{name}")
    } else if RESERVED.split(' ').any(|word| word == name) || is_taken(&name) {
        format!("{name}_game")
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("backstage-starter-{name}-{}.bs2d", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> =
            fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    fn commit() -> Engine {
        Engine::Commit("0123abc".into())
    }

    #[test]
    fn a_crate_is_named_after_its_folder() {
        for (folder, name) in [
            ("My Game.bs2d", "my_game"),
            ("star-ship 2.bs2d", "star_ship_2"),
            ("no_extension", "no_extension"),
            ("2048.bs2d", "game_2048"),
            ("test.bs2d", "test_game"),
            ("Match.bs2d", "match_game"),
            ("con.bs2d", "con_game"),
            ("serde.bs2d", "serde_game"),
            ("backstage-core.bs2d", "backstage_core_game"),
            ("ゲーム.bs2d", "game"),
            ("Größe.bs2d", "gr_e"),
        ] {
            assert_eq!(crate_name(&Path::new("/nowhere").join(folder)), name, "{folder}");
        }
    }

    #[test]
    fn the_manifest_names_the_engine() {
        let text = manifest("my_game", &commit());
        for name in ["backstage_core", "backstage_player"] {
            let line = format!(
                "\n{name} = {{ git = \"https://github.com/unFocus/Backstage2D\", rev = \"0123abc\" }}\n"
            );
            assert!(text.contains(&line), "{text}");
        }
        assert!(text.starts_with("[package]\nname = \"my_game\"\n"), "{text}");

        let odd = if cfg!(windows) { r"C:\my engine" } else { "/my \"engine\"" };
        let text = manifest("my_game", &Engine::Checkout(odd.into()));
        let path = if cfg!(windows) { "C:/my engine" } else { r#"/my \"engine\""# };
        assert!(
            text.contains(&format!("\nbackstage_core = {{ path = \"{path}/crates/backstage_core\" }}\n"))
        );
        assert_eq!(quoted("a\\b\n"), r#""a\\b\u000A""#);
    }

    #[test]
    fn code_is_added_once() {
        let dir = scratch("once");
        fs::write(dir.join("project.ron"), "the project").unwrap();
        add_code(&dir, &commit()).unwrap();
        let there =
            [".gitignore", "AGENTS.md", "CLAUDE.md", "Cargo.lock", "Cargo.toml", "project.ron", "src"];
        assert_eq!(files(&dir), there);
        assert_eq!(files(&dir.join("src")), ["game.rs", "main.rs"]);
        assert!(crate::game_build::has_code(&dir));
        fs::write(dir.join(GAME_FILE), "mine").unwrap();
        assert!(matches!(add_code(&dir, &commit()), Err(AddCodeError::InTheWay(_))));
        assert_eq!(fs::read_to_string(dir.join(GAME_FILE)).unwrap(), "mine");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn files_in_the_way_are_left_alone() {
        for name in CODE {
            let dir = scratch("in-the-way");
            fs::write(dir.join(name), "mine").unwrap();
            assert!(matches!(add_code(&dir, &commit()), Err(AddCodeError::InTheWay(_))), "{name}");
            assert_eq!(files(&dir), [name]);
            fs::remove_dir_all(dir).unwrap();
        }
        // These aren't code, and the user's may say more.
        let dir = scratch("own");
        for name in [".gitignore", "AGENTS.md"] {
            fs::write(dir.join(name), "mine").unwrap();
        }
        add_code(&dir, &commit()).unwrap();
        for name in [".gitignore", "AGENTS.md"] {
            assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), "mine");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failure_leaves_nothing_behind() {
        let dir = scratch("fails");
        let mut made = Vec::new();
        write_new(dir.join("Cargo.lock"), "", &mut made).unwrap();
        assert!(write_new(dir.join("Cargo.lock"), "", &mut made).is_err(), "never overwrites");
        assert_eq!(made.len(), 1, "so it isn't taken for one of ours");
        fs::remove_dir_all(&dir).unwrap();
        // A folder that's gone isn't made again: it would have no project.
        assert!(matches!(add_code(&dir, &commit()), Err(AddCodeError::Io { .. })));
        assert!(!dir.exists());
    }

    /// A manifest that appears after the check fails the last write.
    #[cfg(unix)]
    #[test]
    fn what_was_made_is_removed_when_a_later_file_fails() {
        let dir = scratch("partway");
        std::os::unix::fs::symlink("/nowhere", dir.join(MANIFEST)).unwrap();
        assert!(write_all(&dir, &commit()).is_err());
        assert_eq!(files(&dir), [MANIFEST]);
        fs::remove_dir_all(&dir).unwrap();
    }
}

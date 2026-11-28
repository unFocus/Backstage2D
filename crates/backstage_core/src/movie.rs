//! Published movies (`name.bs2m`): what the player plays, without the
//! editor. See `docs/adr/0007-movie-format.md`.
//!
//! ```text
//! 0..4    magic "BS2M"
//! 4..6    movie version, u16 little-endian
//! 6..8    reserved, zero
//! 8..12   payload length uncompressed, u32 little-endian
//! 12..    payload: zlib (deflate with an Adler-32 check)
//! ```
//!
//! The payload is one RON document in the project files' dialect: the
//! project's format version, settings, root, compositions, and assets.
//! Editor-only data is left out: `EditorPrefs`, the publish output path, and
//! every node's editor flags (hidden nodes still play). The publish title
//! stays: the player shows it.

use crate::graph::Graph;
use crate::id::{AssetId, ClockId, CompId};
use crate::input::Binding;
use crate::io::ron_options;
use crate::node::NodeFlags;
use crate::project::{
    Asset, ClockDef, Composition, EditorPrefs, FORMAT_VERSION, Project, ProjectSettings, PublishSettings,
    Scene,
};
use crate::validate::ValidationError;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// The file extension of published movies.
pub const MOVIE_EXTENSION: &str = "bs2m";
/// The movie version this build writes. It reads this one and older ones.
pub const MOVIE_VERSION: u16 = 1;

const MAGIC: &[u8; 4] = b"BS2M";
const HEADER_LEN: usize = 12;
/// Larger payloads are refused before inflating anything.
const MAX_PAYLOAD: u32 = 256 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum PublishError {
    #[error("invalid project:\n{}", list(.0))]
    Invalid(Vec<ValidationError>),
    #[error("serializing the movie: {0}")]
    Serialize(String),
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
}

#[derive(Debug, thiserror::Error)]
pub enum MovieError {
    #[error("not a Backstage2D movie")]
    NotAMovie,
    #[error("movie version {found} is newer than this build reads ({MOVIE_VERSION})")]
    UnsupportedVersion { found: u16 },
    #[error("corrupt movie: {0}")]
    Corrupt(String),
    #[error("the movie holds project format {found} (this build reads {FORMAT_VERSION})")]
    UnsupportedFormat { found: u32 },
    #[error("the movie's project can't be read: {0}")]
    Parse(String),
    #[error("the movie's project is invalid:\n{}", list(.0))]
    Invalid(Vec<ValidationError>),
}

fn list(errors: &[ValidationError]) -> String {
    errors.iter().map(|e| format!("  - {e}")).collect::<Vec<_>>().join("\n")
}

/// The payload, as written. Field order is the format.
#[derive(Serialize)]
struct MovieOut<'a> {
    format_version: u32,
    settings: &'a ProjectSettings,
    #[serde(skip_serializing_if = "str::is_empty")]
    title: &'a str,
    director: &'a Graph<Scene>,
    compositions: Vec<&'a Composition>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    assets: &'a BTreeMap<AssetId, Asset>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    clocks: &'a BTreeMap<ClockId, ClockDef>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    actions: &'a BTreeMap<String, Vec<Binding>>,
}

/// The payload, as read. `format_version` is checked first, on its own.
#[derive(Deserialize)]
struct MovieIn {
    settings: ProjectSettings,
    #[serde(default)]
    title: String,
    /// Format 2 on.
    #[serde(default)]
    director: Option<Graph<Scene>>,
    /// Format 1: a root composition instead of a director.
    #[serde(default)]
    root: Option<CompId>,
    compositions: Vec<Composition>,
    #[serde(default)]
    assets: BTreeMap<AssetId, Asset>,
    #[serde(default)]
    clocks: BTreeMap<ClockId, ClockDef>,
    #[serde(default)]
    actions: BTreeMap<String, Vec<Binding>>,
}

/// `project` as a movie plays it: no editor preferences, no publish output
/// path, and no node editor flags. Everything that affects playback, and
/// the title, is unchanged.
pub fn strip_for_publishing(project: &Project) -> Project {
    let mut stripped = project.clone();
    stripped.editor = EditorPrefs::default();
    stripped.publish.output = None;
    for comp in stripped.compositions.values_mut() {
        for node in comp.nodes.values_mut() {
            node.editor = NodeFlags::default();
        }
    }
    stripped
}

/// Publishes `project` as movie bytes. The project must be valid. The same
/// project always gives the same bytes.
pub fn publish(project: &Project) -> Result<Vec<u8>, PublishError> {
    project.validate().map_err(PublishError::Invalid)?;
    let project = strip_for_publishing(project);
    let payload = MovieOut {
        format_version: FORMAT_VERSION,
        settings: &project.settings,
        title: &project.publish.title,
        director: &project.director,
        compositions: project.compositions.values().collect(),
        assets: &project.assets,
        clocks: &project.clocks,
        actions: &project.actions,
    };
    let text = ron_options().to_string(&payload).map_err(|e| PublishError::Serialize(e.to_string()))?;
    wrap(MOVIE_VERSION, text.as_bytes()).map_err(PublishError::Serialize)
}

/// Publishes `project` to `path`, replacing any file there. Writes a
/// temporary sibling first and renames it, so a reader never sees half a
/// movie.
pub fn publish_to(project: &Project, path: &Path) -> Result<(), PublishError> {
    let bytes = publish(project)?;
    let io_err = |source| PublishError::Io { path: path.to_owned(), source };
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, bytes).map_err(io_err)?;
    std::fs::rename(&tmp, path).map_err(|source| {
        let _ = std::fs::remove_file(&tmp);
        io_err(source)
    })
}

/// Where File → Publish writes the movie of the project saved in
/// `project_dir` (`None` while untitled). An absolute `output` is used as
/// is. A relative one, or the default `<name>.bs2m`, sits in the folder that
/// holds the project folder. An untitled project has no default.
pub fn movie_path(project_dir: Option<&Path>, publish: &PublishSettings) -> Option<PathBuf> {
    if let Some(output) = publish.output.as_deref().filter(|o| o.is_absolute()) {
        return Some(output.to_owned());
    }
    let dir = project_dir?;
    let parent = dir.parent().unwrap_or(Path::new(""));
    Some(match &publish.output {
        Some(output) => parent.join(output),
        None => parent.join(default_movie_name(dir)?),
    })
}

/// `<name>.bs2m` for the project folder `name.bs2d`.
pub fn default_movie_name(project_dir: &Path) -> Option<String> {
    let stem = project_dir.file_stem()?.to_string_lossy();
    Some(format!("{stem}.{MOVIE_EXTENSION}"))
}

/// The container around `payload`.
fn wrap(version: u16, payload: &[u8]) -> Result<Vec<u8>, String> {
    let len = u32::try_from(payload.len()).ok().filter(|&len| len <= MAX_PAYLOAD).ok_or_else(|| {
        format!("the project is too large ({} bytes, at most {MAX_PAYLOAD})", payload.len())
    })?;
    let mut out = Vec::with_capacity(HEADER_LEN + payload.len() / 4);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&len.to_le_bytes());
    let mut encoder = flate2::write::ZlibEncoder::new(out, Compression::best());
    encoder.write_all(payload).map_err(|e| e.to_string())?;
    encoder.finish().map_err(|e| e.to_string())
}

/// The payload text of a movie, after checking the container.
pub(crate) fn payload_text(bytes: &[u8]) -> Result<String, MovieError> {
    let header: &[u8; HEADER_LEN] =
        bytes.get(..HEADER_LEN).and_then(|h| h.try_into().ok()).ok_or(MovieError::NotAMovie)?;
    if &header[0..4] != MAGIC {
        return Err(MovieError::NotAMovie);
    }
    let version = u16::from_le_bytes([header[4], header[5]]);
    if version == 0 || version > MOVIE_VERSION {
        return Err(MovieError::UnsupportedVersion { found: version });
    }
    if header[6..8] != [0, 0] {
        return Err(MovieError::Corrupt("reserved header bytes are set".into()));
    }
    let len = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
    if len > MAX_PAYLOAD {
        return Err(MovieError::Corrupt(format!("payload of {len} bytes is over the {MAX_PAYLOAD} limit")));
    }
    // Read one byte past the declared length, to notice a longer payload
    // without inflating all of it.
    let mut decoder = flate2::bufread::ZlibDecoder::new(&bytes[HEADER_LEN..]);
    let mut payload = Vec::with_capacity(len as usize);
    (&mut decoder)
        .take(u64::from(len) + 1)
        .read_to_end(&mut payload)
        .map_err(|e| MovieError::Corrupt(format!("payload: {e}")))?;
    if payload.len() != len as usize {
        return Err(MovieError::Corrupt(format!(
            "payload is {}{} bytes, the header says {len}",
            payload.len(),
            if payload.len() > len as usize { "+" } else { "" }
        )));
    }
    if !decoder.into_inner().is_empty() {
        return Err(MovieError::Corrupt("bytes after the payload".into()));
    }
    String::from_utf8(payload).map_err(|e| MovieError::Corrupt(format!("payload: {e}")))
}

/// Reads and validates a movie made by [`publish`] (or by an older build).
pub fn read_movie(bytes: &[u8]) -> Result<Project, MovieError> {
    let text = payload_text(bytes)?;
    // Check the project format before the full parse, so a newer one gets a
    // clear error instead of a confusing parse failure.
    #[derive(Deserialize)]
    struct VersionOnly {
        format_version: u32,
    }
    let parse_err = |e: ron::error::SpannedError| MovieError::Parse(e.to_string());
    let version: VersionOnly = ron_options().from_str(&text).map_err(parse_err)?;
    // Movies published before the director (format 1) still play.
    if !(1..=FORMAT_VERSION).contains(&version.format_version) {
        return Err(MovieError::UnsupportedFormat { found: version.format_version });
    }
    let data: MovieIn = ron_options().from_str(&text).map_err(parse_err)?;
    let mut compositions = BTreeMap::new();
    for comp in data.compositions {
        let id = comp.id;
        if compositions.insert(id, comp).is_some() {
            return Err(MovieError::Parse(format!("composition {id} appears twice")));
        }
    }
    let director = match (version.format_version, data.director, data.root) {
        (1, _, Some(root)) => Project::director_for(root, &compositions),
        (2.., Some(director), _) => director,
        (found, ..) => return Err(MovieError::Parse(format!("format {found}: no director or root"))),
    };
    let project = Project {
        settings: data.settings,
        editor: EditorPrefs::default(),
        publish: PublishSettings { title: data.title, output: None },
        director,
        compositions,
        assets: data.assets,
        clocks: data.clocks,
        actions: data.actions,
    };
    project.validate().map_err(MovieError::Invalid)?;
    Ok(project)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample::{self, ids::*};
    use crate::test_util::{pick, seed};
    use crate::{Time, World, evaluate};
    use proptest::prelude::*;
    use std::path::PathBuf;

    /// The sample with editor-only data set: prefs, and flags on a top-level
    /// node and on a node inside another composition.
    fn flagged() -> Project {
        let mut project = sample::bounce();
        project.editor.spatial_snap = true;
        project.editor.spatial_grid = 25.0;
        project.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&GROUND).unwrap().editor =
            NodeFlags { hidden: true, locked: true, outline: true };
        let ball = project.compositions.get_mut(&BALL).unwrap();
        let root = ball.root;
        ball.nodes.get_mut(&root).unwrap().editor.hidden = true;
        project
    }

    fn movie_error(bytes: &[u8]) -> MovieError {
        read_movie(bytes).expect_err("should be refused")
    }

    /// A container with a hand-made payload.
    fn wrapped(payload: &str) -> Vec<u8> {
        wrap(MOVIE_VERSION, payload.as_bytes()).unwrap()
    }

    fn payload_of(data: &MovieOut) -> String {
        ron_options().to_string(data).unwrap()
    }

    #[test]
    fn a_movie_reads_back_as_the_stripped_project() {
        let project = sample::bounce();
        assert_eq!(read_movie(&publish(&project).unwrap()).unwrap(), strip_for_publishing(&project));
        // The sample has no editor-only data, so stripping changes nothing.
        assert_eq!(strip_for_publishing(&project), project);
        // Clocks play, so they travel.
        let clocked = crate::test_util::clocked_sample();
        assert_eq!(read_movie(&publish(&clocked).unwrap()).unwrap(), clocked);
    }

    #[test]
    fn publishing_drops_editor_prefs_and_node_flags() {
        let project = flagged();
        let read = read_movie(&publish(&project).unwrap()).unwrap();
        assert_eq!(read, strip_for_publishing(&project));
        assert_eq!(read.editor, EditorPrefs::default());
        assert!(
            read.compositions
                .values()
                .flat_map(|c| c.nodes.values())
                .all(|n| n.editor == NodeFlags::default())
        );
        // Everything else is the sample, editor-hidden ground included.
        assert_eq!(read, sample::bounce());
    }

    #[test]
    fn publishing_keeps_the_title_and_drops_the_output_path() {
        let mut project = sample::bounce();
        project.publish = PublishSettings { title: "Bounce!".into(), output: Some("/tmp/x.bs2m".into()) };
        let read = read_movie(&publish(&project).unwrap()).unwrap();
        assert_eq!(read.publish, PublishSettings { title: "Bounce!".into(), output: None });
        assert_eq!(read, strip_for_publishing(&project));
    }

    #[test]
    fn movie_paths() {
        let publish =
            |output: Option<&str>| PublishSettings { title: String::new(), output: output.map(Into::into) };
        let dir = Path::new("/work/films/bounce.bs2d");
        assert_eq!(movie_path(Some(dir), &publish(None)), Some("/work/films/bounce.bs2m".into()));
        assert_eq!(
            movie_path(Some(dir), &publish(Some("out/b.bs2m"))),
            Some("/work/films/out/b.bs2m".into())
        );
        assert_eq!(movie_path(Some(dir), &publish(Some("/srv/b.bs2m"))), Some("/srv/b.bs2m".into()));
        assert_eq!(movie_path(None, &publish(None)), None, "untitled");
        assert_eq!(movie_path(None, &publish(Some("b.bs2m"))), None, "untitled, relative");
        assert_eq!(movie_path(None, &publish(Some("/srv/b.bs2m"))), Some("/srv/b.bs2m".into()));
    }

    #[test]
    fn publish_to_writes_a_readable_movie_and_replaces_the_old_one() {
        let dir = crate::test_util::tempdir("publish_to");
        let path = dir.join("bounce.bs2m");
        std::fs::write(&path, b"old").unwrap();
        publish_to(&sample::bounce(), &path).unwrap();
        assert_eq!(read_movie(&std::fs::read(&path).unwrap()).unwrap(), sample::bounce());
        let names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, ["bounce.bs2m"], "no temporary file left behind");
        let missing = dir.join("no/such/dir/x.bs2m");
        assert!(matches!(publish_to(&sample::bounce(), &missing), Err(PublishError::Io { .. })));
    }

    #[test]
    fn a_movie_plays_like_the_project() {
        let project = flagged();
        let movie = read_movie(&publish(&project).unwrap()).unwrap();
        let state = World::default();
        for ms in [0u32, 250, 1000, 3900, 60_000] {
            let at = Time::from_secs_f64(f64::from(ms) / 1000.0);
            let (want, got) = (evaluate(&project, &state, at), evaluate(&movie, &state, at));
            assert!(!want.items.is_empty());
            assert_eq!(got, want, "at {at}");
        }
    }

    #[test]
    fn publishing_is_deterministic() {
        assert_eq!(publish(&sample::bounce()).unwrap(), publish(&sample::bounce()).unwrap());
    }

    #[test]
    fn invalid_projects_are_not_published() {
        let mut project = sample::bounce();
        project.director = Project::director_for(CompId::from_raw(1), &project.compositions);
        assert!(matches!(publish(&project), Err(PublishError::Invalid(_))));
    }

    #[test]
    fn not_a_movie() {
        for bytes in [&b""[..], b"BS2M", b"BS2M\x01\x00\x00\x00\x00\x00\x00", b"PK\x03\x04 zip file...."] {
            assert!(matches!(movie_error(bytes), MovieError::NotAMovie), "{bytes:?}");
        }
    }

    #[test]
    fn newer_or_zero_versions_are_refused() {
        let mut bytes = publish(&sample::bounce()).unwrap();
        bytes[4..6].copy_from_slice(&(MOVIE_VERSION + 1).to_le_bytes());
        let e = movie_error(&bytes);
        assert!(matches!(e, MovieError::UnsupportedVersion { found } if found == MOVIE_VERSION + 1));
        assert!(e.to_string().contains("newer than this build reads"), "{e}");
        bytes[4..6].copy_from_slice(&0u16.to_le_bytes());
        assert!(matches!(movie_error(&bytes), MovieError::UnsupportedVersion { found: 0 }));
    }

    #[test]
    fn reserved_bytes_must_be_zero() {
        let mut bytes = publish(&sample::bounce()).unwrap();
        bytes[7] = 1;
        assert!(matches!(movie_error(&bytes), MovieError::Corrupt(m) if m.contains("reserved")));
    }

    #[test]
    fn oversized_payloads_are_refused_before_inflating() {
        let mut bytes = publish(&sample::bounce()).unwrap();
        bytes[8..12].copy_from_slice(&(MAX_PAYLOAD + 1).to_le_bytes());
        assert!(matches!(movie_error(&bytes), MovieError::Corrupt(m) if m.contains("limit")));
    }

    #[test]
    fn the_payload_must_have_the_declared_length() {
        let bytes = publish(&sample::bounce()).unwrap();
        let len = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        for declared in [len - 1, len + 1] {
            let mut bytes = bytes.clone();
            bytes[8..12].copy_from_slice(&declared.to_le_bytes());
            assert!(matches!(movie_error(&bytes), MovieError::Corrupt(m) if m.contains("the header says")));
        }
    }

    #[test]
    fn truncated_flipped_or_padded_movies_are_corrupt() {
        let bytes = publish(&sample::bounce()).unwrap();
        let truncated = &bytes[..bytes.len() - 10];
        assert!(matches!(movie_error(truncated), MovieError::Corrupt(_)));
        // The Adler-32 checksum at the end of the zlib stream.
        let mut flipped = bytes.clone();
        *flipped.last_mut().unwrap() ^= 0xff;
        assert!(matches!(movie_error(&flipped), MovieError::Corrupt(_)));
        let mut padded = bytes.clone();
        padded.push(0);
        assert!(matches!(movie_error(&padded), MovieError::Corrupt(m) if m.contains("after the payload")));
    }

    #[test]
    fn another_project_format_is_refused() {
        let project = sample::bounce();
        let data = MovieOut {
            format_version: FORMAT_VERSION + 1,
            settings: &project.settings,
            title: "",
            director: &project.director,
            compositions: project.compositions.values().collect(),
            assets: &project.assets,
            clocks: &project.clocks,
            actions: &project.actions,
        };
        let e = movie_error(&wrapped(&payload_of(&data)));
        assert!(matches!(e, MovieError::UnsupportedFormat { found } if found == FORMAT_VERSION + 1), "{e}");
    }

    #[test]
    fn a_composition_twice_is_refused() {
        let project = sample::bounce();
        let ball = &project.compositions[&BALL];
        let mut compositions: Vec<_> = project.compositions.values().collect();
        compositions.push(ball);
        let data = MovieOut {
            format_version: FORMAT_VERSION,
            settings: &project.settings,
            title: "",
            director: &project.director,
            compositions,
            assets: &project.assets,
            clocks: &project.clocks,
            actions: &project.actions,
        };
        assert!(
            matches!(movie_error(&wrapped(&payload_of(&data))), MovieError::Parse(m) if m.contains("twice"))
        );
    }

    #[test]
    fn unreadable_or_invalid_payloads_are_refused() {
        assert!(matches!(movie_error(&wrapped("(format_version: 1, nonsense")), MovieError::Parse(_)));
        let project = sample::bounce();
        let data = MovieOut {
            format_version: FORMAT_VERSION,
            settings: &project.settings,
            title: "",
            director: &Project::director_for(CompId::from_raw(1), &project.compositions),
            compositions: project.compositions.values().collect(),
            assets: &project.assets,
            clocks: &project.clocks,
            actions: &project.actions,
        };
        assert!(matches!(movie_error(&wrapped(&payload_of(&data))), MovieError::Invalid(_)));
    }

    /// The format snapshot: the header and the payload text of the sample.
    #[test]
    fn movie_format_snapshot() {
        let bytes = publish(&sample::bounce()).unwrap();
        let header: Vec<String> = bytes[..HEADER_LEN].iter().map(|b| format!("{b:02x}")).collect();
        let snapshot = format!("header: {}\npayload:\n{}", header.join(" "), payload_text(&bytes).unwrap());
        insta::assert_snapshot!(snapshot);
    }

    fn checked_in_movie() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/bounce.bs2m")
    }

    /// `samples/bounce.bs2m` is the compatibility fixture: every build must
    /// read it. It's compared by payload, not bytes, so a compression library
    /// upgrade doesn't fail it. Rewrite it with
    /// `BACKSTAGE_BLESS=1 cargo test -p backstage_core sample_matches`.
    #[test]
    fn format_1_movies_still_play() {
        // samples/compat/bounce-v1.bs2m: the sample published before the
        // director. Its root becomes the director's only scene.
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/compat/bounce-v1.bs2m");
        let old = read_movie(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(old, sample::bounce());
    }

    #[test]
    fn sample_matches_checked_in_movie() {
        let fresh = publish(&sample::bounce()).unwrap();
        if std::env::var("BACKSTAGE_BLESS").is_ok_and(|v| v == "1") {
            std::fs::write(checked_in_movie(), &fresh).unwrap();
            return;
        }
        let checked_in = std::fs::read(checked_in_movie()).expect("samples/bounce.bs2m (bless to create)");
        assert_eq!(read_movie(&checked_in).unwrap(), sample::bounce());
        let (want, got) = (payload_text(&checked_in).unwrap(), payload_text(&fresh).unwrap());
        assert!(
            want == got,
            "payload differs (bless to update):\n--- checked in\n{want}\n--- published\n{got}"
        );
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(32))]

        /// Whatever editing leads to, it publishes and reads back.
        #[test]
        fn edited_projects_round_trip(seeds in proptest::collection::vec(seed(), 1..30)) {
            let mut project = sample::bounce();
            for seed in seeds {
                let _ = pick(&project, &seed).apply(&mut project);
            }
            let movie = publish(&project).unwrap();
            prop_assert_eq!(read_movie(&movie).unwrap(), strip_for_publishing(&project));
        }
    }
}

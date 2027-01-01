//! Published movies (`name.bs2m`): what the player plays, without the
//! editor. See `docs/adr/0007-movie-format.md`.
//!
//! ```text
//! 0..4    magic "BS2M"
//! 4..6    movie version, u16 little-endian
//! 6..8    reserved, zero
//! 8..12   payload length uncompressed, u32 little-endian
//! 12..16  payload length compressed, u32 little-endian (version 2 on)
//! 16..    payload: zlib (deflate with an Adler-32 check)
//! then    the asset files (version 2 on): u32 count, then for each, in id
//!         order, its raw id (u64), length (u32), and bytes, stored as is
//! ```
//!
//! Integers are little-endian. Version 1 had no compressed length and no
//! asset files: the payload ran to the end of the file. Such movies still
//! play, with no files.
//!
//! The payload is one RON document in the project files' dialect: the
//! project's format version, settings, director, compositions, and assets
//! (their declarations; the files follow the payload).
//! Editor-only data is left out: `EditorPrefs`, the publish output path,
//! every node's editor flags (hidden nodes still play), and source assets
//! (`AssetKind::Svg`) with the compositions' links to them. The publish title
//! stays: the player shows it.

use crate::assets::AssetFiles;
use crate::graph::Graph;
use crate::id::{AssetId, ClockId, CompId, MaterialId, SoundId};
use crate::input::Binding;
use crate::io::ron_options;
use crate::lighting::Material;
use crate::node::NodeFlags;
use crate::project::{
    Asset, ClockDef, Composition, FORMAT_VERSION, Project, ProjectSettings, PublishSettings, Scene,
};
use crate::sound::Sound;
use crate::validate::ValidationError;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// The file extension of published movies.
pub const MOVIE_EXTENSION: &str = "bs2m";
/// The movie of a published game with code of its own, in the folder of its
/// program.
pub const GAME_MOVIE: &str = "game.bs2m";
/// The movie version this build writes. It reads this one and older ones.
pub const MOVIE_VERSION: u16 = 2;

const MAGIC: &[u8; 4] = b"BS2M";
/// Version 1's header: no compressed length.
const HEADER_LEN_V1: usize = 12;
const HEADER_LEN: usize = 16;
/// Larger payloads are refused before inflating anything.
const MAX_PAYLOAD: u32 = 256 * 1024 * 1024;
/// Deflate shrinks nothing further than this (258 bytes in 2 bits).
const MAX_INFLATION: usize = 1032;

#[derive(Debug, thiserror::Error)]
pub enum PublishError {
    #[error("invalid project:\n{}", list(.0))]
    Invalid(Vec<ValidationError>),
    #[error("serializing the movie: {0}")]
    Serialize(String),
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
    #[error("asset {asset} ({path}) has no file to publish")]
    MissingAsset { asset: AssetId, path: PathBuf },
}

/// What a movie holds: the project as it plays, and its asset files.
#[derive(Debug, Clone, PartialEq)]
pub struct Movie {
    pub project: Project,
    pub files: AssetFiles,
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
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    sounds: &'a BTreeMap<SoundId, Sound>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    materials: &'a BTreeMap<MaterialId, Material>,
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
    #[serde(default)]
    sounds: BTreeMap<SoundId, Sound>,
    #[serde(default)]
    materials: BTreeMap<MaterialId, Material>,
}

/// `project` as a movie plays it: no publish output path, no node editor
/// flags, and no source assets. (Editor prefs aren't in a `Project`.) Everything that affects playback, and
/// the title, is unchanged.
pub fn strip_for_publishing(project: &Project) -> Project {
    let mut stripped = project.clone();
    stripped.publish.output = None;
    // Source files stay with the project.
    stripped.assets.retain(|_, asset| asset.kind.ships());
    for comp in stripped.compositions.values_mut() {
        comp.source = None;
        for node in comp.nodes.values_mut() {
            node.editor = NodeFlags::default();
        }
    }
    stripped
}

/// Publishes `project` as movie bytes, with the file of each asset it
/// declares (other files are left out). The project must be valid. The same
/// project and files always give the same bytes.
pub fn publish(project: &Project, files: &AssetFiles) -> Result<Vec<u8>, PublishError> {
    project.validate().map_err(PublishError::Invalid)?;
    let assets = project
        .assets
        .iter()
        .filter(|(_, asset)| asset.kind.ships())
        .map(|(&id, asset)| {
            files
                .get(id)
                .map(|bytes| (id, bytes))
                .ok_or_else(|| PublishError::MissingAsset { asset: id, path: asset.path.clone() })
        })
        .collect::<Result<Vec<_>, _>>()?;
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
        sounds: &project.sounds,
        materials: &project.materials,
    };
    let text = ron_options().to_string(&payload).map_err(|e| PublishError::Serialize(e.to_string()))?;
    wrap(text.as_bytes(), &assets).map_err(PublishError::Serialize)
}

/// Publishes `project` to `path`, replacing any file there. Writes a
/// temporary sibling first and renames it, so a reader never sees half a
/// movie.
pub fn publish_to(project: &Project, files: &AssetFiles, path: &Path) -> Result<(), PublishError> {
    let bytes = publish(project, files)?;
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

/// The container around `payload`, followed by the asset files (in id
/// order).
fn wrap(payload: &[u8], assets: &[(AssetId, &[u8])]) -> Result<Vec<u8>, String> {
    let len = u32::try_from(payload.len()).ok().filter(|&len| len <= MAX_PAYLOAD).ok_or_else(|| {
        format!("the project is too large ({} bytes, at most {MAX_PAYLOAD})", payload.len())
    })?;
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(payload).map_err(|e| e.to_string())?;
    let compressed = encoder.finish().map_err(|e| e.to_string())?;
    let compressed_len =
        u32::try_from(compressed.len()).map_err(|_| "the compressed project is too large")?;
    let count = u32::try_from(assets.len()).map_err(|_| "too many assets")?;

    let asset_bytes: usize = assets.iter().map(|(_, bytes)| 12 + bytes.len()).sum();
    let mut out = Vec::with_capacity(HEADER_LEN + compressed.len() + 4 + asset_bytes);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&MOVIE_VERSION.to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&compressed_len.to_le_bytes());
    out.extend_from_slice(&compressed);
    out.extend_from_slice(&count.to_le_bytes());
    for &(id, bytes) in assets {
        let len = u32::try_from(bytes.len()).map_err(|_| format!("asset {id} is over 4 GiB"))?;
        out.extend_from_slice(&id.raw().to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(bytes);
    }
    Ok(out)
}

/// The payload text of a movie, after checking the container.
#[cfg(test)]
pub(crate) fn payload_text(bytes: &[u8]) -> Result<String, MovieError> {
    open(bytes).map(|(text, _)| text)
}

/// Checks the container and inflates the payload. Returns its text and the
/// asset files (`None` for version 1, which has none).
fn open(bytes: &[u8]) -> Result<(String, Option<AssetFiles>), MovieError> {
    let header: &[u8; HEADER_LEN_V1] =
        bytes.get(..HEADER_LEN_V1).and_then(|h| h.try_into().ok()).ok_or(MovieError::NotAMovie)?;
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
    let (compressed, assets) = if version == 1 {
        (&bytes[HEADER_LEN_V1..], None)
    } else {
        let mut rest = &bytes[HEADER_LEN_V1..];
        let compressed_len = take_u32(&mut rest, "the header")?;
        let compressed = take(&mut rest, compressed_len as usize, "the payload")?;
        (compressed, Some(rest))
    };
    // Read one byte past the declared length, to notice a longer payload
    // without inflating all of it.
    let mut decoder = flate2::bufread::ZlibDecoder::new(compressed);
    let mut payload = Vec::with_capacity(payload_capacity(len, compressed.len()));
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
    let text = String::from_utf8(payload).map_err(|e| MovieError::Corrupt(format!("payload: {e}")))?;
    Ok((text, assets.map(read_assets).transpose()?))
}

/// How much to reserve for a payload the header says is `len` bytes: no more
/// than its compressed bytes could hold, so a tiny file with a false length
/// can't take 256 MiB.
fn payload_capacity(len: u32, compressed: usize) -> usize {
    (len as usize).min(compressed.saturating_mul(MAX_INFLATION))
}

/// The asset section. Every length is checked against the bytes that
/// remain before anything is copied, so a bad count or length can't make
/// the reader allocate more than the movie holds.
fn read_assets(mut rest: &[u8]) -> Result<AssetFiles, MovieError> {
    let count = take_u32(&mut rest, "the asset count")?;
    let mut files = AssetFiles::new();
    let mut last = None;
    for _ in 0..count {
        let id = u64::from_le_bytes(take(&mut rest, 8, "an asset id")?.try_into().unwrap());
        let len = take_u32(&mut rest, "an asset length")?;
        let bytes = take(&mut rest, len as usize, "an asset file")?;
        if last.is_some_and(|last| last >= id) {
            return Err(MovieError::Corrupt("asset files out of order or repeated".into()));
        }
        last = Some(id);
        files.insert(AssetId::from_raw(id), bytes);
    }
    if !rest.is_empty() {
        return Err(MovieError::Corrupt("bytes after the asset files".into()));
    }
    Ok(files)
}

fn take<'a>(rest: &mut &'a [u8], len: usize, what: &str) -> Result<&'a [u8], MovieError> {
    if rest.len() < len {
        return Err(MovieError::Corrupt(format!("{what} is cut short")));
    }
    let (head, tail) = rest.split_at(len);
    *rest = tail;
    Ok(head)
}

fn take_u32(rest: &mut &[u8], what: &str) -> Result<u32, MovieError> {
    Ok(u32::from_le_bytes(take(rest, 4, what)?.try_into().unwrap()))
}

/// Reads and validates a movie made by [`publish`] (or by an older build).
/// Each asset the project declares has its file (version 1 movies carry
/// none).
pub fn read_movie(bytes: &[u8]) -> Result<Movie, MovieError> {
    let (text, files) = open(bytes)?;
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
        publish: PublishSettings { title: data.title, output: None },
        director,
        compositions,
        assets: data.assets,
        clocks: data.clocks,
        actions: data.actions,
        sounds: data.sounds,
        materials: data.materials,
    };
    project.validate().map_err(MovieError::Invalid)?;
    let Some(files) = files else {
        return Ok(Movie { project, files: AssetFiles::new() });
    };
    if let Some(id) = project.assets.keys().find(|&&id| !files.contains(id)) {
        return Err(MovieError::Corrupt(format!("asset {id} has no file")));
    }
    if let Some((id, _)) = files.iter().find(|(id, _)| !project.assets.contains_key(id)) {
        return Err(MovieError::Corrupt(format!("a file for asset {id}, which the project doesn't declare")));
    }
    Ok(Movie { project, files })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample::{self, ids::*};
    use crate::{Time, World, evaluate};
    use std::path::PathBuf;

    /// The sample with editor-only data set: flags on a top-level node and
    /// on a node inside another composition.
    fn flagged() -> Project {
        let mut project = sample::bounce();
        project.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&GROUND).unwrap().editor =
            NodeFlags { hidden: true, locked: true, outline: true };
        let ball = project.compositions.get_mut(&BALL).unwrap();
        let root = ball.root;
        ball.nodes.get_mut(&root).unwrap().editor.hidden = true;
        project
    }

    fn none() -> AssetFiles {
        AssetFiles::new()
    }

    fn movie_error(bytes: &[u8]) -> MovieError {
        read_movie(bytes).expect_err("should be refused")
    }

    /// A container with a hand-made payload.
    fn wrapped(payload: &str) -> Vec<u8> {
        wrap(payload.as_bytes(), &[]).unwrap()
    }

    fn payload_of(data: &MovieOut) -> String {
        ron_options().to_string(data).unwrap()
    }

    #[test]
    fn a_movie_reads_back_as_the_stripped_project() {
        let project = sample::bounce();
        assert_eq!(
            read_movie(&publish(&project, &none()).unwrap()).unwrap().project,
            strip_for_publishing(&project)
        );
        // The sample has no editor-only data, so stripping changes nothing.
        assert_eq!(strip_for_publishing(&project), project);
        // Clocks play, so they travel.
        let clocked = crate::test_util::clocked_sample();
        assert_eq!(read_movie(&publish(&clocked, &none()).unwrap()).unwrap().project, clocked);
    }

    #[test]
    fn publishing_drops_node_flags() {
        let project = flagged();
        let read = read_movie(&publish(&project, &none()).unwrap()).unwrap().project;
        assert_eq!(read, strip_for_publishing(&project));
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
        let read = read_movie(&publish(&project, &none()).unwrap()).unwrap().project;
        assert_eq!(read.publish, PublishSettings { title: "Bounce!".into(), output: None });
        assert_eq!(read, strip_for_publishing(&project));
    }

    #[test]
    fn movie_paths() {
        let publish =
            |output: Option<&str>| PublishSettings { title: String::new(), output: output.map(Into::into) };
        // A rooted path without a drive isn't absolute on Windows.
        let abs = if cfg!(windows) { r"C:\srv\b.bs2m" } else { "/srv/b.bs2m" };
        let dir = Path::new("/work/films/bounce.bs2d");
        assert_eq!(movie_path(Some(dir), &publish(None)), Some("/work/films/bounce.bs2m".into()));
        assert_eq!(
            movie_path(Some(dir), &publish(Some("out/b.bs2m"))),
            Some("/work/films/out/b.bs2m".into())
        );
        assert_eq!(movie_path(Some(dir), &publish(Some(abs))), Some(abs.into()));
        assert_eq!(movie_path(None, &publish(None)), None, "untitled");
        assert_eq!(movie_path(None, &publish(Some("b.bs2m"))), None, "untitled, relative");
        assert_eq!(movie_path(None, &publish(Some(abs))), Some(abs.into()));
    }

    #[test]
    fn publish_to_writes_a_readable_movie_and_replaces_the_old_one() {
        let dir = crate::test_util::tempdir("publish_to");
        let path = dir.join("bounce.bs2m");
        std::fs::write(&path, b"old").unwrap();
        publish_to(&sample::bounce(), &none(), &path).unwrap();
        assert_eq!(read_movie(&std::fs::read(&path).unwrap()).unwrap().project, sample::bounce());
        let names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, ["bounce.bs2m"], "no temporary file left behind");
        let missing = dir.join("no/such/dir/x.bs2m");
        assert!(matches!(publish_to(&sample::bounce(), &none(), &missing), Err(PublishError::Io { .. })));
    }

    #[test]
    fn a_movie_plays_like_the_project() {
        let project = flagged();
        let movie = read_movie(&publish(&project, &none()).unwrap()).unwrap().project;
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
        assert_eq!(
            publish(&sample::bounce(), &none()).unwrap(),
            publish(&sample::bounce(), &none()).unwrap()
        );
    }

    #[test]
    fn invalid_projects_are_not_published() {
        let mut project = sample::bounce();
        project.director = Project::director_for(CompId::from_raw(1), &project.compositions);
        assert!(matches!(publish(&project, &none()), Err(PublishError::Invalid(_))));
    }

    #[test]
    fn not_a_movie() {
        for bytes in [&b""[..], b"BS2M", b"BS2M\x01\x00\x00\x00\x00\x00\x00", b"PK\x03\x04 zip file...."] {
            assert!(matches!(movie_error(bytes), MovieError::NotAMovie), "{bytes:?}");
        }
    }

    #[test]
    fn newer_or_zero_versions_are_refused() {
        let mut bytes = publish(&sample::bounce(), &none()).unwrap();
        bytes[4..6].copy_from_slice(&(MOVIE_VERSION + 1).to_le_bytes());
        let e = movie_error(&bytes);
        assert!(matches!(e, MovieError::UnsupportedVersion { found } if found == MOVIE_VERSION + 1));
        assert!(e.to_string().contains("newer than this build reads"), "{e}");
        bytes[4..6].copy_from_slice(&0u16.to_le_bytes());
        assert!(matches!(movie_error(&bytes), MovieError::UnsupportedVersion { found: 0 }));
    }

    #[test]
    fn reserved_bytes_must_be_zero() {
        let mut bytes = publish(&sample::bounce(), &none()).unwrap();
        bytes[7] = 1;
        assert!(matches!(movie_error(&bytes), MovieError::Corrupt(m) if m.contains("reserved")));
    }

    #[test]
    fn oversized_payloads_are_refused_before_inflating() {
        let mut bytes = publish(&sample::bounce(), &none()).unwrap();
        bytes[8..12].copy_from_slice(&(MAX_PAYLOAD + 1).to_le_bytes());
        assert!(matches!(movie_error(&bytes), MovieError::Corrupt(m) if m.contains("limit")));
    }

    #[test]
    fn a_false_length_reserves_only_what_the_file_could_hold() {
        assert_eq!(payload_capacity(MAX_PAYLOAD, 0), 0);
        assert_eq!(payload_capacity(MAX_PAYLOAD, 10), 10 * MAX_INFLATION);
        assert_eq!(payload_capacity(5_000, 1_000), 5_000, "a true length is reserved whole");
        // Nothing real is under-reserved: zeros are what deflates furthest.
        let zeros = vec![0; 1 << 20];
        let movie = wrap(&zeros, &[]).unwrap();
        let compressed = movie.len() - HEADER_LEN - 4;
        assert_eq!(payload_capacity(zeros.len() as u32, compressed), zeros.len());
    }

    #[test]
    fn the_payload_must_have_the_declared_length() {
        let bytes = publish(&sample::bounce(), &none()).unwrap();
        let len = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        for declared in [len - 1, len + 1] {
            let mut bytes = bytes.clone();
            bytes[8..12].copy_from_slice(&declared.to_le_bytes());
            assert!(matches!(movie_error(&bytes), MovieError::Corrupt(m) if m.contains("the header says")));
        }
    }

    #[test]
    fn truncated_flipped_or_padded_movies_are_corrupt() {
        let bytes = publish(&sample::bounce(), &none()).unwrap();
        let truncated = &bytes[..bytes.len() - 10];
        assert!(matches!(movie_error(truncated), MovieError::Corrupt(m) if m.contains("cut short")));
        // The Adler-32 checksum at the end of the zlib stream, just before
        // the (empty) asset section.
        let mut flipped = bytes.clone();
        let checksum = bytes.len() - 4 - 1;
        flipped[checksum] ^= 0xff;
        assert!(matches!(movie_error(&flipped), MovieError::Corrupt(m) if m.contains("payload")));
        let mut padded = bytes.clone();
        padded.push(0);
        assert!(
            matches!(movie_error(&padded), MovieError::Corrupt(m) if m.contains("after the asset files"))
        );
    }

    /// The sample with a font declared, and its bytes.
    fn with_assets() -> (Project, AssetFiles) {
        let mut project = sample::bounce();
        let mut files = AssetFiles::new();
        for (raw, path, bytes) in [(9u64, "assets/b.ttf", &b"second"[..]), (3, "assets/a.ttf", b"first file")]
        {
            let id = AssetId::from_raw(raw);
            let asset = Asset { name: path.into(), path: path.into(), kind: crate::AssetKind::Font };
            project.assets.insert(id, asset);
            files.insert(id, bytes);
        }
        (project, files)
    }

    #[test]
    fn source_files_stay_with_the_project() {
        let (mut project, mut files) = with_assets();
        let svg = AssetId::from_raw(20);
        let asset =
            Asset { name: "art.svg".into(), path: "sources/art.svg".into(), kind: crate::AssetKind::Svg };
        project.assets.insert(svg, asset);
        project.compositions.get_mut(&sample::ids::BALL).unwrap().source = Some(svg);
        project.validate().unwrap();
        // Publishing doesn't need the source's bytes, and leaves them out
        // if it has them.
        let without = read_movie(&publish(&project, &files).unwrap()).unwrap();
        files.insert(svg, &b"<svg/>"[..]);
        let with = read_movie(&publish(&project, &files).unwrap()).unwrap();
        assert_eq!(with, without);
        assert!(!with.project.assets.contains_key(&svg));
        assert_eq!(with.files.len(), 2);
        assert!(with.project.compositions.values().all(|c| c.source.is_none()));
        assert_eq!(with.project, strip_for_publishing(&project));
    }

    #[test]
    fn asset_files_travel_in_the_movie() {
        let (project, mut files) = with_assets();
        let movie = read_movie(&publish(&project, &files).unwrap()).unwrap();
        assert_eq!(movie, Movie { project: project.clone(), files: files.clone() });
        // Files of undeclared assets are left out.
        files.insert(AssetId::from_raw(5), &b"stray"[..]);
        let movie = read_movie(&publish(&project, &files).unwrap()).unwrap();
        assert!(!movie.files.contains(AssetId::from_raw(5)));
        assert_eq!(movie.files.len(), 2);
    }

    #[test]
    fn publishing_needs_every_declared_file() {
        let (project, mut files) = with_assets();
        files.remove(AssetId::from_raw(9));
        let e = publish(&project, &files).unwrap_err();
        assert!(
            matches!(e, PublishError::MissingAsset { asset, .. } if asset == AssetId::from_raw(9)),
            "{e}"
        );
        assert!(e.to_string().contains("assets/b.ttf"), "{e}");
    }

    /// The asset section of a published movie starts after the payload.
    fn asset_section(bytes: &[u8]) -> usize {
        HEADER_LEN + u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize
    }

    #[test]
    fn a_bad_asset_section_is_corrupt() {
        let (project, files) = with_assets();
        let bytes = publish(&project, &files).unwrap();
        let at = asset_section(&bytes);
        assert_eq!(&bytes[at..at + 4], &2u32.to_le_bytes());
        let corrupt = |bytes: &[u8], what: &str| match movie_error(bytes) {
            MovieError::Corrupt(m) => assert!(m.contains(what), "{m} (wanted {what})"),
            e => panic!("{e} (wanted {what})"),
        };
        // Every cut inside the section is noticed.
        for end in at..bytes.len() {
            assert!(matches!(movie_error(&bytes[..end]), MovieError::Corrupt(_)), "cut at {end}");
        }
        // A huge count or length runs out of bytes; nothing is allocated.
        let mut huge = bytes.clone();
        huge[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        corrupt(&huge, "cut short");
        let mut huge = bytes.clone();
        huge[at + 12..at + 16].copy_from_slice(&u32::MAX.to_le_bytes());
        corrupt(&huge, "an asset file is cut short");
        // Fewer files than declared assets, or one too many.
        let mut short = bytes.clone();
        short[at..at + 4].copy_from_slice(&1u32.to_le_bytes());
        corrupt(&short, "after the asset files");
        let one_file = {
            let mut one = sample::bounce();
            let id = AssetId::from_raw(3);
            one.assets.insert(id, project.assets[&id].clone());
            publish(&one, &files).unwrap()
        };
        let mut missing = one_file[..asset_section(&one_file)].to_vec();
        missing.extend_from_slice(&0u32.to_le_bytes());
        corrupt(&missing, "has no file");
        // Files for assets the payload doesn't declare.
        let plain = publish(&sample::bounce(), &none()).unwrap();
        let mut extra = plain[..asset_section(&plain)].to_vec();
        extra.extend_from_slice(&bytes[at..]);
        corrupt(&extra, "doesn't declare");
        // Ids in order, once each.
        let mut swapped = bytes.clone();
        let (first, second) = (at + 4, at + 4 + 12 + b"first file".len());
        swapped[first..first + 8].copy_from_slice(&9u64.to_le_bytes());
        swapped[second..second + 8].copy_from_slice(&3u64.to_le_bytes());
        corrupt(&swapped, "out of order");
    }

    #[test]
    fn version_1_movies_still_play() {
        // samples/compat/bounce-movie-v1.bs2m: the sample in the container
        // before asset files (no compressed length; the payload runs to the
        // end).
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/compat/bounce-movie-v1.bs2m");
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(&bytes[4..6], &1u16.to_le_bytes());
        let old = read_movie(&bytes).unwrap();
        assert_eq!(old, Movie { project: sample::bounce(), files: AssetFiles::new() });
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
            sounds: &project.sounds,
            materials: &project.materials,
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
            sounds: &project.sounds,
            materials: &project.materials,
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
            sounds: &project.sounds,
            materials: &project.materials,
        };
        assert!(matches!(movie_error(&wrapped(&payload_of(&data))), MovieError::Invalid(_)));
    }

    /// The format snapshot: the header (but the compressed length, which a
    /// compression library upgrade may change), the payload text, and the
    /// asset section of the sample with two small files.
    #[test]
    fn movie_format_snapshot() {
        let (project, files) = with_assets();
        let bytes = publish(&project, &files).unwrap();
        let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ");
        let snapshot = format!(
            "header: {}\npayload:\n{}\nassets: {}",
            hex(&bytes[..HEADER_LEN_V1]),
            payload_text(&bytes).unwrap(),
            hex(&bytes[asset_section(&bytes)..])
        );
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
        let old = read_movie(&std::fs::read(path).unwrap()).unwrap().project;
        assert_eq!(old, sample::bounce());
    }

    #[test]
    fn sample_matches_checked_in_movie() {
        let fresh = publish(&sample::bounce(), &none()).unwrap();
        if std::env::var("BACKSTAGE_BLESS").is_ok_and(|v| v == "1") {
            std::fs::write(checked_in_movie(), &fresh).unwrap();
            return;
        }
        let checked_in = std::fs::read(checked_in_movie()).expect("samples/bounce.bs2m (bless to create)");
        assert_eq!(read_movie(&checked_in).unwrap().project, sample::bounce());
        let (want, got) = (payload_text(&checked_in).unwrap(), payload_text(&fresh).unwrap());
        assert!(
            want == got,
            "payload differs (bless to update):\n--- checked in\n{want}\n--- published\n{got}"
        );
    }

    #[test]
    fn node_tags_survive_publishing() {
        let mut project = sample::bounce();
        let node =
            project.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&sample::ids::FREE_BALL).unwrap();
        node.tags = vec!["ball".into(), "dynamic".into()];
        node.editor.hidden = true;
        let movie = read_movie(&publish(&project, &none()).unwrap()).unwrap();
        let published_node = &movie.project.compositions[&STAGE].nodes[&sample::ids::FREE_BALL];
        assert_eq!(published_node.tags, ["ball", "dynamic"]);
        assert_eq!(published_node.editor, NodeFlags::default());
    }
}

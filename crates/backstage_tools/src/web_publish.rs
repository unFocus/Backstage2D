//! Publish for Web: writes a self-contained static WebGPU/WASM folder
//! (`index.html`, `backstage_player.js`, `backstage_player_bg.wasm`, and
//! `movie.bs2m`) using a prebuilt web player runtime (`scripts/build-web.sh
//! player`). Pure filesystem logic, unit-tested without GTK.

use backstage_core::{AssetFiles, FORMAT_VERSION, MOVIE_VERSION, Project, PublishError, SoundSource};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Optional environment variable pointing directly at a directory containing
/// the built web player runtime files ([`RUNTIME_FILES`]).
pub const RUNTIME_ENV: &str = "BACKSTAGE_WEB_PLAYER";

/// The static runtime files copied alongside [`MOVIE_FILE`].
pub const RUNTIME_FILES: [&str; 3] = ["index.html", "backstage_player.js", "backstage_player_bg.wasm"];

/// Version stamp written by `scripts/build-web.sh player` so the editor can
/// refuse a stale web player built against an older movie or project format.
pub const RUNTIME_STAMP: &str = "runtime.txt";

/// The published movie file loaded by `index.html`.
pub const MOVIE_FILE: &str = "movie.bs2m";

/// Summary of a completed web publish.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WebPublishReport {
    /// Named sounds that use Ogg Opus files, which cannot play on the web
    /// build until a pure-Rust Opus decoder replaces C `libopus` (ADR 0012).
    pub skipped_opus_sounds: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum WebPublishError {
    #[error(
        "Web player runtime not found (looked in {}). Build it first with `scripts/build-web.sh player` \
         or set {RUNTIME_ENV}.",
        format_paths(.searched)
    )]
    MissingRuntime { searched: Vec<PathBuf> },
    #[error("Web player runtime at {} is missing: {}", .dir.display(), .missing.join(", "))]
    IncompleteRuntime { dir: PathBuf, missing: Vec<&'static str> },
    #[error(
        "Web player runtime at {} is out of date ({found}; editor publishes movie v{MOVIE_VERSION} / \
         format v{FORMAT_VERSION}). Rebuild it with `scripts/build-web.sh player`.",
        .dir.display()
    )]
    StaleRuntime { dir: PathBuf, found: String },
    #[error("{} is a file, not a folder", .0.display())]
    NotAFolder(PathBuf),
    #[error("{0}")]
    Publish(#[from] PublishError),
    #[error("{}: {source}", .path.display())]
    Io { path: PathBuf, source: io::Error },
}

fn format_paths(paths: &[PathBuf]) -> String {
    paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ")
}

fn missing_runtime_files(dir: &Path) -> Vec<&'static str> {
    RUNTIME_FILES.iter().copied().filter(|name| !dir.join(name).is_file()).collect()
}

/// Checks `runtime.txt` in `dir` against the editor's [`MOVIE_VERSION`] and
/// [`FORMAT_VERSION`], refusing older or missing stamps so the author doesn't
/// ship a movie that a stale `.wasm` runtime cannot read.
fn check_runtime_stamp(dir: &Path) -> Result<(), WebPublishError> {
    let stamp_path = dir.join(RUNTIME_STAMP);
    let text = fs::read_to_string(&stamp_path).map_err(|_| WebPublishError::StaleRuntime {
        dir: dir.to_owned(),
        found: format!("missing {RUNTIME_STAMP}"),
    })?;
    let mut movie_ver: Option<u16> = None;
    let mut format_ver: Option<u32> = None;
    for line in text.lines() {
        if let Some((k, v)) = line.split_once('=') {
            match k.trim() {
                "movie_version" => movie_ver = v.trim().parse().ok(),
                "format_version" => format_ver = v.trim().parse().ok(),
                _ => {}
            }
        }
    }
    match (movie_ver, format_ver) {
        (Some(m), Some(f)) if m >= MOVIE_VERSION && f >= FORMAT_VERSION => Ok(()),
        (Some(m), Some(f)) => Err(WebPublishError::StaleRuntime {
            dir: dir.to_owned(),
            found: format!("runtime supports movie v{m} / format v{f}"),
        }),
        _ => Err(WebPublishError::StaleRuntime {
            dir: dir.to_owned(),
            found: format!("unreadable {RUNTIME_STAMP}"),
        }),
    }
}

/// Locates and validates the prebuilt web player runtime directory.
///
/// Search order:
/// 1. `env` (`BACKSTAGE_WEB_PLAYER`), if set (must be complete and current).
/// 2. `<exe_dir>/web-player` (packaged builds beside `backstage_tools`).
/// 3. `<exe_dir>/../web/player` (workspace dev builds: `target/web/player`).
pub fn find_runtime_dir(exe: &Path, env: Option<&Path>) -> Result<PathBuf, WebPublishError> {
    if let Some(dir) = env {
        let missing = missing_runtime_files(dir);
        if !missing.is_empty() {
            return Err(WebPublishError::IncompleteRuntime { dir: dir.to_owned(), missing });
        }
        check_runtime_stamp(dir)?;
        return Ok(dir.to_owned());
    }
    let mut searched = Vec::new();
    if let Some(exe_dir) = exe.parent() {
        searched.push(exe_dir.join("web-player"));
        if let Some(target_dir) = exe_dir.parent() {
            searched.push(target_dir.join("web").join("player"));
        }
    }
    let mut stale: Option<WebPublishError> = None;
    for candidate in &searched {
        if missing_runtime_files(candidate).is_empty() {
            match check_runtime_stamp(candidate) {
                Ok(()) => return Ok(candidate.clone()),
                Err(e) if stale.is_none() => stale = Some(e),
                Err(_) => {}
            }
        }
    }
    Err(stale.unwrap_or(WebPublishError::MissingRuntime { searched }))
}

/// Names of sounds in `project` that reference Ogg Opus files (`OggS` magic),
/// which currently play silently on the web build (ADR 0012 follow-up).
pub fn opus_sound_names(project: &Project, assets: &AssetFiles) -> Vec<String> {
    let mut names = Vec::new();
    for sound in project.sounds.values() {
        let has_opus = sound.sources.iter().any(|src| match src {
            SoundSource::File(id) => assets.get(*id).is_some_and(|b| b.starts_with(b"OggS")),
            SoundSource::Synth(_) | SoundSource::Song(_) => false,
        });
        if has_opus {
            names.push(sound.name.clone());
        }
    }
    names.sort();
    names
}

/// Suggested output folder name for Publish for Web (e.g. `bounce-web`).
pub fn default_folder_name(display_name: &str) -> String {
    format!("{display_name}-web")
}

/// Publishes `project` (with `assets`) and the web player runtime from
/// `runtime_dir` into `output_dir`, ready to serve over HTTP.
///
/// Validates and encodes the movie before creating or modifying `output_dir`,
/// and writes every file via a sibling temporary file + rename so an existing
/// bundle is never left half-written.
pub fn publish_web(
    project: &Project,
    assets: &AssetFiles,
    runtime_dir: &Path,
    output_dir: &Path,
) -> Result<WebPublishReport, WebPublishError> {
    let missing = missing_runtime_files(runtime_dir);
    if !missing.is_empty() {
        return Err(WebPublishError::IncompleteRuntime { dir: runtime_dir.to_owned(), missing });
    }
    check_runtime_stamp(runtime_dir)?;
    match fs::symlink_metadata(output_dir) {
        Ok(meta) if !meta.is_dir() => return Err(WebPublishError::NotAFolder(output_dir.to_owned())),
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(source) => return Err(WebPublishError::Io { path: output_dir.to_owned(), source }),
    }

    // Validate and encode the movie before touching output_dir.
    let movie_bytes = backstage_core::publish(project, assets)?;
    let skipped_opus_sounds = opus_sound_names(project, assets);

    let index_src = runtime_dir.join("index.html");
    let index_html = fs::read_to_string(&index_src)
        .map_err(|source| WebPublishError::Io { path: index_src.clone(), source })?;
    let page_title = page_title(project);
    let patched_html = replace_html_title(&index_html, &page_title);

    fs::create_dir_all(output_dir)
        .map_err(|source| WebPublishError::Io { path: output_dir.to_owned(), source })?;

    write_atomic(&output_dir.join(MOVIE_FILE), &movie_bytes)?;
    write_atomic(&output_dir.join("index.html"), patched_html.as_bytes())?;
    for name in ["backstage_player.js", "backstage_player_bg.wasm"] {
        copy_atomic(&runtime_dir.join(name), &output_dir.join(name))?;
    }
    Ok(WebPublishReport { skipped_opus_sounds })
}

fn page_title(project: &Project) -> String {
    let custom = project.publish.title.trim();
    if !custom.is_empty() {
        return custom.to_owned();
    }
    project
        .home_composition()
        .map(|c| format!("{} — Backstage2D", c.name))
        .unwrap_or_else(|| "Backstage2D".into())
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn replace_html_title(html: &str, title: &str) -> String {
    let Some(start) = html.find("<title>") else {
        return html.to_owned();
    };
    let after_open = start + "<title>".len();
    let Some(rel_end) = html[after_open..].find("</title>") else {
        return html.to_owned();
    };
    let end = after_open + rel_end;
    let mut out = String::with_capacity(html.len() + title.len());
    out.push_str(&html[..after_open]);
    out.push_str(&escape_html(title));
    out.push_str(&html[end..]);
    out
}

fn temp_sibling(dst: &Path) -> PathBuf {
    let name = dst.file_name().unwrap_or_default().to_string_lossy();
    dst.with_file_name(format!(".{name}.tmp-{}", std::process::id()))
}

fn write_atomic(dst: &Path, bytes: &[u8]) -> Result<(), WebPublishError> {
    let tmp = temp_sibling(dst);
    fs::write(&tmp, bytes).map_err(|source| WebPublishError::Io { path: tmp.clone(), source })?;
    fs::rename(&tmp, dst).map_err(|source| {
        let _ = fs::remove_file(&tmp);
        WebPublishError::Io { path: dst.to_owned(), source }
    })
}

fn copy_atomic(src: &Path, dst: &Path) -> Result<(), WebPublishError> {
    let tmp = temp_sibling(dst);
    fs::copy(src, &tmp).map_err(|source| WebPublishError::Io { path: src.to_owned(), source })?;
    fs::rename(&tmp, dst).map_err(|source| {
        let _ = fs::remove_file(&tmp);
        WebPublishError::Io { path: dst.to_owned(), source }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::{Asset, AssetId, AssetKind, Bus, PublishSettings, Sound, SoundId, sample};
    use std::sync::atomic::{AtomicU32, Ordering};

    fn tempdir(tag: &str) -> PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "backstage-web-publish-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_fake_runtime(dir: &Path) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("index.html"), "<html><head><title>Backstage2D</title></head></html>").unwrap();
        fs::write(dir.join("backstage_player.js"), "// js runtime").unwrap();
        fs::write(dir.join("backstage_player_bg.wasm"), b"\0asm\x01\0\0\0").unwrap();
        fs::write(
            dir.join(RUNTIME_STAMP),
            format!("movie_version={MOVIE_VERSION}\nformat_version={FORMAT_VERSION}\n"),
        )
        .unwrap();
    }

    #[test]
    fn finds_runtime_from_env_sibling_or_dev_target() {
        let root = tempdir("find");
        let exe = root.join("target/debug/backstage_tools");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();

        // Missing everywhere reports the searched paths.
        let err = find_runtime_dir(&exe, None).unwrap_err();
        assert!(matches!(err, WebPublishError::MissingRuntime { .. }), "{err}");

        // Dev layout: target/web/player with a stale version stamp is refused.
        let dev_runtime = root.join("target/web/player");
        write_fake_runtime(&dev_runtime);
        fs::write(dev_runtime.join(RUNTIME_STAMP), "movie_version=1\nformat_version=1\n").unwrap();
        assert!(matches!(find_runtime_dir(&exe, None), Err(WebPublishError::StaleRuntime { .. })));

        // Current dev layout succeeds.
        write_fake_runtime(&dev_runtime);
        assert_eq!(find_runtime_dir(&exe, None).unwrap(), dev_runtime);

        // Packaged sibling layout wins over dev layout.
        let sibling = root.join("target/debug/web-player");
        write_fake_runtime(&sibling);
        assert_eq!(find_runtime_dir(&exe, None).unwrap(), sibling);

        // Explicit env var wins over both, rejects incomplete or missing stamp.
        let env_dir = root.join("custom-runtime");
        fs::create_dir_all(&env_dir).unwrap();
        assert!(matches!(
            find_runtime_dir(&exe, Some(&env_dir)),
            Err(WebPublishError::IncompleteRuntime { .. })
        ));
        write_fake_runtime(&env_dir);
        fs::remove_file(env_dir.join(RUNTIME_STAMP)).unwrap();
        assert!(matches!(find_runtime_dir(&exe, Some(&env_dir)), Err(WebPublishError::StaleRuntime { .. })));
        write_fake_runtime(&env_dir);
        assert_eq!(find_runtime_dir(&exe, Some(&env_dir)).unwrap(), env_dir);

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn publishes_playable_bundle_with_escaped_title_and_round_trippable_movie() {
        let root = tempdir("bundle");
        let runtime = root.join("runtime");
        write_fake_runtime(&runtime);

        let mut project = sample::bounce();
        project.publish = PublishSettings { title: "Bounce <Demo> & \"Friends\"".into(), output: None };
        let assets = AssetFiles::new();
        let out = root.join("bounce-web");

        let report = publish_web(&project, &assets, &runtime, &out).unwrap();
        assert!(report.skipped_opus_sounds.is_empty());

        for name in RUNTIME_FILES {
            assert!(out.join(name).is_file(), "missing {name}");
        }
        assert!(out.join(MOVIE_FILE).is_file());
        assert!(!out.join(RUNTIME_STAMP).exists(), "stamp stays in runtime dir, not output bundle");

        let html = fs::read_to_string(out.join("index.html")).unwrap();
        assert!(
            html.contains("<title>Bounce &lt;Demo&gt; &amp; &quot;Friends&quot;</title>"),
            "unexpected html: {html}"
        );
        assert_eq!(fs::read(out.join("backstage_player_bg.wasm")).unwrap(), b"\0asm\x01\0\0\0");

        let movie_bytes = fs::read(out.join(MOVIE_FILE)).unwrap();
        let movie = backstage_core::read_movie(&movie_bytes).unwrap();
        assert_eq!(movie.project, backstage_core::movie::strip_for_publishing(&project));

        // Re-publishing into the same directory updates the title cleanly.
        project.publish.title = "Second Edition".into();
        publish_web(&project, &assets, &runtime, &out).unwrap();
        let html = fs::read_to_string(out.join("index.html")).unwrap();
        assert!(html.contains("<title>Second Edition</title>"), "{html}");

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn reports_ogg_opus_sounds_that_cannot_play_on_web_yet() {
        let root = tempdir("opus");
        let runtime = root.join("runtime");
        write_fake_runtime(&runtime);

        let mut project = sample::bounce();
        let wav_id = AssetId::from_raw(10);
        let opus_id = AssetId::from_raw(11);
        project.assets.insert(
            wav_id,
            Asset { name: "hit_wav".into(), path: "assets/hit.wav".into(), kind: AssetKind::Audio },
        );
        project.assets.insert(
            opus_id,
            Asset { name: "theme_opus".into(), path: "assets/theme.opus".into(), kind: AssetKind::Audio },
        );
        project.sounds.insert(
            SoundId::from_raw(1),
            Sound {
                name: "hit".into(),
                sources: vec![SoundSource::File(wav_id)],
                volume: 1.0,
                pitch_variation: 0.0,
                volume_variation: 0.0,
                bus: Bus::Effects,
                clock: None,
                looping: false,
            },
        );
        project.sounds.insert(
            SoundId::from_raw(2),
            Sound {
                name: "theme".into(),
                sources: vec![SoundSource::File(opus_id)],
                volume: 1.0,
                pitch_variation: 0.0,
                volume_variation: 0.0,
                bus: Bus::Music,
                clock: None,
                looping: true,
            },
        );
        let mut assets = AssetFiles::new();
        assets.insert(wav_id, b"RIFF....WAVE".to_vec());
        assets.insert(opus_id, b"OggS\x00\x02OpusHead".to_vec());

        let out = root.join("opus-web");
        let report = publish_web(&project, &assets, &runtime, &out).unwrap();
        assert_eq!(report.skipped_opus_sounds, vec!["theme"]);

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn refuses_file_target_and_leaves_no_folder_on_invalid_project() {
        let root = tempdir("errors");
        let runtime = root.join("runtime");
        write_fake_runtime(&runtime);

        let existing_file = root.join("not-a-folder");
        fs::write(&existing_file, "hi").unwrap();
        assert!(matches!(
            publish_web(&sample::bounce(), &AssetFiles::new(), &runtime, &existing_file),
            Err(WebPublishError::NotAFolder(_))
        ));

        // Missing declared asset fails before creating output_dir.
        let mut project = sample::bounce();
        project.assets.insert(
            AssetId::from_raw(7),
            Asset { name: "missing".into(), path: "assets/missing.ttf".into(), kind: AssetKind::Font },
        );
        let out = root.join("should-not-exist");
        assert!(matches!(
            publish_web(&project, &AssetFiles::new(), &runtime, &out),
            Err(WebPublishError::Publish(_))
        ));
        assert!(!out.exists(), "invalid project should not create output folder");

        fs::remove_dir_all(&root).unwrap();
    }
}

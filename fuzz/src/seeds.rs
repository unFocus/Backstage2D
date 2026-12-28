//! Writes the inputs each target starts from: `seeds <folder>` makes a folder in
//! it for each target. Run from the repository's root.

#[path = "../../crates/backstage_audio/tests/common/ogg.rs"]
mod ogg;

use backstage_core::input::Key;
use backstage_core::{
    Asset, AssetFiles, AssetId, AssetKind, Binding, ClockDef, ClockId, Envelope, Pitch, PointerButton,
    Project, Sound, SoundId, Synth, Time, Voice, Wave, io, movie, sample,
};
use backstage_edit::{Document, Entry, test_util};
use proptest::{strategy::Strategy, strategy::ValueTree, test_runner::TestRunner};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

/// The longest input scripts/fuzz.sh allows (`-max_len`).
const MAX_LEN: usize = 65536;

fn main() {
    let out = PathBuf::from(std::env::args_os().nth(1).expect("usage: seeds <folder>"));
    let write = |target: &str, name: &str, bytes: &[u8]| {
        // A longer one would be cut off, and only slow the target down.
        if bytes.len() > MAX_LEN {
            eprintln!("warning: no {target} seed from {name}: {} bytes is too long", bytes.len());
            return;
        }
        let dir = out.join(target);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(name), bytes).unwrap();
    };

    let mut movies = vec![
        ("bounce".to_owned(), fs::read("samples/bounce.bs2m").unwrap()),
        ("bounce-v1".to_owned(), fs::read("samples/compat/bounce-movie-v1.bs2m").unwrap()),
        ("bounce-format-1".to_owned(), fs::read("samples/compat/bounce-v1.bs2m").unwrap()),
    ];
    let samples = ["bounce", "scenes", "lit", "remade", "compat/bounce-v1"];
    for sample in samples {
        let dir = Path::new("samples").join(format!("{sample}.bs2d"));
        let name = sample.replace('/', "-");
        write("project", &name, &folder(&dir));
        let project = io::load(&dir).unwrap();
        let files = io::load_asset_files(&project, &dir).unwrap();
        movies.push((name, movie::publish(&project, &files).unwrap()));
    }
    // The samples above have no sounds, clocks, actions, or assets a movie carries,
    // and `brick_breaker`, which does, is too long.
    let (project, files) = full();
    write("project", "full", &joined(io::to_files(&project).unwrap()));
    movies.push(("full".to_owned(), movie::publish(&project, &files).unwrap()));
    for (name, bytes) in movies {
        write("movie", &name, &bytes);
        write("movie_project", &name, &contents(&bytes));
    }

    for file in fs::read_dir("crates/backstage_audio/tests/fixtures").unwrap() {
        let path = file.unwrap().path();
        if path.is_dir() {
            continue;
        }
        write("sound", path.file_name().unwrap().to_str().unwrap(), &fs::read(&path).unwrap());
    }
    // Hostile ones, which the changes to a real file rarely add up to.
    write("sound", "opus-bomb", &ogg::opus_bomb(1_000));
    write("sound", "vorbis-codebooks", &ogg::vorbis_codebooks(1));
    for (name, format, bits) in
        [("float", 3u16, 32u16), ("8", 1, 8), ("16", 1, 16), ("24", 1, 24), ("32", 1, 32)]
    {
        write("sound", &format!("{name}.wav"), &wav(format, bits));
    }

    // Each a short session of valid edits, undone and redone in part.
    let mut runner = TestRunner::deterministic();
    for i in 0..300 {
        let mut document = Document::new(sample::bounce());
        let mut log = String::new();
        for _ in 0..1 + i % 6 {
            let seed = test_util::seed().new_tree(&mut runner).unwrap().current();
            let entry = Entry::Do(test_util::pick(document.project(), &seed));
            if document.apply(&entry).is_ok() {
                log += &(entry.to_line() + "\n");
            }
        }
        if i % 3 == 0 {
            log += "Undo\nRedo\n";
        }
        write("entry", &i.to_string(), log.as_bytes());
    }
}

/// A project folder's text files as the `project` target takes them, as they are
/// on disk (not saved again, so old formats stay old).
fn folder(dir: &Path) -> Vec<u8> {
    let mut paths = vec!["project.ron".to_owned()];
    for file in fs::read_dir(dir.join("compositions")).unwrap() {
        paths.push(format!("compositions/{}", file.unwrap().file_name().to_str().unwrap()));
    }
    paths.sort();
    let read = |path: String| (path.clone().into(), fs::read_to_string(dir.join(path)).unwrap());
    joined(paths.into_iter().map(read).collect())
}

fn joined(files: Vec<(PathBuf, String)>) -> Vec<u8> {
    let parts = files.into_iter().map(|(path, text)| format!("{}\0{text}", path.to_str().unwrap()));
    parts.collect::<Vec<_>>().join("\0").into_bytes()
}

/// The bounce sample with one of each kind of thing the samples leave out.
fn full() -> (Project, AssetFiles) {
    let mut project = sample::bounce();
    let mut files = AssetFiles::new();
    let read = |path: &str| fs::read(path).unwrap();
    for (id, path, kind, bytes) in [
        (1, "assets/a.opus", AssetKind::Audio, read("crates/backstage_audio/tests/fixtures/tone.opus")),
        (2, "assets/b.png", AssetKind::Bitmap, read("crates/backstage_render/tests/golden/tiny_64x64.png")),
    ] {
        let id = AssetId::from_raw(id);
        project.assets.insert(id, Asset { name: path.into(), path: path.into(), kind });
        files.insert(id, bytes);
    }
    let clock = ClockId::from_raw(1);
    project.clocks.insert(clock, ClockDef::new("game"));
    let file = Sound { clock: Some(clock), ..Sound::file("tone", AssetId::from_raw(1)) };
    project.sounds.insert(SoundId::from_raw(1), file);
    let decay = Envelope { decay: Time::from_ratio(1, 10), ..Default::default() };
    let voice = Voice::new(Wave::Square { duty: 0.5 }, Pitch::Hz(440.0), decay);
    project.sounds.insert(SoundId::from_raw(2), Sound::synth("beep", Synth::voice(voice)));
    let bindings = vec![Binding::Key(Key::Enter), Binding::Pointer(PointerButton::Primary)];
    project.actions.insert("start".into(), bindings);
    project.validate().unwrap();
    (project, files)
}

/// A movie's text and asset section, as the `movie_project` target takes them.
fn contents(movie: &[u8]) -> Vec<u8> {
    let version_1 = movie[4] == 1;
    let start = if version_1 { 12 } else { 16 };
    let mut decoder = flate2::bufread::ZlibDecoder::new(&movie[start..]);
    let mut out = Vec::new();
    decoder.read_to_end(&mut out).unwrap();
    if !version_1 {
        out.push(0);
        out.extend(decoder.into_inner());
    }
    out
}

/// A short stereo WAV: `format` is 1 for whole numbers and 3 for floats.
fn wav(format: u16, bits: u16) -> Vec<u8> {
    let frame = 2 * bits / 8;
    let data: Vec<u8> = (0..64 * frame).map(|i| (i % 64) as u8).collect();
    let mut out = b"RIFF".to_vec();
    out.extend((36 + data.len() as u32).to_le_bytes());
    out.extend(b"WAVEfmt \x10\0\0\0");
    out.extend(format.to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(22_050u32.to_le_bytes());
    out.extend((22_050 * frame as u32).to_le_bytes());
    out.extend(frame.to_le_bytes());
    out.extend(bits.to_le_bytes());
    out.extend(b"data");
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    out
}

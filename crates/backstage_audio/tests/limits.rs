//! Small sound files that would take a lot of memory. It runs on `wasm32` too
//! (`scripts/check.sh test`): memory is tightest there, and running out of it
//! stops the player.

#[path = "common/ogg.rs"]
mod ogg;

use backstage_audio::decode::{DecodeError, allowance, decode};

#[test]
fn the_allowance_fits_in_memory() {
    const MIB: usize = 1024 * 1024;
    assert_eq!(allowance(0), 256 * MIB);
    if cfg!(target_pointer_width = "32") {
        // What a clip and its copy may take together stays under 4 GiB.
        assert_eq!([allowance(5 * MIB), allowance(usize::MAX)], [512 * MIB; 2]);
        // 5 MB for its size alone would allow it 2.6 GB.
        assert_eq!(decode(&ogg::opus_bomb(2_300_000)), Err(DecodeError::TooLong));
    } else {
        assert_eq!(allowance(5 * MIB), 2756 * MIB);
    }
}

/// Each of its codebooks takes about 150 MB, before any sound is decoded.
#[test]
fn vorbis_codebooks_cant_fill_the_memory() {
    for books in [1, 40, 256] {
        let file = ogg::vorbis_codebooks(books);
        assert!(file.len() < 6_000, "{} bytes", file.len());
        assert_eq!(decode(&file), Err(DecodeError::Vorbis("its codebooks are too large".into())));
    }
}

#[test]
fn real_files_still_decode() {
    for file in [
        &include_bytes!("fixtures/tone.opus")[..],
        include_bytes!("fixtures/tone.ogg"),
        include_bytes!("fixtures/stereo44.ogg"),
    ] {
        assert!(decode(file).is_ok_and(|clip| clip.frames() > 0));
    }
}

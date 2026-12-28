//! A sound file, as it is and with its Ogg pages' checksums made right: a
//! mutated page is refused before the decoder sees it otherwise.
#![no_main]

#[path = "../src/stack.rs"]
mod stack;

use backstage_audio::decode::decode_within;
use libfuzzer_sys::fuzz_target;

/// Less than a real file may use, so a long sound doesn't take all the time.
const MAX_BYTES: usize = 16 * 1024 * 1024;

/// Their Vorbis code panics on many damaged files. `decode_within` catches that,
/// so it isn't a failure here (docs/roadmap.md, "Loose ends").
const CAUGHT: [&str; 2] = ["/symphonia-format-ogg-", "/symphonia-codec-vorbis-"];

fuzz_target!(init: {
    stack::save_overflows();
    // The hook libFuzzer's crate sets ends the process at any panic.
    let end = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let file = info.location().map_or("", |l| l.file());
        // The Ogg reader's code for Vorbis, not for Opus or for Ogg itself.
        if !(file.contains("vorbis") && CAUGHT.iter().any(|name| file.contains(name))) {
            end(info);
        }
    }));
}, |bytes: &[u8]| {
    check(bytes);
    if bytes.starts_with(b"OggS") {
        let mut bytes = bytes.to_vec();
        repair(&mut bytes);
        check(&bytes);
    }
});

fn check(bytes: &[u8]) {
    if let Ok(clip) = decode_within(bytes, MAX_BYTES) {
        assert!(size_of_val(&*clip.samples) <= MAX_BYTES);
        assert!(clip.rate > 0 && (1..=2).contains(&clip.channels) && clip.frames() > 0);
        assert_eq!(clip.frames() * clip.channels as usize, clip.samples.len());
    }
}

/// Recomputes the CRC of every page that follows on from the one before.
fn repair(bytes: &mut [u8]) {
    let mut at = 0;
    while let Some(page) = bytes.get_mut(at..)
        && page.starts_with(b"OggS")
        && let Some(&segments) = page.get(26)
    {
        let body = 27 + segments as usize;
        let Some(lengths) = page.get(27..body) else { return };
        let len = body + lengths.iter().map(|&s| s as usize).sum::<usize>();
        let Some(page) = page.get_mut(..len) else { return };
        page[22..26].fill(0);
        let mut crc = 0u32;
        for &b in page.iter() {
            crc ^= (b as u32) << 24;
            for _ in 0..8 {
                crc = if crc & 0x8000_0000 != 0 { (crc << 1) ^ 0x04c1_1db7 } else { crc << 1 };
            }
        }
        page[22..26].copy_from_slice(&crc.to_le_bytes());
        at += len;
    }
}

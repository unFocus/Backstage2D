//! What a movie holds, in a container that's always right: the project's text,
//! then, after a zero byte, the asset section. A movie that loads can be
//! published again.
#![no_main]

#[path = "../src/stack.rs"]
mod stack;

use backstage_core::movie::{publish, read_movie};
use flate2::{Compression, write::ZlibEncoder};
use libfuzzer_sys::fuzz_target;
use std::io::Write;

fuzz_target!(init: stack::save_overflows(), |bytes: &[u8]| {
    let (text, assets) = match bytes.iter().position(|&b| b == 0) {
        Some(at) => (&bytes[..at], &bytes[at + 1..]),
        None => (bytes, &[0; 4][..]),
    };
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(text).unwrap();
    let payload = encoder.finish().unwrap();
    let mut movie = b"BS2M\x02\0\0\0".to_vec();
    movie.extend((text.len() as u32).to_le_bytes());
    movie.extend((payload.len() as u32).to_le_bytes());
    movie.extend(payload);
    movie.extend(assets);
    if let Ok(movie) = read_movie(&movie) {
        let again = publish(&movie.project, &movie.files).expect("a movie that loads can be published");
        read_movie(&again).expect("a published movie loads");
    }
});

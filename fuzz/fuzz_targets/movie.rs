//! A `.bs2m` file, as it arrives. Mutations rarely get past the payload's
//! checksum: `movie_project` covers what's behind it.
#![no_main]

#[path = "../src/stack.rs"]
mod stack;

use backstage_core::movie::read_movie;
use libfuzzer_sys::fuzz_target;

fuzz_target!(init: stack::save_overflows(), |bytes: &[u8]| {
    let _ = read_movie(bytes);
});

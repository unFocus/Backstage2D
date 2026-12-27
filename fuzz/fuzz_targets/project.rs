//! A project folder: each file's path and text, all separated by zero bytes. A
//! project that loads can be saved, and loads again.
#![no_main]

#[path = "../src/stack.rs"]
mod stack;

use backstage_core::io::{from_files, to_files};
use libfuzzer_sys::fuzz_target;
use std::path::PathBuf;

fuzz_target!(init: stack::save_overflows(), |text: &str| {
    let parts: Vec<&str> = text.split('\0').collect();
    let files: Vec<(PathBuf, String)> =
        parts.as_chunks::<2>().0.iter().map(|[path, text]| (path.into(), text.to_string())).collect();
    if let Ok(project) = from_files(&files) {
        let saved = to_files(&project).expect("a project that loads can be saved");
        let again = from_files(&saved).expect("a saved project loads");
        assert_eq!(to_files(&again).unwrap(), saved, "saved twice, the same files");
    }
});

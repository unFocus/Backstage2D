//! An SVG or SVGZ file, imported.
#![no_main]

#[path = "../../../../fuzz/src/stack.rs"]
mod stack;

use libfuzzer_sys::fuzz_target;

fuzz_target!(init: stack::save_overflows(), |bytes: &[u8]| {
    let _ = backstage_svg::import(bytes, "fuzz");
});

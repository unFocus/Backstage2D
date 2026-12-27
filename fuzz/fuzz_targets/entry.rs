//! A document log, a line each. An entry that parses is applied to the sample or
//! refused. The project stays valid, and undoing it all gives the sample back.
#![no_main]

#[path = "../src/stack.rs"]
mod stack;

use backstage_core::{io::to_files, sample};
use backstage_edit::{Document, Entry};
use libfuzzer_sys::fuzz_target;

fuzz_target!(init: stack::save_overflows(), |log: &str| {
    let mut document = Document::new(sample::bounce());
    for line in log.lines() {
        if let Ok(entry) = Entry::from_line(line) {
            let line = entry.to_line();
            assert_eq!(Entry::from_line(&line).expect("a written entry reads back").to_line(), line);
            let _ = document.apply(&entry);
        }
    }
    document.project().validate().expect("edits keep a project valid");
    while document.can_undo() {
        document.apply(&Entry::Undo).expect("an edit can be undone");
    }
    assert_eq!(to_files(document.project()).unwrap(), to_files(&sample::bounce()).unwrap());
});

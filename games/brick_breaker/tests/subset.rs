//! The game code keeps to ADR 0009's subset, as far as the early lint
//! (`backstage_script::subset`) can tell.

use std::path::{Path, PathBuf};

fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            found.push(path);
        }
    }
}

#[test]
fn the_game_code_keeps_to_the_subset() {
    let mut files = Vec::new();
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
    assert!(files.len() >= 3, "lib, main, and project: {files:?}");
    let mut report = String::new();
    for file in &files {
        let source = std::fs::read_to_string(file).unwrap();
        match backstage_script::subset::check(&source) {
            Ok(found) => {
                for v in found {
                    report += &format!("{}:{v}\n", file.display());
                }
            }
            Err(e) => report += &format!("{}:{e}\n", file.display()),
        }
    }
    assert!(report.is_empty(), "outside the subset:\n{report}");
}

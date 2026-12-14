//! Docs regression test: the specs in `docs/specs/` stay in step with the
//! code. Each requirement row's status is one of the statuses
//! `docs/specs/README.md` defines, and every name in backticks in a
//! "Verifies" cell still exists: a path names a tracked file, anything else
//! (a test, a function, a module) appears in the source. Prose such as
//! "director tests" isn't checked.
//!
//! When this fails after a rename, update the spec in the same commit.

use std::fs;
use std::path::{Path, PathBuf};

const STATUSES: [&str; 5] = ["Built", "Partial", "Planned", "Proposed", "Dropped"];
/// Where cited names live. Docs aren't searched, so a spec can't vouch for itself.
const SOURCE_DIRS: [&str; 5] = ["crates", "games", "samples", "scripts", ".github"];
const TEXT_EXTENSIONS: [&str; 6] = ["rs", "ron", "toml", "sh", "yml", "ps1"];

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

/// Every file under the source dirs, as `/`-separated paths from the workspace root.
fn files(root: &Path) -> Vec<(String, PathBuf)> {
    fn walk(dir: &Path, root: &Path, out: &mut Vec<(String, PathBuf)>) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            if name == "target" || name == ".git" {
                continue;
            }
            if path.is_dir() {
                walk(&path, root, out);
            } else {
                let rel = path.strip_prefix(root).unwrap();
                let rel =
                    rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
                out.push((rel, path));
            }
        }
    }
    let mut out = Vec::new();
    for dir in SOURCE_DIRS {
        walk(&root.join(dir), root, &mut out);
    }
    out
}

struct Row {
    spec: String,
    id: String,
    status: String,
    verifies: Option<String>,
}

fn cells(line: &str) -> Vec<String> {
    line.trim().trim_matches('|').split('|').map(|c| c.trim().to_owned()).collect()
}

fn is_requirement_id(cell: &str) -> bool {
    let Some((prefix, number)) = cell.split_once('-') else { return false };
    !prefix.is_empty()
        && prefix.chars().all(|c| c.is_ascii_uppercase())
        && !number.is_empty()
        && number.chars().all(|c| c.is_ascii_digit())
}

/// Requirement rows: tables whose header has "Status", rows whose first cell is an ID.
fn rows(root: &Path) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut specs: Vec<_> =
        fs::read_dir(root.join("docs/specs")).unwrap().flatten().map(|e| e.path()).collect();
    specs.sort();
    for spec in specs {
        if spec.extension().is_none_or(|e| e != "md") {
            continue;
        }
        let name = spec.file_name().unwrap().to_string_lossy().into_owned();
        let mut header: Option<(usize, Option<usize>)> = None;
        for line in fs::read_to_string(&spec).unwrap().lines() {
            if !line.starts_with('|') {
                header = None;
                continue;
            }
            let cells = cells(line);
            if let Some(status) = cells.iter().position(|c| c == "Status") {
                let verifies = cells.iter().position(|c| c == "Verifies" || c == "Verified by");
                header = Some((status, verifies));
                continue;
            }
            let Some((status, verifies)) = header else { continue };
            if !is_requirement_id(&cells[0]) {
                continue;
            }
            rows.push(Row {
                spec: name.clone(),
                id: cells[0].clone(),
                status: cells.get(status).cloned().unwrap_or_default(),
                verifies: verifies.and_then(|v| cells.get(v).cloned()),
            });
        }
    }
    rows
}

fn backticked(cell: &str) -> Vec<&str> {
    cell.split('`').skip(1).step_by(2).collect()
}

#[test]
fn requirement_statuses_are_known() {
    let root = workspace();
    let rows = rows(&root);
    assert!(rows.len() > 100, "found only {} requirement rows: has the table format changed?", rows.len());
    let bad: Vec<_> = rows
        .iter()
        .filter(|r| !STATUSES.iter().any(|s| r.status.starts_with(s)))
        .map(|r| format!("{} {}: {:?}", r.spec, r.id, r.status))
        .collect();
    assert!(bad.is_empty(), "statuses must start with one of {STATUSES:?}:\n{}", bad.join("\n"));
}

#[test]
fn verifies_cells_name_things_that_exist() {
    let root = workspace();
    let files = files(&root);
    let sources: Vec<String> = files
        .iter()
        .filter(|(_, p)| p.extension().is_some_and(|e| TEXT_EXTENSIONS.iter().any(|t| e == *t)))
        .filter_map(|(_, p)| fs::read_to_string(p).ok())
        .collect();

    let mut checked = 0;
    let mut missing = Vec::new();
    for row in rows(&root) {
        let Some(verifies) = &row.verifies else { continue };
        for name in backticked(verifies) {
            checked += 1;
            let found = if name.contains('/') || (name.contains('.') && !name.contains("::")) {
                // A path: a file or folder whose path ends with it.
                let name = name.trim_end_matches('/');
                files.iter().any(|(rel, _)| {
                    rel == name
                        || rel.ends_with(&format!("/{name}"))
                        || rel.contains(&format!("/{name}/"))
                        || rel.starts_with(&format!("{name}/"))
                })
            } else {
                // A test, function, or module: its last segment appears in the source.
                let ident = name.rsplit("::").next().unwrap().split('(').next().unwrap().trim();
                sources.iter().any(|s| s.contains(ident))
            };
            if !found {
                missing.push(format!("{} {}: `{name}`", row.spec, row.id));
            }
        }
    }
    assert!(checked > 50, "checked only {checked} names: has the table format changed?");
    assert!(
        missing.is_empty(),
        "specs cite names that no longer exist (update the spec):\n{}",
        missing.join("\n")
    );
}

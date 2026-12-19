//! Architecture regression test: the runtime side never links the GUI, and
//! the GUI never links the GPU renderer or script VM. See
//! `docs/architecture.md` (rule 5). Only normal and build dependencies count;
//! dev-dependencies don't ship.

use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::sync::OnceLock;

struct Graph {
    names: HashMap<String, String>,
    licenses: HashMap<String, Option<String>>,
    workspace: BTreeSet<String>,
    deps: HashMap<String, Vec<String>>,
}

impl Graph {
    fn load() -> Self {
        let out = std::process::Command::new(env!("CARGO"))
            .args(["metadata", "--format-version", "1", "--locked"])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .expect("running cargo metadata");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let meta: Value = serde_json::from_slice(&out.stdout).unwrap();

        let workspace = meta["workspace_members"]
            .as_array()
            .unwrap()
            .iter()
            .map(|id| id.as_str().unwrap().to_owned())
            .collect();
        let mut names = HashMap::new();
        let mut licenses = HashMap::new();
        for p in meta["packages"].as_array().unwrap() {
            let id = p["id"].as_str().unwrap().to_owned();
            names.insert(id.clone(), p["name"].as_str().unwrap().to_owned());
            licenses.insert(id, p["license"].as_str().map(str::to_owned));
        }
        let mut deps = HashMap::new();
        for node in meta["resolve"]["nodes"].as_array().unwrap() {
            let shipped = node["deps"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|d| {
                    d["dep_kinds"].as_array().unwrap().iter().any(|k| k["kind"].as_str() != Some("dev"))
                })
                .map(|d| d["pkg"].as_str().unwrap().to_owned())
                .collect();
            deps.insert(node["id"].as_str().unwrap().to_owned(), shipped);
        }
        Self { names, licenses, workspace, deps }
    }

    /// Package IDs of all packages `root` depends on, transitively.
    fn closure_ids(&self, root: &str) -> BTreeSet<String> {
        let start = self.names.iter().find(|(_, n)| *n == root).map(|(id, _)| id.clone());
        let mut stack = vec![start.unwrap_or_else(|| panic!("no package {root}"))];
        let mut seen = BTreeSet::new();
        while let Some(id) = stack.pop() {
            for dep in &self.deps[&id] {
                if seen.insert(dep.clone()) {
                    stack.push(dep.clone());
                }
            }
        }
        seen
    }

    /// Names of all packages `root` depends on, transitively.
    fn closure(&self, root: &str) -> BTreeSet<String> {
        self.closure_ids(root).into_iter().map(|id| self.names[&id].clone()).collect()
    }
}

fn graph() -> &'static Graph {
    static GRAPH: OnceLock<Graph> = OnceLock::new();
    GRAPH.get_or_init(Graph::load)
}

fn assert_excludes(graph: &Graph, root: &str, forbidden: &[&str]) {
    let closure = graph.closure(root);
    let found: Vec<_> = forbidden.iter().filter(|f| closure.contains(**f)).collect();
    assert!(found.is_empty(), "{root} must not depend on {found:?}");
}

#[test]
fn runtime_crates_never_link_the_gui() {
    let graph = graph();
    for root in [
        "backstage_core",
        "backstage_protocol",
        "backstage_render",
        "backstage_script",
        "backstage_stage",
        "backstage_player",
        "backstage_web",
        "backstage_audio",
    ] {
        assert_excludes(graph, root, &["gtk4", "relm4", "backstage_tools"]);
    }
}

#[test]
fn tools_never_links_gpu_or_vm() {
    assert_excludes(graph(), "backstage_tools", &["wgpu", "lyon", "backstage_render", "backstage_script"]);
}

#[test]
fn nothing_ships_the_ui_test_driver() {
    // backstage_uidriver is a test tool: tests start it as a separate binary.
    let graph = graph();
    for root in [
        "backstage_core",
        "backstage_protocol",
        "backstage_render",
        "backstage_script",
        "backstage_stage",
        "backstage_player",
        "backstage_web",
        "backstage_tools",
    ] {
        assert_excludes(graph, root, &["backstage_uidriver", "wayland-protocols-misc"]);
    }
}

#[test]
fn only_the_editor_links_svg_import() {
    // SVG import is an editing tool: shipped games and the stage never
    // parse SVG.
    let graph = graph();
    for root in [
        "backstage_core",
        "backstage_protocol",
        "backstage_render",
        "backstage_script",
        "backstage_stage",
        "backstage_player",
        "backstage_web",
        "backstage_audio",
    ] {
        assert_excludes(graph, root, &["backstage_svg", "usvg", "resvg"]);
    }
}

#[test]
fn only_the_player_links_audio() {
    // ADR 0012: decoding and the mixer are the player's; the editor's tools
    // never link audio, and the stage stays silent for now.
    let graph = graph();
    for root in [
        "backstage_core",
        "backstage_protocol",
        "backstage_render",
        "backstage_script",
        "backstage_stage",
        "backstage_tools",
    ] {
        assert_excludes(
            graph,
            root,
            &[
                "backstage_audio",
                "symphonia-opus",
                "symphonia-codec-vorbis",
                "symphonia-format-ogg",
                "symphonia-core",
                "hound",
            ],
        );
    }
}

#[test]
fn core_is_pure_data() {
    // The document model is shared by every process and must stay headless.
    assert_excludes(graph(), "backstage_core", &["wgpu", "gtk4", "relm4", "lyon", "winit"]);
}

#[test]
fn nothing_depends_on_a_game() {
    // Games (`games/*`) sit on top: they use the engine; the engine never
    // uses them.
    let graph = graph();
    for root in [
        "backstage_core",
        "backstage_protocol",
        "backstage_render",
        "backstage_script",
        "backstage_stage",
        "backstage_player",
        "backstage_web",
        "backstage_tools",
        "backstage_uidriver",
        "backstage_audio",
    ] {
        assert_excludes(graph, root, &["brick_breaker"]);
    }
}

#[test]
fn games_are_runtime_crates() {
    // A game ships the player, not the editor, the test driver, or the
    // subset lint (its tests use that as a dev-dependency).
    assert_excludes(
        graph(),
        "brick_breaker",
        &["gtk4", "relm4", "backstage_tools", "backstage_uidriver", "backstage_script"],
    );
}

const EDITOR_GPL_CRATES: &[&str] = &["backstage_tools", "backstage_stage", "backstage_svg"];

/// True when an SPDX license string has no non-GPL option (disjunctive `OR`
/// licenses such as `MIT OR GPL-2.0` or `MIT OR LGPL-2.1` are allowed).
fn requires_gpl(expr: &str) -> bool {
    expr.split(" OR ").all(|branch| {
        let upper = branch.to_ascii_uppercase();
        // Match GPL / AGPL without matching LGPL.
        upper
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
            .any(|tok| tok.starts_with("GPL") || tok.starts_with("AGPL"))
    })
}

#[test]
fn workspace_licenses_match_the_split() {
    // ADR 0014: the editor crates are GPL-3.0-only; every runtime crate,
    // test tool, and template game is MIT OR Apache-2.0.
    let graph = graph();
    for id in &graph.workspace {
        let name = &graph.names[id];
        let license = graph.licenses[id].as_deref();
        let expected = if EDITOR_GPL_CRATES.contains(&name.as_str()) {
            Some("GPL-3.0-only")
        } else {
            Some("MIT OR Apache-2.0")
        };
        assert_eq!(
            license, expected,
            "workspace crate {name} has unexpected license {license:?} (expected {expected:?})"
        );
    }
}

#[test]
fn permissive_crates_never_depend_on_gpl_crates() {
    // ADR 0014: MIT OR Apache-2.0 crates (runtime, games, protocol, test
    // tooling) must never pull a GPL-only crate into their shipped closure.
    let graph = graph();
    for id in &graph.workspace {
        let name = &graph.names[id];
        if EDITOR_GPL_CRATES.contains(&name.as_str()) {
            continue;
        }
        let gpl_deps: Vec<_> = graph
            .closure_ids(name)
            .into_iter()
            .filter_map(|dep_id| {
                let lic = graph.licenses[&dep_id].as_deref()?;
                requires_gpl(lic).then(|| format!("{} ({lic})", graph.names[&dep_id]))
            })
            .collect();
        assert!(gpl_deps.is_empty(), "permissive crate {name} must not depend on GPL crates: {gpl_deps:?}");
    }
}

#[test]
fn no_crate_depends_on_third_party_gpl_code() {
    // AGENTS.md: no GPL or AGPL dependencies anywhere, the GPL editor
    // included, so the editor can also be licensed commercially (ADR 0014's
    // CLA). A dependency without an SPDX `license` can't be checked, so it
    // fails too.
    let graph = graph();
    for id in &graph.workspace {
        let name = &graph.names[id];
        let bad: Vec<_> = graph
            .closure_ids(name)
            .into_iter()
            .filter(|dep_id| !graph.workspace.contains(dep_id))
            .filter_map(|dep_id| match graph.licenses[&dep_id].as_deref() {
                None => Some(format!("{} (no SPDX license)", graph.names[&dep_id])),
                Some(lic) if requires_gpl(lic) => Some(format!("{} ({lic})", graph.names[&dep_id])),
                Some(_) => None,
            })
            .collect();
        assert!(bad.is_empty(), "{name} depends on third-party code that is GPL or unchecked: {bad:?}");
    }
}

/// The repository's root directory.
fn repo_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn license_and_cla_workflow_name_the_editor_crates() {
    // ADR 0014: the GPL crates are listed in LICENSE (section 2), in the
    // CLA workflow's path check, and in EDITOR_GPL_CRATES. A crate added to
    // one but not the others would be licensed or checked wrongly.
    let expected: BTreeSet<String> = EDITOR_GPL_CRATES.iter().map(|s| (*s).to_owned()).collect();

    let license = std::fs::read_to_string(repo_root().join("LICENSE")).unwrap();
    let section = license
        .split("\n## 2.")
        .nth(1)
        .and_then(|rest| rest.split("\n## 3.").next())
        .expect("LICENSE has sections 2 and 3");
    let listed: BTreeSet<String> = section
        .lines()
        .filter_map(|l| l.trim().strip_prefix("- `crates/")?.strip_suffix('`').map(str::to_owned))
        .collect();
    assert_eq!(listed, expected, "LICENSE section 2's crates");

    let workflow = std::fs::read_to_string(repo_root().join(".github/workflows/cla.yml")).unwrap();
    let pattern = workflow
        .split("^crates/(")
        .nth(1)
        .and_then(|rest| rest.split(")/").next())
        .expect("cla.yml matches editor paths with ^crates/(a|b)/");
    let checked: BTreeSet<String> = pattern.split('|').map(str::to_owned).collect();
    assert_eq!(checked, expected, "cla.yml's editor path check");
}

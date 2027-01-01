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
    /// Our own crates: the workspace's, and the brick breaker sample, which is
    /// a workspace of its own.
    workspace: BTreeSet<String>,
    deps: HashMap<String, Vec<String>>,
    /// The root file of each library and binary of ours, with its
    /// crate's name.
    roots: Vec<(String, std::path::PathBuf)>,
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

        // Only a crate from elsewhere has a source.
        let is_ours = |p: &Value| p["source"].is_null();
        let mut workspace = BTreeSet::new();
        let mut names = HashMap::new();
        let mut licenses = HashMap::new();
        let mut roots = Vec::new();
        for p in meta["packages"].as_array().unwrap() {
            let id = p["id"].as_str().unwrap().to_owned();
            if is_ours(p) {
                workspace.insert(id.clone());
                for target in p["targets"].as_array().unwrap() {
                    let other = ["test", "example", "bench", "custom-build"];
                    let kinds = target["kind"].as_array().unwrap();
                    if !kinds.iter().any(|k| other.contains(&k.as_str().unwrap())) {
                        let name = p["name"].as_str().unwrap().to_owned();
                        roots.push((name, target["src_path"].as_str().unwrap().into()));
                    }
                }
            }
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
        Self { names, licenses, workspace, deps, roots }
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
        "backstage_edit",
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
fn only_the_editor_shares_textures() {
    // ADR 0002, option C: the stage makes them and the tools show them. Games
    // draw to their own window.
    let graph = graph();
    for (share, by) in [("backstage_share", "backstage_stage"), ("backstage_show", "backstage_tools")] {
        let used = cfg!(any(target_os = "linux", windows, target_os = "macos"));
        assert!(graph.closure(by).contains(share) || !used);
        for root in graph.workspace.iter().map(|id| graph.names[id].as_str()) {
            if root != share && root != by {
                assert_excludes(graph, root, &[share]);
            }
        }
    }
}

#[test]
fn nothing_ships_the_ui_test_driver() {
    // backstage_uidriver is a test tool: tests start it as a separate binary.
    let graph = graph();
    for root in [
        "backstage_core",
        "backstage_edit",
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
        "backstage_edit",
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
fn only_the_editor_links_editing() {
    // ADR 0004: commands, undo, and the on-stage edits are the editor's
    // (protocol, stage, and tools). Games and the player never carry them,
    // and core never comes to need them.
    let graph = graph();
    for root in [
        "backstage_core",
        "backstage_render",
        "backstage_audio",
        "backstage_script",
        "backstage_player",
        "backstage_web",
        "brick_breaker",
        "brick_breaker_project",
    ] {
        assert_excludes(graph, root, &["backstage_edit"]);
    }
}

#[test]
fn only_the_player_and_the_stage_link_audio() {
    // ADR 0012: decoding and the mixer are the player's, and the stage's to
    // listen to a sound with; the editor's tools never link audio.
    let graph = graph();
    for root in [
        "backstage_core",
        "backstage_edit",
        "backstage_protocol",
        "backstage_render",
        "backstage_script",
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
    // The document model, and the edits to it, are shared by several
    // processes and must stay headless.
    for root in ["backstage_core", "backstage_edit"] {
        assert_excludes(graph(), root, &["wgpu", "gtk4", "relm4", "lyon", "winit"]);
    }
}

#[test]
fn nothing_depends_on_a_game() {
    // Games (`games/*`) sit on top: they use the engine; the engine never
    // uses them.
    let graph = graph();
    for root in [
        "backstage_core",
        "backstage_edit",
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
        assert_excludes(graph, root, &["brick_breaker", "brick_breaker_project", "starter"]);
    }
}

/// The crates whose own code uses `unsafe`: the protocol crate and the UI
/// driver to map shared memory, the first also to call Windows for the editor,
/// `backstage_share` to call Vulkan, Direct3D 12, Metal, and IOSurface, and
/// `backstage_show` to call GTK, Direct3D 12, Vulkan, OpenGL, and IOSurface.
const UNSAFE_CRATES: &[&str] =
    &["backstage_protocol", "backstage_share", "backstage_show", "backstage_uidriver"];

/// Every other library and binary has the compiler refuse `unsafe`. The
/// attribute is in the source, not under `[lints]`, which would cover the
/// integration tests that need `unsafe` too.
#[test]
fn only_four_crates_may_use_unsafe() {
    let roots = &graph().roots;
    for name in UNSAFE_CRATES {
        assert!(roots.iter().any(|(n, _)| n == name), "no crate {name}");
    }
    for (name, path) in roots {
        let text = std::fs::read_to_string(path).unwrap();
        let forbids = text.lines().any(|line| line == "#![forbid(unsafe_code)]");
        let path = path.display();
        if UNSAFE_CRATES.contains(&name.as_str()) {
            assert!(!forbids, "{path} forbids `unsafe`, so take {name} out of UNSAFE_CRATES");
        } else {
            assert!(forbids, "{path} needs `#![forbid(unsafe_code)]`");
        }
    }
}

#[test]
fn games_are_runtime_crates() {
    // A game ships the player, not the editor, the test driver, or the
    // subset lint (its tests use that as a dev-dependency).
    for game in ["brick_breaker", "brick_breaker_project", "starter"] {
        assert_excludes(
            graph(),
            game,
            &["gtk4", "relm4", "backstage_tools", "backstage_uidriver", "backstage_script"],
        );
    }
}

const EDITOR_GPL_CRATES: &[&str] =
    &["backstage_tools", "backstage_stage", "backstage_svg", "backstage_share", "backstage_show"];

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

/// Workspace crates that are desktop/host-only (editor, stage subprocess,
/// SVG importer, edit commands, wire protocol, subset lint, Wayland UI test
/// driver, and the sample and the starter, which play their own folders); every other workspace crate (runtime crates and games) must stay
/// linted for `wasm32-unknown-unknown` in `scripts/check.sh`.
const HOST_ONLY_WORKSPACE_CRATES: &[&str] = &[
    "backstage_edit",
    "backstage_protocol",
    "backstage_script",
    "backstage_share",
    "backstage_show",
    "backstage_stage",
    "backstage_svg",
    "backstage_tools",
    "backstage_uidriver",
    "brick_breaker_project",
    "starter",
];

/// Extracts every Fedora release number (`Fedora 45`, `fedora:45`,
/// `:fedora45-...`) mentioned in `text`, ignoring placeholders like
/// `fedora:<N>`, so wording tweaks around the version don't break CI while any
/// stale release number anywhere in the file still fails.
fn fedora_releases(text: &str) -> BTreeSet<String> {
    let lower = text.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut found = BTreeSet::new();
    let mut i = 0;
    while let Some(pos) = lower[i..].find("fedora") {
        let start = i + pos;
        let at_word_start = start == 0 || !bytes[start - 1].is_ascii_alphabetic();
        i = start + "fedora".len();
        if !at_word_start {
            continue;
        }
        let rest = lower[i..].strip_prefix(':').unwrap_or(&lower[i..]);
        let rest = if rest.len() < lower[i..].len() { rest } else { rest.trim_start() };
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if !digits.is_empty() {
            found.insert(digits);
        }
    }
    found
}

#[test]
fn fedora_release_matches_across_ci_and_docs() {
    assert_eq!(
        fedora_releases("immutable, Fedora 45 (:fedora45-abc, fedora:<N>, on Fedora, 3 jobs)"),
        BTreeSet::from(["45".to_owned()])
    );

    let root = repo_root();
    let dockerfile = std::fs::read_to_string(root.join(".github/ci-container/Dockerfile")).unwrap();
    let release = dockerfile
        .lines()
        .find_map(|l| l.trim().strip_prefix("FROM fedora:"))
        .expect("Dockerfile has FROM fedora:<N>")
        .trim();
    assert!(release.chars().all(|c| c.is_ascii_digit()), "unexpected Fedora tag {release:?}");
    let expected = BTreeSet::from([release.to_owned()]);

    let agents = std::fs::read_to_string(root.join("AGENTS.md")).unwrap();
    assert_eq!(
        fedora_releases(&agents),
        expected,
        "AGENTS.md Fedora release mentions do not match Dockerfile's fedora:{release}"
    );

    let testing = std::fs::read_to_string(root.join("docs/testing.md")).unwrap();
    assert_eq!(
        fedora_releases(&testing),
        expected,
        "docs/testing.md Fedora release mentions do not match Dockerfile's fedora:{release}"
    );
}

#[test]
fn windows_gvsbuild_version_matches_cache_key_and_docs() {
    let root = repo_root();
    let windows = std::fs::read_to_string(root.join(".github/workflows/windows.yml")).unwrap();
    let ver = windows
        .split("gvsbuild==")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .expect("windows.yml pins gvsbuild==<ver>");
    let cache_prefix = format!("gtk4-gvsbuild-{ver}-");
    assert!(
        windows.contains(&cache_prefix),
        "windows.yml GTK_CACHE_KEY must include {cache_prefix:?} so bumping gvsbuild invalidates the GTK cache"
    );

    let setup = std::fs::read_to_string(root.join("docs/dev-setup.md")).unwrap();
    assert!(
        setup.contains(&format!("gvsbuild=={ver}")),
        "docs/dev-setup.md gvsbuild version must match windows.yml's gvsbuild=={ver}"
    );
}

#[test]
fn wasm_bindgen_version_matches_docs() {
    let root = repo_root();
    let cargo_toml = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let ver = cargo_toml
        .lines()
        .find_map(|l| l.trim().strip_prefix("wasm-bindgen = \"")?.strip_suffix('"'))
        .expect("Cargo.toml pins wasm-bindgen = \"<ver>\"");
    let setup = std::fs::read_to_string(root.join("docs/dev-setup.md")).unwrap();
    assert!(
        setup.contains(&format!("wasm-bindgen-cli@{ver}")),
        "docs/dev-setup.md must name wasm-bindgen-cli@{ver} to match Cargo.toml"
    );
    // Web CI reads it, and pins only the download's checksum.
    let web = std::fs::read_to_string(root.join(".github/workflows/web.yml")).unwrap();
    assert!(
        web.contains("Cargo.lock)") && !web.contains(ver),
        "web.yml must take wasm-bindgen's version from Cargo.lock, not name {ver}"
    );
}

#[test]
fn wasm_clippy_covers_every_web_capable_workspace_crate() {
    let check_sh = std::fs::read_to_string(repo_root().join("scripts/check.sh")).unwrap();
    let wasm_block = check_sh
        .split("cargo clippy --target wasm32-unknown-unknown")
        .nth(1)
        .and_then(|rest| rest.split("--bins").next())
        .expect("scripts/check.sh has a wasm32-unknown-unknown clippy command");
    let mut linted = BTreeSet::new();
    let mut tokens = wasm_block.split_whitespace();
    while let Some(tok) = tokens.next() {
        if tok == "-p"
            && let Some(pkg) = tokens.next()
        {
            linted.insert(pkg.to_owned());
        }
    }

    let host_only: BTreeSet<String> = HOST_ONLY_WORKSPACE_CRATES.iter().map(|s| (*s).to_owned()).collect();
    let graph = graph();
    let expected_web: BTreeSet<String> = graph
        .workspace
        .iter()
        .map(|id| graph.names[id].clone())
        .filter(|name| !host_only.contains(name))
        .collect();
    assert_eq!(
        linted, expected_web,
        "scripts/check.sh wasm32 clippy crates must match non-host-only workspace crates (update scripts/check.sh or HOST_ONLY_WORKSPACE_CRATES)"
    );
}

/// Integration test targets (`(crate, stem)` for `tests/<stem>.rs`) that render
/// against Linux/lavapipe reference images (on local Mac hardware they run via
/// `scripts/check.sh`). What happens in `brick_breaker`'s replays is its
/// `replay` test, which every platform runs.
const LAVAPIPE_GOLDEN_TESTS: &[(&str, &str)] =
    &[("backstage_render", "golden"), ("backstage_svg", "render"), ("brick_breaker", "replay_frames")];

/// `backstage_audio`'s `golden` shares its target stem with
/// `backstage_render`'s `golden`, so Windows and macOS CI run it via a separate
/// `--test golden sounds_as_it_did` invocation.
const AUDIO_GOLDEN_FILTERED_TESTS: &[(&str, &str)] = &[("backstage_audio", "golden")];

/// Ignored Wayland `cage` smoke harnesses run only by `scripts/check.sh smoke`.
const IGNORED_CAGE_SMOKE_TESTS: &[(&str, &str)] = &[
    ("backstage_player", "player_smoke"),
    ("backstage_tools", "smoke"),
    ("backstage_tools", "ui_smoke"),
    ("brick_breaker", "smoke"),
    ("starter", "smoke"),
];

/// GPU integration tests that run on Linux (lavapipe), Windows (DX12 WARP), or
/// both, but not on hosted macOS VMs (which have no Metal adapter).
const GPU_STAGE_INTEGRATION_TESTS: &[(&str, &str)] = &[
    ("backstage_share", "share_windows"),
    ("backstage_stage", "stage_protocol"),
    ("backstage_tools", "supervisor"),
];

fn parse_workflow_test_targets(yaml: &str) -> BTreeSet<String> {
    let mut targets = BTreeSet::new();
    let mut tokens = yaml.split_whitespace();
    while let Some(tok) = tokens.next() {
        if tok == "--test"
            && let Some(name) = tokens.next()
            && name != "golden"
        {
            targets.insert(name.to_owned());
        }
    }
    targets
}

#[test]
fn windows_and_macos_ci_cover_every_non_lavapipe_integration_test() {
    let root = repo_root();
    let mut all_tests = BTreeSet::new();
    for group in ["crates", "games"] {
        for member in std::fs::read_dir(root.join(group)).unwrap() {
            let member_path = member.unwrap().path();
            let Some(crate_name) = member_path.file_name().and_then(|n| n.to_str()) else { continue };
            let Ok(entries) = std::fs::read_dir(member_path.join("tests")) else { continue };
            for entry in entries {
                let path = entry.unwrap().path();
                if path.extension().and_then(|e| e.to_str()) == Some("rs")
                    && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                {
                    all_tests.insert((crate_name.to_owned(), stem.to_owned()));
                }
            }
        }
    }

    for &(pkg, stem) in LAVAPIPE_GOLDEN_TESTS
        .iter()
        .chain(AUDIO_GOLDEN_FILTERED_TESTS)
        .chain(IGNORED_CAGE_SMOKE_TESTS)
        .chain(GPU_STAGE_INTEGRATION_TESTS)
    {
        assert!(
            all_tests.contains(&(pkg.to_owned(), stem.to_owned())),
            "CI exemption ({pkg:?}, {stem:?}) does not match any tests/{stem}.rs file"
        );
    }

    let skipped_everywhere: BTreeSet<(&str, &str)> = LAVAPIPE_GOLDEN_TESTS
        .iter()
        .chain(AUDIO_GOLDEN_FILTERED_TESTS)
        .chain(IGNORED_CAGE_SMOKE_TESTS)
        .copied()
        .collect();
    let skipped_everywhere_stems: BTreeSet<&str> = skipped_everywhere.iter().map(|&(_, s)| s).collect();

    let windows_pairs: Vec<&(String, String)> =
        all_tests.iter().filter(|(c, s)| !skipped_everywhere.contains(&(c.as_str(), s.as_str()))).collect();
    for (pkg, stem) in &windows_pairs {
        assert!(
            !skipped_everywhere_stems.contains(stem.as_str()),
            "{pkg}/tests/{stem}.rs shares its `--test {stem}` target name with a skipped/filtered integration test, so `cargo test --workspace --test` cannot select one without the other; rename {pkg}/tests/{stem}.rs"
        );
    }
    let expected_windows: BTreeSet<String> = windows_pairs.iter().map(|(_, s)| s.clone()).collect();

    let gpu_stage: BTreeSet<(&str, &str)> = GPU_STAGE_INTEGRATION_TESTS.iter().copied().collect();
    let macos_skipped_stems: BTreeSet<&str> =
        skipped_everywhere_stems.union(&gpu_stage.iter().map(|&(_, s)| s).collect()).copied().collect();
    let macos_pairs: Vec<&&(String, String)> =
        windows_pairs.iter().filter(|(c, s)| !gpu_stage.contains(&(c.as_str(), s.as_str()))).collect();
    for (pkg, stem) in &macos_pairs {
        assert!(
            !macos_skipped_stems.contains(stem.as_str()),
            "{pkg}/tests/{stem}.rs shares its `--test {stem}` target name with a GPU stage integration test skipped on macOS; rename {pkg}/tests/{stem}.rs"
        );
    }
    let expected_macos: BTreeSet<String> = macos_pairs.iter().map(|(_, s)| s.clone()).collect();

    let windows = std::fs::read_to_string(root.join(".github/workflows/windows.yml")).unwrap();
    assert!(
        windows.contains("--test golden sounds_as_it_did"),
        "windows.yml must run backstage_audio's golden tests (`--test golden sounds_as_it_did`)"
    );
    assert_eq!(
        parse_workflow_test_targets(&windows),
        expected_windows,
        "windows.yml `--test` list drifted from `tests/*.rs` (update windows.yml or the classification constants above)"
    );

    let macos = std::fs::read_to_string(root.join(".github/workflows/macos.yml")).unwrap();
    assert!(
        macos.contains("--test golden sounds_as_it_did"),
        "macos.yml must run backstage_audio's golden tests (`--test golden sounds_as_it_did`)"
    );
    assert_eq!(
        parse_workflow_test_targets(&macos),
        expected_macos,
        "macos.yml `--test` list drifted from `tests/*.rs` (update macos.yml or the classification constants above)"
    );
}

/// `PROPTEST_CASES` has to reach every random test, and the weekly run has to
/// include it (`docs/testing.md`, "Random tests").
#[test]
fn the_weekly_run_covers_every_random_test() {
    fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }
    let root = repo_root();
    let check = std::fs::read_to_string(root.join("scripts/check.sh")).unwrap();
    let mut files = Vec::new();
    sources(&root.join("crates"), &mut files);
    sources(&root.join("games"), &mut files);
    let mut random = 0;
    for path in files.iter().filter(|p| !p.ends_with("dependency_boundaries.rs")) {
        let text = std::fs::read_to_string(path).unwrap();
        for (at, call) in text.match_indices("with_cases(") {
            let count = &text[at + call.len()..];
            assert!(
                count.starts_with("cases("),
                "{}: use `with_cases(cases(n))` (backstage_edit::test_util), so PROPTEST_CASES can raise it",
                path.display()
            );
        }
        if !text.contains("proptest!") && !text.contains("TestRunner::new") {
            continue;
        }
        random += 1;
        // The libraries' own tests all run.
        if !path.components().any(|c| c.as_os_str() == "src") {
            let target = format!("--test {}", path.file_stem().unwrap().to_str().unwrap());
            assert!(
                check.contains(&target),
                "scripts/check.sh random must run {} (`{target}`)",
                path.display()
            );
        }
    }
    assert!(random > 5, "found only {random} files with random tests");
}

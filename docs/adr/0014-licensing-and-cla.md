# ADR 0014: Split licensing and an editor-only CLA

**Status:** Accepted (2026-12-17). Replaces the placeholder all-rights-reserved
notice in `LICENSE`.

## Context
Backstage2D has two distinct halves that are already separated by crate
boundaries (`crates/backstage_tools/tests/dependency_boundaries.rs`):
- The **runtime side** (`backstage_core`, `backstage_render`,
  `backstage_audio`, `backstage_player`, `backstage_web`, `backstage_script`,
  `backstage_protocol`, plus `backstage_uidriver`, template games in `games/`,
  and `samples/`), which ships inside users' games and web bundles.
- The **editor side** (`backstage_tools`, `backstage_stage`, `backstage_svg`),
  the standalone visual authoring application.

We want:
1. Creators and studios to ship closed-source desktop, web, and console games
   with zero royalty, zero copyleft obligations, and zero legal friction.
2. The editor's source to stay open, with improvements to redistributed forks
   shared back in the open rather than quietly rebranded.
3. The option to package the editor for restricted distribution channels (such
   as app stores or proprietary SDK integrations), offer commercial
   dual-licensing to partners who want to embed the editor, or change the
   editor's license later if needed.
4. No unnecessary friction for contributors fixing bugs in the permissive
   runtime.

## Decision

### 1. Runtime, templates, samples, and test tooling: `MIT OR Apache-2.0`
`backstage_core`, `backstage_render`, `backstage_audio`, `backstage_player`,
`backstage_web`, `backstage_script`, `backstage_protocol`,
`backstage_uidriver`, `games/*`, `samples/`, `docs/`, and `scripts/` are
dual-licensed under `MIT OR Apache-2.0` (standard Rust ecosystem terms).

- **No CLA is required** for contributions that touch only these paths.
  Permissive `MIT OR Apache-2.0` terms already permit proprietary console SDK
  ports (Nintendo Switch, PlayStation, Xbox) and closed-source commercial
  games without contributor relicensing rights.
- User-created art, `.bs2d` projects, `.bs2m` movies, and compiled games carry
  no GPL obligations and no royalties.

### 2. Editor crates: `GPL-3.0-only`
`backstage_tools`, `backstage_stage`, and `backstage_svg` are licensed under
`GPL-3.0-only`.

- **Why GPLv3 rather than GPLv2-only:** Rust dependencies in the workspace
  include Apache-2.0 crates, which are compatible with GPLv3 and incompatible
  with GPLv2-only. Dynamic linking against LGPL-2.1+ GTK 4 and MPL-2.0 crates
  is compatible with GPLv3.
- **Why GPLv3 rather than MIT:** Prevents proprietary rebranding or closed
  embedding of the editor without a commercial license, while keeping the
  editor free to use, study, and modify—including private in-house studio
  modifications (which are not distribution).

### 3. Editor-only Harmony-style inbound CLA
Contributions touching `crates/backstage_tools/`, `crates/backstage_stage/`,
or `crates/backstage_svg/` require signing [CLA.md](../../CLA.md), an
individual/entity inbound Contributor License Agreement adapted from Harmony
CLA v1.0.

- **Contributors retain copyright ownership** and grant Kevin Newman a
  perpetual, irrevocable copyright and patent license including the right to
  sublicense under alternative or commercial licenses (conditioned on also
  licensing the contribution under the project's outbound open-source license
  in effect on the submission date).
- **Path-scoped enforcement:** `.github/workflows/cla.yml` inspects PR file
  paths via the GitHub API (never checking out untrusted fork code under
  `pull_request_target`) and runs `contributor-assistant/github-action` only
  when an editor crate is modified. Runtime-only PRs pass automatically.

### 4. Automated boundary enforcement
`crates/backstage_tools/tests/dependency_boundaries.rs` verifies via
`cargo metadata` that:
- Every workspace crate declares its expected SPDX license (`GPL-3.0-only` for
  editor crates, `MIT OR Apache-2.0` for everything else).
- No `MIT OR Apache-2.0` workspace crate transitively depends on any GPL-only
  crate (workspace or third-party).

## Consequences
- Every crate's `Cargo.toml` declares an explicit `license` instead of
  inheriting a single root `license-file`.
- The root [LICENSE](../../LICENSE) summarizes the split and points to the
  verbatim texts (`LICENSE-MIT`, `LICENSE-APACHE`, `LICENSE-GPL-3.0`) and
  third-party asset notices (`assets/fonts/atkinson-hyperlegible-next/OFL.txt`).
- Before enabling branch protection on the `Editor CLA check` job, an
  unprotected `cla-signatures` branch must exist on GitHub so CLA Assistant
  Lite can store `cla/signatures.json` off `main`.

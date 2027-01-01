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
- The **editor side** (`backstage_tools`, `backstage_stage`, `backstage_svg`,
  and since 2026-12-30 `backstage_share` and `backstage_show`),
  the standalone visual authoring application.

We want:
1. Creators and studios to ship closed-source desktop, web, and console games
   with zero royalty, zero copyleft obligations, and zero legal friction.
2. The editor's source to stay open, with improvements to redistributed forks
   shared back in the open rather than shipped closed.
3. The option to package the editor for restricted distribution channels (such
   as app stores or proprietary SDK integrations), offer commercial
   dual-licensing to partners who want to embed the editor, or change the
   editor's license later if needed.
4. No unnecessary friction for contributors fixing bugs in the permissive
   runtime.

## Decision

### 1. Runtime, templates, samples, and test tooling: `MIT OR Apache-2.0`
`backstage_core`, `backstage_edit` (since 2026-12-24),
`backstage_render`, `backstage_audio`, `backstage_player`,
`backstage_web`, `backstage_script`, `backstage_protocol`,
`backstage_uidriver`, `games/*`, `samples/`, `web/`, `docs/`, and `scripts/`
are dual-licensed under `MIT OR Apache-2.0` (standard Rust ecosystem terms).
So is everything else not named as an editor crate: `LICENSE` makes this the
default, so a new folder is never left unlicensed. `web/` matters most, since
its pages are copied into every published web bundle.

- **No CLA is required** for contributions that touch only these paths.
  Permissive `MIT OR Apache-2.0` terms already permit proprietary console SDK
  ports (Nintendo Switch, PlayStation, Xbox) and closed-source commercial
  games without contributor relicensing rights.
- User-created art, `.bs2d` projects, `.bs2m` movies, and compiled games carry
  no GPL obligations and no royalties. Whatever the editor itself writes
  into a project or its output (starter templates, generated code, the web
  player's pages) is licensed `MIT OR Apache-2.0`, so GPL text never reaches
  users' work through the editor.

### 2. Editor crates: `GPL-3.0-only`
`backstage_tools`, `backstage_stage`, `backstage_svg`, `backstage_share`, and
`backstage_show` are licensed under `GPL-3.0-only`.

- **A new crate that only supports the editor is GPL** (Kevin, 2026-12-30).
  `backstage_edit` and `backstage_protocol` stay as they were decided above.

- **Why GPLv3 rather than GPLv2-only:** Rust dependencies in the workspace
  include Apache-2.0 crates, which are compatible with GPLv3 and incompatible
  with GPLv2-only. Dynamic linking against LGPL-2.1+ GTK 4 and MPL-2.0 crates
  is compatible with GPLv3.
- **Why GPLv3 rather than MIT:** anyone who distributes the editor, or a
  modified one, must share its source under the GPL, so it can't be shipped
  closed or embedded in a closed product without a commercial license. It
  stays free to use, study, and modify, including private in-house studio
  modifications (which are not distribution).
- **What the GPL doesn't do:** it doesn't stop a fork from renaming or
  rebranding the editor, nor stop it from using our name. That's trademark
  law: protecting the Backstage2D name and logo would take a trademark
  policy, which is separate from this decision and not written yet.
- **No GPL dependencies, even here:** the editor being GPL doesn't make GPL
  or AGPL dependencies acceptable in it. The CLA exists so the editor can
  also be licensed commercially, and one third-party GPL crate would rule
  that out.

### 3. Editor-only inbound CLA: Harmony's, verbatim
Contributions touching `crates/backstage_tools/`, `crates/backstage_stage/`,
`crates/backstage_svg/`, `crates/backstage_share/`, or `crates/backstage_show/` require signing [CLA.md](../../CLA.md): the
Harmony Individual Contributor License Agreement (HA-CLA-I) v1.0, used
verbatim, with its blanks filled in, Option Five as the outbound license,
and New York law (where the project is run). Harmony's text is licensed CC
BY 3.0, so CLA.md credits it.

- **Why verbatim:** a standard text is one contributors and their employers
  may already have reviewed, and editing it risks changing its meaning. A
  hand adaptation tried first had dropped one of the contributor's
  protections: the patent license's condition on the outbound license.
  Anything project-specific (the scope, how to sign, what to do with work
  you didn't write) goes in the blanks, the non-binding summary, and
  `CONTRIBUTING.md`.
- **Individual version only:** someone contributing for an employer asks for
  Harmony's entity version (HA-CLA-E), filled in the same way.
- **Not yet reviewed by a lawyer.** It should be before the editor is
  licensed commercially, which is what relies on it.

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
- No crate, the editor's included, depends on third-party GPL or AGPL code,
  or on a crate without an SPDX license to check.
- `LICENSE`, the CLA workflow's path check, and the test's own list name the
  same editor crates.

## Consequences
- Every crate's `Cargo.toml` declares an explicit `license` instead of
  inheriting a single root `license-file`.
- The root [LICENSE](../../LICENSE) summarizes the split and points to the
  verbatim texts (`LICENSE-MIT`, `LICENSE-APACHE`, `LICENSE-GPL-3.0`) and
  third-party asset notices (`assets/fonts/atkinson-hyperlegible-next/OFL.txt`).
- Before enabling branch protection on the `Editor CLA` check, a
  `cla-signatures` branch must exist on GitHub so CLA Assistant Lite can
  store `cla/signatures.json` off `main`. The bot pushes to it directly, so
  its rules may block deletion and force pushes, but must not require pull
  requests or status checks, or restrict updates.

# Contributing to Backstage2D

Thanks for your interest in Backstage2D.

## Licensing & Contributor License Agreement (CLA)

Backstage2D uses a split license (see [LICENSE](LICENSE) and
[ADR 0014](docs/adr/0014-licensing-and-cla.md)):

| Area | Paths | License | CLA required? |
|---|---|---|---|
| Runtime, templates, samples, test tooling, docs | `crates/backstage_core`, `backstage_edit`, `backstage_render`, `backstage_audio`, `backstage_player`, `backstage_web`, `backstage_script`, `backstage_protocol`, `backstage_uidriver`, `games/`, `samples/`, `docs/`, `scripts/` | `MIT OR Apache-2.0` | **No** |
| Visual editor | `crates/backstage_tools`, `crates/backstage_stage`, `crates/backstage_svg`, `crates/backstage_share`, `crates/backstage_show` | `GPL-3.0-only` | **Yes** ([CLA.md](CLA.md)) |

### How the CLA check works
- **Runtime / template / docs PRs:** No CLA is needed. Your contribution is
  accepted under `MIT OR Apache-2.0` (with Apache-2.0 Section 5 applying).
  The automated CLA check detects that no editor crates were touched and
  passes automatically.
- **Editor PRs:** If your PR modifies files under `crates/backstage_tools/`,
  `crates/backstage_stage/`, `crates/backstage_svg/`, `crates/backstage_share/`,
  or `crates/backstage_show/`, the PR check asks
  you to sign [CLA.md](CLA.md) by leaving a confirmation comment on the PR.
  You retain copyright ownership of your code; the CLA grants Kevin Newman
  the right to distribute the editor under GPLv3 as well as alternative or
  commercial licenses (for example, app store packaging or commercial
  dual-licensing).
- **Mixed PRs:** If a PR touches both runtime and editor crates, the editor
  CLA check applies. If you only wish to contribute under `MIT OR Apache-2.0`
  without signing the CLA, split the runtime changes into a separate PR.

### Signing the editor CLA
When a pull request touches an editor crate, the **Editor CLA** check posts
a comment asking you to sign. Read [CLA.md](CLA.md), then reply on the pull
request with exactly:

> I have read the CLA Document and I hereby sign the CLA

The check records your GitHub account and the date, and passes. You sign
once; later pull requests find your signature. To run the check again
without signing, comment `recheck`. If you contribute as part of your job,
ask first for the entity version of the agreement.

### Work you didn't write
If a contribution includes anything you didn't write yourself (code, art,
fonts, or text copied or adapted from elsewhere, including generated code
you can't vouch for):
- say so in the pull request description, naming the source, its author,
  and its license, plus any patents, trademarks, or other restrictions you
  know of;
- mark it in the files themselves where it lives (a comment naming the
  source and license, or the license file beside an asset); and
- use only work whose license fits the part it goes into: `MIT OR
  Apache-2.0`-compatible terms anywhere, and no GPL or AGPL code anywhere
  (LGPL and MPL dependencies are fine).

## Before opening a pull request

1. Read [docs/architecture.md](docs/architecture.md), the relevant spec in
   `docs/specs/`, and any relevant ADRs in `docs/adr/`.
2. Run the full check suite locally (requires GTK 4 dev files; see
   [docs/dev-setup.md](docs/dev-setup.md)):
   ```sh
   scripts/check.sh
   ```
3. Keep tests in the right tier ([docs/testing.md](docs/testing.md)) and keep
   docs current with behavior changes.

## Merging

This is a guide for whoever merges, person or coding agent. It asks for
judgement: pick what leaves the history most useful to the next reader.

- **Usually, rebase and fast-forward.** Rebase the branch onto `main`, and
  tidy it into a logical set of commits where that's reasonable: review fixes
  folded into the commits they fix, each commit making sense on its own.
- **Squash** when the pull request is really one change, and its separate
  commits only show how it got there. Do it on GitHub, never locally.
- **Use a merge commit** when you want to be able to revert a larger set of
  commits from a pull request easily, as one.

To squash, use GitHub's "Squash and merge", or the same thing from a shell:

```sh
gh pr merge <number> --squash --match-head-commit <sha> --subject "<title> (#<number>)" --body-file <file>
```

GitHub signs the commit, so it shows as verified, and the pull request keeps
its commits and review history. Don't squash locally and force-push first: it
gains nothing, rewrites the branch under anyone using it, and runs CI again.
Write the message for the finished change (GitHub's default lists every
commit's message), and keep any `Co-authored-by` lines. `<sha>` is the commit
that was reviewed and passed CI; the merge is refused if the branch has moved.

To fast-forward several commits, once the checks pass on the rebased branch:

```sh
git fetch && git rebase origin/main && git push --force-with-lease   # on the branch
gh pr checks --watch
git switch main && git merge --ff-only origin/main
git merge --ff-only <branch> && git push
```

GitHub then marks the pull request merged. Its own "Rebase and merge" button
recreates the commits without their signatures, so fast-forward locally
instead. (That is only about rebasing: its squash button is the one to use.)
Rebasing a contributor's branch for them also replaces their signatures; ask
them to do it if that matters.

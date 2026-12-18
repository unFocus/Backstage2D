@AGENTS.md

# Claude Code only

`AGENTS.md` holds the project's instructions for every coding agent
(Claude Code, Antigravity, OpenCode). Put shared rules there; this file
is for notes that only apply to Claude Code.

- **Planning:** "plan each step first" means plan mode (`EnterPlanMode`,
  then `ExitPlanMode` for approval), or the plan sidebar in sessions that
  have one instead.
- **Long runs:** run `gh pr checks --watch`, `gh run watch`,
  `scripts/check.sh`, and slow `cargo test` runs in the background and
  wait for the notification rather than polling.
- **Screenshots** from headless `cage` sessions or `spectacle`: read the
  PNG with the Read tool to look at it before blessing goldens or
  calling a visual change done.
- **Memory** (the per-project memory directory) is for the user's
  preferences and decisions that aren't in the repo. Project facts that
  other agents also need belong in `AGENTS.md` or `docs/`.

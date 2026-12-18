#!/usr/bin/env bash
# Runs every automated check: formatting, lints, unit + integration +
# regression tests, and the headless UI smoke test. See docs/testing.md.
#
# Usage: scripts/check.sh [lint] [test] [smoke]
# With no parts it runs them all, in that order. CI runs each part as its own
# parallel job.
set -euo pipefail
cd "$(dirname "$0")/.."

# Homebrew's pkgconf finds the GTK 4 dev files (docs/dev-setup.md).
if [[ -z "${PKG_CONFIG:-}" ]]; then
    for candidate in /opt/homebrew/bin/pkgconf /usr/local/bin/pkgconf /home/linuxbrew/.linuxbrew/bin/pkgconf; do
        if [[ -x "$candidate" ]]; then
            export PKG_CONFIG="$candidate"
            break
        fi
    done
fi
# Tests render on the software adapter (lavapipe): no GPU needed, deterministic.
export BACKSTAGE_WGPU_FALLBACK=1
# Tests play no sound through the speakers (the mixer is tested offline).
export BACKSTAGE_AUDIO=off

step() { printf '\n==> %s\n' "$*"; }

parts=("$@")
if [[ ${#parts[@]} -eq 0 ]]; then
    parts=(lint test smoke)
fi
for part in "${parts[@]}"; do
    case "$part" in
        lint | test | smoke) ;;
        *)
            echo "error: unknown part '$part' (expected lint, test, or smoke)" >&2
            exit 2
            ;;
    esac
done
wants() {
    local p
    for p in "${parts[@]}"; do
        [[ "$p" == "$1" ]] && return 0
    done
    return 1
}

if wants lint; then
step "cargo fmt --check"
cargo fmt --all --check

step "cargo clippy"
cargo clippy --workspace --all-targets --locked -- -D warnings

if rustup target list --installed | grep -qx wasm32-unknown-unknown; then
    step "cargo clippy (wasm32-unknown-unknown)"
    cargo clippy --target wasm32-unknown-unknown --locked \
        -p backstage_core -p backstage_render -p backstage_audio -p backstage_player -p backstage_web -p brick_breaker \
        --bins --lib -- -D warnings
elif [[ -n "${CI:-}" ]]; then
    echo "error: wasm32-unknown-unknown target must be installed in CI" >&2
    exit 1
else
    step "skipping wasm32-unknown-unknown clippy (install with: rustup target add wasm32-unknown-unknown)"
fi
fi

if wants test; then
step "cargo test"
cargo test --workspace --locked
fi

if ! wants smoke; then
    :
elif [[ "$(uname -s)" == "Linux" ]]; then
    step "UI smoke tests (headless cage): editor, player, and the brick breaker"
    cargo test -p backstage_tools --test ui_smoke --locked -- --ignored
    cargo test -p backstage_player --test player_smoke --locked -- --ignored
    cargo test -p brick_breaker --test smoke --locked -- --ignored
else
    step "skipping headless cage UI smoke tests on $(uname -s) (Linux/Wayland only)"
fi

step "all checks passed (${parts[*]})"

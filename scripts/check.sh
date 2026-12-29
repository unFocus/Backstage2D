#!/usr/bin/env bash
# Runs every automated check: formatting, lints, unit + integration +
# regression tests, and the headless UI smoke test. See docs/testing.md.
#
# Usage: scripts/check.sh [lint] [test] [smoke]
# With no parts it runs them all, in that order. CI runs each part as its own
# parallel job.
#
# `scripts/check.sh random` isn't one of them: it runs the random tests
# (proptests) with far more cases, which takes about 10 minutes. CI does it
# weekly (docs/testing.md#random-tests).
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
# Headless Wayland (cage) and wgpu need a private XDG_RUNTIME_DIR when run
# outside a desktop login session (containers, sandboxes). Use `mktemp -d` so
# the directory is newly created, `0700`, and owned by us, and prefer `/tmp`
# when `TMPDIR` is long so Unix socket paths stay under the 107-byte limit.
if [[ -z "${XDG_RUNTIME_DIR:-}" || ! -d "${XDG_RUNTIME_DIR}" ]]; then
    xdg_base="${TMPDIR:-/tmp}"
    if (( ${#xdg_base} > 45 )) && [[ -d /tmp && -w /tmp ]]; then
        xdg_base=/tmp
    fi
    XDG_RUNTIME_DIR="$(mktemp -d "${xdg_base}/bs2d-xdg.XXXXXX")"
    chmod 0700 "$XDG_RUNTIME_DIR"
    export XDG_RUNTIME_DIR
    trap 'rm -rf "$XDG_RUNTIME_DIR"' EXIT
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
        lint | test | smoke | random) ;;
        *)
            echo "error: unknown part '$part' (expected lint, test, smoke, or random)" >&2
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
# The sample's game code is a workspace of its own.
cargo clippy -p brick_breaker_project --locked -- -D warnings

if rustup target list --installed | grep -qx wasm32-unknown-unknown; then
    step "cargo clippy (wasm32-unknown-unknown)"
    cargo clippy --target wasm32-unknown-unknown --locked \
        -p backstage_core -p backstage_render -p backstage_audio -p backstage_player -p backstage_web -p brick_breaker \
        --bins --lib -- -D warnings
    cargo clippy --target wasm32-unknown-unknown --locked -p brick_breaker --test replay -- -D warnings
    cargo clippy --target wasm32-unknown-unknown --locked -p backstage_audio --test limits -- -D warnings
elif [[ -n "${CI:-}" ]]; then
    echo "error: wasm32-unknown-unknown target must be installed in CI" >&2
    exit 1
else
    step "skipping wasm32-unknown-unknown clippy (install with: rustup target add wasm32-unknown-unknown)"
fi
fi

if wants test; then
step "cargo test"
BACKSTAGE_PREBUILT_COMPANIONS=1 cargo test --workspace --locked

if rustup target list --installed | grep -qx wasm32-unknown-unknown && command -v node >/dev/null; then
    step "replays and sound limits (wasm32-unknown-unknown, in Node)"
    # Cargo splits this at spaces, so no $PWD, and runs it in the package's folder.
    CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER="node ../../scripts/wasm-test-runner.mjs" \
        cargo test --target wasm32-unknown-unknown --locked -p brick_breaker --test replay
    CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER="node ../../scripts/wasm-test-runner.mjs" \
        cargo test --target wasm32-unknown-unknown --locked -p backstage_audio --test limits
elif [[ -n "${CI:-}" ]]; then
    echo "error: the wasm32-unknown-unknown target and Node must be installed in CI" >&2
    exit 1
else
    step "skipping the wasm32-unknown-unknown tests (they need that Rust target and Node)"
fi
fi

if wants random; then
# Tests that discard some inputs may discard more of them in a longer run, and
# a failure is made smaller for at most five minutes, so it's always reported.
export PROPTEST_MAX_GLOBAL_REJECTS=100000
export PROPTEST_MAX_SHRINK_TIME=300000
failed=()
step "random tests, many cases"
# Every library, and each test in a `tests/` folder that uses proptest
# (dependency_boundaries.rs checks they're all here).
PROPTEST_CASES="${RANDOM_CASES:-20000}" BACKSTAGE_PREBUILT_COMPANIONS=1 \
    cargo test --workspace --locked --no-fail-fast --lib --test import || failed+=(random)
step "crashes and restarts, many cases"
PROPTEST_CASES="${RANDOM_CRASH_CASES:-5000}" BACKSTAGE_PREBUILT_COMPANIONS=1 \
    cargo test --workspace --locked --test crash || failed+=(crash)
if [[ ${#failed[@]} -gt 0 ]]; then
    echo "error: failed: ${failed[*]}. To repeat one, see docs/testing.md#random-tests." >&2
    exit 1
fi
fi

if ! wants smoke; then
    :
elif [[ "$(uname -s)" == "Linux" ]]; then
    step "UI smoke tests (headless cage): editor, player, and the brick breaker"
    # Build every binary and the three smoke test harnesses in the exact same
    # feature graph so `cargo test` below recompiles nothing (even under CI's
    # `CARGO_PROFILE_DEV_DEBUG=line-tables-only`) and spawns no nested builds.
    cargo build --workspace --locked --bins --test ui_smoke --test player_smoke --test smoke
    BACKSTAGE_PREBUILT_COMPANIONS=1 cargo test --workspace --locked \
        --test ui_smoke --test player_smoke --test smoke \
        -- --ignored
else
    step "skipping headless cage UI smoke tests on $(uname -s) (Linux/Wayland only)"
fi

step "all checks passed (${parts[*]})"

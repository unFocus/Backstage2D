#!/usr/bin/env bash
# Proves the time and rate maths in backstage_core for every input, with Kani
# (docs/testing.md#proofs). CI runs it weekly, never on a pull request.
#
#   scripts/kani.sh --install    install the pinned Kani (about 460 MB), then prove
#   scripts/kani.sh [args]       prove; args go to `cargo kani`, e.g. --harness NAME
set -euo pipefail
cd "$(dirname "$0")/.."

# Kani brings its own Rust toolchain, so a new version can change what compiles.
version=0.69.0

if [[ "${1:-}" == "--install" ]]; then
    shift
    cargo install --locked "kani-verifier@$version"
    cargo kani setup
fi
if ! found="$(cargo kani --version 2>/dev/null)" || [[ "$found" != *" $version"* ]]; then
    echo "error: this needs Kani $version (found: ${found:-none}). Run scripts/kani.sh --install" >&2
    exit 1
fi

# Its own target folder: Kani's compiler would make cargo rebuild everything.
CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target}/kani" \
    cargo kani -p backstage_core --output-format terse -Z unstable-options --harness-timeout 5m "$@"

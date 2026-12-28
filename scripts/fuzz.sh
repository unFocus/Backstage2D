#!/usr/bin/env bash
# Fuzzes our own loaders: movies, sounds, projects, the document log, and SVG
# import. See docs/testing.md#fuzzing. CI runs it weekly; nothing else needs it.
#
# Usage: scripts/fuzz.sh [target|all] [seconds each]
#
# Needs cargo-fuzz (`cargo install --locked cargo-fuzz@0.13.2`) and a C++
# compiler. Everything it makes is in target/fuzz: `corpus` (inputs that reached
# new code, kept for the next run) and `failures`.
set -euo pipefail
cd "$(dirname "$0")/.."

all=(movie movie_project sound project entry svg)
target="${1:-all}"
seconds="${2:-300}"
if [[ "$target" == all ]]; then
    targets=("${all[@]}")
elif [[ " ${all[*]} " == *" $target "* ]]; then
    targets=("$target")
else
    echo "error: unknown target '$target' (expected all, ${all[*]})" >&2
    exit 2
fi

if ! cargo fuzz --version >/dev/null 2>&1; then
    echo "error: cargo-fuzz is missing: cargo install --locked cargo-fuzz@0.13.2" >&2
    exit 1
fi
if [[ -z "${PKG_CONFIG:-}" && -x /home/linuxbrew/.linuxbrew/bin/pkgconf ]]; then
    export PKG_CONFIG=/home/linuxbrew/.linuxbrew/bin/pkgconf
fi
# libFuzzer is C++. Bazzite has no C++ compiler: use brew's LLVM, with its own
# standard library (`brew install llvm`).
llvm=/home/linuxbrew/.linuxbrew/opt/llvm
if [[ -z "${CXX:-}" ]] && ! command -v c++ >/dev/null && [[ -x "$llvm/bin/clang++" ]]; then
    export CXX="$llvm/bin/clang++" CXXFLAGS=-stdlib=libc++ CXXSTDLIB=c++
    export LIBRARY_PATH="$llvm/lib" LD_LIBRARY_PATH="$llvm/lib"
fi

out="$PWD/target/fuzz"
host="$(rustc -vV | sed -n 's/^host: //p')"
folder_of() { [[ "$1" == svg ]] && echo crates/backstage_svg/fuzz || echo fuzz; }

# The versions we ship; cargo drops what a fuzz crate doesn't use.
cp Cargo.lock fuzz/Cargo.lock
cp Cargo.lock crates/backstage_svg/fuzz/Cargo.lock

for t in "${targets[@]}"; do
    printf '\n==> building %s\n' "$t"
    # No sanitizer: the loaders are safe Rust, so what's looked for is panics,
    # hangs, and memory. That's faster, and works on stable Rust. --release leaves
    # the overflow checks to the profile in each Cargo.toml.
    cargo fuzz build --fuzz-dir "$(folder_of "$t")" --target-dir "$out/build" --release --sanitizer none "$t"
done
if [[ "${targets[*]}" != svg ]]; then
    rm -rf "$out/seeds"
    cargo run --quiet --manifest-path fuzz/Cargo.toml --target-dir "$out/build" --bin seeds -- "$out/seeds"
fi
mkdir -p "$out/seeds/svg"
cp crates/backstage_svg/tests/fixtures/{,fuzz/}*.svg "$out/seeds/svg/"
gzip -nc crates/backstage_svg/tests/fixtures/gradients.svg >"$out/seeds/svg/gradients.svgz"

failed=()
for t in "${targets[@]}"; do
    printf '\n==> fuzzing %s for %s s\n' "$t" "$seconds"
    mkdir -p "$out/corpus/$t" "$out/failures/$t"
    # Inputs of at most 64 KiB, each within 10 s and 2 GB.
    "$out/build/$host/release/$t" "$out/corpus/$t" "$out/seeds/$t" \
        -max_total_time="$seconds" -max_len=65536 -timeout=10 -rss_limit_mb=2048 \
        -artifact_prefix="$out/failures/$t/" -print_final_stats=1 || failed+=("$t")
done

if [[ ${#failed[@]} -gt 0 ]]; then
    echo
    echo "error: failed: ${failed[*]}. The inputs are in target/fuzz/failures/<target>/." >&2
    echo "To repeat one, and what to do with it: docs/testing.md#fuzzing." >&2
    exit 1
fi
printf '\n==> nothing found (%s)\n' "${targets[*]}"

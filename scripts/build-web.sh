#!/usr/bin/env bash
# Builds static WebGPU/WASM bundles for Backstage2D:
#
#   scripts/build-web.sh player [out-dir] [--movie file.bs2m]
#       Builds the generic .bs2m web player bundle (default: target/web/player).
#       If --movie is given, copies it as movie.bs2m beside index.html.
#
#   scripts/build-web.sh game <crate> [out-dir]
#       Builds a Rust game crate (e.g. brick_breaker) as a static web bundle
#       (default: target/web/<crate>).
#
# Serve any output folder locally with:
#   python3 -m http.server --directory <out-dir> 8080
set -euo pipefail
cd "$(dirname "$0")/.."

usage() {
    cat >&2 <<'EOF'
usage:
  scripts/build-web.sh player [out-dir] [--movie file.bs2m]
  scripts/build-web.sh game <crate> [out-dir]
EOF
    exit 2
}

if [[ $# -lt 1 ]]; then
    usage
fi

mode="$1"
shift

if ! rustup target list --installed | grep -qx wasm32-unknown-unknown; then
    echo "error: missing Rust target wasm32-unknown-unknown" >&2
    echo "install with: rustup target add wasm32-unknown-unknown" >&2
    exit 1
fi

wasm_bindgen_ver() {
    awk '/^name = "wasm-bindgen"$/ { found=1; next } found && /^version = / { gsub(/"/, "", $3); print $3; exit }' Cargo.lock
}

expected_ver="$(wasm_bindgen_ver)"
if ! command -v wasm-bindgen >/dev/null 2>&1; then
    echo "error: wasm-bindgen CLI not found on PATH" >&2
    echo "install with: cargo install --locked wasm-bindgen-cli@${expected_ver}" >&2
    exit 1
fi

installed_ver="$(wasm-bindgen --version | awk '{print $2}')"
if [[ -n "$expected_ver" && "$installed_ver" != "$expected_ver" ]]; then
    echo "error: wasm-bindgen CLI is ${installed_ver}, but Cargo.lock uses ${expected_ver}" >&2
    echo "install matching version: cargo install --locked wasm-bindgen-cli@${expected_ver}" >&2
    exit 1
fi

optimize_wasm() {
    local file="$1"
    if command -v wasm-opt >/dev/null 2>&1; then
        echo "==> wasm-opt -Oz $file"
        wasm-opt -Oz "$file" -o "$file"
    fi
}

case "$mode" in
    player)
        out="target/web/player"
        movie=""
        if [[ $# -gt 0 && "$1" != --* ]]; then
            out="$1"
            shift
        fi
        while [[ $# -gt 0 ]]; do
            case "$1" in
                --movie)
                    [[ $# -ge 2 ]] || usage
                    movie="$2"
                    shift 2
                    ;;
                *) usage ;;
            esac
        done

        echo "==> cargo build (backstage_web, wasm32 release)"
        cargo build --target wasm32-unknown-unknown --release --locked -p backstage_web

        mkdir -p "$out"
        echo "==> wasm-bindgen -> $out"
        wasm-bindgen \
            --target web \
            --no-typescript \
            --out-dir "$out" \
            --out-name backstage_player \
            target/wasm32-unknown-unknown/release/backstage_web.wasm
        optimize_wasm "$out/backstage_player_bg.wasm"
        cp web/index.html "$out/index.html"
        movie_ver="$(awk '/^pub const MOVIE_VERSION:/ { gsub(/;/, "", $NF); print $NF; exit }' crates/backstage_core/src/movie.rs)"
        format_ver="$(awk '/^pub const FORMAT_VERSION:/ { gsub(/;/, "", $NF); print $NF; exit }' crates/backstage_core/src/project.rs)"
        printf 'movie_version=%s\nformat_version=%s\n' "$movie_ver" "$format_ver" > "$out/runtime.txt"
        if [[ -n "$movie" ]]; then
            cp "$movie" "$out/movie.bs2m"
        fi
        echo "==> ready: $out"
        ls -lh "$out"
        echo "serve with: python3 -m http.server --directory \"$out\" 8080"
        ;;

    game)
        [[ $# -ge 1 ]] || usage
        crate="$1"
        shift
        out="${1:-target/web/${crate}}"
        if [[ $# -gt 1 ]]; then
            usage
        fi

        echo "==> cargo build (${crate}, wasm32 release)"
        cargo build --target wasm32-unknown-unknown --release --locked -p "$crate" --bin "$crate"

        mkdir -p "$out"
        echo "==> wasm-bindgen -> $out"
        wasm-bindgen \
            --target web \
            --no-typescript \
            --out-dir "$out" \
            --out-name game \
            "target/wasm32-unknown-unknown/release/${crate}.wasm"
        optimize_wasm "$out/game_bg.wasm"
        cp web/game.html "$out/index.html"
        echo "==> ready: $out"
        ls -lh "$out"
        echo "serve with: python3 -m http.server --directory \"$out\" 8080"
        ;;

    *)
        usage
        ;;
esac

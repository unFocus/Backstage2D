#!/usr/bin/env bash
# System packages and Rust toolchain required by Linux CI (`.github/workflows/ci.yml`).
#
# Single source of truth for the Linux CI environment:
# - `.github/ci-container/Dockerfile` runs `install.sh` (no arguments) when
#   building the prebuilt GHCR container image.
# - `.github/workflows/ci.yml` runs `install.sh --ensure` after checkout: a ~30 ms
#   no-op when the prebuilt image is current, or an automatic `dnf install` /
#   `rustup` top-up when a fork PR (without GHCR push access) adds a package here.
#
# Keep in sync when adding or bumping system-backed dependencies:
# - Linux dev host (`brew install ...`): `docs/dev-setup.md`, `AGENTS.md`
# - macOS CI & dev (`brew install ...`): `.github/workflows/macos.yml`, `docs/dev-setup.md`
# - Windows CI & bundle (`gvsbuild`): `.github/workflows/windows.yml`
#   (`gvsbuild==...` and `GTK_CACHE_KEY`), `scripts/bundle-windows.ps1`, `docs/dev-setup.md`
# - Fedora host release (`FROM fedora:NN`): `.github/ci-container/Dockerfile`,
#   `AGENTS.md`, `docs/testing.md` (checked by `dependency_boundaries.rs`).
set -euo pipefail

mode="${1:-build}"

export RUSTUP_HOME="${RUSTUP_HOME:-/usr/local/rustup}"
export CARGO_HOME="${CARGO_HOME:-/usr/local/cargo}"
export PATH="${CARGO_HOME}/bin:${PATH}"

PACKAGES=(
    # Source checkout (`actions/checkout`).
    git
    # C compiler, linker, and `.pc` lookup for `-sys` build scripts.
    gcc
    pkgconf-pkg-config
    # `backstage_tools` (`gtk4` / `relm4`).
    gtk4-devel
    # `backstage_audio` and `backstage_player` (`cpal` ALSA backend).
    alsa-lib-devel
    # Software Vulkan (`BACKSTAGE_WGPU_FALLBACK=1`, Mesa lavapipe) for `wgpu`
    # headless rendering, stage integration tests, and golden images.
    mesa-vulkan-drivers
    vulkan-loader
    # Headless Wayland compositor for `ui_smoke`, `player_smoke`, and game smoke.
    cage
    xorg-x11-server-Xwayland
    # Runs the replays on wasm32 (`scripts/wasm-test-runner.mjs`).
    nodejs
    # Archive tools for `Swatinem/rust-cache` and `actions/cache` (`.tzst`).
    tar
    gzip
    zstd
    # Toolchain and RFC 8251 test-vector downloads.
    curl
    ca-certificates
)

# Fail over quickly away from stalled Fedora mirrors (default `minrate=1000`
# over 30 s lets a 5-35 KiB/s mirror stall a job for 20-30 minutes).
DNF_FLAGS=(
    -y
    --setopt=install_weak_deps=False
    --setopt=max_parallel_downloads=10
    --setopt=minrate=100k
    --setopt=timeout=10
    --setopt=retries=10
)

install_rust() {
    if ! command -v rustup >/dev/null 2>&1; then
        curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain none --no-modify-path
    fi
    # Keep components aligned with `rust-toolchain.toml` (`rustfmt`, `clippy`)
    # plus the WebGPU wasm target required by `scripts/check.sh`.
    rustup toolchain install stable --profile minimal --component rustfmt,clippy --target wasm32-unknown-unknown --default
    chmod -R a+rX "$RUSTUP_HOME" "$CARGO_HOME"
}

case "$mode" in
    build)
        dnf install "${DNF_FLAGS[@]}" "${PACKAGES[@]}"
        dnf clean all
        rm -rf /var/cache/dnf /var/cache/libdnf5
        install_rust
        ;;
    --ensure)
        if [[ -n "${GITHUB_PATH:-}" ]]; then
            echo "${CARGO_HOME}/bin" >> "$GITHUB_PATH"
        fi
        if ! rpm -q "${PACKAGES[@]}" >/dev/null 2>&1; then
            echo "Installing missing Fedora packages..."
            dnf install "${DNF_FLAGS[@]}" "${PACKAGES[@]}"
        fi
        if ! command -v rustc >/dev/null 2>&1 \
            || ! command -v cargo-clippy >/dev/null 2>&1 \
            || ! command -v rustfmt >/dev/null 2>&1 \
            || ! rustup target list --installed | grep -qx wasm32-unknown-unknown; then
            echo "Ensuring Rust toolchain and wasm32-unknown-unknown target..."
            install_rust
        fi
        ;;
    *)
        echo "usage: $0 [--ensure]" >&2
        exit 2
        ;;
esac

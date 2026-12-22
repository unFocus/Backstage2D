# Prebuilt Fedora CI container for `.github/workflows/ci.yml`.
#
# Matches the primary dev host's Fedora release (GTK 4, cage, Mesa lavapipe) so
# golden images rendered on lavapipe match. Keep `FROM fedora:<N>` in sync with
# `AGENTS.md` and `docs/testing.md` (`dependency_boundaries.rs` checks this, and
# `ci.yml` derives its `rust-cache` key from this `FROM` line automatically).
FROM fedora:45

LABEL org.opencontainers.image.source="https://github.com/unFocus/Backstage2D"
LABEL org.opencontainers.image.description="Backstage2D Fedora CI container (system packages and Rust toolchain)"

# Install Rust outside $HOME: GitHub Actions mounts an empty host folder over
# `/github/home` (`-e HOME=/github/home`) when starting job containers.
ENV RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH=/usr/local/cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin

WORKDIR /tmp/ci-setup
COPY rust-toolchain.toml /tmp/ci-setup/rust-toolchain.toml
COPY .github/ci-container/install.sh /tmp/ci-setup/install.sh
RUN chmod +x /tmp/ci-setup/install.sh && /tmp/ci-setup/install.sh && rm -rf /tmp/ci-setup
WORKDIR /

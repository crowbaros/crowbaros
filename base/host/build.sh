#!/bin/sh
# Build the desktop (Fulcrum and the GPUI apps) against Void's own libraries,
# inside the Void build root, with the pinned Rust from RUST. Each project's tests run in CI on every pull
# request, so they are not run again here. Runs as fake root in a user and mount
# namespace (`unshare -r -m`), so nothing here needs sudo and no mount outlives
# the script.
# Inputs: B (build root), SRC (repository root), TARGET (cargo target dir),
# RUST (the pinned Rust toolchain, bound in at /opt/rust),
# WORKSPACE_BINS (space-separated binary names in the root Cargo workspace to build),
# CARGO_REGISTRY and CARGO_GIT (the host's downloaded crates; the build is
# offline and takes exactly what Cargo.lock names). CARGO_BUILD_JOBS, if set,
# limits how many jobs Cargo runs at once; unset, it runs one for each CPU.
set -eu
mount --make-rslave /
mkdir -p "$B/src" "$B/target" "$B/cargo/registry" "$B/cargo/git" "$B/opt/rust"
mount --rbind /proc "$B/proc"
mount --rbind /dev "$B/dev"
mount --bind "$SRC" "$B/src"
mount --bind "$TARGET" "$B/target"
mount --bind "$CARGO_REGISTRY" "$B/cargo/registry"
mount --bind "$CARGO_GIT" "$B/cargo/git"
mount --bind "$RUST" "$B/opt/rust"
chroot "$B" /usr/bin/env -i HOME=/root PATH=/opt/rust/bin:/usr/bin:/usr/sbin \
  CARGO_HOME=/cargo ${CARGO_BUILD_JOBS:+CARGO_BUILD_JOBS="$CARGO_BUILD_JOBS"} \
  WORKSPACE_BINS="$WORKSPACE_BINS" \
  sh -ec '
    rustc --version
    CARGO_TARGET_DIR=/target/compositor \
      cargo build --release --locked --offline --manifest-path /src/compositor/Cargo.toml
    set --
    for bin in $WORKSPACE_BINS; do
      set -- "$@" --bin "$bin"
    done
    CARGO_TARGET_DIR=/target \
      cargo build --release --locked --offline --manifest-path /src/Cargo.toml "$@"
  '

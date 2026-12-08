#!/bin/sh
# Build Fulcrum and workspace binaries offline in the Void chroot (ADR 0056; tests run in CI).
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
      cargo build --release --locked --offline --manifest-path /src/compositor/Cargo.toml \
        --bin crowbar-compositor --bin crowbar-probe
    set --
    for bin in $WORKSPACE_BINS; do
      set -- "$@" --bin "$bin"
    done
    CARGO_TARGET_DIR=/target \
      cargo build --release --locked --offline --manifest-path /src/Cargo.toml "$@"
  '

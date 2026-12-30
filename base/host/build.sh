#!/bin/sh
# Build Fulcrum and workspace binaries offline in the Void chroot (tests run in CI).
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
  sh -ec '
    rustc --version
    CARGO_TARGET_DIR=/target/compositor \
      cargo build --release --locked --offline --manifest-path /src/compositor/Cargo.toml \
        --bin crowbar-compositor --bin crowbar-probe
    PKG_CONFIG=$(sh /src/base/host/fontconfig.sh /tmp /usr/lib/libfontconfig.so /usr/lib/libfreetype.so)
    export PKG_CONFIG
    CARGO_TARGET_DIR=/target \
      cargo build --release --locked --offline --config /src/.cargo/config.toml --manifest-path /src/Cargo.toml "$@"
  ' sh "$@"

#!/bin/sh
set -eu
tools=$HOME/.local/share/crowbaros
tool=${0##*/}
if [ "$tool" = cargo ]; then
    export PATH="$tools/rust/bin:$HOME/.local/bin:$PATH:${CARGO_HOME:-$HOME/.cargo}/bin"
    exec "$tools/rust/bin/cargo" "$@"
fi
export KANI_HOME="$tools/kani"
export PATH="$KANI_HOME/toolchain/bin:$PATH"
export CARGO="$KANI_HOME/toolchain/bin/cargo"
exec "$KANI_HOME/bin/$tool" "$@"

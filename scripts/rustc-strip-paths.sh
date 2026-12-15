#!/usr/bin/env bash
# RUSTC_WRAPPER that keeps local folders out of compiled binaries.
#
# Panic messages and debug info then name ./ossm/core/src/lib.rs,
# /cargo/registry/src/... and /rustup/toolchains/... instead of the home
# folder, the checkout or the Cargo and rustup folders of the build machine.
#
#   RUSTC_WRAPPER="$PWD/scripts/rustc-strip-paths.sh" cargo build --release
set -euo pipefail

rustc="$1"
shift
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

args=()
# When several prefixes match, rustc applies the last one, so the most
# specific folders come last.
remap() {
    [[ -n "$1" ]] || return 0
    args+=("--remap-path-prefix=$1=$2")
    local real
    real="$(cd "$1" 2>/dev/null && pwd -P)" || return 0
    [[ "$real" == "$1" ]] || args+=("--remap-path-prefix=$real=$2")
}
remap "$HOME" "~"
remap "${RUSTUP_HOME:-$HOME/.rustup}" "/rustup"
remap "${CARGO_HOME:-$HOME/.cargo}" "/cargo"
remap "$root" "."

exec "$rustc" "$@" "${args[@]}"

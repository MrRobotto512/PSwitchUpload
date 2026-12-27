#!/bin/bash
# Builds libps5nx_core.a for the Switch (run inside the build container).
set -euo pipefail
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-/target}
here=$(cd "$(dirname "$0")/.." && pwd)
lib=$(rustc --print sysroot)/lib/rustlib/src/rust/library
cd "$here/core"
cargo fetch --quiet --locked
cargo fetch --quiet --locked --manifest-path "$lib/std/Cargo.toml"
python3 "$here/tools/patch_crates.py"
cargo build --locked --release --lib --target "$here/aarch64-nintendo-switch-homebrew.json" \
  -Z build-std=std,panic_abort "$@"

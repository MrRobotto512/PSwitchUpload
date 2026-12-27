#!/bin/bash
# Builds the stand-in PS5 and the file-rule checker (run inside the build container).
set -euo pipefail
cd "$(dirname "$0")"
out=${CARGO_TARGET_DIR:-/target}
gcc -O2 -shared -fPIC -o "$out/switchfs.so" switchfs.c -ldl
# This GCC is newer than ps5upload's own and warns about one of its test files.
cd fakeps5
CFLAGS="-Wno-error=format-truncation" CARGO_TARGET_DIR="$out/fakeps5" cargo build --release --quiet

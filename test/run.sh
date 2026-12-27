#!/bin/bash
# The core's tests against the stand-in PS5 (run inside the build container; build_fakeps5.sh first).
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
out=${CARGO_TARGET_DIR:-/target}
export CARGO_TARGET_DIR=$out/host
cd "$here/core"
python3 "$here/tools/patch_crates.py"
# The Switch's event loop, not Linux's.
export RUSTFLAGS="--cfg mio_unsupported_force_poll_poll --cfg ps5nx_loop"
bins=$(cargo test --release --no-run --message-format=json 2>/dev/null | python3 -c '
import json,sys
for l in sys.stdin:
    m=json.loads(l)
    if m.get("reason")=="compiler-message" and m["message"]["level"]=="error": print(m["message"]["rendered"],file=sys.stderr)
    if m.get("executable") and m.get("profile",{}).get("test"): print(m["executable"])')
work=$(mktemp -d "$out/ps5nx-test.XXXX")
mkdir "$work/sd"
export SWITCHFS_ROOT=$work/sd SWITCHFS_LOG=$work/broken-rules FAKEPS5=$out/fakeps5/release/fakeps5
export PS5NX_ELF=${PS5NX_ELF:-$(ls "$here"/../dl/ps5upload-*.elf "$here"/romfs/ps5upload.elf 2>/dev/null | head -1)}
rc=0
for b in $bins; do LD_PRELOAD=$out/switchfs.so "$b" "$@" || rc=1; done
if [ -s "$SWITCHFS_LOG" ]; then echo "The Switch would have refused:"; sort "$SWITCHFS_LOG" | uniq -c | head -20; rc=1; fi
[ $rc = 0 ] && rm -rf "$work" || echo "left for a look: $work"
exit $rc

#!/bin/bash
# Drives the whole app without a Switch: test/sim.sh <script> <out folder> <font>...
# A mock SD card is the app's file system root; the stand-in PS5 is on the other end.
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
script=$(realpath "$1"); out=$(realpath "$2"); shift 2
target=${CARGO_TARGET_DIR:-/target}
port=${PS5NX_PORT:-23000}
# PS5NX_LOOP=1: with the Switch's event loop, not Linux's (as test/run.sh does).
flags='-C target-feature=+crt-static --cfg getrandom_backend="linux_getrandom"'; built=static
if [ -n "${PS5NX_LOOP:-}" ]; then flags+=' --cfg mio_unsupported_force_poll_poll --cfg ps5nx_loop'; built=static-loop; fi
(cd "$here/core" && RUSTFLAGS=$flags CARGO_TARGET_DIR=$target/$built \
  cargo build --quiet --release --bin sim --target x86_64-unknown-linux-gnu)
work=$(mktemp -d "$target/sim.XXXX")
sd=$work/sd
mkdir -p "$sd"/{atmosphere/contents,bootloader,Nintendo,switch,"PS5 games"/"Star Courier [PPSA01234]"/{sce_sys,data},dumps,.x} "$work"/ps5/data/{homebrew,"Moon Garden"} "$work"/ps5/data/etaHEN
cp "$target/$built/x86_64-unknown-linux-gnu/release/sim" "$sd/.x/sim"
i=0; fonts=(); for f in "$@"; do cp "$f" "$sd/.x/f$i"; fonts+=("/.x/f$i"); i=$((i+1)); done
cp "${PS5NX_ELF:-$(ls "$here"/../dl/ps5upload-*.elf | head -1)}" "$sd/.x/elf"
head -c 700000000 /dev/zero > "$sd/PS5 games/Star Courier [PPSA01234]/data/pak0.bin"
head -c 41000000 /dev/urandom > "$sd/PS5 games/Star Courier [PPSA01234]/eboot.bin"
for n in $(seq 40); do head -c $((n * 9000)) /dev/urandom > "$sd/PS5 games/Star Courier [PPSA01234]/sce_sys/icon$n.png"; done
head -c 12300000 /dev/urandom > "$sd/homebrew-store-with-quite-a-long-file-name-v2.10.4-release-signed.pkg"
echo hi > "$sd/日本語のファイル.txt"; echo hi > "$sd/notes.txt"
for n in $(seq 60); do echo $n > "$work/ps5/data/log-$n.txt"; done
head -c 88000000 /dev/urandom > "$work/ps5/data/Moon Garden/eboot.bin"
mkdir -p "$sd/.x/out" "$sd/.x/state"
FAKEPS5_RP="$sd/.x/state/rp" FAKEPS5_PAD="$sd/.x/state/pad" setsid "$target/fakeps5/release/fakeps5" "$work/ps5" "$sd/.x/state" ${FAKE_HELPER:+--helper} --port "$port" --loader-port $((port + 2)) 2> "$work/ps5.log" &
ps5=$!
sleep 0.7
rc=0
LIGHT_=${LIGHT:-}; PS5NX_PORT=$port PS5NX_IP=${PS5NX_IP:-127.0.0.77} PS5NX_RP=/.x/state/rp PS5NX_PAD=/.x/state/pad ${LIGHT_:+env LIGHT=1} chroot "$sd" /.x/sim /switch/ps5upload /.x/elf /.x/out "${fonts[@]}" < "$script" || rc=$?
cp "$sd"/.x/out/*.png "$out"/ 2>/dev/null || true
kill -9 -- -$ps5 2>/dev/null || true
[ $rc = 0 ] || tail -5 "$work/ps5.log"
echo "sd card afterwards:"; (cd "$sd" && find . -path ./.x -prune -o -newer .x/elf -type f -print | head -5); echo "ps5 afterwards:"; (cd "$work/ps5" && find . -newer "$sd/.x/elf" -type f | grep -v log- | head -12)
rm -rf "$work"
exit $rc

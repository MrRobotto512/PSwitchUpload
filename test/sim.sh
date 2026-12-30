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
# SIM_MORE=1: a PS5 with saves, captures and cheat files (made-up ones), laid out as on a console.
if [ -n "${SIM_MORE:-}" ]; then
  u="$work/ps5/user/home/10000001"
  mkdir -p "$u"/savedata_prospero/{PPSA01234,PPSA09999}/sce_sys "$u"/savedata/CUSA00900
  head -c 2500000 /dev/urandom > "$u/savedata_prospero/PPSA01234/sdimg_sce_sdmemory"
  head -c 96 /dev/urandom > "$u/savedata_prospero/PPSA01234/sce_sdmemory.bin"
  head -c 40000 /dev/urandom > "$u/savedata_prospero/PPSA01234/sce_sys/icon0.png"
  echo sfo > "$u/savedata_prospero/PPSA01234/sce_sys/param.sfo"
  head -c 700000 /dev/urandom > "$u/savedata_prospero/PPSA09999/sdimg_sce_sdmemory"
  head -c 300000 /dev/urandom > "$u/savedata/CUSA00900/sdimg_SLOT1"; head -c 96 /dev/urandom > "$u/savedata/CUSA00900/SLOT1.bin"
  for n in $(seq 10 19); do mkdir -p "$u/savedata/CUSA100$n"; head -c $((n * 1000)) /dev/urandom > "$u/savedata/CUSA100$n/sdimg_A"; done
  find "$u" -exec touch -d "2026-11-0$((RANDOM % 9 + 1)) 12:00" {} +
  find "$u/savedata/CUSA00900" -exec touch -d "2026-12-20 18:30" {} +
  find "$u/savedata_prospero/PPSA01234" -exec touch -d "2026-12-28 21:15" {} +
  cp -a "$u/savedata_prospero/PPSA01234" "$work/save-first"
  c="$work/ps5/data/ps5upload/cheats/json"; mkdir -p "$c"
  m(){ printf '{"name":"%s","type":"checkbox","memory":[{"offset":"1A2B3C","on":"90","off":"74"}]}' "$1"; }
  # Captures: test patterns made with ffmpeg (test/captures), under the names a PS5 gives.
  a="$work/ps5/user/av_contents"; cap="$here/test/captures"
  one(){ # kind file game folder moment [thumbnail]
    local d="NPXS40028/$3/$4" e="${2##*.}"
    mkdir -p "$a/$1/$d" "$a/thumbnails/$1/$d"
    cp "$cap/$2" "$a/$1/$d/$5.$e"
    if [ -n "${6:-}" ]; then cp "$cap/$6" "$a/thumbnails/$1/$d/$5.$e.$([ "${6##*.}" = jxr ] && echo jxr || echo jpeg)"; fi
  }
  one photo shot1.jpg PPSA01234 001 20261224_183000_00000001 shot1.jpg
  # The newest screenshot of this game says the game's name, as one from a real PS5 does.
  one photo shot2-named.jpg PPSA05678 002 20261225_101500_00000002 shot2.jpg
  one photo shot3.jxr PPSA01234 003 20261226_200100_00000003 shot3.jxr
  one video clip1.webm PPSA01234 004 20261227_090000_00000004 clip1.jpg
  one video clip2.mp4 CUSA00900 005 20261227_213000_00000005 clip2.jpg
  one video clip3-hdr.webm PPSA05678 006 20261228_120000_00000006 clip3-hdr.jpg
  # One whose thumbnail the console lost: a JPEG stands in for itself, a JPEG XR has none.
  one photo shot2.jpg CUSA00900 007 20261220_080000_00000007
  one photo shot3.jxr CUSA00900 008 20261219_080000_00000008
  # A small one in HDR (10 bits a colour), with its thumbnail in HDR as the PS5 keeps it.
  one photo shot4-hdr.jxr PPSA05678 009 20261218_080000_00000009 shot4-hdr.jxr
  for n in $(seq 10 24); do one photo shot$((n % 2 + 1)).jpg PPSA0$((n % 2 * 4444 + 1234)) 0$n 202611${n}_1200${n}_000000$n shot$((n % 2 + 1)).jpg; done
  # A game's description, where the console keeps it.
  mkdir -p "$work/ps5/user/appmeta/CUSA00900"
  printf '{"titleId":"CUSA00900","localizedParameters":{"defaultLanguage":"en-US","en-US":{"titleName":"Harbor Lights"}}}' > "$work/ps5/user/appmeta/CUSA00900/param.json"
  printf '{"name":"Star Courier","id":"PPSA01234","version":"01.00","process":"eboot.bin","mods":[%s,%s,%s,%s]}' "$(m "Infinite fuel")" "$(m "Max credits")" "$(m "A broken cheat")" "$(m "Speed x2 (old version)")" > "$c/PPSA01234_01.00.json"
fi
FAKEPS5_RP="$sd/.x/state/rp" FAKEPS5_PAD="$sd/.x/state/pad" setsid "$target/fakeps5/release/fakeps5" "$work/ps5" "$sd/.x/state" ${FAKE_HELPER:+--helper} --port "$port" --loader-port $((port + 2)) 2> "$work/ps5.log" &
ps5=$!
sleep 0.7
rc=0
LIGHT_=${LIGHT:-}; PS5NX_PS5_ROOT="$work/ps5" PS5NX_PORT=$port PS5NX_IP=${PS5NX_IP:-127.0.0.77} PS5NX_RP=/.x/state/rp PS5NX_PAD=/.x/state/pad ${LIGHT_:+env LIGHT=1} chroot "$sd" /.x/sim /switch/ps5upload /.x/elf /.x/out "${fonts[@]}" < "$script" || rc=$?
cp "$sd"/.x/out/*.png "$out"/ 2>/dev/null || true
kill -9 -- -$ps5 2>/dev/null || true
[ $rc = 0 ] || tail -5 "$work/ps5.log"
# A tour may bring a check of what it left on both sides: <tour>.check <ps5 root> <sd card> <work>.
if [ $rc = 0 ] && [ -f "${script%.txt}.check" ]; then bash "${script%.txt}.check" "$work/ps5" "$sd" "$work" || rc=$?; fi
echo "sd card afterwards:"; (cd "$sd" && find . -path ./.x -prune -o -newer .x/elf -type f -print | head -5); echo "ps5 afterwards:"; (cd "$work/ps5" && find . -newer "$sd/.x/elf" -type f | grep -v log- | head -12)
rm -rf "$work"
exit $rc

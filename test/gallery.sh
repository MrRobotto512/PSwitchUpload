#!/bin/bash
# Takes the README's screenshots: test/gallery.sh <out folder> <font>...
# For a container of its own, as the stand-in PS5's files are its /data and /mnt:
#   docker run --rm --network none --cap-add NET_ADMIN -v ... pswitchupload /work/app/test/gallery.sh ...
# after build_fakeps5.sh and a run of sim.sh have built the programs.
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
[ ! -e /data ] || { echo "/data exists: run this in a container of its own"; exit 1; }
target=${CARGO_TARGET_DIR:-/target}
out=$(realpath "$1"); shift
# An invented home network, inside this container only.
python3 - <<'PY'
import fcntl, socket, struct
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
for name, ip in (("lo:1", "192.168.1.20"), ("lo:2", "192.168.1.42")):
    addr = lambda a: struct.pack("16sH2x4s8x", name.encode(), socket.AF_INET, socket.inet_aton(a))
    fcntl.ioctl(s, 0x8916, addr(ip)); fcntl.ioctl(s, 0x891C, addr("255.255.255.255"))
PY
# The stand-in's helper listens on 127.0.0.1 only: pass its connections on.
python3 - <<'PY' &
import asyncio
async def pump(r, w):
    try:
        while d := await r.read(1 << 18):
            w.write(d); await w.drain()
    except OSError: pass
    finally: w.close()
async def link(r, w):
    r2, w2 = await asyncio.open_connection("127.0.0.1", 23000)
    await asyncio.gather(pump(r, w2), pump(r2, w))
async def main():
    await (await asyncio.start_server(link, "192.168.1.42", 23000)).serve_forever()
asyncio.run(main())
PY
trap 'kill $(jobs -p) 2>/dev/null' EXIT
export FAKEPS5_NAME="Living room PS5"
sd=/tmp/sd; x=$sd/switch/.x
mkdir -p "$sd"/{atmosphere,bootloader,"Holiday videos",Homebrew,Music,Nintendo,switch} "$x"/{state,out} /data/{Homebrew,Music,Pictures,Videos} /mnt/{ext1,usb0}
file() { truncate -s "$1" "$2"; }
file 912M "$sd/Holiday videos/Beach.mp4"; file 640M "$sd/Holiday videos/Mountains.mp4"; file 388M "$sd/Holiday videos/New Year.mp4"
file 48M "$sd/homebrew-app.pkg"; file 4200 "$sd/notes.txt"; file 9100 "$sd/hbmenu.nro"
file 36M /data/backup.zip; file 2100 /data/readme.txt; file 118M /data/soundtrack.flac
i=0; for f in "$sd"/* /data/*; do i=$((i+1)); touch -d "2026-12-$((i + 6))" "$f"; done
# Saves, cheat files and captures, all made up: the games are the stand-in's own three.
u=/user/home/10000001
save() { mkdir -p "$u/$1/$2"; file "$3" "$u/$1/$2/sdimg_sce_sdmemory"; find "$u/$1/$2" -exec touch -d "$4" {} +; }
save savedata_prospero PPSA01234 72M "2026-12-28 21:15"; save savedata_prospero PPSA05678 18M "2026-12-27 19:40"
save savedata CUSA00900 31M "2026-12-21 23:05"; save savedata_prospero PPSA04321 9M "2026-12-14 17:20"
save savedata CUSA03177 132M "2026-11-30 20:10"; save savedata_prospero PPSA07410 106M "2026-11-22 09:45"
c=/data/ps5upload/cheats/json; mkdir -p "$c"
m(){ printf '{"name":"%s","type":"checkbox","memory":[{"offset":"1A2B3C","on":"90","off":"74"}]}' "$1"; }
printf '{"name":"Star Courier","id":"PPSA01234","version":"01.04","process":"eboot.bin","mods":[%s,%s,%s,%s,%s]}' "$(m "Infinite fuel")" "$(m "Shields never drop")" "$(m "Max credits")" "$(m "All star maps")" "$(m "Fast travel anywhere")" > "$c/PPSA01234_01.04.json"
printf '{"name":"Harbor Lights","id":"CUSA00900","version":"01.10","process":"eboot.bin","mods":[%s,%s]}' "$(m "Full tank")" "$(m "No fog")" > "$c/CUSA00900_01.10.json"
a=/user/av_contents; cap="$here/test/captures"
one(){ # kind file game folder moment thumbnail
  local d="NPXS40028/$3/$4" e="${2##*.}"
  mkdir -p "$a/$1/$d" "$a/thumbnails/$1/$d"
  cp "$cap/$2" "$a/$1/$d/$5.$e"
  cp "$cap/$6" "$a/thumbnails/$1/$d/$5.$e.$([ "${6##*.}" = jxr ] && echo jxr || echo jpeg)"
}
one video clip2.mp4 CUSA00900 001 20261228_213000_00000001 clip2.jpg
one photo shot1.jpg PPSA01234 002 20261228_201500_00000002 shot1.jpg
one photo shot3.jxr PPSA05678 003 20261227_194000_00000003 shot3.jxr
one video clip1.webm PPSA01234 004 20261226_090000_00000004 clip1.jpg
one photo shot2.jpg CUSA00900 005 20261225_101500_00000005 shot2.jpg
n=5; for d in 24 23 21 20 18 17 15 14 12 11; do n=$((n+1)); f=shot$((n % 3 + 1)); f=$f.$([ $f = shot3 ] && echo jxr || echo jpg); one photo $f $([ $((n % 2)) = 0 ] && echo PPSA01234 || echo PPSA05678) 0$n 202612${d}_18${d}00_000000$n $f; done
cp "$target/static/x86_64-unknown-linux-gnu/release/sim" "$x/sim"
cp "$here/romfs/ps5upload.elf" "$x/elf"
n=0; fonts=(); for f in "$@"; do cp "$f" "$x/f$n"; fonts+=("/switch/.x/f$n"); n=$((n+1)); done
"$target/fakeps5/release/fakeps5" / "$x/state" --helper --port 23000 --loader-port 23002 2> /tmp/ps5.log &
sleep 0.7
PS5NX_PORT=23000 PS5NX_IP=192.168.1.20 chroot "$sd" /switch/.x/sim /switch/ps5upload /switch/.x/elf /switch/.x/out "${fonts[@]}" < "$here/test/gallery.txt" || { tail /tmp/ps5.log; exit 1; }
cp "$x"/out/*.png "$out/"

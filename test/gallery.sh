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
cp "$target/static/x86_64-unknown-linux-gnu/release/sim" "$x/sim"
cp "$here/romfs/ps5upload.elf" "$x/elf"
n=0; fonts=(); for f in "$@"; do cp "$f" "$x/f$n"; fonts+=("/switch/.x/f$n"); n=$((n+1)); done
"$target/fakeps5/release/fakeps5" / "$x/state" --helper --port 23000 --loader-port 23002 2> /tmp/ps5.log &
sleep 0.7
PS5NX_PORT=23000 PS5NX_IP=192.168.1.20 chroot "$sd" /switch/.x/sim /switch/ps5upload /switch/.x/elf /switch/.x/out "${fonts[@]}" < "$here/test/gallery.txt" || { tail /tmp/ps5.log; exit 1; }
cp "$x"/out/*.png "$out/"

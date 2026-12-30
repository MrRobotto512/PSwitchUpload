#!/bin/bash
# Builds everything: dist/ps5upload.nro, and dist/nsp/ for make_nsp.py. Run inside the build container.
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
export DEVKITPRO=${DEVKITPRO:-/opt/devkitpro}
export PATH=$DEVKITPRO/tools/bin:$DEVKITPRO/devkitA64/bin:$PATH
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$here/core/Cargo.toml" | head -1)
target=${CARGO_TARGET_DIR:-/target}
out=$target/nro
[ -f "$here/romfs/ps5upload.elf" ] || { echo "romfs/ps5upload.elf is missing: see Building in README.md"; exit 1; }
"$here/tools/build_core.sh"
mkdir -p "$out" "$here/dist/nsp"
arch="-march=armv8-a+crc+crypto -mtune=cortex-a57 -mtp=soft -fPIE"
for f in main posix video audio pad install; do
  aarch64-none-elf-gcc $arch -std=gnu11 -O2 -g -Wall -Wextra -Werror -ffunction-sections -D__SWITCH__ -DPS5NX_VERSION="\"$version\"" \
    -I"$DEVKITPRO/libnx/include" -I"$DEVKITPRO/portlibs/switch/include" -c "$here/shim/$f.c" -o "$out/$f.o"
done
for s in full:vert video:frag sharp:frag overlay:frag deep:frag; do
  uam -s "${s#*:}" -o "$here/romfs/${s%:*}.dksh" "$here/shim/shaders/${s%:*}.${s#*:}"
done
wrap=; for f in rename fcntl fchmod chmod getsockopt; do wrap+=" -Wl,--wrap=$f"; done
aarch64-none-elf-gcc -specs="$DEVKITPRO/libnx/switch.specs" $arch -g $wrap -Wl,-Map,"$out/ps5upload.map" \
  "$out"/{main,posix,video,audio,pad,install}.o "$target/aarch64-nintendo-switch-homebrew/release/libps5nx_core.a" \
  -L"$DEVKITPRO/portlibs/switch/lib" -L"$DEVKITPRO/libnx/lib" \
  -lavcodec -ldav1d -lswresample -lavutil -lopus -lz -ldeko3d -lnx -pthread -lm -o "$out/ps5upload.elf"
nacptool --create "PS5Upload" "ps5upload-nx (after phantomptr/ps5upload)" "$version" "$out/control.nacp"
elf2nro "$out/ps5upload.elf" "$here/dist/ps5upload.nro" --icon="$here/icon.jpg" --nacp="$out/control.nacp" --romfsdir="$here/romfs"

# The same program as a HOME Menu title, in the pieces make_nsp.py puts together.
n=$here/dist/nsp
mkdir -p "$n"
elf2nso "$out/ps5upload.elf" "$n/main"
npdmtool "$here/tools/title.json" "$n/main.npdm"
build_romfs "$here/romfs" "$n/romfs.bin"
cp "$out/control.nacp" "$here/icon.jpg" "$n/"
cp "$here/tools/make_nsp.py" "$n/"
echo "built $here/dist/ps5upload.nro and $n"

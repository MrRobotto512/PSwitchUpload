#!/bin/bash
# Checks the picture's colour maths on the build computer (run inside the build container).
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
out=$(mktemp -d)
sed -n '/^typedef struct { float r\[4\]/,/^}/p' "$here/shim/video.c" > "$out/constants.inc"
gcc -Wall -I"$out" -I/opt/devkitpro/portlibs/switch/include "$here/test/colours.c" -lm -o "$out/colours"
"$out/colours"
rm -rf "$out"

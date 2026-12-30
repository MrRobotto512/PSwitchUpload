#!/bin/bash
# The Switch's picture shaders on the CPU: the GLSL text itself, compiled as C++, draws a test
# picture at every size the PS5 sends. Fails when a shader reads outside the picture, gives a
# value that is not a brightness, or the one that enlarges along edges is not the sharper one.
# The one for pictures of 10 bits a colour is checked for its colours: greys stay grey, black,
# white and HDR's brightness land where the sums say.
# test/shader/run.sh [folder for the pictures]. Run inside the build container.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=${CARGO_TARGET_DIR:-/target}/shader
mkdir -p "$out"
prep() { # GLSL to what a C++ compiler takes
  sed -E -e '/^#version/d' \
    -e 's/^layout \(location = 0\) in vec2 uv;/static vec2 uv;/' \
    -e 's/^layout \(location = 0\) out vec4 rgba;/static vec4 rgba;/' \
    -e 's/^layout \(binding = [0-9]\) uniform sampler2D (\w+);/static sampler2D \1;/' \
    -e '/^layout \(std140/d' -e 's/^};$//' \
    -e 's/^    vec4 (r, g, b|part|cpart|size|opt);/static vec4 \1;/' \
    -e 's/gl_FragCoord\.xy/frag_xy/g' \
    -e 's/inout (float|vec2) /\1 \&/g' \
    -e 's/\b(size|part|cpart)\.(xy|zw)\b/\2(\1)/g' \
    -e 's/^void main\(\)/static void shader_main()/' "$1"
}
for s in video sharp deep; do
  { echo "namespace $s {"; prep "$here/../../shim/shaders/$s.frag"; echo "}"; } > "$out/$s.inc"
done
sed 's/^namespace sharp {/namespace single {/' "$out/sharp.inc" > "$out/single.inc"

g++ -std=c++17 -O2 -Wall -Wno-unused -I"$out" -o "$out/harness" "$here/harness.cpp"
if [ "${1:-}" = deep ]; then exec "$out/harness" "$@"; fi
"$out/harness" "$@"

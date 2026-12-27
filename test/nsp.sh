#!/bin/bash
# Packs an NSP with made-up keys and has hactool take it apart again. Run inside the build container.
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
h=${DEVKITPRO:-/opt/devkitpro}/tools/bin/hactool
w=$(mktemp -d); cd "$w"
r() { head -c "$1" /dev/urandom | od -An -tx1 | tr -d ' \n'; }
printf 'header_key = %s\nkey_area_key_application_00 = %s\n' "$(r 32)" "$(r 16)" > prod.keys
time python3 "$here/dist/nsp/make_nsp.py" "$w/prod.keys"
"$h" -k prod.keys -t pfs0 --outdir=nsp PS5Upload.nsp > /dev/null
ok=0
for f in nsp/*.nca; do
  "$h" -k prod.keys -y --section0dir=$f.0 --section1dir=$f.1 "$f" > $f.txt 2> $f.err || true
  echo "== $(basename "$f")"; grep -vE "^ +[0-9A-F]{32}|^$" $f.txt | grep -E "Type|Size:|GOOD|FAIL|Title ID|Titleid|Verify|Crypto|valid" | sort | uniq -c; cat $f.err | sort | uniq -c | head -5
  [ "$(sha256sum "$f" | cut -c1-32)" = "$(basename "$f" | cut -c1-32)" ] || { echo "name is not its hash"; ok=1; }
  grep -qE "FAIL|INVALID" $f.txt && { echo "(some check failed)"; }
done
find nsp -type f -not -name '*.nca*' -o -path '*.nca.*/*' -type f | sort
p=$(dirname "$(find nsp -name main.npdm)")
cmp "$p/main" "$here/dist/nsp/main"
cmp "$(find nsp -name ps5upload.elf)" "$here/romfs/ps5upload.elf"
cmp "$(find nsp -name control.nacp)" "$here/dist/nsp/control.nacp"
cmp "$(find nsp -name 'icon_*')" "$here/dist/nsp/icon.jpg"
echo "contents match"; "$h" -t npdm "$p/main.npdm" | sed -n 1,40p
rm -rf "$w"; exit $ok

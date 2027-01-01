#!/usr/bin/env bash
# Cross-bootstrap only the ordinary guest recipe driver; independently rebuild
# the host-reference archive for a byte comparison. Nothing here is injected
# as a prebuilt zlib payload into the guest.
set -euo pipefail
: "${DUNIT_LLVM_BIN:?pinned host LLVM 23.1.5 bin}"
: "${DUNIT_SYSROOT:?matched strict Dunit SDK sysroot}"
: "${DUNIT_BUILTINS:?matched target builtins archive}"
: "${SOURCE:?exact prepared upstream input directory}"
: "${OUTPUT:?fresh absolute output dir}"
HERE=$(cd -- "$(dirname -- "$0")" && pwd)
B="$DUNIT_LLVM_BIN"; S="$DUNIT_SYSROOT"; RT="$DUNIT_BUILTINS"
printf '%s  %s\n' \
   2033aa32d783adec2a3d30a5d9229b60d9a7594ad73e19e87c3fd2b5ed21a9c2 "$B/clang" \
   6f4b80ec87e2f2aca80a90564b0cbff2e223ba95cba1c8a40f288ae4e74f6337 "$B/ld.lld" \
   739e1aeba35694dddd16800c301c1580c88bd64d09bcba20321804ea03635a98 "$B/llvm-ar" \
   4c018503f82c25b84898206260c2347ff4b5e54f61a284d550953e2e30b3a138 "$S/lib/libc.a" \
   510e2761d5daef95e1471638cc59062e848461755715c26cb8be0c2113fb8030 "$RT" | sha256sum -c -
mkdir "$OUTPUT"
"$B/clang" --no-default-config --target=x86_64-unknown-dunit --sysroot="$S" -nostdinc \
   -isystem "$S/include" -isystem "$B/../lib/clang/23/include" -D__DUNIT__=1 \
   -fno-stack-protector -fno-pic -ffunction-sections -fdata-sections -O2 -Wall -Wextra -Werror \
   -c "$HERE/guest.c" -o "$OUTPUT/guest.o"
"$B/clang" --no-default-config --target=x86_64-unknown-linux-musl --ld-path="$B/ld.lld" \
   --sysroot="$S" -nostdlib -static -Wl,-z,separate-loadable-segments,-z,noexecstack,-z,relro,-z,now,--gc-sections,--no-undefined \
   "$S/lib/crt1.o" "$S/lib/crti.o" "$OUTPUT/guest.o" -o "$OUTPUT/zlib-build-guest" \
   -Wl,--start-group "$RT" "$S/lib/libc.a" -Wl,--end-group "$S/lib/crtn.o"
printf '%s  %s\n' d5f89a29669ebe29b01f2764f7785818e8b3141dc6ba0e1bbae55a08054aa8da "$OUTPUT/zlib-build-guest" | sha256sum -c -
X="$OUTPUT/reference"; mkdir "$X"
python3 - "$SOURCE" "$X" "$HERE/upstream-inventory.json" <<'PY'
import hashlib,json,sys
from pathlib import Path
src,dst,inventory=map(Path,sys.argv[1:])
rows=json.loads(inventory.read_bytes())
for r in rows:
    p=src/r["path"]; b=p.read_bytes()
    assert len(b)==r["size"] and hashlib.sha256(b).hexdigest()==r["sha256"]
    if p.suffix in (".h",".c") and "/" not in r["path"] or r["path"]=="LICENSE":
        (dst/p.name).write_bytes(b)
def once(s,old,new):
    assert s.count(old)==1
    return s.replace(old,new)
s=(src/"zconf.h").read_text()
for macro in ("HAVE_UNISTD_H","HAVE_STDARG_H"):
    s=once(s,f"#if {macro}-0     /* may be set to #if 1 by ./configure */","#if 1     /* was set to #if 1 by ./configure */")
(dst/"zconf.h").write_text(s)
s=(src/"zlib.pc.in").read_text()
for k,v in {"prefix":"/system","exec_prefix":"${prefix}","libdir":"${exec_prefix}/lib","sharedlibdir":"${libdir}","includedir":"${prefix}/include","VERSION":"1.4"}.items():
    s=once(s,"@"+k+"@",v)
(dst/"zlib.pc").write_text(s)
PY
units=(adler32 crc32 deflate infback inffast inflate inftrees trees zutil compress uncompr gzclose gzlib gzread gzwrite)
objects=()
for u in "${units[@]}"; do
    "$B/clang" --no-default-config --target=x86_64-unknown-dunit --sysroot="$S" -resource-dir="$B/../lib/clang/23" \
       -nostdinc -isystem "$S/include" -isystem "$B/../lib/clang/23/include" -D__DUNIT__=1 \
       -O2 -ffunction-sections -fdata-sections -fPIC -D_LARGEFILE64_SOURCE=1 -DHAVE_HIDDEN \
       -c "$X/$u.c" -o "$X/$u.o"
    objects+=("$X/$u.o")
done
# Same two batches as the native recipe, within the Dunit spawn bound.
"$B/llvm-ar" rcsD "$X/libz.a" "${objects[@]:0:9}"
"$B/llvm-ar" rcsD "$X/libz.a" "${objects[@]:9:6}"
python3 - "$X" "$HERE/host-reference-review.json" <<'PY'
import hashlib,json,sys
from pathlib import Path
x,review=map(Path,sys.argv[1:])
for r in json.loads(review.read_bytes())["packages"][0]["files"]:
    p=x/Path(r["path"]).name; b=p.read_bytes()
    assert len(b)==r["size"] and hashlib.sha256(b).hexdigest()==r["sha256"],r["path"]
print("host reference: exact five artifact bytes reproduced")
PY

#!/usr/bin/env python3
"""Build a deterministic native-private selector, archive and independent host oracle."""
from pathlib import Path
import struct
import sys
if len(sys.argv) != 2:
    raise SystemExit("usage: make-job.py WITNESS_BUILD_DIR")
root = Path(sys.argv[1])
elf = (root / "arm64_c_sdk.elf").read_bytes()
assert elf[:4] == b"\x7fELF"
data = bytes((i * 73 + 19 + (i >> 4)) & 255 for i in range(3072))
(root / "input.bin").write_bytes(data)
entries = {b"/app/arm64_c_sdk": elf, b"/assets/arm64-c-input.bin": data}
with (root / "root-archive.bin").open("xb") as out:
    out.write(struct.pack("<8sI", b"DUNITRD1", len(entries)))
    for name, value in sorted(entries.items()):
        out.write(struct.pack("<II", len(name), len(value)))
        out.write(name)
        out.write(value)
(root / "selector.txt").write_text(
    "DUNIT-PRIVATE-STATIC-APP-1\n/app/arm64_c_sdk\n/assets/arm64-c-input.bin\n")
h = 14695981039346656037
for byte in data:
    h = ((h ^ byte) * 1099511628211) & ((1 << 64) - 1)
(root / "expected.txt").write_text(
    "AArch64 C: argc=1 argv=/app/arm64_c_sdk env=0 spmod16=0 data+bss=ok\n"
    f"arena: mapped=8192 aligned=16,64 used=6064 input=3072 fnv1a64={h:016x}\n")

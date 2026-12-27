#!/usr/bin/env python3
"""Compare independently generated expected bytes and actual private guest serial capture."""
import argparse
import re
from pathlib import Path

p = argparse.ArgumentParser()
p.add_argument("build", type=Path)
p.add_argument("gic2", type=Path)
p.add_argument("gic3", type=Path)
a = p.parse_args()
data = (a.build / "input.bin").read_bytes()
assert data == bytes((i * 73 + 19 + (i >> 4)) & 255 for i in range(3072))
h = 14695981039346656037
for byte in data:
    h = ((h ^ byte) * 1099511628211) & ((1 << 64) - 1)
expected = ("AArch64 C: argc=1 argv=/app/arm64_c_sdk env=0 spmod16=0 data+bss=ok\n"
            f"arena: mapped=8192 aligned=16,64 used=6064 input=3072 fnv1a64={h:016x}\n").encode()
assert expected == (a.build / "expected.txt").read_bytes()
for version, log in [(2, a.gic2), (3, a.gic3)]:
    serial = log.read_text(errors="replace")
    matches = re.findall(r"\[ARM-APP-CAPTURE\] stdout bytes=(\d+) hex=([0-9a-f]+)", serial)
    assert len(matches) == 1
    count, hex_data = matches[0]
    assert int(count) == len(expected) and bytes.fromhex(hex_data) == expected
    for marker in [
        f"ARM IRQ armed: GICv{version}", "DUNITRD1 archive validated; files=2",
        "[ARM-APP-PMM] root frames reclaimed; committed heap growth=0 bytes",
        "[ARM-APP-FD] common descriptor table: 3 authentic slot bindings retired;",
        "[ARM-APP-CAPTURE] stderr bytes=0 hex=",
        "argc=1 mapped_heap=1 bytes=8192 reads=1 writes=2 unsupported=0 Exit(0); actual root and streams reclaimed; returns=5 resumes=4",
    ]:
        assert marker in serial, (version, marker)
    for forbidden in ["[PANIC]", "[ARM-APP-FAIL]", "[ARM-APP-ABORT]"]:
        assert forbidden not in serial, (version, forbidden)
    print(f"GICv{version}: native exact stdout ({len(expected)} bytes), 5 syscalls, frame/FD cleanup PASS")

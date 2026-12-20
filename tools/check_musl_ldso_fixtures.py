#!/usr/bin/env python3
"""Check real linked native loader fixtures without running a VM."""

import argparse
from pathlib import Path
import subprocess
import sys

from build_installed_native_c import (
    DEP, NOPIE, PIE, PLUGIN, build_environment, verify_elf,
)


# The Live PIE expects /system/lib; the original non-PIE and DSOs use no
# explicit search path. Do not copy the installed addon's RUNPATH policy.
ROLES = {
    DEP: (3, False, False, set()),
    PLUGIN: (3, False, False, {DEP}),
    PIE: (3, True, True, {"libc.so", DEP}),
    NOPIE: (2, True, False, {"libc.so", DEP}),
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("artifacts", type=Path)
    args = parser.parse_args()
    env = build_environment()
    try:
        for name, role in ROLES.items():
            verify_elf(args.artifacts / name, *role, env)
    except (OSError, RuntimeError, subprocess.CalledProcessError) as error:
        print(f"[MUSL-DSO] FAIL: {error}", file=sys.stderr)
        return 1
    print("[MUSL-DSO] native ELF type, interpreter, runpath and DT_NEEDED verified")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

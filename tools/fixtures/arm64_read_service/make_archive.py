#!/usr/bin/env python3
"""Build a real DUNITRD1 fixture using the repository's existing packer."""
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from pack_initrd import pack

def main() -> None:
    if len(sys.argv) != 2:
        raise SystemExit("usage: make_archive.py output.bin")
    output = Path(sys.argv[1])
    output.parent.mkdir(parents=True, exist_ok=True)
    # Ordinary immutable file data, not a kernel-embedded expected response.
    output.write_bytes(pack([("/assets/native-read-proof.bin", bytes(range(1, 65)))]))

if __name__ == "__main__":
    main()

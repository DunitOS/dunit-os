#!/usr/bin/env python3
"""Build a disposable AArch64 early-boot ESP. This is not an OS installer."""
import argparse
from pathlib import Path
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out-dir", required=True, type=Path)
    parser.add_argument("--loader", required=True, type=Path)
    parser.add_argument("--kernel", required=True, type=Path)
    args = parser.parse_args()
    for path in (args.loader, args.kernel):
        if not path.is_file():
            parser.error(f"not a regular input file: {path}")
    args.out_dir.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(dir=args.out_dir) as tmp:
        img = Path(tmp) / "early.img"
        cfg = Path(tmp) / "limine.conf"
        cfg.write_text("timeout: 0\n/Green Tea EL1\n    protocol: limine\n    path: boot():/boot/kernel.elf\n")
        with img.open("xb") as file:
            file.truncate(64 * 1024 * 1024)
        subprocess.run(["mformat", "-i", img, "-F", "::"], check=True)
        subprocess.run(["mmd", "-i", img, "::/EFI", "::/EFI/BOOT", "::/boot"], check=True)
        for src, dst in ((args.loader, "::/EFI/BOOT/BOOTAA64.EFI"), (args.kernel, "::/boot/kernel.elf"), (cfg, "::/limine.conf")):
            subprocess.run(["mcopy", "-i", img, src, dst], check=True)
        img.replace(args.out_dir / "arm64-early.img")


if __name__ == "__main__":
    main()

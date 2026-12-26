#!/usr/bin/env python3
"""Build a disposable private AArch64 EL0 test ESP, never a release image."""
import argparse
from pathlib import Path
import subprocess
import tempfile

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out-dir", type=Path, required=True)
    for name in ("loader", "kernel", "probe", "fault", "timeout"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--stack", type=Path, help="Optional external native initial-stack fixture")
    args = parser.parse_args()
    for name in ("loader", "kernel", "probe", "fault", "timeout"):
        if not getattr(args, name).is_file():
            parser.error(f"{name} must be a regular file")
    args.out_dir.mkdir(exist_ok=True, parents=True)
    labels = [("probe", "dunit-el0-probe"), ("fault", "dunit-el0-fault"),
              ("timeout", "dunit-el0-timeout")]
    if args.stack is not None:
        if not args.stack.is_file():
            parser.error("stack must be a regular file")
        labels.append(("stack", "dunit-el0-stack"))
    with tempfile.TemporaryDirectory(dir=args.out_dir) as tmp:
        img = Path(tmp) / "probe.img"
        cfg = Path(tmp) / "limine.conf"
        config = "timeout: 0\n/Green Tea EL0 private fixture\n    protocol: limine\n    path: boot():/boot/kernel.elf\n"
        for name, label in labels:
            config += f"    module_path: boot():/boot/{name}.elf\n    module_cmdline: {label}\n"
        cfg.write_text(config)
        with img.open("xb") as file:
            file.truncate(64 * 1024 * 1024)
        subprocess.run(["mformat","-i",img,"-F","::"],check=True)
        subprocess.run(["mmd","-i",img,"::/EFI","::/EFI/BOOT","::/boot"],check=True)
        files = [(args.loader, "::/EFI/BOOT/BOOTAA64.EFI"),
                 (args.kernel, "::/boot/kernel.elf"), (cfg, "::/limine.conf")]
        files += [(getattr(args, name), f"::/boot/{name}.elf") for name, _ in labels]
        for src, dst in files:
            subprocess.run(["mcopy","-i",img,src,dst],check=True)
        img.replace(args.out_dir / "arm64-el0-probe.img")

if __name__ == "__main__":
    main()

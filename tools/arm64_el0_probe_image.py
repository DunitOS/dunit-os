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
    parser.add_argument("--clock", type=Path, help="Optional external shared ClockGetTime fixture")
    parser.add_argument("--system-facts", type=Path, help="Optional external complete-SystemStats refusal and real resource/clock qualification")
    parser.add_argument("--read", type=Path, help="Optional external shared VFS Read fixture")
    parser.add_argument("--archive", type=Path, help="Optional DUNITRD1 test root archive")
    parser.add_argument("--write", type=Path, help="Optional external private MemFS Write fixture")
    parser.add_argument("--file-meta", type=Path, help="Optional external owned VFS Seek/Fstat fixture")
    parser.add_argument("--vm-fault", type=Path, help="Optional external nonpresent/guard/borrowed EL0 fixture")
    parser.add_argument("--static-app", type=Path, help="Optional trusted VFS static-app selector (private only)")
    parser.add_argument("--static-app-peer", type=Path, help="Optional explicit second private VFS static-app selector")
    parser.add_argument("--static-app-child", type=Path, help="Optional explicit private wait-child VFS selector")
    parser.add_argument("--switch-a", type=Path, help="Optional first external native switch fixture")
    parser.add_argument("--switch-b", type=Path, help="Optional second external native switch fixture")
    parser.add_argument("--sleep-a", type=Path, help="Optional first external native Sleep fixture")
    parser.add_argument("--sleep-b", type=Path, help="Optional second external native Sleep fixture")
    parser.add_argument("--fsck-volume", type=Path, help="Optional explicitly scoped read-only DunitFS partition snapshot")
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
    if args.clock is not None:
        if not args.clock.is_file():
            parser.error("clock must be a regular file")
        labels.append(("clock", "dunit-el0-clock"))
    if args.system_facts is not None:
        if not args.system_facts.is_file() or args.archive is None:
            parser.error("system-facts requires a regular fixture and real data root archive")
        labels.append(("system_facts", "dunit-el0-system-facts"))
    if args.read is not None:
        if not args.read.is_file():
            parser.error("read must be a regular file")
        if args.archive is None:
            parser.error("the Read fixture requires its real data root archive")
        labels.append(("read", "dunit-el0-read"))
    if args.archive is not None:
        if not args.archive.is_file():
            parser.error("archive must be a regular file")
        labels.append(("archive", "dunit-root-archive"))
    if args.write is not None:
        if not args.write.is_file():
            parser.error("write must be a regular file")
        labels.append(("write", "dunit-el0-write"))
    if args.file_meta is not None:
        if not args.file_meta.is_file():
            parser.error("file-meta must be a regular file")
        if args.archive is None:
            parser.error("the file-meta fixture requires its real data root archive")
        labels.append(("file_meta", "dunit-el0-file-meta"))
    if args.vm_fault is not None:
        if not args.vm_fault.is_file():
            parser.error("vm-fault must be a regular file")
        labels.append(("vm_fault", "dunit-el0-vm-fault"))
    if args.static_app is not None:
        if not args.static_app.is_file() or args.archive is None:
            parser.error("static-app requires a selector file and real data root archive")
        labels.append(("static_app", "dunit-private-static-app"))
    if args.static_app_peer is not None:
        if not args.static_app_peer.is_file() or args.static_app is None or args.archive is None or args.fsck_volume is not None:
            parser.error("static-app-peer requires a regular selector, primary selector and root archive, without a shared Fsck grant")
        labels.append(("static_app_peer", "dunit-private-static-app-peer"))
    if args.static_app_child is not None:
        if not args.static_app_child.is_file() or args.static_app is None or args.archive is None or args.static_app_peer is not None or args.fsck_volume is not None:
            parser.error("static-app-child requires a regular selector, primary selector and root archive, without peer or Fsck grants")
        labels.append(("static_app_child", "dunit-private-static-app-child"))
    if (args.switch_a is None) != (args.switch_b is None):
        parser.error("two-root switch qualification requires both external ELFs")
    if args.switch_a is not None:
        for slot in ("switch_a", "switch_b"):
            if not getattr(args, slot).is_file():
                parser.error(f"{slot} must be a regular file")
            labels.append((slot, "dunit-el0-" + slot.replace("_", "-")))
    if (args.sleep_a is None) != (args.sleep_b is None):
        parser.error("blocked deadline qualification requires both external ELFs")
    if args.sleep_a is not None:
        for slot in ("sleep_a", "sleep_b"):
            if not getattr(args, slot).is_file():
                parser.error(f"{slot} must be a regular file")
            labels.append((slot, "dunit-el0-" + slot.replace("_", "-")))
    if args.fsck_volume is not None:
        if not args.fsck_volume.is_file() or args.static_app is None:
            parser.error("fsck-volume requires a regular volume file and static-app selector")
        labels.append(("fsck_volume", "dunit-private-fsck-volume"))
    def module_filename(name):
        if name == "archive":
            return "root-archive.bin"
        if name == "static_app":
            return "static-app-selector.txt"
        if name == "static_app_peer":
            return "static-app-peer-selector.txt"
        if name == "static_app_child":
            return "static-app-child-selector.txt"
        if name == "fsck_volume":
            return "fsck-volume.bin"
        return f"{name}.elf"
    with tempfile.TemporaryDirectory(dir=args.out_dir) as tmp:
        img = Path(tmp) / "probe.img"
        cfg = Path(tmp) / "limine.conf"
        config = "timeout: 0\n/Green Tea EL0 private fixture\n    protocol: limine\n    path: boot():/boot/kernel.elf\n"
        for name, label in labels:
            config += f"    module_path: boot():/boot/{module_filename(name)}\n    module_cmdline: {label}\n"
        cfg.write_text(config)
        with img.open("xb") as file:
            file.truncate(64 * 1024 * 1024)
        subprocess.run(["mformat","-i",img,"-F","::"],check=True)
        subprocess.run(["mmd","-i",img,"::/EFI","::/EFI/BOOT","::/boot"],check=True)
        files = [(args.loader, "::/EFI/BOOT/BOOTAA64.EFI"),
                 (args.kernel, "::/boot/kernel.elf"), (cfg, "::/limine.conf")]
        files += [(getattr(args, name), f"::/boot/{module_filename(name)}") for name, _ in labels]
        for src, dst in files:
            subprocess.run(["mcopy","-i",img,src,dst],check=True)
        img.replace(args.out_dir / "arm64-el0-probe.img")

if __name__ == "__main__":
    main()

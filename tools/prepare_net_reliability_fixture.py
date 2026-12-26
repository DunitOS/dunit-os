#!/usr/bin/env python3
"""Seal a private native stock-netd ordinary reliability ISO (no desktop)."""
import argparse
import hashlib
from pathlib import Path
import shutil
import subprocess
import tempfile
from boot_image_validation import check_efi, verify_efi_media, extract_iso
from check_kernel_elf import validate_bytes
from check_userspace_elf import check
from check_image_profile import read_archive
from pack_initrd import pack

ROOT=Path(__file__).resolve().parents[1]


def main():
    p=argparse.ArgumentParser(description=__doc__)
    for arg in ("kernel","init","netd","client","limine","output"):
        p.add_argument("--"+arg,required=True,type=Path)
    p.add_argument("--scenario", choices=("reliability", "link", "dhcp-link"), default="reliability")
    a=p.parse_args();output=a.output.resolve()
    if output.exists() or output.is_symlink():raise FileExistsError(output)
    output.parent.mkdir(parents=True,exist_ok=True)
    kernel=a.kernel.read_bytes();validate_bytes(kernel,"x86_64")
    client = "net_reliability_test" if a.scenario == "reliability" else "net_link_test"
    entries={"/app/init":a.init.read_bytes(),"/system/libexec/netd":a.netd.read_bytes(),"/system/libexec/"+client:a.client.read_bytes()}
    for blob in entries.values():check(blob,architecture="x86_64")
    fixture=ROOT/"tests/fixtures"/{
        "reliability":"net-reliability","link":"net-link-recovery",
        "dhcp-link":"net-dhcp-link-recovery",
    }[a.scenario]/"system/boot-services"
    config="netd-nics.conf" if a.scenario == "dhcp-link" else "netd-ipv4.conf"
    for name in ("netd.toml",config,"net-reliability-test.toml" if a.scenario == "reliability" else "net-link-test.toml"):
        entries["/system/boot-services/"+name]=(fixture/name).read_bytes()
    archive=pack(sorted(entries.items()))
    if read_archive(archive)!=entries:raise ValueError("unexpected private archive contents")
    efi=(a.limine/"BOOTX64.EFI").read_bytes();check_efi(efi,"x86_64")
    with tempfile.TemporaryDirectory(prefix="net-reliability-private-",dir=output.parent) as temp:
        scratch=Path(temp);tree=scratch/"tree"
        (tree/"boot/limine").mkdir(parents=True);(tree/"EFI/BOOT").mkdir(parents=True)
        for name in ("limine-bios.sys","limine-bios-cd.bin","limine-uefi-cd.bin"):
            shutil.copyfile(a.limine/name,tree/"boot/limine"/name)
        (tree/"EFI/BOOT/BOOTX64.EFI").write_bytes(efi)
        (tree/"boot/kernel.elf").write_bytes(kernel)
        (tree/"boot/root-archive.bin").write_bytes(archive)
        (tree/"boot/limine/limine.conf").write_text("""timeout: 0
interface_branding: Dunit private stock-netd reliability
/Dunit network fixture (no desktop)
    protocol: limine
    kernel_path: boot():/boot/kernel.elf
    module_path: boot():/boot/root-archive.bin
    resolution: 1024x768x32
    kaslr: no
""")
        staged=scratch/"network.iso"
        subprocess.run(["xorriso","-as","mkisofs","-b","boot/limine/limine-bios-cd.bin","-no-emul-boot","-boot-load-size","4","-boot-info-table","--efi-boot","boot/limine/limine-uefi-cd.bin","-efi-boot-part","--efi-boot-image","--protective-msdos-label",str(tree),"-o",str(staged)],check=True)
        subprocess.run([str((a.limine/"limine").resolve()),"bios-install",str(staged)],check=True)
        if verify_efi_media(staged,scratch,("x86_64",))["x86_64"]!=efi:raise ValueError("EFI identity mismatch")
        for source,blob in (("/boot/kernel.elf",kernel),("/boot/root-archive.bin",archive)):
            if extract_iso(staged,source,scratch/Path(source).name)!=blob:raise ValueError("sealed image payload mismatch")
        output.hardlink_to(staged)
    print(f"[NET-RELIABILITY-PRIVATE] {output} SHA256={hashlib.sha256(output.read_bytes()).hexdigest()} archive={hashlib.sha256(archive).hexdigest()}")


if __name__=="__main__":main()

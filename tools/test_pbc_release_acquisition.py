#!/usr/bin/env python3
"""Use the normal release PBC command with the existing isolated HTTPS grant path.

The fixture is not a distributable image: no installer modules, no disk,
fresh local test CA, volatile state, and a loopback-only Ethernet peer.
"""
import argparse
import json
from pathlib import Path
import re
import tomllib
import subprocess
import sys
import tempfile

from check_image_profile import check_iso, read_archive
from check_userspace_elf import check
from pack_initrd import pack
from pbc_network_fixture import generate_source, SOURCE_SIZE
from test_dwm_release_network import PRESENT, PROMPT, DESKTOP_READY

ROOT=Path(__file__).resolve().parents[1]
MODES=("source","source-corrupt","source-redirect","source-host-redirect","source-oversize")
START="[PBC-SOURCE] requesting sealed HTTPS fetcher"
ADMIT="[INIT] pbc-fetcher: Live source requested"
GRANT="[PBC-FETCH] outbound capability only"
REAP="[INIT] pbc-fetcher: Live result recorded"
DONE="pbc: verified source bzip2, 810029 bytes at /tmp/pbc-net-inbox/bzip2-source.tar.gz; not installed"
FETCH="[PBC-FETCH] HTTPS verified 810029 bytes"
REFUSE="pbc: requested HTTPS source fetch failed"
VERIFY="pbc: verified bzip2 source archive, 810029 bytes; not installed"
SOURCE="/tmp/pbc-net-inbox/bzip2-source.tar.gz"
DENIED="pbc: no reviewed HTTPS source route for this package"
MISSING="pbc: ENOENT"
REPEAT="pbc: Live source inbox not fresh"

def iso(stock, fetcher, fixture, out):
    if out.exists() or out.resolve().is_relative_to("/dev"):
        raise ValueError("fresh regular private output required")
    check_iso(stock,"dwm")
    if fetcher.is_symlink() or not fetcher.is_file() or not 1<=fetcher.stat().st_size<=4*1024*1024:
        raise ValueError("invalid native fetcher")
    worker=fetcher.read_bytes();check(worker)
    with tempfile.TemporaryDirectory(prefix=".pbc-release-https-",dir=out.parent) as folder:
        folder=Path(folder);tree=folder/"media";tree.mkdir()
        (tree/"boot/limine").mkdir(parents=True)
        for name in ("boot/kernel.elf","boot/root-archive.bin","boot/limine/limine-uefi-cd.bin",
                     "boot/limine/limine.conf","boot/limine.png"):
            subprocess.run(["xorriso","-osirrox","on","-indev",str(stock),"-extract","/"+name,str(tree/name)],
                           check=True,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
        archive=tree/"boot/root-archive.bin";entries=read_archive(archive.read_bytes())
        additions={"/system/libexec/pbc_fetcher":worker,
            "/system/boot-services/pbc-fetch-on-request.policy":(ROOT/"images/minimal/installed-network-v1/pbc-fetcher.toml").read_bytes(),
            "/system/boot-services/pbc-fetch.v1":(fixture/"pbc-fetch.v1").read_bytes(),
            "/system/boot-services/pbc-roots.dcrt":(fixture/"roots.dcrt").read_bytes()}
        if entries.keys()&additions.keys() or "/app/pbc" not in entries or any(k.startswith("/tmp/pbc") for k in entries):
            raise ValueError("expected original release without network-package context")
        # No physical-media installer in a TLS fixture. Remove the stock
        # installer-only Welcome policy (its ordinary binary remains).
        del entries["/system/boot-services/live-welcome.policy"]
        archive.chmod(0o644);archive.write_bytes(pack(sorted((entries|additions).items())))
        cfg=tree/"boot/limine/limine.conf";text=cfg.read_text()
        for name in ("installer-esp.img","installer-bios.bin"):
            line=f"    module_path: boot():/boot/{name}\n"
            if text.count(line)!=1:raise ValueError("expected stock installer modules")
            text=text.replace(line,"")
        if "cmdline:" in text:raise ValueError("expected ordinary stock DWM boot mode")
        text=text.replace("/Dunit OS - Dunit-WM","/Dunit PBC LOCAL TEST ONLY")
        text=text.replace("    protocol: limine\n","    protocol: limine\n    cmdline: mode=gui dunit.root=live-volatile\n")
        cfg.chmod(0o644);cfg.write_text(text)
        if any("installer-" in str(p) for p in tree.rglob("*")):raise ValueError("fixture installer overlap")
        subprocess.run(["xorriso","-as","mkisofs","--efi-boot","boot/limine/limine-uefi-cd.bin",
            "-efi-boot-part","--efi-boot-image","--protective-msdos-label",str(tree),"-o",str(out)],check=True,
            stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)

def boot(media, work, fixture,mode):
    work.mkdir(parents=True,exist_ok=False)
    # Default launcher order is checked by the stock composition and the
    # configured super+space shortcut. Use the actual keyboard interface
    # (not service injection) to choose Terminal in the private Live image.
    with tempfile.TemporaryDirectory(dir=work) as temp:
        raw=Path(temp)/"root.bin"
        subprocess.run(["xorriso","-osirrox","on","-indev",str(media),"-extract","/boot/root-archive.bin",str(raw)],
            check=True,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
        e=read_archive(raw.read_bytes())
        cfg=tomllib.loads(e["/system/share/dwm/default.toml"].decode())
    entries=cfg["launcher"]["entries"];assert entries.count("gui_terminal")==1
    assert cfg["shortcuts"]["cmd_mod"]=="super" and cfg["shortcuts"]["launcher"] is True
    def key(*codes):
        return [{"execute":"send-key","arguments":{"keys":[{"type":"qcode","data":code} for code in codes],"hold-time":80}},
                {"delay_ms":180}]
    actions=key("meta_l","spc")
    for _ in range(entries.index("gui_terminal")):actions += key("down")
    actions += key("ret")+[{"wait_marker":PRESENT,"timeout":90},{"wait_marker":PROMPT,"timeout":90}]
    def typed(cmd, marker, timeout=60):
        actions.extend([{"type_text":cmd,"key_interval_ms":90},{"wait_marker":marker,"timeout":timeout},{"delay_ms":600}])
    typed("pbc --fetch-source zlib",DENIED)
    typed("pbc --fetch-source bzip2",DONE if mode=="source" else REFUSE,130)
    if mode=="source":
        typed("pbc --verify-source bzip2 "+SOURCE,VERIFY)
        typed("pbc --fetch-source bzip2",REPEAT)
    else:
        typed("pbc --verify-source bzip2 "+SOURCE,MISSING)
    good=mode=="source"
    required=["[BOOT] firmware=UEFI","[DUNIT-ROOT] live-volatile persist=volatile; no disk mount",
              "[GUI] launching /app/init",DESKTOP_READY,DENIED,START,ADMIT,GRANT,REAP]
    forbidden=["[PANIC]","[USER-FAULT]","[DUNITFS] auto-mounted","[BOOT-GPT] candidate",
               "[PBC-LIVE]","[PBC-MANAGED]","[PBC-NATIVE-BUILD]","dsh: command not found"]
    if good:
        required += [DONE,FETCH,VERIFY,REPEAT]
        forbidden += [REFUSE]
    else:
        required += [REFUSE,MISSING]
        forbidden += [DONE,FETCH,VERIFY]
        required += [{"source-corrupt":"[PBC-FETCH] response identity, size or digest refused",
                     "source-redirect":"[PBC-FETCH] refused: too many HTTP redirects",
                     "source-host-redirect":"[PBC-FETCH] refused: too many HTTP redirects",
                     "source-oversize":"[PBC-FETCH] refused: HTTP message exceeds limit"}[mode]]
    markers={"required":required,"forbidden":forbidden,"run":{"actions":actions,
             "net_pbc_https":{"fixture":str(fixture),"mode":mode}}}
    mark=work/"markers.json";mark.write_text(json.dumps(markers,indent=2)+"\n")
    args=[sys.executable,str(ROOT/"tools/qemu_test.py"),"--iso",str(media),"--uefi","--accel","tcg",
          "--cpus","2","--mem","1024M","--qmp-transport","stdio",
          "--timeout","480","--boot-timeout","180","--cmd-timeout","150","--ready-marker",DESKTOP_READY,
          "--post-boot-delay","3","--markers-file",str(mark),"--workdir",str(work),"--json"]
    with (work/"result.json").open("w") as out,(work/"stderr.log").open("w") as err:
        subprocess.run(args,cwd=ROOT,stdout=out,stderr=err,check=True)
    r=json.loads((work/"result.json").read_text())
    assert r["ok"] and r["booted"] and r["exit_code"]==0 and not r["missing_markers"] and not r["forbidden_hits"]
    peer=json.loads((work/"net-peer.json").read_text())
    assert peer["ok"] and peer["mode"]==mode and set(peer["stages"])=={"dhcp","dns","tls","request","response_acked"}
    if good or mode=="source-corrupt":assert peer["http_response_bytes"]>SOURCE_SIZE
    else:assert peer["http_response_bytes"]<1024
    serial=(work/"qemu-serial.full.log").read_text(errors="replace")
    assert serial.count(ADMIT)==serial.count(GRANT)==serial.count(REAP)==1
    assert serial.index(DENIED)<serial.index(START)<serial.index(ADMIT)<serial.index(GRANT)<serial.index(REAP)
    def exited(marker, code):
        suffix=serial[serial.index(marker):]
        exit_marker=re.search(r"\[PROCESS-RUN\] exited pid=(\d+) code=(\d+)",suffix)
        assert exit_marker and int(exit_marker.group(2))==code
        assert f"[WAIT] pid={exit_marker.group(1)} kind=0 code={code}" in suffix
    exited(DENIED,1)
    if good:
        assert serial.index(FETCH)<serial.index(REAP)<serial.index(DONE)
        exited(DONE,0);exited(VERIFY,0);exited(REPEAT,1)
    else:
        assert serial.index(REAP)<serial.index(REFUSE)<serial.index(MISSING)
        exited(REFUSE,1);exited(MISSING,1)
    print("Actual release client scoped HTTPS fixture:",mode,"PASS",flush=True)

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    for name in ("stock","fetcher","source","workdir"):
        p.add_argument("--"+name,type=Path,required=True)
    p.add_argument("--p384",action="store_true",help="test-only P-384 CA and server certificate; requires a feature-on worker")
    p.add_argument("--modes",nargs="+",choices=MODES,default=MODES)
    a=p.parse_args();work=a.workdir.resolve();work.mkdir(parents=True,exist_ok=False)
    fixture=work/"fixture";generate_source(a.source,fixture,p384=a.p384);media=work/"test-only-dwm.iso"
    iso(a.stock.resolve(),a.fetcher.resolve(),fixture,media)
    for mode in a.modes:boot(media,work/mode,fixture,mode)

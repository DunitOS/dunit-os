#!/usr/bin/env python3
"""Real QEMU isolated HTTPS zlib source tests, with disposable NVMe only."""
import argparse,hashlib,importlib.util,json,sys,subprocess
from pathlib import Path
HERE=Path(__file__).resolve().parent
ROOT=HERE.parents[2]
sys.path.insert(0,str(ROOT/"tools"))
from pbc_network_fixture import ZLIB_SOURCE_SIZE
from qemu_test import nvme_drive_arguments
baseline_spec=importlib.util.spec_from_file_location("zlib_net_baseline",HERE/"test-network-baseline.py")
baseline_module=importlib.util.module_from_spec(baseline_spec);baseline_spec.loader.exec_module(baseline_module)

QUIET="[PBC-ZLIB-NET] no boot prefetch or wrong-package/binary request PASS"
SEALED="[PBC-ZLIB] sealed 560 SDK entries and native tools verified before fetch"
REQUEST="[PBC-SOURCE] requesting sealed HTTPS fetcher"
ADMITTED="[INIT] pbc-fetcher: Live source requested"
SPAWN="[INIT] pbc-fetcher: spawn pid="
RESULT="[INIT] pbc-fetcher: Live result recorded"
FETCH="[PBC-FETCH] HTTPS verified 1569180 bytes, fresh /tmp/pbc-net-inbox/zlib-source.tar.gz"
EXTRACT="[PBC-ZLIB] pinned gzip and 311 tar records verified, exact 29 sources extracted"
BUILT="[PBC-LIVE] native source-built zlib, 5 files, 284026 bytes; volatile only"
READY="[INIT] pbc-proof: exited cleanly (code 0)"

def sha(path):
    with path.open("rb") as f:return hashlib.file_digest(f,"sha256").hexdigest()
def run(iso,fixture,lane,mode,accel,baseline,desktop=False):
    control=baseline_module.verify(baseline)
    lane.mkdir(parents=True,exist_ok=False)
    scratch=lane/"scratch.img"
    with scratch.open("xb") as f:f.truncate(128*1024*1024)
    before=sha(scratch)
    required=["[BOOT] firmware=UEFI","[DUNIT-ROOT] live-volatile persist=volatile; no disk mount",
              "[GUI] launching /app/init","[PBC-LIVE-NET] ordinary witness system-control denied",
              "[PBC-LIVE-NET-SOURCE] ordinary compiler/SDK mutation denied",QUIET,READY]
    forbidden=["[PANIC]","[USER-FAULT]","[PBC-LIVE] binary installed","[DUNITFS] auto-mounted","[BOOT-GPT] candidate"]
    if mode=="good":
        required += [SEALED,REQUEST,ADMITTED,SPAWN,RESULT,FETCH,EXTRACT,
            "[PBC-ZLIB] exact 29 source files, 560 SDK entries and native tools verified",
            "fifteen native deterministic archive members PASS","zlib version 1.4 = 0x1400",
            "gzread(): hello, hello!","inflate with dictionary: hello, hello!",
            "[PBC-ZLIB-SOURCE] unmodified upstream example native exit=0",BUILT,
            "[PBC] pinned stage bytes verified: 5 files, 284026 bytes; no install or ABI/mode claim",
            "[PBC-ZLIB-NET] real HTTPS source, native build, exact five-file stage, duplicate and library-only PASS"]
        forbidden += ["[PBC-ZLIB-SOURCE] FAIL","[PBC] stage refused"]
    elif mode=="sdk-tamper":
        required += ["[PBC-LIVE] refused: payload digest mismatch","[PBC-ZLIB-NET] changed SDK refused before request PASS"]
        forbidden += [REQUEST,ADMITTED,SPAWN,RESULT,FETCH,EXTRACT,BUILT,"[PBC-ZLIB-SOURCE]"]
    else:
        required += [SEALED,REQUEST,ADMITTED,SPAWN,RESULT,
            "[PBC-LIVE] refused: requested HTTPS source fetch failed",
            "[PBC-ZLIB-NET] requested source refused, duplicate blocked, no candidate PASS"]
        if mode=="corrupt":required += ["[PBC-FETCH] response identity, size or digest refused"]
        forbidden += [FETCH,EXTRACT,BUILT,"[PBC-ZLIB-SOURCE]"]
    spec={"run":{"ready_marker":READY},"required":required,"forbidden":forbidden}
    if desktop:
        if mode!="good":raise ValueError("compact desktop good lane only")
        required.append("gui_server: desktop ready")
        spec["run"]["actions"]=[{"wait_marker":"gui_server: desktop ready","timeout":60}]
    if mode in ("good","corrupt"):
        wire_mode="zlib-source" if mode=="good" else "zlib-source-corrupt"
        spec["run"]["net_pbc_https"]={"fixture":str(fixture),"mode":wire_mode,"scratch":str(scratch)}
    markers=lane/"markers.json";markers.write_text(json.dumps(spec,indent=2)+"\n")
    args=[sys.executable,str(ROOT/"tools/qemu_test.py"),"--iso",str(iso),"--uefi","--accel",accel,
          "--cpus","2","--mem","2048M","--qmp-transport","stdio","--timeout","720",
          "--boot-timeout","600","--cmd-timeout","40","--markers-file",str(markers),
          "--workdir",str(lane),"--block-stats-file",str(lane/"blockstats.json"),"--json"]
    if desktop:args += ["--screenshot",str(lane/"desktop.ppm")]
    if mode in ("no-link","sdk-tamper"):
        args += ["--qemu-arg=-nic","--qemu-arg=none"]
        args += ["--qemu-arg="+arg for arg in nvme_drive_arguments(scratch)]
    with (lane/"result.json").open("w") as out,(lane/"stderr.log").open("w") as err:
        subprocess.run(args,cwd=ROOT,stdout=out,stderr=err,check=True)
    result=json.loads((lane/"result.json").read_text());assert result["ok"]
    serial=(lane/"qemu-serial.full.log").read_text()
    if mode!="sdk-tamper":
        assert serial.count(REQUEST)==serial.count(ADMITTED)==serial.count(SPAWN)==serial.count(RESULT)==1
        assert serial.index(QUIET)<serial.index(SEALED)<serial.index(REQUEST)<serial.index(ADMITTED)<serial.index(SPAWN)<serial.index(RESULT)
    if mode=="good":assert serial.index(FETCH)<serial.index(RESULT)<serial.index(EXTRACT)<serial.index(BUILT)
    if mode in ("good","corrupt"):
        wire=json.loads((lane/"net-peer.json").read_text())
        assert wire["ok"] and wire["mode"]==wire_mode and wire["http_response_bytes"]>ZLIB_SOURCE_SIZE
        assert {"dhcp","dns","tls","request","response_acked"}<=set(wire["stages"])
    assert sha(scratch)==before
    # The independent no-PBC UEFI/NVMe control records its real boot-level
    # counters; require exact equality, including parent and unmap counters.
    # This is not a claim that the firmware/device emitted zero write requests.
    actual=baseline_module.counters(lane/"blockstats.json")
    assert before==control["disk_sha256"] and actual==control["counters"]
    (lane/"receipt.json").write_text(json.dumps({"mode":mode,"disk_bytes":128*1024*1024,
        "disk_sha256":before,"qmp_boot_control":control["counters"],"qmp_actual":actual,
        "additional_write_operations":0,"additional_write_bytes":0,"passed":True},indent=2)+"\n")
    print("[PBC-ZLIB-NET] actual verified",mode,flush=True)
if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    for name in ("iso","fixture","workdir","baseline"):p.add_argument("--"+name,type=Path,required=True)
    p.add_argument("--mode",choices=("good","corrupt","no-link","sdk-tamper"),required=True)
    p.add_argument("--accel",choices=("tcg","kvm"),default="tcg")
    p.add_argument("--desktop",action="store_true")
    a=p.parse_args();run(a.iso.resolve(strict=True),a.fixture.resolve(strict=True),a.workdir.resolve(),a.mode,a.accel,a.baseline.resolve(strict=True),a.desktop)

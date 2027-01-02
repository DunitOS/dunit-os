#!/usr/bin/env python3
"""Same UEFI/NVMe Live boot without PBC or network services; measure counters."""
import argparse,hashlib,json,sys,subprocess
from pathlib import Path
HERE=Path(__file__).resolve().parent
ROOT=HERE.parents[2]
sys.path.insert(0,str(ROOT/"tools"))
from check_image_profile import read_archive,verify_entries
from pack_protected_installer import read_regular
from pack_pbc_source_live import check
from pack_pbc_network_fixture import make_fixture_iso
from qemu_test import nvme_drive_arguments

def sha(path):
    with path.open("rb") as f:return hashlib.file_digest(f,"sha256").hexdigest()
def counters(path):
    rows=json.loads(path.read_bytes());result=[]
    for phase in ("before_commands","after_commands"):
        row,=[r for r in rows[phase] if r.get("device")=="nvm"]
        fields=("wr_operations","wr_bytes","wr_highest_offset","unmap_operations","unmap_bytes")
        result.append({"device":{k:row["stats"][k] for k in fields},
                       "parent":{k:row["parent"]["stats"][k] for k in fields}})
    if result[0]!=result[1]:raise ValueError("control block counters changed")
    return result[0]
def verify(lane):
    r=json.loads((lane/"result.json").read_bytes())
    if not r["ok"] or r["missing_markers"] or r["forbidden_hits"]:raise ValueError("control boot failed")
    serial=(lane/"qemu-serial.full.log").read_text()
    if "[INIT] no services registered; idling" not in serial or "[PBC-" in serial or "pbc-fetcher:" in serial:
        raise ValueError("control includes a PBC service")
    disk=lane/"scratch.img"
    expected="254bcc3fc4f27172636df4bf32de9f107f620d559b20d760197e452b97453917"
    if disk.stat().st_size!=128*1024*1024 or sha(disk)!=expected:raise ValueError("control disk changed")
    actual=counters(lane/"blockstats.json")
    return {"disk_sha256":expected,"counters":actual}
def run(stock,init,kernel,lane,accel):
    lane.mkdir(parents=True,exist_ok=False)
    entries=read_archive(read_regular(stock,32*1024*1024));verify_entries(entries,"minimal")
    del entries["/app/pbc"]  # Keep the separately pinned worker / negative control isolated.
    extras={"/app/init":check(init,"e0fb0a87f4e3654f54ab1273d820b6d838950b61eaab73280452ad2dd4f510c3",122656,True)}
    iso=lane/"baseline.iso";make_fixture_iso(entries,extras,iso,volatile=True,kernel=kernel)
    scratch=lane/"scratch.img"
    with scratch.open("xb") as f:f.truncate(128*1024*1024)
    marker={"run":{"ready_marker":"[INIT] no services registered; idling"},
        "required":["[BOOT] firmware=UEFI","[DUNIT-ROOT] live-volatile persist=volatile; no disk mount","[GUI] launching /app/init","[INIT] no services registered; idling"],
        "forbidden":["[PANIC]","[USER-FAULT]","[DUNITFS] auto-mounted","[BOOT-GPT] candidate","pbc-fetcher:","PBC-ZLIB"]}
    (lane/"markers.json").write_text(json.dumps(marker,indent=2)+"\n")
    args=[sys.executable,str(ROOT/"tools/qemu_test.py"),"--iso",str(iso),"--uefi","--accel",accel,
          "--cpus","2","--mem","2048M","--qmp-transport","stdio","--timeout","150","--boot-timeout","120",
          "--cmd-timeout","40","--markers-file",str(lane/"markers.json"),"--workdir",str(lane),
          "--block-stats-file",str(lane/"blockstats.json"),"--json","--qemu-arg=-nic","--qemu-arg=none"]
    args += ["--qemu-arg="+arg for arg in nvme_drive_arguments(scratch)]
    with (lane/"result.json").open("w") as out,(lane/"stderr.log").open("w") as err:
        subprocess.run(args,cwd=ROOT,stdout=out,stderr=err,check=True)
    (lane/"receipt.json").write_text(json.dumps(verify(lane),indent=2)+"\n")
if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    for name in ("stock","init","kernel","workdir"):p.add_argument("--"+name,type=Path,required=True)
    p.add_argument("--accel",choices=("tcg","kvm"),default="tcg")
    a=p.parse_args();run(a.stock.resolve(),a.init.resolve(),a.kernel.resolve(),a.workdir.resolve(),a.accel)

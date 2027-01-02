#!/usr/bin/env python3
"""Exercise offline release PBC from the real DWM Terminal and Minimal shell."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
from check_image_profile import check_iso
from test_dwm_release_network import terminal_actions, DESKTOP_READY

ROOT=Path(__file__).resolve().parents[1]
DENIAL="pbc: package changes unavailable in this image; no changes made"
CASES=(
    ("pbc -s FFprobe","dunit/ffmpeg "),
    ("pbc --search bzip2","dunit/bzip2 1.0.8 [x86_64] recipe-only"),
    ("pbc -s zzz-no-such-recipe","0 recipe match(es)"),
    ("pbc -i dwm",DENIAL),
    ("pbc --verify-source bzip2 /assets/exec-path","pbc: payload digest mismatch"),
    ("pbc --fetch-source zlib","pbc: no reviewed HTTPS source route for this package"),
    ("pbc --fetch-source bzip2","pbc: reviewed HTTPS source acquisition unavailable in this image"),
)


def manifest(profile,work):
    m=json.loads((ROOT/"tools"/("dwm_release_markers.json" if profile=="dwm" else "minimal_markers.json")).read_text())
    m["required"] += [marker for _,marker in CASES]
    m["forbidden"] += ["[PBC-FETCH]", "[PBC-SOURCE] requesting sealed HTTPS fetcher", "[PBC-LIVE] binary installed", "[PBC] PANIC", "dsh: command not found: pbc"]
    if profile=="dwm":
        # Reuse the stock DWM network gate's ordinary dock click and prompt,
        # stopping before its first typed command. Never inject into the shell.
        actions=[]
        for action in terminal_actions(work):
            if "type_text" in action: break
            actions.append(action)
        for cmd,marker in CASES:
            actions += [{"type_text":cmd,"key_interval_ms":90},{"wait_marker":marker,"timeout":60},{"delay_ms":650}]
        m["run"]={"actions":actions}
    else:
        for i,(command,marker) in enumerate(CASES):
            cmd="exec /app/"+command
            m["run"]["cmd"].append(cmd)
            m["run"]["command_actions"][cmd]=[{"wait_marker": marker,"timeout":60},
                                               {"wait_marker":f"/app/pbc returned code={int(i>=3)}","timeout":60}]
    return m


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--iso",type=Path,required=True)
    p.add_argument("--profile",choices=["dwm","minimal"],required=True)
    p.add_argument("--workdir",type=Path,required=True)
    a=p.parse_args();iso=a.iso.resolve();work=a.workdir.resolve();work.mkdir(parents=True,exist_ok=False)
    check_iso(iso,a.profile)
    markers=work/"markers.json";markers.write_text(json.dumps(manifest(a.profile,work),indent=2)+"\n")
    cmd=[sys.executable,str(ROOT/"tools/qemu_test.py"),"--iso",str(iso),"--uefi","--accel","tcg",
        "--cpus","2","--mem","1024M","--qemu-arg=-cpu","--qemu-arg=qemu64","--qmp-transport","stdio",
        "--workdir",str(work),"--markers-file",str(markers),"--boot-timeout","180","--timeout","420",
        "--cmd-timeout","60","--post-boot-delay","3","--json"]
    if a.profile=="dwm": cmd+=["--ready-marker",DESKTOP_READY]
    with (work/"result.json").open("w") as out,(work/"stderr.log").open("w") as err:
        proc=subprocess.run(cmd,cwd=ROOT,stdout=out,stderr=err,timeout=450)
    if proc.returncode:raise SystemExit(proc.returncode)
    if json.loads((work/"result.json").read_text()).get("ok") is not True:raise RuntimeError("harness did not pass")
    print(f"{a.profile} offline PBC release commands passed")

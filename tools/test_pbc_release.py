#!/usr/bin/env python3
"""Exercise offline release PBC from the real DWM Terminal and Minimal shell."""
import argparse
import json
import re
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


def review_cases(source_fetch=False):
    if not source_fetch:
        return CASES
    # The separately qualified public-hosted native test exercises real bzip2
    # acquisition. This offline stock-entry gate never reaches the Internet;
    # every other original CLI oracle is unchanged and upgrade remains denied.
    return CASES[:-1] + (("pbc --help", "No install, remove or update in this image. HTTPS source fetch requires a reviewed route."),)


def manifest(profile,work,source_fetch=False):
    cases=review_cases(source_fetch)
    m=json.loads((ROOT/"tools"/("dwm_release_markers.json" if profile=="dwm" else "minimal_live_markers.json")).read_text())
    m["required"] += [marker for _,marker in cases]
    m["forbidden"] += ["[PBC-FETCH]", "[INIT] pbc-fetcher: spawn pid=", "[INIT] pbc-fetcher: network grant delivered", "[PBC-SOURCE] requesting sealed HTTPS fetcher", "[PBC-LIVE] binary installed", "[PBC] PANIC", "dsh: command not found: pbc"]
    if profile=="dwm":
        # Reuse the stock DWM network gate's ordinary dock click and prompt,
        # stopping before its first typed command. Never inject into the shell.
        actions=[]
        for action in terminal_actions(work):
            if "type_text" in action: break
            actions.append(action)
        for cmd,marker in cases:
            actions += [{"type_text":cmd,"key_interval_ms":90},{"wait_marker":marker,"timeout":60},{"delay_ms":650}]
        m["run"]={"actions":actions}
    else:
        for command,marker in cases:
            m["run"]["actions"] += [{"type_text":command,"key_interval_ms":90},
                                    {"wait_marker":marker,"timeout":60},{"delay_ms":650}]
    return m


def verify_minimal_command_outcomes(serial: str, source_fetch=False) -> None:
    # DSH redraws the partial command on each keystroke. The submit line is
    # distinguished by disabling bracketed paste (not by a fixed prompt/PID).
    # Match the exact submitted command, then require its unique child spawn,
    # completion, native wait/reap and expected output in that command interval.
    lines = serial.splitlines()
    submissions = [i for i,line in enumerate(lines) if line.startswith("[STDOUT] \x1b[?2004l")]
    previous = -1
    for index,(command,marker) in enumerate(review_cases(source_fetch)):
        matches = [i for i in submissions if lines[i].endswith(command)]
        if len(matches) != 1 or matches[0] <= previous:
            raise RuntimeError(f"missing, repeated or out-of-order PBC command submission: {command}")
        start = matches[0]
        end = next((i for i in submissions if i > start), len(lines))
        segment = "\n".join(lines[start+1:end])
        expected = int(index >= 3 and command != "pbc --help")
        pids = re.findall(r"(?m)^\[SPAWN\] ready pid=(\d+)$", segment)
        if len(pids) != 1:
            raise RuntimeError(f"PBC command does not have one observed native child: {command}")
        pid = pids[0]
        spawn = segment.index(f"[SPAWN] ready pid={pid}")
        exits = re.findall(rf"(?m)^\[PROCESS-RUN\] exited pid={pid} code=(-?\d+)$", segment)
        waits = re.findall(rf"(?m)^\[WAIT\] pid={pid} kind=(\d+) code=(-?\d+)$", segment)
        if exits != [str(expected)] or waits != [("0",str(expected))]:
            raise RuntimeError(f"PBC {command} unexpected exit/wait status: {exits}/{waits}")
        exit_at = segment.index(f"[PROCESS-RUN] exited pid={pid} code={expected}")
        wait_at = segment.index(f"[WAIT] pid={pid} kind=0 code={expected}")
        if not (spawn < exit_at < wait_at and marker in segment[spawn:wait_at]):
            raise RuntimeError(f"PBC {command} output or lifecycle ordering not proved")
        previous = start


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--iso",type=Path,required=True)
    p.add_argument("--profile",choices=["dwm","minimal"],required=True)
    p.add_argument("--workdir",type=Path,required=True)
    p.add_argument("--pbc-github-source-fetch-v1",action="store_true")
    a=p.parse_args();iso=a.iso.resolve();work=a.workdir.resolve();work.mkdir(parents=True,exist_ok=False)
    check_iso(iso,a.profile,pbc_github_source_fetch_v1=a.pbc_github_source_fetch_v1)
    markers=work/"markers.json";markers.write_text(json.dumps(manifest(a.profile,work,a.pbc_github_source_fetch_v1),indent=2)+"\n")
    cmd=[sys.executable,str(ROOT/"tools/qemu_test.py"),"--iso",str(iso),"--uefi","--accel","tcg",
        "--cpus","2","--mem","1024M","--qemu-arg=-cpu","--qemu-arg=qemu64","--qmp-transport","stdio",
        "--workdir",str(work),"--markers-file",str(markers),"--boot-timeout","180","--timeout","420",
        "--cmd-timeout","60","--post-boot-delay","3","--json"]
    if a.profile=="dwm": cmd+=["--ready-marker",DESKTOP_READY]
    with (work/"result.json").open("w") as out,(work/"stderr.log").open("w") as err:
        proc=subprocess.run(cmd,cwd=ROOT,stdout=out,stderr=err,timeout=450)
    if proc.returncode:raise SystemExit(proc.returncode)
    if json.loads((work/"result.json").read_text()).get("ok") is not True:raise RuntimeError("harness did not pass")
    if a.profile == "minimal":
        verify_minimal_command_outcomes((work/"qemu-serial.log").read_text(errors="replace"),a.pbc_github_source_fetch_v1)
    print(f"{a.profile} offline PBC release commands passed")

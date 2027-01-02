"""Shared native proof: ordinary discovery remains ordinary in an operator DSH."""
import re

DISCOVERY=(
    ("pbc -s FFprobe","dunit/ffmpeg "),
    ("pbc --search bzip2","dunit/bzip2 1.0.8 [x86_64] recipe-only"),
    ('pbc "--search" \'zzz-no-such-recipe\'',"0 recipe match(es)"),
)
DISCOVERY_COMMANDS=[cmd for cmd,_ in DISCOVERY]
DISCOVERY_WAITS={cmd:[marker] for cmd,marker in DISCOVERY}
DISCOVERY_MARKERS=[marker for _,marker in DISCOVERY]

def verify_discovery(serial:str)->None:
    """Bound each actual shell submission, require its own native ordinary child."""
    lines=serial.splitlines()
    submissions=[i for i,line in enumerate(lines) if line.startswith("[STDOUT] \x1b[?2004l")]
    previous=-1
    for cmd,marker in DISCOVERY:
        matches=[i for i in submissions if lines[i].endswith(cmd)]
        if len(matches)!=1 or matches[0]<=previous:
            raise RuntimeError(f"missing, repeated, or out-of-order discovery submission: {cmd}")
        start=matches[0]
        end=next((i for i in submissions if i>start),len(lines))
        segment="\n".join(lines[start+1:end])
        pids=re.findall(r"(?m)^\[SPAWN\] ready pid=(\d+)$",segment)
        if len(pids)!=1:
            raise RuntimeError(f"discovery did not run in one ordinary child: {cmd}")
        pid=pids[0]
        spawn=segment.index(f"[SPAWN] ready pid={pid}")
        exits=re.findall(rf"(?m)^\[PROCESS-RUN\] exited pid={pid} code=(-?\d+)$",segment)
        waits=re.findall(rf"(?m)^\[WAIT\] pid={pid} kind=(\d+) code=(-?\d+)$",segment)
        if exits!=["0"] or waits!=[("0","0")]:
            raise RuntimeError(f"unexpected discovery child exit/wait status: {cmd}")
        exit_at=segment.index(f"[PROCESS-RUN] exited pid={pid} code=0")
        wait_at=segment.index(f"[WAIT] pid={pid} kind=0 code=0")
        if not (spawn<exit_at<wait_at and marker in segment[spawn:wait_at]):
            raise RuntimeError(f"discovery output not tied to observed ordinary child: {cmd}")
        if any(s in segment for s in ("[PBC-GEN]","[PBC-MANAGED]","protected transaction completed","pbc: use -i ")):
            raise RuntimeError(f"discovery incorrectly entered private operator route: {cmd}")
        previous=start

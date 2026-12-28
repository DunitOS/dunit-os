#!/usr/bin/env python3
"""Check exact private workspace receipts across independent native roots."""
import re
import sys
from pathlib import Path

def check(text: str) -> list[int]:
    if any(marker in text for marker in ("[WORKSPACE-FAIL]", "[PANIC]", "[USER-FAULT]")):
        raise ValueError("fixture failure")
    observed = [(phase, int(value)) for phase, value in re.findall(
        r"\[WORKSPACE-(ROOT|ADMITTED|INHERITED|FD|OPEN|LEASE|DIRECTORY|PREAD|THREAD|POLICY|EXEC|PASS)\] id=(\d+)", text)]
    expected = ["ROOT", "ADMITTED", "INHERITED", "FD", "OPEN", "LEASE", "DIRECTORY", "PREAD", "THREAD", "POLICY", "EXEC", "PASS"]
    if [phase for phase, _ in observed] != expected * 2:
        raise ValueError(f"unexpected workspace receipt sequence {observed}")
    roots = []
    for i in (0, len(expected)):
        block = observed[i:i + len(expected)]
        values = {value for _, value in block}
        if len(values) != 1 or block[0][1] <= 0:
            raise ValueError(f"lineage changed in workspace launch: {block}")
        roots.append(block[0][1])
    if roots[0] == roots[1]:
        raise ValueError("independent roots shared a lineage")
    if text.count("privileged-denied") != 2:
        raise ValueError("expected privileged denial in both roots")
    if text.count("[EXEC] /app/musl_workspace returned code=0") != 2:
        raise ValueError("expected two successful terminal launches")
    if text.count("[PROCESS-RUN] VFS handles clean") < 2:
        raise ValueError("expected clean handle receipts")
    return roots

if __name__ == "__main__":
    result = check(Path(sys.argv[1]).read_text(errors="replace"))
    print(f"PASS private native workspace independent roots {result}; ordinary admission/inheritance/thread/exec/data mode policy exact")

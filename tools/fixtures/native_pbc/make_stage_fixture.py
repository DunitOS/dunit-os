#!/usr/bin/env python3
"""Generate native PBC fresh-candidate staging fixture (disposable live boot)."""
import argparse
import copy
import hashlib
import json
from pathlib import Path
from make_fixture import fixture


def sha(data):
    return hashlib.sha256(data).hexdigest()


def stage_fixture(output):
    fixture(output)
    overlay = output / "overlay"
    base = overlay / "pbc-test"
    raw = (base / "review.json").read_bytes()
    pin = sha(raw)
    manifest = json.loads(raw)
    alternate = copy.deepcopy(manifest)
    for source in sorted((base / "good").rglob("*")):
        if not source.is_file():
            continue
        relative = source.relative_to(base / "good")
        data = source.read_bytes()
        # Seed the original stage directly under a volatile /persist only
        # for the source-parent overlap negative. No live host data.
        seed = overlay / "persist" / relative
        seed.parent.mkdir(parents=True, exist_ok=True)
        seed.write_bytes(data)
        target = base / "alternate" / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        if relative.name == "stream.data":
            data = data[:-1] + bytes([data[-1] ^ 1])
            package, path = relative.as_posix().split("/", 1)
            for block in alternate["packages"]:
                if block["name"] == package:
                    for entry in block["files"]:
                        if entry["path"] == path:
                            entry["sha256"] = sha(data)
        target.write_bytes(data)
    other_raw = json.dumps(alternate, sort_keys=True, separators=(",", ":")).encode()
    (base / "alternate.json").write_bytes(other_raw)
    altpin = sha(other_raw)
    assert altpin != pin
    total_files = sum(len(p["files"]) for p in manifest["packages"])
    total_bytes = sum(f["size"] for p in manifest["packages"] for f in p["files"])
    review = "/pbc-test/review.json"
    verify = f"[PBC] pinned stage bytes verified: {total_files} files, {total_bytes} bytes; no install or ABI/mode claim"
    success = f"[PBC] fresh candidate synced and read back: {total_files} files, {total_bytes} bytes; no activation or persistence claim"
    destination = "/persist/pbc-stage-demo"
    cases = []
    def add(command, result, code):
        cases.append(("exec /app/pbc " + command, result, code))
    def absent(name):
        add(f"--verify-stage /persist/pbc-stage-{name} {review} {pin}", "[PBC] stage refused: ENOENT", 1)
    add(f"--stage /persist {review} {pin} /persist/pbc-stage-overlap", "[PBC] stage refused: source overlaps staging parent", 1)
    absent("overlap")
    add(f"--stage /pbc-test/wrong {review} {pin} /persist/pbc-stage-tamper", "[PBC] stage refused: payload digest mismatch", 1)
    absent("tamper")
    add(f"--stage /pbc-test/good {review} {'f'*64} /persist/pbc-stage-pin", "[PBC] stage refused: manifest pin mismatch", 1)
    absent("pin")
    add(f"--stage /pbc-test/good {review} {pin} /persist/pbc-stage-bad/child", "[PBC] stage refused: invalid fresh stage name", 1)
    absent("bad")
    add(f"--stage /pbc-test/good {review} {pin} {destination}", success, 0)
    add(f"--stage /pbc-test/alternate /pbc-test/alternate.json {altpin} {destination}", "[PBC] stage refused: EEXIST", 1)
    add(f"--verify-stage {destination}/packages {destination}/review.json {pin}", verify, 0)
    commands, actions, required = [], {}, ["[TERM-007] Starting main loop"]
    for command, marker, code in cases:
        assert command not in actions
        commands.append(command)
        status = f"[EXEC] /app/pbc returned code={code}"
        required.extend([marker, status])
        actions[command] = [{"wait_marker": marker, "timeout": 30},
                            {"wait_marker": status, "timeout": 15}]
    markers = {"description": "Native fresh-candidate staging on disposable volatile /persist; copy, sync, re-read; no activation",
               "run": {"config": "limine_test_terminal.conf", "cmd": commands, "command_actions": actions},
               "required": sorted(set(required)),
               "forbidden": ["[PANIC]", "[PBC] PANIC", "[USER-FAULT]", "[PROCESS-RUN] VFS handles leaked"]}
    (output / "markers-stage.json").write_text(json.dumps(markers, indent=2) + "\n")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("output", type=Path)
    stage_fixture(cli.parse_args().output)

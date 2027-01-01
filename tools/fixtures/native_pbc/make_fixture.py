#!/usr/bin/env python3
"""Generate original inert native PBC verification fixtures and QEMU markers.

Usage: python3 tools/fixtures/native_pbc/make_fixture.py NEW_SCRATCH_DIR
The directory must not exist. No recipes are obtained, built, or executed.
"""
import argparse
import copy
import hashlib
import json
from pathlib import Path


def sha(data):
    return hashlib.sha256(data).hexdigest()


def fixture(output):
    output.mkdir()
    overlay = output / "overlay"
    root = overlay / "pbc-test"
    root.mkdir(parents=True)
    leaves = {
        "demo/app/demo.data": b"demo-fixture\n",
        "lib/system/lib/empty.data": b"",
        "lib/system/lib/stream.data": bytes(range(251)) * 19,
    }
    manifest = {
        "format": 1, "kind": "offline-stage-review", "target": "x86_64",
        "plan_sha256": "1"*64, "sdk_sha256": "2"*64, "abi_sha256": "3"*64,
        "packages": [],
    }
    for package in ("demo", "lib"):
        files = []
        for relative, data in leaves.items():
            name, path = relative.split("/", 1)
            if name == package:
                files.append({"path": path, "size": len(data), "sha256": sha(data), "executable": False})
        manifest["packages"].append({"name": package, "files": files})

    def write_json(name, value):
        raw = json.dumps(value, sort_keys=True, separators=(",", ":")).encode()
        (root / name).write_bytes(raw)
        return sha(raw)

    pin = write_json("review.json", manifest)
    bad_path = copy.deepcopy(manifest)
    bad_path["packages"][0]["files"][0]["path"] = "app/../demo.data"
    bad_path_pin = write_json("path.json", bad_path)
    bad_target = copy.deepcopy(manifest)
    bad_target["target"] = "aarch64"
    bad_target_pin = write_json("target.json", bad_target)
    bad_owner = copy.deepcopy(manifest)
    bad_owner["packages"][1]["files"][0]["path"] = "app/demo.data"
    bad_owner_pin = write_json("owner.json", bad_owner)
    for name in ("good", "wrong", "extra", "missing"):
        for relative, data in leaves.items():
            if name == "missing" and relative.endswith("stream.data"):
                continue
            if name == "wrong" and relative.endswith("stream.data"):
                data = data[:-1] + bytes([data[-1] ^ 1])
            target = root / name / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
        if name == "extra":
            (root / name / "demo/app/extra.data").write_bytes(b"unexpected")
    good_marker = f"[PBC] pinned stage bytes verified: {len(leaves)} files, {sum(map(len, leaves.values()))} bytes; no install or ABI/mode claim"
    cases = [
        ("good", "review.json", pin, good_marker, 0),
        ("wrong", "review.json", pin, "[PBC] stage refused: payload digest mismatch", 1),
        ("extra", "review.json", pin, "[PBC] stage refused: stage directory entry count mismatch", 1),
        ("missing", "review.json", pin, "[PBC] stage refused: stage directory entry count mismatch", 1),
        ("good", "review.json", "f"*64, "[PBC] stage refused: manifest pin mismatch", 1),
        ("good", "path.json", bad_path_pin, "[PBC] stage refused: invalid artifact path", 1),
        ("good", "target.json", bad_target_pin, "[PBC] stage refused: manifest context mismatch", 1),
        ("good", "owner.json", bad_owner_pin, "[PBC] stage refused: duplicate artifact ownership", 1),
    ]
    commands, actions, required = [], {}, ["[TERM-007] Starting main loop"]
    for folder, review, digest, marker, code in cases:
        command = f"exec /app/pbc --verify-stage /pbc-test/{folder} /pbc-test/{review} {digest}"
        status = f"[EXEC] /app/pbc returned code={code}"
        commands.append(command)
        actions[command] = [{"wait_marker": marker, "timeout": 30}, {"wait_marker": status, "timeout": 15}]
        required.extend([marker, status])
    markers = {"description": "Native read-only PBC fixture; hashes actual VFS files and denies malformed or changed stages",
               "run": {"config": "limine_test_terminal.conf", "cmd": commands, "command_actions": actions},
               "required": sorted(set(required)),
               "forbidden": ["[PANIC]", "[PBC] PANIC", "[SDK] PANIC", "[USER-FAULT]", "[PROCESS-RUN] VFS handles leaked"]}
    (output / "markers.json").write_text(json.dumps(markers, indent=2) + "\n")
    print(output / "overlay")
    print(output / "markers.json")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("output", type=Path)
    fixture(cli.parse_args().output)

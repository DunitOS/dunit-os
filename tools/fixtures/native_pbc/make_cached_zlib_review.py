#!/usr/bin/env python3
"""Read-only review of the original zlib 1.4 Dunit-PB cache, no rebuild.

Copies only five known recipe outputs into a new private fixture directory.
SDK/ABI inventories pin the selected *review* context, not the historical
build SDK or a machine-code compatibility claim.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[3]
PINNED_SOURCE = "99623ef7097352da7993ba614161fd6a311e046e"
PB_RECEIPT_SHA = "2f5d6766538d678fe51d92ceb3e676a9268ae6f36b35bfb76f9dbac1e1c8277c"
PKGCONFIG_SHA = "ed507614eeb37ef0eb01927dc32287e73361c8b0e939317a18c0851c9afbceb0"
SELECTED_INVENTORY_SHA = "b4673e88e558e962cb24adf1fb4340f197cf276874bda2d89d82d2612a9be437"
PATHS = ("lib/libz.a", "include/zlib.h", "include/zconf.h",
         "share/licenses/zlib/LICENSE", "lib/pkgconfig/zlib.pc")


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def write_json(path, data):
    path.write_text(json.dumps(data, sort_keys=True, separators=(",", ":")) + "\n")
    return sha(path)


def inventory(base, name, out):
    rows = []
    for path in base.rglob("*"):
        rel = path.relative_to(base).as_posix()
        if path.is_symlink():
            rows.append({"path": rel, "type": "symlink", "target": os.readlink(path)})
        elif path.is_file():
            rows.append({"path": rel, "type": "file", "size": path.stat().st_size,
                         "sha256": sha(path), "mode": stat.S_IMODE(path.stat().st_mode)})
    if not rows:
        raise ValueError(f"empty {name}")
    return write_json(out / (name + ".json"), {
        "kind": name,
        "scope": "selected local review context; not historical build SDK provenance or running native ABI proof",
        "entries": sorted(rows, key=lambda row: row["path"]),
    })


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pb-root", type=Path, required=True)
    parser.add_argument("--artifact-system", type=Path, required=True)
    parser.add_argument("--artifact-inventory", type=Path, required=True)
    parser.add_argument("--cache-inventory", type=Path, required=True)
    parser.add_argument("--sdk-root", type=Path, required=True)
    parser.add_argument("--out-dir", type=Path, required=True)
    args = parser.parse_args()
    pb = args.pb_root.resolve()
    out = args.out_dir.resolve()
    if args.out_dir.is_symlink() or out.exists() or out.is_relative_to("/dev"):
        raise ValueError("use a new private fixture directory")
    out.mkdir(parents=True)
    cmd = [sys.executable, "-B"]
    with (out / "plan.json").open("x") as stream:
        subprocess.run(cmd + [str(pb / "tools/resolve_graph.py"), "--root", str(pb),
                               "--target", "x86_64", "zlib"], check=True, stdout=stream)
    plan = json.loads((out / "plan.json").read_text())
    graph = plan["build_order"]
    if len(graph) != 1 or graph[0]["name"] != "zlib" or graph[0]["version"] != "1.4" or graph[0]["source"]["commit"] != PINNED_SOURCE:
        raise ValueError("unexpected recipe graph")
    sdkpin = inventory(args.sdk_root.resolve(), "sdk-review-inventory", out)
    abipin = inventory(ROOT / "abi", "abi-review-inventory", out)
    original_path = pb / "zlib/proofs/x86_64.json"
    pkgconfig_path = pb / "zlib/proofs/x86_64-pkgconfig.json"
    if (sha(original_path) != PB_RECEIPT_SHA or sha(pkgconfig_path) != PKGCONFIG_SHA
            or sha(args.artifact_inventory) != SELECTED_INVENTORY_SHA):
        raise ValueError("historical independent evidence hashes do not match")
    original = json.loads(original_path.read_text())
    pkgconfig = json.loads(pkgconfig_path.read_text())
    if original["source_revision"] != PINNED_SOURCE or original["target"] != "x86_64":
        raise ValueError("historical zlib receipt is not the selected one")
    expected = json.loads(args.artifact_inventory.read_text())["files"]
    cached = json.loads(args.cache_inventory.read_text())["files"]
    receipts = {entry["path"].removeprefix("/system/"): entry for entry in original["artifacts"]}
    receipts["lib/pkgconfig/zlib.pc"] = {"sha256": pkgconfig["metadata_sha256"],
                                         "size": pkgconfig["metadata_bytes"]}
    files = []
    for rel in PATHS:
        source = args.artifact_system / rel
        if source.is_symlink() or not source.is_file():
            raise ValueError(f"not a regular cached artifact: {rel}")
        digest, size = sha(source), source.stat().st_size
        if ((expected[rel]["sha256"], expected[rel]["bytes"]) != (digest, size)
                or cached[rel]["sha256"] != digest or not cached[rel]["historical_exact"]):
            raise ValueError(f"cached artifact disagrees with historical inventory: {rel}")
        if rel in receipts and (receipts[rel]["sha256"], receipts[rel]["size"]) != (digest, size):
            raise ValueError(f"cached artifact disagrees with PB receipt: {rel}")
        destination = out / "stage/zlib/system" / rel
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, destination)
        destination.chmod(0o644)
        files.append({"path": "system/" + rel, "sha256": digest,
                      "size": size, "executable": False})
    manifestpin = write_json(out / "review.json", {
        "format": 1, "kind": "offline-stage-review", "target": "x86_64",
        "plan_sha256": plan["plan_sha256"], "sdk_sha256": sdkpin, "abi_sha256": abipin,
        "packages": [{"name": "zlib", "files": sorted(files, key=lambda row: row["path"])}],
    })
    context = {"scope": "Historical exact recipe-qualified zlib 1.4 bytes, no rebuild; current SDK/ABI review context independently inventoried, not original build key, signed publisher trust or compatibility qualification",
               "original_package_receipt_sha256": sha(original_path),
               "original_pkgconfig_receipt_sha256": sha(pkgconfig_path),
               "original_musl_revision": original["musl_revision"],
               "artifact_inventory_sha256": sha(args.artifact_inventory),
               "cache_inventory_sha256": sha(args.cache_inventory),
               "plan_sha256": plan["plan_sha256"], "sdk_review_sha256": sdkpin,
               "abi_review_sha256": abipin, "manifest_sha256": manifestpin,
               "total_bytes": sum(file["size"] for file in files), "files": files}
    (out / "review-context.json").write_text(json.dumps(context, indent=2, sort_keys=True) + "\n")
    subprocess.run(cmd + [str(pb / "tools/verify_stage.py"), "--root", str(pb),
                           "--plan", str(out / "plan.json"), "--manifest", str(out / "review.json"),
                           "--manifest-sha256", manifestpin, "--sdk-sha256", sdkpin,
                           "--abi-sha256", abipin, "--stage", str(out / "stage")], check=True)
    print(f"reviewed 5 historical zlib files, {context['total_bytes']} bytes; manifest SHA-256={manifestpin}")


if __name__ == "__main__":
    main()

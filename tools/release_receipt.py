#!/usr/bin/env python3
"""Offline local observation of Dunit release image integrity, NOT a signature."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
import tempfile

NAMES = ("dunit_dwm.iso", "dunit_minimal.iso")
GITLINKS = (
    "toolchains/dunit-musl", "toolchains/dunit-tcc",
    "userspace/system_apps/gui_server",
)
TOOLS = ("rustc", "cargo", "linker", "xorriso", "limine_commit")
SCHEMA = "dunit-release-receipt-v1"
SCOPE = "local-observation-integrity-only"
HEX40 = re.compile(r"[0-9a-f]{40}\Z")
HEX64 = re.compile(r"[0-9a-f]{64}\Z")

def need(condition, message):
    if not condition:
        raise ValueError(message)

def no_duplicates(pairs):
    result = {}
    for key, value in pairs:
        need(key not in result, "duplicate JSON key")
        result[key] = value
    return result

def load_json(path):
    with path.open(encoding="utf-8") as file:
        return json.load(file, object_pairs_hook=no_duplicates)

def hex_value(value, pattern):
    return isinstance(value, str) and pattern.fullmatch(value) is not None

def exact_keys(obj, keys, message):
    need(isinstance(obj, dict) and set(obj) == set(keys), message)

def git(repo, *args):
    return subprocess.check_output(["git", "-C", str(repo), *args], text=True,
                                   stderr=subprocess.PIPE).strip()

def source_info(repo):
    commit = git(repo, "rev-parse", "HEAD")
    tree = git(repo, "rev-parse", "HEAD^{tree}")
    dirty = bool(git(repo, "status", "--porcelain", "--untracked-files=no"))
    need(not dirty, "tracked source is dirty; cannot record clean-source receipt")
    links = {}
    for path in GITLINKS:
        row = git(repo, "ls-tree", "HEAD", "--", path)
        fields, _, name = row.partition("\t")
        mode, typ, sha = fields.split() if fields else ("", "", "")
        need(mode == "160000" and typ == "commit" and name == path
             and hex_value(sha, HEX40), f"missing exact gitlink {path}")
        links[path] = sha
    return {"commit": commit, "tree": tree, "tracked_dirty": False,
            "gitlinks": links}

def file_record(directory, name):
    need(name in NAMES, "unexpected artifact")
    path = directory / name
    # Keep one open descriptor for both bytes counted and bytes hashed.
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0)
    fd = os.open(path, flags)
    with os.fdopen(fd, "rb") as file:
        before = os.fstat(file.fileno())
        need(stat.S_ISREG(before.st_mode) and before.st_size > 0,
             f"{name}: not a nonempty regular file")
        h = hashlib.sha256()
        size = 0
        while chunk := file.read(1024 * 1024):
            h.update(chunk)
            size += len(chunk)
        after = os.fstat(file.fileno())
        need(size == before.st_size == after.st_size
             and before.st_mtime_ns == after.st_mtime_ns
             and before.st_ctime_ns == after.st_ctime_ns,
             f"{name}: changed during reading")
    return {"name": name, "size_bytes": size, "sha256": h.hexdigest()}

def validate(receipt):
    exact_keys(receipt, ("schema", "scope", "source", "tools", "artifacts"),
               "unexpected receipt fields")
    need(receipt["schema"] == SCHEMA and receipt["scope"] == SCOPE,
         "unsupported receipt schema/scope")
    source = receipt["source"]
    exact_keys(source, ("commit", "tree", "tracked_dirty", "gitlinks"),
               "invalid source fields")
    need(hex_value(source["commit"], HEX40) and hex_value(source["tree"], HEX40)
         and source["tracked_dirty"] is False, "invalid source identity")
    exact_keys(source["gitlinks"], GITLINKS, "invalid gitlink set")
    need(all(hex_value(v, HEX40) for v in source["gitlinks"].values()),
         "invalid gitlink identity")
    tools = receipt["tools"]
    exact_keys(tools, TOOLS, "invalid tool identity fields")
    need(all(isinstance(tools[k], str) and 0 < len(tools[k].strip()) <= 4096
             for k in TOOLS), "invalid tool identity")
    need(hex_value(tools["limine_commit"], HEX40),
         "missing exact Limine commit identity")
    art = receipt["artifacts"]
    need(isinstance(art, list) and len(art) == len(NAMES), "invalid artifact set")
    for record, name in zip(art, NAMES):
        exact_keys(record, ("name", "size_bytes", "sha256"), "invalid artifact fields")
        need(record["name"] == name and type(record["size_bytes"]) is int
             and record["size_bytes"] > 0 and hex_value(record["sha256"], HEX64),
             f"{name}: invalid artifact metadata")

def create(repo, directory, output, tool_versions):
    receipt = {"schema": SCHEMA, "scope": SCOPE,
               "source": source_info(repo), "tools": load_json(tool_versions),
               "artifacts": [file_record(directory, name) for name in NAMES]}
    validate(receipt)
    need(output.resolve() not in {(directory / n).resolve() for n in NAMES},
         "receipt must not overwrite an ISO")
    tmp = None
    try:
        with tempfile.NamedTemporaryFile("w", dir=output.parent, delete=False,
                                         encoding="utf-8") as f:
            tmp = Path(f.name)
            json.dump(receipt, f, sort_keys=True, indent=2)
            f.write("\n")
        os.replace(tmp, output)
    finally:
        if tmp is not None:
            tmp.unlink(missing_ok=True)
    return receipt

def verify(directory, receipt):
    validate(receipt)
    for expected in receipt["artifacts"]:
        observed = file_record(directory, expected["name"])
        need(observed == expected, f"{expected['name']}: size or SHA-256 mismatch")

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    p = sub.add_parser("create")
    p.add_argument("--repo", type=Path, default=Path("."))
    p.add_argument("--artifact-dir", type=Path, required=True)
    p.add_argument("--output", type=Path, required=True)
    p.add_argument("--tool-versions", type=Path, required=True,
                   help="explicit local version capture (no tool download)")
    p = sub.add_parser("verify")
    p.add_argument("--artifact-dir", type=Path, required=True)
    p.add_argument("--receipt", type=Path, required=True)
    args = parser.parse_args()
    try:
        if args.action == "create":
            create(args.repo, args.artifact_dir, args.output, args.tool_versions)
        else:
            verify(args.artifact_dir, load_json(args.receipt))
        print("Dunit release image receipt: local integrity only, not publisher authentication")
        return 0
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        print(f"release receipt: {error}", file=sys.stderr)
        return 1

if __name__ == "__main__":
    raise SystemExit(main())

#!/usr/bin/env python3
"""Read-only review gate for the fixed, non-installing Wi-Fi diagnostic input set."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import stat

MANIFEST_SHA = "a1f7e03d24fed91ee2978b7f6c0300e970bfa32999f221648a99323d9bdde663"
COMMITS = {"397a1b97fc3659ced2f46c7db9ad36c7dbc5ce37", "12fe085fa4096dedd82a9af0901fb8721379011f"}
MAX_FILE = 32 * 1024 * 1024
EXPECTED = {"firmware": (52, 81_196_342), "license": (21, 1_430_550), "provenance": (2, 674_346)}


def relative_parts(value):
    if not isinstance(value, str) or not value or value.startswith("/"):
        raise ValueError(f"not a canonical relative path: {value!r}")
    parts = value.split("/")
    if any(p in ("", ".", "..") or not re.fullmatch(r"[A-Za-z0-9_.-]+", p) for p in parts):
        raise ValueError(f"noncanonical path: {value!r}")
    return parts


def load_manifest(manifest):
    # The digest is independently supplied by the reviewed source receipt, not
    # obtained from the manifest or its directory. No user-defined path additions.
    fd = os.open(manifest, os.O_RDONLY | os.O_CLOEXEC | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as stream:
        info = os.fstat(stream.fileno())
        if not stat.S_ISREG(info.st_mode) or not 1 <= info.st_size <= 256 * 1024:
            raise ValueError("unapproved manifest type or size")
        raw = stream.read(256 * 1024 + 1)
    if len(raw) > 256 * 1024 or hashlib.sha256(raw).hexdigest() != MANIFEST_SHA:
        raise ValueError("unapproved manifest content")
    data = json.loads(raw)
    if data["schema"] != "dunit-wifi-diagnostic-firmware-review-v1" or not data["review_only"] or data["activation"] or data["installer"]:
        raise ValueError("unexpected scope")
    groups = {k: [0, 0] for k in EXPECTED}
    paths, destinations = set(), set()
    for entry in data["entries"]:
        kind, commit, rel = entry["kind"], entry["commit"], entry["source_relative"]
        if commit not in COMMITS or kind not in EXPECTED:
            raise ValueError("unknown commit or kind")
        relative_parts(rel)
        stage = entry["staging_relative"]
        relative_parts(stage)
        if stage != commit + "/" + rel or stage in paths:
            raise ValueError("duplicate or incorrect staging path")
        paths.add(stage)
        dest = entry["destination"]
        if not dest.startswith(("/system/firmware/", "/system/share/licenses/")):
            raise ValueError("destination outside reviewed data roots")
        relative_parts(dest[1:])
        if (kind == "firmware") != dest.startswith("/system/firmware/") or dest in destinations:
            raise ValueError("wrong or duplicate VFS path")
        destinations.add(dest)
        size = entry["bytes"]
        if type(size) is not int or not 1 <= size <= MAX_FILE or not re.fullmatch(r"[0-9a-f]{64}", entry["sha256"]):
            raise ValueError("invalid size or digest")
        groups[kind][0] += 1
        groups[kind][1] += size
    if {k: tuple(v) for k, v in groups.items()} != EXPECTED or len(paths) != 75 or data["total_payload_bytes"] != 83_301_238:
        raise ValueError("unexpected count/aggregate")
    if sum(8 + len(e["destination"].encode()) + e["bytes"] for e in data["entries"]) != 83_306_442:
        raise ValueError("unexpected packed increment")
    licenses = {e["destination"] for e in data["entries"] if e["kind"] == "license"}
    for entry in data["entries"]:
        if entry["kind"] == "firmware" and (not entry["license_destinations"] or not set(entry["license_destinations"]) <= licenses):
            raise ValueError("missing associated license")
    return data


def open_regular(root_fd, relative):
    parts = relative_parts(relative)
    owned = os.dup(root_fd)
    try:
        for part in parts[:-1]:
            nxt = os.open(part, os.O_RDONLY | os.O_DIRECTORY | os.O_CLOEXEC | os.O_NOFOLLOW, dir_fd=owned)
            os.close(owned)
            owned = nxt
        fd = os.open(parts[-1], os.O_RDONLY | os.O_CLOEXEC | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=owned)
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            os.close(fd)
            raise ValueError(f"not a regular file: {relative}")
        return fd
    finally:
        os.close(owned)


def verify_file(root_fd, relative, entry, sink=None):
    fd = open_regular(root_fd, relative)
    try:
        expected = entry["bytes"]
        before = os.fstat(fd)
        if before.st_size != expected or not 0 < expected <= MAX_FILE:
            raise ValueError(f"incorrect file length: {relative}")
        remaining = expected
        digest = hashlib.sha256()
        while remaining:
            chunk = os.read(fd, min(1024 * 1024, remaining))
            if not chunk:
                raise ValueError(f"truncated file: {relative}")
            digest.update(chunk)
            if sink is not None:
                sink.write(chunk)
            remaining -= len(chunk)
        if os.read(fd, 1):
            raise ValueError(f"unexpected file suffix: {relative}")
        after = os.fstat(fd)
        if (before.st_dev, before.st_ino, before.st_size, before.st_mtime_ns) != (after.st_dev, after.st_ino, after.st_size, after.st_mtime_ns):
            raise ValueError(f"file changed during verification: {relative}")
        if digest.hexdigest() != entry["sha256"]:
            raise ValueError(f"incorrect file digest: {relative}")
        return digest.hexdigest()
    finally:
        os.close(fd)


def tree_members(root):
    files, directories = set(), set()
    if root.is_symlink() or not root.is_dir():
        raise ValueError("stage is not a real directory")
    for current, dirs, names in os.walk(root, followlinks=False):
        for name, kind in [(n, "dir") for n in dirs] + [(n, "file") for n in names]:
            p = Path(current) / name
            rel = p.relative_to(root).as_posix()
            relative_parts(rel)
            mode = p.lstat().st_mode
            if kind == "dir" and stat.S_ISDIR(mode):
                directories.add(rel)
            elif kind == "file" and stat.S_ISREG(mode):
                files.add(rel)
            else:
                raise ValueError(f"nonregular stage member: {rel}")
    return files, directories


def verify_stage(stage, data):
    expected_paths = {e["staging_relative"] for e in data["entries"]}
    expected_dirs = {"/".join(relative_parts(p)[:i]) for p in expected_paths for i in range(1, len(relative_parts(p)))}
    if tree_members(stage) != (expected_paths, expected_dirs):
        raise ValueError("stage has missing or unlisted files/directories")
    root_fd = os.open(stage, os.O_RDONLY | os.O_DIRECTORY | os.O_CLOEXEC | os.O_NOFOLLOW)
    try:
        for e in data["entries"]:
            verify_file(root_fd, e["staging_relative"], e)
    finally:
        os.close(root_fd)
    if tree_members(stage) != (expected_paths, expected_dirs):
        raise ValueError("stage changed during verification")
    return {"scope": "review-only, no installer/activation", "entries": len(expected_paths), "bytes": data["total_payload_bytes"], "manifest_sha256": MANIFEST_SHA, "metadata_verified": True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stage", type=Path)
    parser.add_argument("--manifest", type=Path, default=Path(__file__).with_name("diagnostic-firmware-public.json"))
    args = parser.parse_args()
    print(json.dumps(verify_stage(args.stage, load_manifest(args.manifest)), indent=2))


if __name__ == "__main__":
    main()

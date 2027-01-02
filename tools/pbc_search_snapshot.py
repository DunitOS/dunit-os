#!/usr/bin/env python3
"""Project only search metadata from an exact, local Package Base git commit.

No checkout, imports, recipe scripts, submodules or network fetches. The
committer reviews the source commit separately. The projection is metadata
for offline discovery, never authority to run a recipe or trust an artifact.
"""
import argparse
import hashlib
import os
from pathlib import Path
import re
import subprocess
import tomllib

NAME = re.compile(r"[a-z0-9][a-z0-9+._-]{0,63}\Z")
HEX40 = re.compile(r"[0-9a-f]{40}\Z")
MAX_BLOB = 32 * 1024
MAX_ROWS = 256
MAX_INDEX = 128 * 1024


def git(repo, *args):
    # Bound output before splitting it into rows. Do not fetch missing blobs
    # or consult replacement refs in a partially populated local repository.
    limit = 4 * 1024 * 1024 if args[0] == "ls-tree" else MAX_BLOB
    with subprocess.Popen(["git", "-C", str(repo), *args], stdout=subprocess.PIPE,
                          env={**os.environ, "GIT_NO_LAZY_FETCH": "1",
                               "GIT_NO_REPLACE_OBJECTS": "1", "GIT_TERMINAL_PROMPT": "0"}) as proc:
        raw = proc.stdout.read(limit + 1)
        if len(raw) > limit:
            proc.kill()
            raise ValueError("git input exceeds projection limit")
        if proc.wait():
            raise ValueError("cannot read exact local git object")
        return raw


def field(value, limit, label):
    if (not isinstance(value, str) or not 1 <= len(value) <= limit or
            not value.isascii() or any(not 32 <= ord(ch) < 127 for ch in value)):
        raise ValueError(f"invalid {label}")
    if value != " ".join(value.split()):
        raise ValueError(f"noncanonical whitespace in {label}")
    return value


def words(value, kind):
    if (not isinstance(value, list) or len(value) > 32 or
            any(not isinstance(s, str) or not NAME.fullmatch(s) for s in value) or
            len(set(value)) != len(value)):
        raise ValueError(f"invalid {kind}")
    if kind == "keywords" and any(not re.fullmatch(r"[a-z]+(?:-[a-z]+)*", s) for s in value):
        raise ValueError("invalid keyword")
    return ",".join(sorted(value))


def build(repo, commit, source="dunit"):
    if not HEX40.fullmatch(commit) or int(commit, 16) == 0 or not NAME.fullmatch(source):
        raise ValueError("invalid source identity")
    if git(repo, "cat-file", "-t", commit) != b"commit\n":
        raise ValueError("exact commit required")
    # Default path quoting is irrelevant with -z. Require non-executable regular
    # recipe files and folder/name agreement. Symlinks and submodule trees are
    # not followed. Inspect all direct package.toml entries or fail atomically.
    entries = git(repo, "ls-tree", "-rlz", commit).split(b"\0")
    recipes = []
    for entry in entries:
        if not entry:
            continue
        meta, path = entry.split(b"\t", 1)
        if path.count(b"/") != 1 or not path.endswith(b"/package.toml"):
            continue
        folder = path.split(b"/", 1)[0].decode("ascii")
        mode, kind, oid, size = meta.split()
        if (not NAME.fullmatch(folder) or (mode, kind) != (b"100644", b"blob")
                or not size.isdigit() or not 0 < int(size) <= MAX_BLOB):
            raise ValueError(f"{folder}: invalid recipe object")
        recipes.append((folder, oid.decode("ascii"), int(size)))
    if not 0 < len(recipes) <= MAX_ROWS:
        raise ValueError("catalogue recipe count outside bounds")
    rows = []
    for folder, oid, size in sorted(recipes):
        data = git(repo, "cat-file", "blob", oid)
        if len(data) != size:
            raise ValueError(f"{folder}: recipe size mismatch")
        recipe = tomllib.loads(data.decode("utf-8"))
        if type(recipe.get("format")) is not int or recipe["format"] != 1 or recipe.get("name") != folder:
            raise ValueError(f"{folder}: invalid recipe identity")
        version = field(recipe.get("version"), 64, "version")
        description = field(recipe.get("description"), 512, "description")
        commands = words(recipe.get("commands"), "commands")
        keywords = words(recipe.get("keywords", []), "keywords")
        targets = recipe.get("build", {}).get("targets")
        if (not isinstance(targets, list) or not targets or
                any(t not in ("x86_64", "aarch64") for t in targets) or len(set(targets)) != len(targets)):
            raise ValueError(f"{folder}: invalid targets")
        src = recipe.get("source", {})
        kind = src.get("kind")
        pin = src.get("sha256") if kind == "archive" else src.get("commit") if kind == "git" else None
        width = 64 if kind == "archive" else 40
        if not isinstance(pin, str) or not re.fullmatch(r"[a-f0-9]{%s}" % width, pin) or not int(pin, 16):
            raise ValueError(f"{folder}: invalid source pin")
        rows.append("\t".join((folder, version, ",".join(sorted(targets)),
                              commands, keywords, description, kind, pin, hashlib.sha256(data).hexdigest())))
    header = f"DUNIT-PBC-SEARCH-V1\t{source}\t{commit}\t{len(rows)}"
    raw = ("\n".join([header, *rows]) + "\n").encode("ascii")
    if len(raw) > MAX_INDEX:
        raise ValueError("index exceeds bound")
    return raw


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--repo", type=Path, required=True)
    p.add_argument("--commit", required=True)
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--check", action="store_true")
    a = p.parse_args()
    raw = build(a.repo, a.commit)
    if a.check:
        if a.out.read_bytes() != raw:
            p.error("stored snapshot does not match exact recipe commit")
    else:
        with a.out.open("xb") as f:
            f.write(raw)
    print(f"{len(raw)} bytes; SHA256 {hashlib.sha256(raw).hexdigest()}")

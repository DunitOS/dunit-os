#!/usr/bin/env python3
"""Create, verify or install the separate, offline Dunit text shaping kit."""

import argparse
import gzip
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import tarfile
import tempfile
import tomllib

import bundle


SOURCE = bundle.ROOT / "sdk-kits/text-shaping"
KIND = "dunit-text-shaping-kit"
LOCK_SHA256 = "30b8d08e3e7aa4b0595ab7c40035fbf7d5ea33676063bd9d3b66dfc274eb49cc"
MAX_BYTES = 16 * 1024 * 1024
MAX_FILES = 4000
ORIGIN = "registry+https://github.com/rust-lang/crates.io-index"
CONFIG = """[source.crates-io]
replace-with = "dunit-shaping-vendor"
[source.dunit-shaping-vendor]
directory = "vendor"
[net]
offline = true
"""


def locked_packages(root):
    lock = root / "Cargo.lock"
    if lock.is_symlink() or lock.stat().st_size > 32_768 or bundle.digest(lock) != LOCK_SHA256:
        raise ValueError("the text shaping kit lock does not match the reviewed closure")
    packages = tomllib.loads(lock.read_text())["package"]
    return sorted((entry for entry in packages if entry.get("source") == ORIGIN), key=lambda p: p["name"])


def provenance(root, packages):
    vendors = root / "vendor"
    names = {f"{entry['name']}-{entry['version']}" for entry in packages}
    if len(names) != 13 or {p.name for p in vendors.iterdir()} != names:
        raise ValueError("the kit must contain exactly the 13 locked vendor directories")
    result = []
    for entry in packages:
        name = f"{entry['name']}-{entry['version']}"
        vendor = vendors / name
        declared = tomllib.loads((vendor / "Cargo.toml").read_text())["package"]
        if declared["name"] != entry["name"] or declared["version"] != entry["version"]:
            raise ValueError(f"mismatched vendor identity: {name}")
        checksum = json.loads((vendor / ".cargo-checksum.json").read_text())
        files = {f.relative_to(vendor).as_posix(): bundle.digest(f) for f in bundle.regular_files(vendor)
                 if f != vendor / ".cargo-checksum.json"}
        if checksum != {"package": entry["checksum"], "files": files}:
            raise ValueError(f"vendor receipt mismatch: {name}")
        notices = sorted(f for f in files if f.upper().startswith(("LICENSE", "COPYRIGHT", "COPYING")))
        if not isinstance(declared.get("license"), str) or not notices:
            raise ValueError(f"missing shipped license files: {name}")
        result.append({"package": name, "source": entry["source"], "archive_sha256": entry["checksum"],
                       "declared_license": declared["license"], "notices": notices})
    return result


def entries(root):
    count = size = 0
    for file in bundle.regular_files(root):
        if file.relative_to(root).as_posix() == bundle.MANIFEST:
            continue
        attributes = file.stat()
        size += attributes.st_size
        count += 1
        if count > MAX_FILES or size > MAX_BYTES:
            raise ValueError("the opt-in kit exceeds its file/byte limits")
        yield file, attributes


def verify(root):
    root = root.resolve(strict=True)
    metadata = root / bundle.MANIFEST
    if not metadata.is_file() or metadata.is_symlink() or metadata.stat().st_size > 2 * 1024 * 1024:
        raise ValueError("missing or oversized opt-in kit manifest")
    manifest = json.loads(metadata.read_text())
    if not isinstance(manifest, dict) or manifest.get("kind") != KIND:
        raise ValueError("this is not the independent Dunit text shaping kit")
    # Apply the smaller kit bounds before the generic SDK reads any hashes.
    count = sum(1 for _ in entries(root))
    bundle.verify(root)
    if (root / ".cargo/config.toml").read_text() != CONFIG:
        raise ValueError("missing or changed kit-local offline Cargo configuration")
    expected = provenance(root, locked_packages(root))
    if json.loads((root / "sources.json").read_text()) != expected:
        raise ValueError("the kit's source/license inventory does not match its vendored inputs")
    return count


def create(output, cargo_home):
    output = output.absolute()
    if output.exists() or output.is_symlink():
        raise ValueError("kit archive output already exists")
    packages = locked_packages(SOURCE)
    with tempfile.TemporaryDirectory(prefix=".dunit-text-kit-", dir=output.parent) as temp:
        scratch = Path(temp)
        stage = scratch / "kit"
        stage.mkdir()
        for name in ("Cargo.toml", "Cargo.lock", "README.md"):
            shutil.copyfile(SOURCE / name, stage / name)
        for directory in ("src", "tests", "fixtures"):
            bundle.copy_tree(SOURCE / directory, stage / directory)
        tools = stage / "tools"
        tools.mkdir()
        shutil.copyfile(Path(__file__), tools / "text_shaping_kit.py")
        shutil.copyfile(Path(bundle.__file__), tools / "bundle.py")
        vendor = stage / "vendor"
        vendor.mkdir()
        for package in packages:
            bundle.vendor_crate(package, cargo_home, vendor)
        (stage / ".cargo").mkdir()
        (stage / ".cargo/config.toml").write_text(CONFIG)
        (stage / "sources.json").write_text(json.dumps(provenance(stage, packages), sort_keys=True, indent=2) + "\n")

        files = {}
        for file, attr in entries(stage):
            mode = 0o755 if attr.st_mode & 0o111 else 0o644
            file.chmod(mode)
            files[file.relative_to(stage).as_posix()] = {
                "sha256": bundle.digest(file), "size": attr.st_size, "mode": mode,
            }
        (stage / bundle.MANIFEST).write_text(
            json.dumps({"kind": KIND, "schema_version": 1, "files": files}, sort_keys=True, indent=2) + "\n")
        (stage / bundle.MANIFEST).chmod(0o644)
        verify(stage)

        archive = scratch / "kit.tar.gz"
        with (archive.open("wb") as stream,
              gzip.GzipFile(filename="", mode="wb", fileobj=stream, mtime=0) as compressed,
              tarfile.open(fileobj=compressed, mode="w") as tar):
            for file in bundle.regular_files(stage):
                header = tar.gettarinfo(str(file), arcname=file.relative_to(stage).as_posix())
                header.uid = header.gid = header.mtime = 0
                header.uname = header.gname = ""
                with file.open("rb") as source:
                    tar.addfile(header, source)
        os.link(archive, output)
    return output


def install(archive, destination, expected_sha256):
    if not re.fullmatch(r"[a-f0-9]{64}", expected_sha256) or not archive.is_file():
        raise ValueError("a regular opt-in kit archive and expected SHA-256 are required")
    with archive.open("rb") as stream:
        snapshot = stream.read(MAX_BYTES + 1)
    if len(snapshot) > MAX_BYTES or hashlib.sha256(snapshot).hexdigest() != expected_sha256:
        raise ValueError("kit archive does not match its expected SHA-256 or input limit")
    destination = destination.absolute()
    if destination.exists() or destination.is_symlink():
        raise ValueError("kit install destination already exists")
    with tempfile.TemporaryDirectory(prefix=".dunit-text-kit-install-", dir=destination.parent) as temp:
        checked = Path(temp) / "checked.tar.gz"
        checked.write_bytes(snapshot)
        with tarfile.open(checked, "r:gz") as tar:
            size = 0
            seen = set()
            for item in tar:
                bundle.safe_name(item.name)
                size += item.size
                if (not item.isfile() or item.mode not in (0o644, 0o755) or item.name in seen
                        or size > MAX_BYTES or len(seen) == MAX_FILES):
                    raise ValueError("opt-in kit archive contains unsupported or excess entries")
                seen.add(item.name)
        staged = bundle.install(checked, Path(temp) / "kit")
        verify(staged)
        destination.mkdir()
        try:
            os.rename(staged, destination)
        except BaseException:
            destination.rmdir()
            raise
    return destination


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    pack = commands.add_parser("create")
    pack.add_argument("archive", type=Path)
    pack.add_argument("--cargo-home", type=Path, required=True, help="prefilled separate kit cache")
    unpack = commands.add_parser("install")
    unpack.add_argument("archive", type=Path)
    unpack.add_argument("destination", type=Path)
    unpack.add_argument("--sha256", required=True)
    check = commands.add_parser("verify")
    check.add_argument("directory", type=Path)
    args = parser.parse_args()
    try:
        if args.command == "create":
            print(create(args.archive, args.cargo_home))
        elif args.command == "install":
            print(install(args.archive, args.destination, args.sha256))
        else:
            print(f"verified {verify(args.directory)} files in the opt-in text shaping kit")
    except (OSError, ValueError, KeyError, tarfile.TarError) as error:
        parser.exit(1, f"[TEXT-KIT] {error}\n")


if __name__ == "__main__":
    main()

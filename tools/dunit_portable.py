#!/usr/bin/env python3
"""Private host-only prototype: two native CLI ELFs, one identity and resource set.

This is not an installed package format, trust policy, or public ARM launcher.
"""
from __future__ import annotations

import argparse
import fcntl
import gzip
import hashlib
import io
import json
import os
from pathlib import Path, PurePosixPath
import re
import struct
import stat
import subprocess
import tempfile

from check_userspace_elf import check
from dunit_manifest import parse_manifest, installed_manifest

ROOT = Path(__file__).resolve().parents[1]
TARGETS = {"x86_64": ("x86_64-unknown-none", 62),
           "aarch64": ("aarch64-unknown-none-softfloat", 183)}
MAX_ELF = 16 * 1024 * 1024
MAX_INDEX = 128 * 1024
MAX_RESOURCE = 2 * 1024 * 1024
MAX_RESOURCES = 64
MAX_RESOURCE_BYTES = 8 * 1024 * 1024
PROFILE = "native-static-v0"


def digest(data):
    return hashlib.sha256(data).hexdigest()


def abi_digest(root):
    files = sorted((root / "abi").glob("*.abi"))
    if not files:
        raise ValueError("native ABI sources missing")
    return digest(b"".join(p.name.encode() + b"\0" + p.read_bytes() for p in files))


def bounded_read(path, limit):
    if path.is_symlink() or not path.is_file() or path.stat().st_size > limit:
        raise ValueError(f"expected bounded regular file: {path}")
    with path.open("rb") as source:
        data = source.read(limit + 1)
    if len(data) > limit:
        raise ValueError(f"oversized file: {path}")
    return data


def json_unique(data):
    def pairs(items):
        obj = {}
        for name, value in items:
            if name in obj:
                raise ValueError(f"duplicate JSON key: {name}")
            obj[name] = value
        return obj
    return json.loads(data, object_pairs_hook=pairs)


def fields(obj, required, label):
    if type(obj) is not dict or set(obj) != set(required.split()):
        raise ValueError(f"unexpected {label} fields")


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def digest_field(value):
    return isinstance(value, str) and re.fullmatch(r"[0-9a-f]{64}", value) is not None


def size_field(value, limit):
    return type(value) is int and 0 <= value <= limit


def relative_name(name):
    require(isinstance(name, str) and len(name) <= 120 and bool(name), "invalid resource path")
    parts = name.split("/")
    require(all(p not in ("", ".", "..") and re.fullmatch(r"[A-Za-z0-9_.-]+", p) for p in parts),
            "resource path must be normalized relative ASCII")
    return PurePosixPath(name)


def resource_destination(app_id, name):
    path = f"assets/apps/{app_id}/{relative_name(name)}"
    require(len(path.encode()) <= 120, "resource path exceeds native example bound")
    return path


def regular_tree(root, file_limit=MAX_RESOURCES + 4):
    require(root.is_dir() and not root.is_symlink(), "expected a regular package directory")
    files = set()
    count = 0
    for path in root.rglob("*"):
        count += 1
        require(count <= 512, "package path count exceeds limit")
        if path.is_symlink() or not (path.is_dir() or path.is_file()):
            raise ValueError(f"symlink/special file in package: {path}")
        if path.is_file():
            files.add(path.relative_to(root).as_posix())
            require(len(files) <= file_limit, "package file count exceeds limit")
    return files


def publish_directory(destination, make):
    destination = destination.absolute()
    require(not destination.exists() and not destination.is_symlink(), "output already exists")
    destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".dunit-portable-", dir=destination.parent) as tmp:
        stage = Path(tmp) / "generation"
        stage.mkdir()
        make(stage)
        # Reserve exclusively. Never replace an unrelated existing generation.
        destination.mkdir()
        try:
            os.rename(stage, destination)
        except BaseException:
            try:
                destination.rmdir()
            except OSError:
                pass
            raise
    return destination


def publish_cached_generation(directory, make):
    """Publish an immutable verified build generation, reusing only exact bytes.

    Compiles in a fresh sibling so a failed architecture cannot leave partial
    output. The artifact index commits to manifest, ELF payloads, original ELF
    symbols and all resources; the complete tree is compared on cache hits.
    """
    directory = directory.absolute()
    require(not directory.is_symlink(), "portable generation root may not be a symlink")
    directory.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".dunit-portable-", dir=directory) as tmp:
        stage = Path(tmp) / "generation"
        stage.mkdir()
        make(stage)
        key = digest(bounded_read(stage / "package/artifacts.json", MAX_INDEX))
        destination = directory / key
        # Open without truncation/symlink following. Serializes publication, not
        # Cargo compilation, whose independent target caches use Cargo's locks.
        fd = os.open(directory / ".publish.lock", os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW | os.O_NONBLOCK, 0o600)
        with os.fdopen(fd, 'rb+') as lock:
            require(stat.S_ISREG(os.fstat(lock.fileno()).st_mode), "portable generation lock must be regular")
            fcntl.flock(lock, fcntl.LOCK_EX)
            if destination.exists() or destination.is_symlink():
                expected = regular_tree(stage, MAX_RESOURCES + 6)
                require(regular_tree(destination, MAX_RESOURCES + 6) == expected,
                        "existing portable generation tree differs; choose a fresh --portable-output")
                for name in sorted(expected):
                    require(bounded_read(stage / name, MAX_ELF) == bounded_read(destination / name, MAX_ELF),
                            "existing portable generation bytes differ; choose a fresh --portable-output")
                return destination
            destination.mkdir()
            try:
                os.rename(stage, destination)
            except BaseException:
                try:
                    destination.rmdir()
                except OSError:
                    pass
                raise
        return destination


def compress(data):
    stream = io.BytesIO()
    with gzip.GzipFile(filename="", fileobj=stream, mode="wb", mtime=0, compresslevel=9) as output:
        output.write(data)
    return stream.getvalue()


def decompress(data, raw_size):
    require(size_field(raw_size, MAX_ELF) and raw_size > 0, "invalid ELF decoded size")
    with gzip.GzipFile(fileobj=io.BytesIO(data), mode="rb") as source:
        decoded = source.read(raw_size + 1)
    require(len(decoded) == raw_size, "ELF decoded size mismatch")
    return decoded


def loaded_identity(data):
    """Compare loaded bytes and entry/LOAD layout across target-capable stripping.

    Strip legitimately changes non-runtime ELF section-table fields in the
    mapped ELF header. Do not ignore other loaded bytes or any program headers.
    """
    _, machine, _, entry, phoff, _, _, _, phsize, phnum, _, _, _ = struct.unpack_from("<HHIQQQIHHHHHH", data, 16)
    result = []
    for index in range(phnum):
        header = struct.unpack_from("<IIQQQQQQ", data, phoff + phsize * index)
        typ, _, off, _, _, size, _, _ = header
        if typ == 1:
            segment = bytearray(data[off:off + size])
            for first, last in ((40, 48), (58, 64)):
                for position in range(max(first, off), min(last, off + size)):
                    segment[position - off] = 0
            result.append((header, digest(segment)))
        else:
            result.append(header)
    return machine, entry, result


def tool_info():
    sysroot = Path(subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip())
    version = subprocess.check_output(["rustc", "-vV"], text=True)
    host = next(line.split(": ", 1)[1] for line in version.splitlines() if line.startswith("host: "))
    strip = sysroot / "lib/rustlib" / host / "bin/llvm-strip"
    require(strip.is_file(), "portable preview needs rustup llvm-tools (target-capable llvm-strip)")
    return strip, version


def prepare_resources(root, app, package):
    if root is None:
        return []
    blobs = package / "resources"
    index = []
    total = 0
    for name in sorted(regular_tree(root, MAX_RESOURCES)):
        require(len(index) < MAX_RESOURCES, "resource count exceeds limit")
        destination = resource_destination(app.id, name)
        data = bounded_read(root.joinpath(*relative_name(name).parts), MAX_RESOURCE)
        total += len(data)
        require(total <= MAX_RESOURCE_BYTES, "total logical resource bytes exceed limit")
        sha = digest(data)
        path = blobs / sha
        path.parent.mkdir(exist_ok=True)
        if not path.exists():
            path.write_bytes(data)
        index.append({"path": destination, "blob": f"resources/{sha}", "sha256": sha, "bytes": len(data)})
    return index


def build_preview(output, app, resources, compile_target, lock, root=ROOT, *, cached=False):
    require(app.kind == "cli", "only CLI native static preview is supported")
    lock_hash = digest(bounded_read(lock, 2 * 1024 * 1024))
    strip, version = tool_info()
    def make(stage):
        package = stage / "package"
        package.mkdir()
        manifest = installed_manifest(app).encode("utf-8")
        (package / "dunit.toml").write_bytes(manifest)
        common = prepare_resources(resources, app, package)
        index = {"schema_version": 1, "profile": PROFILE, "abi_sha256": abi_digest(root),
                 "manifest_sha256": digest(manifest), "manifest_bytes": len(manifest),
                 "id": app.id, "binary": app.binary, "lock_sha256": lock_hash,
                 "rustc": version, "targets": {}, "resources": common}
        with tempfile.TemporaryDirectory(prefix=".elf-", dir=stage) as temporary:
            temporary = Path(temporary)
            arm_checker = temporary / "arm-elf-plan-check"
            subprocess.run(["rustc", "--edition=2021", str(root / "tools/test_arm64_elf_plan.rs"),
                            "-o", str(arm_checker)], check=True)
            for arch, (target, machine) in TARGETS.items():
                path = compile_target(arch)
                require(digest(bounded_read(lock, 2 * 1024 * 1024)) == lock_hash, "Cargo.lock changed between architectures")
                original = bounded_read(path, MAX_ELF)
                old = check(original, architecture=arch)
                require(old["symbols"] > 0, "expected symbol-bearing original ELF")
                symbols = stage / "symbols" / arch / (app.binary + ".elf")
                symbols.parent.mkdir(parents=True)
                symbols.write_bytes(original)
                stripped = temporary / (arch + ".elf")
                subprocess.run([str(strip), "--strip-all", "-o", str(stripped), str(symbols)], check=True)
                raw = bounded_read(stripped, MAX_ELF)
                new = check(raw, architecture=arch)
                require(new["symbols"] == 0 and loaded_identity(original) == loaded_identity(raw), "strip changed native load identity or retained symbols")
                if arch == "aarch64":
                    subprocess.run([str(arm_checker), str(symbols), str(stripped)], check=True)
                encoded = compress(raw)
                require(len(encoded) <= MAX_ELF, "compressed ELF exceeds limit")
                name = f"payload/{arch}/{app.binary}.elf.gz"
                payload = package / name
                payload.parent.mkdir(parents=True)
                payload.write_bytes(encoded)
                index["targets"][arch] = {"target": target, "machine": machine, "path": name,
                    "elf_bytes": len(raw), "elf_sha256": digest(raw),
                    "gzip_bytes": len(encoded), "gzip_sha256": digest(encoded),
                    "symbol_elf_bytes": len(original), "symbol_elf_sha256": digest(original)}
        (package / "artifacts.json").write_text(json.dumps(index, sort_keys=True, indent=2) + "\n")
        verify(package, root)
    result = (publish_cached_generation if cached else publish_directory)(output, make)
    print(f"[dunit] portable preview: {result / 'package'}; host symbol ELFs: {result / 'symbols'} (build-only; ARM general run unqualified)", flush=True)
    return result


def verify(package, root=ROOT):
    actual = regular_tree(package)
    index = json_unique(bounded_read(package / "artifacts.json", MAX_INDEX))
    fields(index, "schema_version profile abi_sha256 manifest_sha256 manifest_bytes id binary lock_sha256 rustc targets resources", "index")
    require(type(index["schema_version"]) is int and index["schema_version"] == 1 and index["profile"] == PROFILE, "unsupported portable preview profile")
    require(index["abi_sha256"] == abi_digest(root) and digest_field(index["lock_sha256"]), "native ABI or lock identity invalid")
    require(isinstance(index["rustc"], str) and bool(index["rustc"]), "missing toolchain identity")
    manifest = bounded_read(package / "dunit.toml", 65536)
    require(size_field(index["manifest_bytes"], 65536) and index["manifest_bytes"] == len(manifest)
            and index["manifest_sha256"] == digest(manifest), "manifest integrity mismatch")
    app = parse_manifest(manifest.decode("utf-8"), package / "dunit.toml", [index["binary"]], root / "abi/rights.abi")
    require(app.kind == "cli" and app.id == index["id"] and app.binary == index["binary"], "application identity mismatch")
    require(type(index["targets"]) is dict and set(index["targets"]) == set(TARGETS), "both native target variants required")
    expected = {"artifacts.json", "dunit.toml"}
    variants = {}
    for arch, (target, machine) in TARGETS.items():
        item = index["targets"][arch]
        fields(item, "target machine path elf_bytes elf_sha256 gzip_bytes gzip_sha256 symbol_elf_bytes symbol_elf_sha256", arch)
        path = f"payload/{arch}/{app.binary}.elf.gz"
        require(item["target"] == target and type(item["machine"]) is int and item["machine"] == machine
                and item["path"] == path, "target identity mismatch")
        require(all(size_field(item[k], MAX_ELF) and item[k] > 0 for k in ("elf_bytes", "gzip_bytes", "symbol_elf_bytes")), "invalid target size")
        require(all(digest_field(item[k]) for k in ("elf_sha256", "gzip_sha256", "symbol_elf_sha256")), "invalid ELF digest")
        encoded = bounded_read(package / path, MAX_ELF)
        require(len(encoded) == item["gzip_bytes"] and digest(encoded) == item["gzip_sha256"], "compressed ELF integrity mismatch")
        raw = decompress(encoded, item["elf_bytes"])
        require(digest(raw) == item["elf_sha256"], "ELF integrity mismatch")
        require(check(raw, architecture=arch)["symbols"] == 0, "deployment ELF retained symbol table")
        variants[arch] = raw
        expected.add(path)
    resources = index["resources"]
    require(type(resources) is list and len(resources) <= MAX_RESOURCES, "invalid resource count")
    seen = set()
    resolved = {}
    total = 0
    prefix = f"assets/apps/{app.id}/"
    for item in resources:
        fields(item, "path blob sha256 bytes", "resource")
        path = item["path"]
        require(isinstance(path, str) and path.startswith(prefix) and path == resource_destination(app.id, path[len(prefix):]), "resource namespace violation")
        require(path not in seen, "duplicate resource path")
        seen.add(path)
        sha = item["sha256"]
        require(digest_field(sha) and size_field(item["bytes"], MAX_RESOURCE) and item["blob"] == f"resources/{sha}", "invalid resource identity")
        data = bounded_read(package / item["blob"], MAX_RESOURCE)
        require(len(data) == item["bytes"] and digest(data) == sha, "resource integrity mismatch")
        total += len(data)
        require(total <= MAX_RESOURCE_BYTES, "total logical resource bytes exceed limit")
        expected.add(item["blob"])
        resolved[path] = data
    require(actual == expected, "unexpected/missing package files")
    return app, manifest, variants, resolved


def select(package, arch, output, root=ROOT):
    """Materialize one native archive overlay, not an installed-system API."""
    require(arch in TARGETS, "unknown architecture")
    app, manifest, variants, resources = verify(package, root)
    def make(stage):
        exe = stage / "app" / app.binary
        exe.parent.mkdir()
        exe.write_bytes(variants[arch]); exe.chmod(0o755)
        meta = stage / "system/share/dunit/apps" / app.id / "dunit.toml"
        meta.parent.mkdir(parents=True); meta.write_bytes(manifest)
        for path, data in resources.items():
            file = stage / path
            file.parent.mkdir(parents=True, exist_ok=True); file.write_bytes(data)
    return publish_directory(output, make)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    command = commands.add_parser("verify")
    command.add_argument("package", type=Path)
    command = commands.add_parser("select")
    command.add_argument("package", type=Path)
    command.add_argument("--arch", choices=tuple(TARGETS), required=True)
    command.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    try:
        if args.command == "verify":
            app, _, variants, resources = verify(args.package)
            print(f"[portable-preview] {app.id}: verified {len(variants)} native ELFs, {len(resources)} logical resources")
        else:
            print(select(args.package, args.arch, args.output))
    except (ValueError, OSError, EOFError, KeyError, TypeError) as error:
        parser.error(str(error))

if __name__ == "__main__":
    main()

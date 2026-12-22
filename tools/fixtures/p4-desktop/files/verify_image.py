#!/usr/bin/env python3
"""Read back typed-clipboard donor and fixture ISO bytes; never run or pack."""
import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import shlex
import stat
import subprocess
import sys

CONFIG = "limine_sdk_terminal.conf"
PACKED_CONFIG = "/boot/limine/limine.conf"
KERNEL = "/boot/kernel.elf"
ARCHIVE = "/boot/root-archive.bin"
MARKER_SHA = "fec9ba9689741271e42979412236a09e8bc53a8c0136b85f8f25afb0e40e5d46"
FIXTURE_PATHS = {"/app/p4_rust_typed_files", "/app/p4_cxx_typed_files",
                 "/assets/p4-typed-files/startup.toml"}
ASSETS = {"/system/share/dwm/default.toml": "assets/dwm/default.toml", **{
    "/" + name: name for name in ("assets/dwm/palettes/default.toml",
                                  "assets/fonts/DejaVuSans.ttf", "assets/fonts/DejaVuSansMono.ttf")}}
REQUIRED = {"/app/gui_server", "/app/setup", "/system/bin/tcc", "/system/bin/lua"}
LBA = re.compile(r"^File data lba:\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*,\s*(.+)$")
LIMITS = {PACKED_CONFIG: 16 * 1024, KERNEL: 32 * 1024**2, ARCHIVE: 256 * 1024**2}


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def stamp(data):
    return {"bytes": len(data), "sha256": sha(data)}


def file_identity(s):
    # Ignore atime, which this read-only verifier can legitimately update.
    return s.st_dev, s.st_ino, s.st_mode, s.st_size, s.st_mtime_ns, s.st_ctime_ns


def validate_markers(path):
    data = path.read_bytes()
    require(sha(data) == MARKER_SHA and json.loads(data)["run"]["config"] == CONFIG,
            "typed marker or no-smoke run.config mismatch")


def extents(report, size):
    found, confs = {}, []
    for line in report.splitlines():
        if not line.startswith("File data lba:"):
            continue
        match = LBA.fullmatch(line)
        require(match is not None, "malformed xorriso extent record")
        part, start, blocks, count = map(int, match.groups()[:4])
        names = shlex.split(match[5])
        require(len(names) == 1, "ambiguous xorriso path")
        name, = names
        if PurePosixPath(name).name.casefold().split(";", 1)[0] in {"limine.conf", "limine.cfg"}:
            confs.append(name)
        if name not in LIMITS:
            continue
        require(name not in found and part == 0 and 0 < count <= LIMITS[name]
                and blocks == (count + 2047) // 2048 and start > 0
                and (start + blocks) * 2048 <= size, f"invalid ISO extent: {name}")
        found[name] = (start * 2048, count)
    require(confs == [PACKED_CONFIG] and found.keys() == LIMITS.keys(),
            "need the single canonical Limine config, kernel and Live root archive")
    ordered = sorted(found.values())
    require(all(a + n <= b for (a, n), (b, _) in zip(ordered, ordered[1:])), "overlapping ISO extents")
    return found


def inspect_iso(repo, image, iso_pin, kernel_pin, read_archive, full_profile):
    for pin in (iso_pin, kernel_pin):
        require(bool(re.fullmatch(r"[a-f0-9]{64}", pin)), "need independently recorded lowercase SHA-256 pins")
    image = image.absolute()
    previous = image.lstat()
    require(stat.S_ISREG(previous.st_mode), "ISO must be a regular file, not a symlink")
    with image.open("rb") as stream:
        require(file_identity(os.fstat(stream.fileno())) == file_identity(previous), "ISO changed before opening")
        require(hashlib.file_digest(stream, "sha256").hexdigest() == iso_pin, "ISO SHA-256 mismatch")
        report = subprocess.run(["xorriso", "-indev", str(image), "-find", "/", "-type", "f",
                                 "-exec", "report_lba", "--"], check=True,
                                capture_output=True, text=True).stdout
        files = extents(report, previous.st_size)

        def read(name):
            start, count = files[name]
            stream.seek(start)
            data = stream.read(count)
            require(len(data) == count, f"short packed ISO read: {name}")
            return data

        config = read(PACKED_CONFIG)
        require(config == (repo / CONFIG).read_bytes(), "packed config is not exact no-smoke SDK Terminal")
        require(sha(read(KERNEL)) == kernel_pin, "packed kernel is not the independent no-smoke donor")
        payload = read(ARCHIVE)
        archive_sha = sha(payload)
        contents = read_archive(payload)
    after = image.lstat()
    require(file_identity(previous) == file_identity(after), "ISO changed during boot preflight")
    require(json.loads(contents["/system/share/dunit-image.json"]) == full_profile,
            "packed profile is not Full developer DWM/Terminal")
    require(all(contents.get(k, b"").startswith(b"\x7fELF") for k in REQUIRED),
            "Full image lacks stock setup/compositor/toolchain executables")
    for destination, source in ASSETS.items():
        require(contents.get(destination) == (repo / source).read_bytes(),
                f"stock non-smoke desktop asset mismatch: {destination}")
    return {"iso_sha256": iso_pin, "kernel_sha256": kernel_pin, "boot_config": CONFIG,
            "boot_config_sha256": sha(config), "root_archive_sha256": archive_sha,
            "entries": len(contents)}, {name: stamp(data) for name, data in contents.items()}


def candidate_delta(donor, actual, lock):
    require(lock.keys() == FIXTURE_PATHS, "typed overlay lock needs exactly two ELFs and startup TOML")
    require(not (donor.keys() & FIXTURE_PATHS), "typed payload already exists in the stock donor")
    require(actual == (donor | lock), "packed typed candidate replaces, omits or adds unapproved files")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", type=Path, default=Path(__file__).resolve().parents[4])
    parser.add_argument("--stock", type=Path, required=True)
    parser.add_argument("--stock-sha256", required=True)
    parser.add_argument("--stock-no-smoke-kernel-sha256", required=True)
    parser.add_argument("--candidate", type=Path)
    parser.add_argument("--candidate-sha256")
    parser.add_argument("--overlay-lock", type=Path)
    args = parser.parse_args()
    try:
        require(all(v is not None for v in (args.candidate, args.candidate_sha256, args.overlay_lock))
                or all(v is None for v in (args.candidate, args.candidate_sha256, args.overlay_lock)),
                "candidate ISO, SHA and exact three-file overlay lock are required together")
        validate_markers(Path(__file__).with_name("markers.json"))
        sys.path.insert(0, str(args.repo / "tools"))
        from check_image_profile import read_archive
        from image_profile import load_profile
        options = (args.stock_no_smoke_kernel_sha256, read_archive, load_profile("full"))
        stock, before = inspect_iso(args.repo, args.stock, args.stock_sha256, *options)
        require(not (before.keys() & FIXTURE_PATHS), "stock donor already contains a typed fixture path")
        result = {"stock": stock}
        if args.candidate is not None:
            current, after = inspect_iso(args.repo, args.candidate, args.candidate_sha256, *options)
            lock = json.loads(args.overlay_lock.read_text())
            candidate_delta(before, after, lock)
            result.update(candidate=current, overlay=lock)
        print(json.dumps(result, indent=2, sort_keys=True))
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"typed clipboard image preflight: {error}\n")


if __name__ == "__main__":
    main()

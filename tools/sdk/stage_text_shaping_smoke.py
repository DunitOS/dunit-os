#!/usr/bin/env python3
"""Stage an external native project with separately sealed SDK and shaping kit."""

import argparse
import json
import os
from pathlib import Path
import shutil
import tempfile
import tomllib

import bundle
import text_shaping_kit


FIXTURES = {
    "line": ("p4_text_shaping_kit_smoke", "native.rs"),
    "wrapped": ("p4_text_shaping_wrap_smoke", "wrapped-native.rs"),
}


def add_rust_source_vendor(sdk, rust_source, staged):
    """Supply build-std's locked registry resolution without changing SDK or kit."""
    rust_source = rust_source.resolve(strict=True)
    layout = json.loads((sdk / "sdk-layout.json").read_text())
    lock = rust_source / "Cargo.lock"
    if lock.is_symlink() or not lock.is_file() or lock.stat().st_size > 1024 * 1024:
        raise ValueError("the rust-src workspace lock must be a bounded regular file")
    if layout.get("rust_source_lock_sha256") != bundle.digest(lock):
        raise ValueError("rust-src lock does not match the sealed Dunit SDK")
    vendor = rust_source / "vendor"
    if vendor.is_symlink() or not vendor.is_dir():
        raise ValueError("the installed rust-src vendor directory is required")
    for package in tomllib.loads(lock.read_text())["package"]:
        if package.get("source") != text_shaping_kit.ORIGIN:
            continue
        name = f'{package["name"]}-{package["version"]}'
        bundle.safe_name(name)
        if "/" in name:
            raise ValueError(f"invalid rust-src package identity: {name}")
        # A base SDK may already carry the same .crate. Keep its known
        # directory in that case; cargo-vendor drops some packaging extras.
        source = staged.get(name, vendor / name)
        checksum = source / ".cargo-checksum.json"
        if source.is_symlink() or checksum.is_symlink():
            raise ValueError(f"unexpected symlink for rust-src input: {name}")
        receipt = json.loads(checksum.read_text())
        if receipt.get("package") != package["checksum"]:
            raise ValueError(f"rust-src vendor checksum mismatch: {name}")
        if name not in staged:
            files = {f.relative_to(source).as_posix(): bundle.digest(f) for f in bundle.regular_files(source)
                     if f != checksum}
            if receipt.get("files") != files:
                raise ValueError(f"rust-src vendored files differ from receipt: {name}")
            staged[name] = source


def stage(sdk, kit, project, rust_source=None, *, fixture="line"):
    project_name, fixture_source = FIXTURES[fixture]
    sdk, kit = sdk.resolve(strict=True), kit.resolve(strict=True)
    project = project.absolute()
    inputs = (sdk, kit) if rust_source is None else (sdk, kit, rust_source.resolve(strict=True))
    if project.exists() or project.is_symlink() or any(
            project.resolve().is_relative_to(root) for root in inputs):
        raise ValueError("use a new project directory outside the sealed and rust-src inputs")
    bundle.verify(sdk)
    text_shaping_kit.verify(kit)

    with tempfile.TemporaryDirectory(prefix=".dunit-text-smoke-", dir=project.parent) as temp:
        result = Path(temp) / "project"
        result.mkdir()
        (result / "vendor").mkdir()
        staged = {}
        for package in (sdk, kit):
            for source in sorted((package / "vendor").iterdir()):
                name = source.name
                if name in staged:
                    old = json.loads((staged[name] / ".cargo-checksum.json").read_text())
                    if old != json.loads((source / ".cargo-checksum.json").read_text()):
                        raise ValueError(f"conflicting vendor package: {name}")
                    continue
                staged[name] = source
        if rust_source is not None:
            add_rust_source_vendor(sdk, rust_source, staged)
        for name, source in sorted(staged.items()):
            # Compute relative to the final path, not the private staging dir.
            (result / "vendor" / name).symlink_to(os.path.relpath(source, project / "vendor"),
                                                   target_is_directory=True)
        (result / ".cargo").mkdir()
        (result / ".cargo/config.toml").write_text(text_shaping_kit.CONFIG)
        (result / "src").mkdir()
        shutil.copyfile(kit / "fixtures" / fixture_source, result / "src/main.rs")
        paths = {name: json.dumps(os.path.relpath(root, project)) for name, root in (
            ("sdk", sdk / "runtime/dunit"), ("font", sdk / "runtime/dunit-text"), ("kit", kit),
        )}
        (result / "Cargo.toml").write_text(
            f'[package]\nname = "{project_name}"\nversion = "0.1.0"\nedition = "2021"\n\n'
            f'[dependencies]\ndunit = {{ path = {paths["sdk"]}, features = ["gui"] }}\n'
            f'dunit_text = {{ path = {paths["font"]} }}\n'
            f'dunit_text_shaping = {{ path = {paths["kit"]} }}\n'
            f'\n[profile.release]\npanic = "abort"\nlto = true\ncodegen-units = 1\n')
        project.mkdir()
        try:
            os.rename(result, project)
        except BaseException:
            project.rmdir()
            raise
    return project



def verify_project_lock(kit, project):
    """Check the actual project resolution, not only the kit's own Cargo.lock."""
    lock = project / "Cargo.lock"
    if lock.is_symlink() or not lock.is_file() or lock.stat().st_size > 1024 * 1024:
        raise ValueError("the external project lock must be a bounded regular file")
    text_shaping_kit.verify(kit)
    expected = {(p["name"], p["version"], p["source"], p["checksum"])
                for p in text_shaping_kit.locked_packages(kit)}
    manifest = tomllib.loads((kit / "Cargo.toml").read_text())["package"]
    data = tomllib.loads(lock.read_text())
    if data.get("version") != 4:
        raise ValueError("unsupported external Cargo.lock format")
    by_name = {}
    for package in data["package"]:
        by_name.setdefault(package["name"], []).append(package)

    def resolve(dependency):
        name, *rest = dependency.split(maxsplit=2)
        version = rest[0] if rest else None
        source = rest[1] if len(rest) == 2 else None
        candidates = [p for p in by_name.get(name, [])
                      if (version is None or p["version"] == version)
                      and (source is None or f'({p.get("source", "")})' == source)]
        if len(candidates) != 1:
            raise ValueError(f"unresolved or ambiguous kit lock dependency: {dependency}")
        return candidates[0]

    root = resolve(f'{manifest["name"]} {manifest["version"]}')
    if "source" in root or "checksum" in root:
        raise ValueError("the project is not using the local sealed shaping kit")
    seen = set()
    pending = list(root.get("dependencies", []))
    while pending:
        package = resolve(pending.pop())
        key = (package["name"], package["version"], package.get("source"), package.get("checksum"))
        if key not in expected:
            raise ValueError(f"unreviewed kit lock dependency: {package['name']} {package['version']}")
        if key not in seen:
            seen.add(key)
            pending.extend(package.get("dependencies", []))
    if seen != expected:
        raise ValueError("the project must resolve the complete reviewed kit dependency closure")
    return len(seen)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sdk", type=Path)
    parser.add_argument("--rust-source", type=Path, help="installed nightly rust-src library directory for build-std")
    parser.add_argument("--kit", type=Path, required=True)
    parser.add_argument("--project", type=Path, required=True)
    parser.add_argument("--check-lock", action="store_true", help="verify the staged project after offline lock generation")
    parser.add_argument("--fixture", choices=FIXTURES, help="native witness to stage (default: line)")
    args = parser.parse_args()
    if not args.check_lock and args.sdk is None:
        parser.error("--sdk is required when staging")
    if args.check_lock and any(value is not None for value in (args.sdk, args.rust_source, args.fixture)):
        parser.error("--check-lock verifies only the sealed kit and staged project")
    try:
        if args.check_lock:
            print(f"verified {verify_project_lock(args.kit, args.project)} resolved kit dependencies")
        else:
            print(stage(args.sdk, args.kit, args.project, args.rust_source, fixture=args.fixture or "line"))
    except (OSError, ValueError, KeyError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()

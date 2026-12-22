#!/usr/bin/env python3
"""Build native static and PIE compiler-rt smoke fixtures for a QEMU overlay."""

import argparse
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from build_compiler_rt import ARCHIVE, SMOKE_SYMBOLS, SOURCE_SHA256, SOURCE_VERSION, sdk


ROOT = Path(__file__).resolve().parents[3]
DRIVER = ROOT / "tools/sdk/dunit_cxx.py"
FIXTURE = ROOT / "userspace/ctests/cpp20_builtins.cpp"


def readelf_metadata(binary, env):
    # The checks below match GNU readelf's English interpreter label.
    return subprocess.check_output(["readelf", "--wide", "-l", "-d", binary],
                                   env={**env, "LC_ALL": "C"}, text=True)


def prepare(sysroot, llvm_bin, package, output):
    if output.is_symlink() or output.exists():
        raise ValueError(f"smoke output directory already exists: {output}")
    output = output.resolve()
    sysroot = sysroot.resolve(strict=True)
    package = package.resolve(strict=True)
    llvm_bin = llvm_bin.resolve(strict=True)
    if output.is_relative_to(sysroot) or output.is_relative_to(package):
        raise ValueError("smoke output must be outside the sysroot and builtins package")
    library = package / ARCHIVE
    build = json.loads((package / "build.json").read_text())
    expected = {"target": sdk.TARGET, "llvm_version": SOURCE_VERSION,
                "source_sha256": SOURCE_SHA256, "archive_sha256": sdk.digest(library)}
    if not isinstance(build, dict) or any(build.get(k) != v for k, v in expected.items()):
        raise ValueError("builtins package or archive identity mismatch")
    sdk.require_archive(library)

    env = sdk.safe_environment()
    with tempfile.TemporaryDirectory(prefix=".dunit-builtins-smoke-", dir=output.parent) as temp:
        scratch = Path(temp)
        result = scratch / "result"
        app = result / "overlay/app"
        app.mkdir(parents=True)
        for mode in ("static", "pie"):
            profile = sdk.emit_profile(sysroot, scratch / "profiles", mode)
            options = [sys.executable, DRIVER, "--profile", profile, "--llvm-bin", llvm_bin, "--trace"]
            obj = scratch / f"smoke-{mode}.o"
            binary = app / f"cpp20_builtins_{mode}"
            compile_log = subprocess.run(
                [*options, "-c", FIXTURE, "-o", obj], check=True, env=env,
                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
            ).stdout
            imported = subprocess.check_output(
                [llvm_bin / "llvm-nm", "--undefined-only", "--format=posix", obj], env=env,
                text=True,
            ).splitlines()
            if not SMOKE_SYMBOLS <= {parts[0] for line in imported if (parts := line.split())}:
                raise ValueError(f"{mode} C++ object did not import both builtins")
            linked = subprocess.run(
                [*options, "--link-only", obj, library, "-o", binary], check=True, env=env,
                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
            ).stdout
            for symbol in SMOKE_SYMBOLS:
                if not re.search(rf"{re.escape(str(library))}\({symbol[2:]}\.c\.(?:o|obj)\)", linked):
                    raise ValueError(f"{mode} link did not select {symbol} from {library}")
            check = [sys.executable, ROOT / "tools/check_userspace_elf.py", binary]
            if mode == "pie":
                check.append("--allow-dynamic")
            subprocess.run(check, check=True, env=env)
            headers = readelf_metadata(binary, env)
            if mode == "pie":
                interpreters = re.findall(r"Requesting program interpreter: ([^\]]+)", headers)
                needed = re.findall(r"\(NEEDED\).*?\[([^\]]+)\]", headers)
                if (interpreters != [sdk.INTERPRETER] or needed != ["libc.so"]
                        or "GNU_RELRO" not in headers or re.search(r"\((?:RPATH|RUNPATH)\)", headers)):
                    raise ValueError("PIE must have Dunit musl, libc.so only, RELRO and no RPATH/RUNPATH")
            (result / f"{mode}.log").write_text(compile_log + linked + headers)
            print(f"[CRT-BUILTINS] {mode} linked both helpers from {library.name}; "
                  f"sha256={sdk.digest(binary)}")
        result.rename(output)
    print(f"[CRT-BUILTINS] verified smoke overlay: {output / 'overlay'}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sysroot", required=True, type=Path)
    parser.add_argument("--llvm-bin", required=True, type=Path)
    parser.add_argument("--package", required=True, type=Path, help="result of build_compiler_rt.py")
    parser.add_argument("--output", required=True, type=Path, help="new directory for overlay and logs")
    args = parser.parse_args()
    try:
        prepare(args.sysroot, args.llvm_bin, args.package, args.output)
    except subprocess.CalledProcessError as error:
        parser.error(error.stdout or str(error))
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""Build a native static/PIE mixed C/C++ POSIX integration overlay."""

import argparse
import hashlib
from pathlib import Path
import re
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
C_TESTS = ROOT / "userspace/ctests"
DRIVER = ROOT / "tools/sdk/dunit_cxx.py"
GENERATOR = ROOT / "tools/dunit_sdk.py"
sys.path.insert(0, str(ROOT / "tools/sdk/runtime"))
from prepare_builtins_smoke import readelf_metadata, sdk


def build(sysroot, llvm_bin, output):
    if output.is_symlink() or output.exists():
        raise ValueError(f"output directory already exists: {output}")
    sysroot = sysroot.resolve(strict=True)
    llvm_bin = llvm_bin.resolve(strict=True)
    output = output.resolve()
    sdk_root = sysroot.parent
    if output.is_relative_to(sysroot) or (
            (sdk_root / "sdk-manifest.json").is_file() and output.is_relative_to(sdk_root)):
        raise ValueError("fixture output must be outside the sysroot and sealed SDK")
    compiler = sysroot / "bin/x86_64-dunit-cc"
    if not compiler.is_file() or not compiler.resolve().is_relative_to(sysroot):
        raise ValueError(f"missing native C compiler in the Dunit SDK: {compiler}")
    env = sdk.safe_environment()
    with tempfile.TemporaryDirectory(prefix=".dunit-posix-chain-", dir=output.parent) as temp:
        scratch = Path(temp)
        result = scratch / "result"
        app = result / "overlay/app"
        app.mkdir(parents=True)
        for mode, option in (("static", "-fno-pic"), ("pie", "-fPIE")):
            profiles = scratch / "profiles"
            subprocess.run([sys.executable, GENERATOR, "--sysroot", sysroot, "--output", profiles,
                            "--cxx-bootstrap", mode], env=env, check=True)
            profile = profiles / f"cxx-bootstrap-{mode}.json"
            cxx = [sys.executable, DRIVER, "--profile", profile, "--llvm-bin", llvm_bin, "--trace"]
            bridge = scratch / "ipc.o"
            main = scratch / "chain.o"
            fixture = app / f"cpp20_posix_{mode}"
            subprocess.run([compiler, "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", option,
                            "-c", C_TESTS / "cpp20_posix_chain_ipc.c", "-o", bridge],
                           env=env, check=True)
            compiled = subprocess.run(
                [*cxx, "-c", C_TESTS / "cpp20_posix_chain.cpp", "-o", main],
                check=True, env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            ).stdout
            linked = subprocess.run(
                [*cxx, "--link-only", main, bridge, "-o", fixture],
                check=True, env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            ).stdout
            check = [sys.executable, ROOT / "tools/check_userspace_elf.py", fixture]
            if mode == "pie":
                check.append("--allow-dynamic")
            subprocess.run(check, env=env, check=True)
            headers = readelf_metadata(fixture, env)
            if mode == "pie":
                interpreter = re.findall(r"Requesting program interpreter: ([^\]]+)", headers)
                needed = re.findall(r"\(NEEDED\).*?\[([^\]]+)\]", headers)
                if (interpreter != [sdk.INTERPRETER] or needed != ["libc.so"]
                        or "GNU_RELRO" not in headers or re.search(r"\((?:RPATH|RUNPATH)\)", headers)):
                    raise ValueError("PIE must have Dunit musl, libc.so only, RELRO and no RPATH/RUNPATH")
            (result / f"{mode}.log").write_text(compiled + linked + headers)
            with fixture.open("rb") as file:
                digest = hashlib.file_digest(file, "sha256").hexdigest()
            print(f"[POSIX-CHAIN] {mode} native ELF sha256={digest}")
        result.rename(output)
    print(f"[POSIX-CHAIN] verified overlay: {output / 'overlay'}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sysroot", type=Path, required=True)
    parser.add_argument("--llvm-bin", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True, help="new directory for overlay and logs")
    args = parser.parse_args()
    try:
        build(args.sysroot, args.llvm_bin, args.output)
    except subprocess.CalledProcessError as error:
        parser.error(error.stdout or str(error))
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()

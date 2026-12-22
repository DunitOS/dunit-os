#!/usr/bin/env python3
"""Build a controlled native PIE/DSO build-ID diagnostic overlay."""

import argparse
import json
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools/sdk/runtime"))
from build_compiler_rt import llvm_programs, sdk
from build_shared_libunwind import check_dynamic

from report_native_crash_buildid import APP, DSO, inspect_elf


def build(sysroot, llvm_bin, output):
    if output.is_symlink() or output.exists():
        raise ValueError(f"output directory already exists: {output}")
    sysroot, llvm_bin = (p.resolve(strict=True) for p in (sysroot, llvm_bin))
    output = output.resolve()
    root = sysroot.parent
    if (output.is_relative_to(sysroot)
            or ((root / "sdk-manifest.json").is_file() and output.is_relative_to(root))):
        raise ValueError("the diagnostic output cannot be inside the SDK")
    inputs = sdk.sysroot_inputs(sysroot, pie=True)
    env = {**sdk.safe_environment(), "LC_ALL": "C"}
    clang = llvm_programs(llvm_bin, env)["clang"]
    _, lld = sdk.llvm_tools(llvm_bin, env, exact_token=True)
    fixture = ROOT / "tests/fixtures/native-crash-buildid"
    with tempfile.TemporaryDirectory(prefix=".dunit-crash-id-", dir=output.parent) as temp:
        scratch = Path(temp)
        result = scratch / "result"
        elf = result / "overlay" / APP
        shared = result / "overlay" / DSO
        for directory in (elf.parent, shared.parent):
            directory.mkdir(parents=True)
        for tag, pic in (("probe", "-fPIE"), ("library", "-fPIC")):
            obj = scratch / f"{tag}.o"
            subprocess.run([clang, "--no-default-config", f"--target={sdk.TARGET}", f"--sysroot={sysroot}",
                            "-nostdinc", "-isystem", sysroot / "include", "-std=c11", "-O2",
                            "-Wall", "-Wextra", "-Werror", "-fno-stack-protector", pic,
                            "-fasynchronous-unwind-tables", "-c", fixture / f"{tag}.c", "-o", obj],
                           env=env, check=True)
            sdk.require_elf(obj, 1)
        flags = sdk.link_command(lld, sysroot, pie=False, trace=False)
        flags.remove("-static")
        subprocess.run([*flags, "--shared", "--soname", shared.name, "--eh-frame-hdr", "--build-id=sha1",
                        "-o", shared, scratch / "library.o"], cwd=sysroot / "lib", env=env, check=True)
        check_dynamic(shared, env, soname=shared.name, needed=())
        subprocess.run([*sdk.link_command(lld, sysroot, pie=True, trace=False), "--no-allow-shlib-undefined",
                        "--eh-frame-hdr", "--build-id=sha1", "-o", elf, "Scrt1.o", "crti.o",
                        scratch / "probe.o", shared, "libc.so", "crtn.o"],
                       cwd=sysroot / "lib", env=env, check=True)
        check_dynamic(elf, env, interp=sdk.INTERPRETER, needed=(shared.name, "libc.so"))
        artifacts = {str(path): {"sha256": sdk.digest(file), "build_id": inspect_elf(file.read_bytes()).build_id}
                     for path, file in ((APP, elf), (DSO, shared))}
        (result / "build.json").write_text(json.dumps({"target": sdk.TARGET, "llvm_version": sdk.LLVM_VERSION,
                                                      "sysroot_inputs": inputs, "artifacts": artifacts},
                                                     sort_keys=True, indent=2) + "\n")
        result.rename(output)
    print(f"[CRASH-ID] verified overlay: {output / 'overlay'}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sysroot", type=Path, required=True)
    parser.add_argument("--llvm-bin", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    try:
        build(args.sysroot, args.llvm_bin, args.output)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()

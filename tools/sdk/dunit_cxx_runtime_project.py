#!/usr/bin/env python3
"""Generate opt-in relocatable Dunit C++20 runtime project cross files."""

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
import dunit_cxx_runtime as runtime
from dunit_cxx_runtime import ARCHIVES, bootstrap
from dunit_cxx_runtime_shared import image_metadata, LIBC, LIBS, SONAME, validate_shared


PROFILE = "dunit-cxx20-runtime-project"
SCHEMA = 1
MODULE = Path(__file__).resolve()
TEMPLATES = MODULE.parent / "templates"
SDK_MODULES = ("dunit_cxx_runtime_project.py", "dunit_cxx_runtime_shared.py",
               "dunit_cxx_runtime.py", "dunit_cxx.py")


def launcher_source(relative_sdk, tool):
    # A missing relocated SDK must not fall through to ambient imports. GNU
    # env -S preserves the pinned host Python flags when executed via CMake/Meson.
    return """#!/usr/bin/env -S python3 -I -S
import runpy
import sys
from pathlib import Path
sys.dont_write_bytecode = True
here = Path(__file__).resolve().parent
modules = {modules!r}
try:
    sdk = (here / {package!r}).resolve(strict=True)
    for name in modules:
        module = sdk / name
        if module.is_symlink() or not module.is_file():
            raise ValueError(f"missing regular SDK module: {{module}}")
except (OSError, ValueError) as error:
    sys.exit(f"Dunit runtime launcher: selected SDK is unavailable: {{error}}")
sys.path.insert(0, str(sdk))
driver = runpy.run_path(str(sdk / modules[0]))["driver"]
driver(here / "runtime.json", {tool!r}, sys.argv[1:])
""".format(modules=SDK_MODULES, package=relative_sdk, tool=tool)


def actual_inputs(mode, sysroot, packages, resource):
    return (runtime.validate_inputs if mode == "static" else validate_shared)(sysroot, packages, resource)


def relative(path, directory):
    value = os.path.relpath(path, directory)
    if any(ord(x) < 32 for x in value) or any(x in value for x in (";", "'''", "@DIRNAME@", "@GLOBAL_SOURCE_ROOT@")):
        raise ValueError(f"unsupported relative project profile path: {path}")
    return value


def identity(mode):
    return {"schema_version": SCHEMA, "profile": PROFILE, "mode": mode, "target": bootstrap.TARGET,
            "llvm_version": bootstrap.LLVM_VERSION, "source_sha256": runtime.source_sha256()}


def generate(mode, sysroot, packages, source, llvm, output):
    sysroot, source = (p.resolve(strict=True) for p in (sysroot, source))
    packages = {key: p.resolve(strict=True) for key, p in packages.items()}
    output = runtime.writable_output(output, sysroot, packages)
    if output.exists():
        raise ValueError(f"project profile already exists: {output}")
    if not source.is_dir() or output == source:
        raise ValueError("project source root must be an existing directory")
    _, _, resource = runtime.toolchain(llvm, bootstrap.safe_environment())
    _, _, fingerprints = actual_inputs(mode, sysroot, packages, resource)
    profile = {
        **identity(mode), "sysroot": relative(sysroot, output), "project_source": relative(source, output),
        "packages": {key: relative(path, output) for key, path in packages.items()},
        "inputs": fingerprints,
    }
    with tempfile.TemporaryDirectory(prefix=".dunit-runtime-project-", dir=output.parent) as tmp:
        result = Path(tmp) / "profile"
        result.mkdir()
        (result / "runtime.json").write_text(json.dumps(profile, indent=2, sort_keys=True) + "\n")
        package = relative(MODULE.parent, output)
        for tool in ("cc", "cxx", "ar"):
            path = result / f"dunit-runtime-{tool}"
            path.write_text(launcher_source(package, tool))
            path.chmod(0o755)
        for name in ("toolchain-runtime.cmake", "meson-runtime.cross"):
            template = (TEMPLATES / (name + ".in")).read_text()
            replacements = {"SYSROOT": profile["sysroot"], "TARGET": bootstrap.TARGET,
                            "LIBRARY": "static" if mode == "static" else "shared"}
            rendered = re.sub(r"@(SYSROOT|TARGET|LIBRARY)@", lambda m: replacements[m[1]], template)
            (result / name).write_text(rendered)
        result.rename(output)


def context(path, llvm, env):
    data = json.loads(path.read_text())
    mode = data.get("mode") if isinstance(data, dict) else None
    if mode not in ("static", "dynamic"):
        raise ValueError("invalid Dunit runtime project mode")
    fixed = identity(mode)
    if (set(data) != {*fixed, "sysroot", "project_source", "packages", "inputs"}
            or any(type(data[key]) is not type(value) or data[key] != value for key, value in fixed.items())
            or not isinstance(data["packages"], dict) or data["packages"].keys() != ARCHIVES.keys()):
        raise ValueError("invalid Dunit C++ runtime project profile")
    sysroot, source = (runtime.relative_directory(path.parent, data[key]) for key in ("sysroot", "project_source"))
    packages = {key: runtime.relative_directory(path.parent, location) for key, location in data["packages"].items()}
    clang, lld, resource = runtime.toolchain(llvm, env)
    files, headers, fingerprints = actual_inputs(mode, sysroot, packages, resource)
    if fingerprints != data["inputs"]:
        raise ValueError("Dunit runtime project inputs changed; regenerate the profile")
    return mode, sysroot, source, packages, clang, lld, resource, files, headers


def compile_command(clang, sysroot, resource, headers, mode, tool, trace):
    flags = bootstrap.compile_command(clang, sysroot, pie=False, trace=trace)
    flags = [x for x in flags if x not in ("-fno-exceptions", "-fno-rtti", "-fno-pic")]
    if tool == "cc":
        flags[flags.index("c++")] = "c"
        flags[flags.index("-std=c++20")] = "-std=c17"
    else:
        index = flags.index("-isystem")
        flags[index:index] = ["-isystem", headers]
        flags.extend(("-fexceptions", "-frtti"))
    return [*flags, "-isystem", resource, "-fasynchronous-unwind-tables",
            "-fPIC" if mode == "dynamic" else "-fno-pic"]


def local_input(value, roots, *, directory=False):
    path = Path(value).resolve(strict=True)
    if not any(path.is_relative_to(root) for root in roots) or not (path.is_dir() if directory else path.is_file()):
        raise ValueError(f"project input outside source/build directories: {value}")
    return path


def parse_arguments(argv, roots, mode):
    inputs, flags, depfiles, linker = [], [], [], []
    output = soname = None
    compile_only = shared = trace = build_rpath = False
    args = iter(argv)
    for arg in args:
        if arg == "-o":
            if output is not None:
                raise ValueError("multiple outputs")
            output = Path(next(args))
        elif arg == "-c":
            compile_only = True
        elif arg == "-shared":
            shared = True
        elif arg == "-v":
            trace = True
        elif arg == f"--target={bootstrap.TARGET}":
            continue
        elif arg in ("-MF", "-MT", "-MQ"):
            value = next(args)
            if not value or value.startswith(("-", "@")):
                raise ValueError(f"invalid project dependency target: {value!r}")
            if arg == "-MF":
                depfiles.append(Path(value))
            flags.extend((arg, value))
        elif arg == "-I" or arg.startswith("-I"):
            value = next(args) if arg == "-I" else arg[2:]
            flags.extend(("-I", local_input(value, roots, directory=True)))
        elif (arg in ("-MD", "-MMD", "-MP", "-g", "-pipe", "-fpermissive", "-std=c++20", "-std=c17", "-std=gnu17")
              or re.fullmatch(r"-O(?:[0123gsz]|fast)", arg)
              or re.fullmatch(r"-fdiagnostics-color=(?:auto|always|never)", arg)
              or re.fullmatch(r"-D[A-Za-z_][A-Za-z_0-9]*(?:=.*)?", arg)
              or re.fullmatch(r"-U[A-Za-z_][A-Za-z_0-9]*", arg)
              or re.fullmatch(r"-W(?:all|extra|invalid-pch|error(?:=[A-Za-z0-9_-]+)?|no-[A-Za-z0-9_-]+)", arg)):
            flags.append(arg)
        elif arg in ("-fPIC", "-fPIE", "-fpic", "-fpie") and mode == "dynamic":
            continue  # enforced for all dynamic project objects
        elif arg in ("-Wl,--no-undefined", "-Wl,-O1", "-Wl,--start-group", "-Wl,--end-group"):
            linker.append((len(inputs), arg[4:]))
        elif arg == "-Wl,-rpath,$ORIGIN/" and mode == "dynamic" and not build_rpath:
            # Meson's same-directory link_with adds a host-side build RUNPATH.
            # The guest uses its runtime directory instead, so never pass it to LLD.
            build_rpath = True
        elif arg.startswith(("-Wl,-soname,", "-Wl,--soname,", "-Wl,--soname=")):
            name = re.split("[,=]", arg)[-1]
            if soname is not None or not SONAME.fullmatch(name) or name in (LIBC, *(x[0] for x in LIBS.values())):
                raise ValueError("invalid or reserved native project SONAME")
            soname = name
        elif arg.startswith(("-", "@")):
            raise ValueError(f"unsupported Dunit runtime project argument: {arg}")
        else:
            inputs.append(local_input(arg, roots))
    if not inputs or (compile_only and len(inputs) != 1):
        raise ValueError("native build needs one compile source or at least one link input")
    if build_rpath and (compile_only or shared or not any(
            ".so" in path.name and path.parent == Path.cwd() for path in inputs)):
        raise ValueError("Meson build RUNPATH requires a same-directory project DSO")
    if shared != bool(soname) or (shared and (mode != "dynamic" or compile_only)):
        raise ValueError("native shared link requires the dynamic profile and an explicit SONAME")
    if compile_only and linker:
        raise ValueError("linker flags on a compile-only step")
    if not compile_only and (depfiles or "-I" in flags or any(x in ("-MD", "-MMD", "-MP", "-MT", "-MQ") for x in flags)):
        raise ValueError("include paths and depfiles belong to compile steps")
    return inputs, flags, depfiles, linker, output or Path(inputs[0].stem + ".o" if compile_only else "a.out"), compile_only, shared, soname, trace


def native_link(lld, sysroot, libs, inputs, linker, staged, mode, shared, soname, trace):
    pie = mode == "dynamic" and not shared
    command = bootstrap.link_command(lld, sysroot, pie=pie, trace=trace)
    known = {value[0] for value in LIBS.values()} | {LIBC}
    for path in inputs:
        if path.suffix in (".o", ".obj"):
            bootstrap.require_elf(path, 1)
        elif path.suffix == ".a":
            bootstrap.require_archive(path)
        elif mode == "dynamic" and ".so" in path.name:
            names, depends = image_metadata(path, pie=False)
            if names[0] in known or names[0] == soname or not set(depends) <= known:
                raise ValueError(f"project DSO must not replace a runtime or add undeclared dependencies: {path}")
            known.add(names[0])
        else:
            raise ValueError(f"unexpected native project link input: {path}")
    inputs = list(inputs)
    for index, flag in reversed(linker):
        inputs.insert(index, flag)
    if mode == "static":
        extra = ["crt1.o", "crti.o", *inputs, "--start-group",
                 *(libs[name] for name in ARCHIVES), "libc.a", "--end-group", "crtn.o"]
    else:
        command.append("--no-allow-shlib-undefined")
        if shared:
            command.remove("-static")
            command.extend(("--shared", "--soname", soname))
        extra = [*([] if shared else ["Scrt1.o"]), "crti.o", *inputs,
                 *(libs[name] for name in ARCHIVES), LIBC, "crtn.o"]
    subprocess.run([*command, "--eh-frame-hdr", "-o", staged, *extra],
                   cwd=sysroot / "lib", env=bootstrap.safe_environment(), check=True)
    if mode == "static":
        bootstrap.require_profile_image(staged, False)
    else:
        _, depends = image_metadata(staged, pie=pie, soname=(soname,) if shared else ())
        if not {LIBC, *(value[0] for value in LIBS.values())} <= set(depends) <= known:
            raise ValueError("project dynamic ELF lacks the exact native runtime closure")


def run_driver(profile, tool, argv):
    token = os.environ.get("DUNIT_LLVM_BIN")
    if not token:
        raise ValueError("set DUNIT_LLVM_BIN to the pinned LLVM tool directory")
    llvm, env = Path(token).resolve(strict=True), bootstrap.safe_environment()
    mode, sysroot, source, packages, clang, lld, resource, libs, headers = context(profile, llvm, env)
    if tool == "ar":
        ar = sysroot / "bin/x86_64-dunit-ar"
        if argv in (["--version"], ["-V"]):
            subprocess.run([ar, "--version"], env=env, check=True)
            return
        if len(argv) < 3 or argv[0] not in ("qc", "cr", "csr", "csrD", "csrDT", "csrT"):
            raise ValueError("expected an ordinary project archive creation")
        output = runtime.writable_output(Path(argv[1]), sysroot, packages, (profile,))
        if not output.is_relative_to(Path.cwd()) or output.is_relative_to(profile.parent):
            raise ValueError("project archive output must stay within the build directory")
        members = [local_input(arg, (Path.cwd(),)) for arg in argv[2:]]
        for member in members:
            bootstrap.require_elf(member, 1)
        subprocess.run([ar, argv[0].removesuffix("T"), output, *members], env=env, check=True)
        bootstrap.require_archive(output)
        return
    if argv in (["--version"], ["-Wl,--version"], ["-Wl,-v"]):
        probe = ([clang, "--no-default-config", f"--target={bootstrap.TARGET}", "--version"]
                 if argv == ["--version"] else [lld, argv[0].removeprefix("-Wl,")])
        subprocess.run(probe, env=env, check=True)
        return
    if argv in (["-E", "-dM", "-"], ["-x", "c++", "-E", "-dM", "-"],
                ["-x", "c", "-E", "-dM", "-"], ["-xc++", "-E", "-v", "-"],
                ["-xc", "-E", "-v", "-"]):
        args = ["-E", "-dM", "-"] if "-dM" in argv else ["-E", "-"]
        cc = compile_command(clang, sysroot, resource, headers, mode, tool, "-v" in argv)
        subprocess.run([*cc, *args], env=env, check=True)
        return
    request = parse_arguments(argv, (source, Path.cwd()), mode)
    inputs, flags, depfiles, linker, output, compile_only, shared, soname, trace = request
    trace |= os.environ.get("DUNIT_RUNTIME_TRACE") == "1"
    immutable = (*inputs, profile, resource, llvm, clang.resolve(), lld.resolve())
    output = runtime.writable_output(output, sysroot, packages, immutable)
    for path in (output, *(runtime.writable_output(d, sysroot, packages, (*immutable, output)) for d in depfiles)):
        if (not path.is_relative_to(Path.cwd()) or path.is_relative_to(profile.parent)
                or path.is_relative_to(resource) or path.is_relative_to(llvm)):
            raise ValueError("project outputs must stay within the build directory")
    with tempfile.TemporaryDirectory(prefix=".dunit-runtime-project-", dir=output.parent) as tmp:
        staged = Path(tmp) / output.name
        if compile_only:
            cc = compile_command(clang, sysroot, resource, headers, mode, tool, trace)
            subprocess.run([*cc, *flags, "-c", inputs[0], "-o", staged], env=env, check=True)
            bootstrap.require_elf(staged, 1)
        else:
            native_link(lld, sysroot, libs, inputs, linker, staged, mode, shared, soname, trace)
        staged.replace(output)


def driver(profile, tool, argv):
    try:
        run_driver(profile, tool, argv)
    except (OSError, ValueError, StopIteration) as error:
        sys.exit(f"Dunit C++ runtime project: {error or 'missing option value'}")
    except subprocess.CalledProcessError as error:
        sys.exit(error.returncode)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mode", choices=("static", "dynamic"), required=True)
    parser.add_argument("--sysroot", type=Path, required=True)
    parser.add_argument("--source-root", type=Path, required=True)
    parser.add_argument("--llvm-bin", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True, help="new directory outside input packages")
    for package in ARCHIVES:
        parser.add_argument(f"--{package}-package", type=Path, required=True)
    args = parser.parse_args()
    packages = {key: getattr(args, f"{key}_package") for key in ARCHIVES}
    try:
        generate(args.mode, args.sysroot, packages, args.source_root, args.llvm_bin, args.output)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""Generate opt-in relocatable Dunit C++20 runtime project cross files."""

import argparse
import hashlib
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
CMAKE_STATIC_PROFILE = "dunit-cxx20-runtime-cmake-static-native"
SCHEMA = 1
# Exact CMake 3.31.6 upstream ABI probe inputs. These are compiler inputs, not
# cached ABI results. Only the matching source for a C/C++ launcher and its
# adjacent header may be staged; no CMake module directory is an include root.
CMAKE_ABI_VERSION = "3.31.6"
CMAKE_ABI_SOURCE_SHA256 = {
    "CMakeCCompilerABI.c": "cbfd8e8ad2a4c80ff299ecda953808e35d3bca562e22adfe332314728e5140eb",
    "CMakeCXXCompilerABI.cpp": "c0a7473f0caf0da9735e708af9157bb8e686ce4df91d9ff2d1aeaabe797c2c32",
    "CMakeCompilerABI.h": "62b46f92fc9761d644af763910c29b2ccbfbbfbbefcbc125eed7585d036f5345",
}
CMAKE_ABI_SOURCE = {"cc": "CMakeCCompilerABI.c", "cxx": "CMakeCXXCompilerABI.cpp"}
CMAKE_LANGUAGE_FLAGS = {
    "cc": frozenset(("-std=c17", "-std=gnu17", "-std=gnu11")),
    "cxx": frozenset(("-std=c++17", "-std=c++20", "-std=c++23")),
}
# Narrow actual QtCore/QtGui static module and bundled third-party compile options. The C
# launcher alone may suppress C-only exception code and warnings requested
# by bundled C targets. QtGui uses split C sections and exception-compatible
# C object emission; the C++ launcher retains the qualified exceptions
# and RTTI policy. No target ISA, dynamic linking or arbitrary flags.
CMAKE_STATIC_COMPILE_FLAGS = {
    "cc": frozenset(("-fvisibility=hidden", "-fno-exceptions", "-w",
                     "-ffunction-sections", "-fdata-sections", "-fexceptions")),
    "cxx": frozenset(("-fvisibility=hidden", "-fvisibility-inlines-hidden",
                      "-ffunction-sections", "-fdata-sections", "-fexceptions",
                      "-ftemplate-depth=2048")),
}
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


def identity(mode, *, cmake_static=False):
    result = {"schema_version": SCHEMA, "profile": CMAKE_STATIC_PROFILE if cmake_static else PROFILE,
              "mode": mode, "target": bootstrap.TARGET,
              "llvm_version": bootstrap.LLVM_VERSION, "source_sha256": runtime.source_sha256()}
    if cmake_static:
        if mode != "static":
            raise ValueError("CMake static-native profile cannot use the dynamic runtime")
        result.update(cmake_abi_version=CMAKE_ABI_VERSION, cmake_abi_source_sha256=CMAKE_ABI_SOURCE_SHA256)
    return result


def cmake_abi_inputs(modules):
    if not modules.is_dir() or modules.resolve(strict=True) != modules:
        raise ValueError("CMake ABI modules must be a canonical directory")
    content = {}
    for name, digest in CMAKE_ABI_SOURCE_SHA256.items():
        path = modules / name
        if path.is_symlink() or not path.is_file() or path.stat().st_size > 16384:
            raise ValueError(f"missing regular pinned CMake ABI input: {name}")
        with path.open("rb") as stream:
            data = stream.read(16385)
        if len(data) > 16384 or hashlib.sha256(data).hexdigest() != digest:
            raise ValueError(f"CMake ABI input does not match pinned {CMAKE_ABI_VERSION} content: {name}")
        content[name] = data
    return content


def generate(mode, sysroot, packages, source, llvm, output, *, cmake_modules=None):
    sysroot, source = (p.resolve(strict=True) for p in (sysroot, source))
    packages = {key: p.resolve(strict=True) for key, p in packages.items()}
    if cmake_modules is not None:
        if mode != "static":
            raise ValueError("CMake static-native profile cannot use the dynamic runtime")
        cmake_modules = cmake_modules.resolve(strict=True)
        cmake_abi_inputs(cmake_modules)
    output = runtime.writable_output(output, sysroot, packages)
    if cmake_modules is not None and (output.is_relative_to(cmake_modules)
                                      or cmake_modules.is_relative_to(output)):
        raise ValueError("profile must not write into or replace the CMake ABI module directory")
    if output.exists():
        raise ValueError(f"project profile already exists: {output}")
    if not source.is_dir() or output == source:
        raise ValueError("project source root must be an existing directory")
    _, _, resource = runtime.toolchain(llvm, bootstrap.safe_environment())
    _, _, fingerprints = actual_inputs(mode, sysroot, packages, resource)
    profile = {
        **identity(mode, cmake_static=cmake_modules is not None), "sysroot": relative(sysroot, output),
        "project_source": relative(source, output),
        "packages": {key: relative(path, output) for key, path in packages.items()},
        "inputs": fingerprints,
    }
    if cmake_modules is not None:
        profile["cmake_abi_modules"] = relative(cmake_modules, output)
    with tempfile.TemporaryDirectory(prefix=".dunit-runtime-project-", dir=output.parent) as tmp:
        result = Path(tmp) / "profile"
        result.mkdir()
        (result / "runtime.json").write_text(json.dumps(profile, indent=2, sort_keys=True) + "\n")
        package = relative(MODULE.parent, output)
        for tool in ("cc", "cxx", "ar"):
            path = result / f"dunit-runtime-{tool}"
            path.write_text(launcher_source(package, tool))
            path.chmod(0o755)
        templates = {"toolchain-runtime.cmake": "toolchain-runtime.cmake.in",
                     "meson-runtime.cross": "meson-runtime.cross.in"}
        if cmake_modules is not None:
            templates = {"toolchain-runtime.cmake": "toolchain-runtime-cmake-static-native.cmake.in",
                         "cmake/Platform/Dunit.cmake": "platform-dunit-static-native.cmake.in"}
        for name, template_name in templates.items():
            template = (TEMPLATES / template_name).read_text()
            replacements = {"SYSROOT": profile["sysroot"], "TARGET": bootstrap.TARGET,
                            "LIBRARY": "static" if mode == "static" else "shared"}
            rendered = re.sub(r"@(SYSROOT|TARGET|LIBRARY)@", lambda m: replacements[m[1]], template)
            destination = result / name
            destination.parent.mkdir(parents=True, exist_ok=True)
            destination.write_text(rendered)
        result.rename(output)


def context(path, llvm, env, *, include_cmake=False):
    data = json.loads(path.read_text())
    mode = data.get("mode") if isinstance(data, dict) else None
    if mode not in ("static", "dynamic"):
        raise ValueError("invalid Dunit runtime project mode")
    cmake_static = data.get("profile") == CMAKE_STATIC_PROFILE
    fixed = identity(mode, cmake_static=cmake_static)
    extras = {"cmake_abi_modules"} if cmake_static else set()
    if (set(data) != {*fixed, "sysroot", "project_source", "packages", "inputs", *extras}
            or any(type(data[key]) is not type(value) or data[key] != value for key, value in fixed.items())
            or not isinstance(data["packages"], dict) or data["packages"].keys() != ARCHIVES.keys()):
        raise ValueError("invalid Dunit C++ runtime project profile")
    sysroot, source = (runtime.relative_directory(path.parent, data[key]) for key in ("sysroot", "project_source"))
    packages = {key: runtime.relative_directory(path.parent, location) for key, location in data["packages"].items()}
    cmake_modules = None
    if cmake_static:
        cmake_modules = runtime.relative_directory(path.parent, data["cmake_abi_modules"])
        cmake_abi_inputs(cmake_modules)
    clang, lld, resource = runtime.toolchain(llvm, env)
    files, headers, fingerprints = actual_inputs(mode, sysroot, packages, resource)
    if fingerprints != data["inputs"]:
        raise ValueError("Dunit runtime project inputs changed; regenerate the profile")
    result = (mode, sysroot, source, packages, clang, lld, resource, files, headers)
    return (*result, cmake_modules) if include_cmake else result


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


def parse_arguments(argv, roots, mode, *, cmake_modules=None, tool=None, predefs_includes=()):
    if cmake_modules is not None and (mode != "static" or tool not in CMAKE_LANGUAGE_FLAGS):
        raise ValueError("CMake native project arguments require the static C/C++ launcher")
    abi_source = cmake_modules / CMAKE_ABI_SOURCE[tool] if cmake_modules is not None else None
    cmake_language = None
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
            path = Path(value).resolve(strict=True)
            # AUTOMOC passes the compiler's implicit include roots back as
            # explicit -I arguments. For its exact pinned ABI predefines
            # probe only, the three already-fingerprinted runtime/resource
            # include directories may be repeated verbatim, not their parents.
            if predefs_includes and path in predefs_includes and path.is_dir():
                flags.extend(("-I", path))
            else:
                flags.extend(("-I", local_input(value, roots, directory=True)))
        elif cmake_modules is not None and arg.startswith("-std="):
            if arg not in CMAKE_LANGUAGE_FLAGS[tool] or (cmake_language is not None and arg != cmake_language):
                raise ValueError(f"unsupported or conflicting CMake native language standard: {arg}")
            cmake_language = arg
            flags.append(arg)
        elif arg == "-std=c++23" and cmake_modules is None:
            # Opt-in, initially static only. C++20 remains the default.
            # Do not broaden C flags, dynamic ABI or arbitrary Clang switches.
            if mode != "static" or tool != "cxx":
                raise ValueError("C++23 is an opt-in static C++ project compile standard")
            flags.append(arg)
        elif cmake_modules is not None and (arg == "-fPIC" or arg in CMAKE_STATIC_COMPILE_FLAGS[tool]):
            flags.append(arg)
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
            # Exact CMake's built-in ABI input path is the only exceptional
            # source. The validated bytes (including its quoted adjacent
            # header) are copied to a private build temp before compiling.
            if abi_source is not None and Path(arg) == abi_source:
                inputs.append(abi_source)
            else:
                inputs.append(local_input(arg, roots))
    if "-std=c++23" in flags and (not compile_only
            or any(flag.startswith("-std=") and flag != "-std=c++23" for flag in flags)):
        raise ValueError("C++23 is compile-only and cannot be combined with another language standard")
    if cmake_modules is not None and not compile_only and (
            abi_source in inputs or "-fPIC" in flags or cmake_language
            or any(flag in CMAKE_STATIC_COMPILE_FLAGS[tool] for flag in flags)):
        raise ValueError("CMake ABI inputs, language standards and PIC are compile-only; native compiler options likewise")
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


def stage_cmake_abi_source(modules, tool, directory):
    content = cmake_abi_inputs(modules)
    abi_dir = directory / "cmake-abi"
    abi_dir.mkdir()
    for name in (CMAKE_ABI_SOURCE[tool], "CMakeCompilerABI.h"):
        (abi_dir / name).write_bytes(content[name])
    return abi_dir / CMAKE_ABI_SOURCE[tool]


def cmake_native_predefs(argv, roots, mode, modules, tool, include_dirs=()):
    # CMake AUTOMOC asks the native C++ launcher for real predefines using
    # -dM -E -c and its exact built-in CXX ABI file. This is not a general
    # preprocessor mode: no alternate inputs, outputs, dependency files,
    # linker flags, code-generation flags or arbitrary compiler options.
    if (modules is None or tool != "cxx" or argv.count("-dM") != 1
            or argv.count("-E") != 1 or argv.count("-c") != 1
            or "-o" in argv):
        raise ValueError("expected exact CMake native C++ ABI predefines probe")
    compile_args = [arg for arg in argv if arg not in ("-dM", "-E")]
    parsed = parse_arguments(compile_args, roots, mode, cmake_modules=modules, tool=tool,
                             predefs_includes=include_dirs)
    inputs, flags, depfiles, linker, _, compile_only, shared, soname, trace = parsed
    expected = modules / CMAKE_ABI_SOURCE["cxx"]
    if inputs != [expected] or not compile_only or shared or soname or depfiles or linker:
        raise ValueError("expected exact CMake native C++ ABI predefines probe")
    # Keep CMake-supplied language, macro and checked project include args.
    # parse_arguments already canonicalized each -I argument within roots.
    index = 0
    while index < len(flags):
        flag = flags[index]
        if flag == "-I":
            index += 2
            continue
        if not (flag.startswith(("-D", "-U")) or flag in CMAKE_LANGUAGE_FLAGS["cxx"]):
            raise ValueError(f"unsupported CMake predefines compiler argument: {flag}")
        index += 1
    return flags, trace


def run_driver(profile, tool, argv):
    token = os.environ.get("DUNIT_LLVM_BIN")
    if not token:
        raise ValueError("set DUNIT_LLVM_BIN to the pinned LLVM tool directory")
    llvm, env = Path(token).resolve(strict=True), bootstrap.safe_environment()
    mode, sysroot, source, packages, clang, lld, resource, libs, headers, cmake_modules = context(
        profile, llvm, env, include_cmake=True)
    if tool == "ar":
        ar = sysroot / "bin/x86_64-dunit-ar"
        if argv in (["--version"], ["-V"]):
            subprocess.run([ar, "--version"], env=env, check=True)
            return
        if len(argv) < 3 or argv[0] not in ("qc", "cr", "csr", "csrD", "csrDT", "csrT"):
            raise ValueError("expected an ordinary project archive creation")
        output = runtime.writable_output(Path(argv[1]), sysroot, packages, (profile,))
        if (not output.is_relative_to(Path.cwd()) or output.is_relative_to(profile.parent)
                or (cmake_modules is not None and output.is_relative_to(cmake_modules))):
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
    if cmake_modules is not None and ("-dM" in argv or "-E" in argv):
        flags, trace = cmake_native_predefs(argv, (source, Path.cwd()), mode, cmake_modules, tool,
                                            (headers, sysroot / "include", resource))
        cwd = Path.cwd()
        # The verified bytes are staged in the actual build directory, not
        # under the selected SDK, runtime packages or CMake installation.
        runtime.writable_output(cwd / ".dunit-cmake-predefs", sysroot, packages)
        if any(cwd.is_relative_to(path) for path in (profile.parent, resource, llvm, cmake_modules)):
            raise ValueError("CMake predefines staging must stay in the build directory")
        with tempfile.TemporaryDirectory(prefix=".dunit-cmake-predefs-", dir=cwd) as tmp:
            compile_source = stage_cmake_abi_source(cmake_modules, tool, Path(tmp))
            cc = compile_command(clang, sysroot, resource, headers, mode, tool, trace)
            subprocess.run([*cc, *flags, "-dM", "-E", compile_source], env=env, check=True)
        return
    request = parse_arguments(argv, (source, Path.cwd()), mode, cmake_modules=cmake_modules, tool=tool)
    inputs, flags, depfiles, linker, output, compile_only, shared, soname, trace = request
    trace |= os.environ.get("DUNIT_RUNTIME_TRACE") == "1"
    immutable = (*inputs, profile, resource, llvm, clang.resolve(), lld.resolve())
    if cmake_modules is not None:
        immutable = (*immutable, *(cmake_modules / name for name in CMAKE_ABI_SOURCE_SHA256))
    output = runtime.writable_output(output, sysroot, packages, immutable)
    for path in (output, *(runtime.writable_output(d, sysroot, packages, (*immutable, output)) for d in depfiles)):
        if (not path.is_relative_to(Path.cwd()) or path.is_relative_to(profile.parent)
                or path.is_relative_to(resource) or path.is_relative_to(llvm)
                or (cmake_modules is not None and path.is_relative_to(cmake_modules))):
            raise ValueError("project outputs must stay within the build directory")
    with tempfile.TemporaryDirectory(prefix=".dunit-runtime-project-", dir=output.parent) as tmp:
        staged = Path(tmp) / output.name
        if compile_only:
            cc = compile_command(clang, sysroot, resource, headers, mode, tool, trace)
            compile_source = inputs[0]
            if cmake_modules is not None and compile_source == cmake_modules / CMAKE_ABI_SOURCE[tool]:
                # Stage only checked bytes, never give Clang access to the
                # unbounded host CMake Modules directory or host headers.
                compile_source = stage_cmake_abi_source(cmake_modules, tool, Path(tmp))
            subprocess.run([*cc, *flags, "-c", compile_source, "-o", staged], env=env, check=True)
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
    parser.add_argument("--cmake-static-native", action="store_true",
                        help="opt in to the pinned CMake static-native project profile")
    parser.add_argument("--cmake-abi-modules", type=Path,
                        help="selected CMake 3.31.6 Modules directory (three pinned ABI inputs only)")
    parser.add_argument("--sysroot", type=Path, required=True)
    parser.add_argument("--source-root", type=Path, required=True)
    parser.add_argument("--llvm-bin", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True, help="new directory outside input packages")
    for package in ARCHIVES:
        parser.add_argument(f"--{package}-package", type=Path, required=True)
    args = parser.parse_args()
    packages = {key: getattr(args, f"{key}_package") for key in ARCHIVES}
    if args.cmake_static_native != (args.cmake_abi_modules is not None):
        parser.error("--cmake-static-native and --cmake-abi-modules must be supplied together")
    try:
        generate(args.mode, args.sysroot, packages, args.source_root, args.llvm_bin, args.output,
                 cmake_modules=args.cmake_abi_modules)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()

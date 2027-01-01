"""Build a native x86_64 Dunit graphics SDK and a developer initrd overlay."""
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
CACHE = ROOT / "build/graphics-sources"
SYSROOT = ROOT / "build/dunit-sysroot"
CC = SYSROOT / "bin/dunit-cc"
SOURCES = {
    "Mesa-7.7.1": (
        "https://archive.mesa3d.org/older-versions/7.x/7.7.1/MesaLib-7.7.1.tar.bz2",
        "dc44f73e50d2ccdb96e7b72cc71e56024c198a228112c69c5e86dbc610fd4e84"),
    "Vulkan-Headers-1.4.309": (
        "https://codeload.github.com/KhronosGroup/Vulkan-Headers/tar.gz/refs/tags/v1.4.309",
        "437925ada160d86ed763d29dcb9318c1bb0d024d7deaf77bc7c170b8eb6b6f10"),
    "Vulkan-Loader-1.4.309": (
        "https://codeload.github.com/KhronosGroup/Vulkan-Loader/tar.gz/refs/tags/v1.4.309",
        "3e4085a55f6e356fe9dbd47e6dc762be732790add3532943da824b3e8c062827"),
}


def run(*cmd, cwd=ROOT, env=None):
    subprocess.run(cmd, check=True, cwd=cwd, env=env)


def unpack(name, work, fetch):
    url, expected = SOURCES[name]
    archive = CACHE / name
    if not archive.is_file() and fetch:
        CACHE.mkdir(parents=True, exist_ok=True)
        with tempfile.NamedTemporaryFile(dir=CACHE) as download:
            run("curl", "--fail", "--location", "--proto", "=https", "--retry", "2",
                "--output", download.name, url)
            if hashlib.sha256(download.read()).hexdigest() != expected:
                raise ValueError(f"unexpected download for {name}")
            shutil.copyfile(download.name, archive)
    if not archive.is_file():
        raise FileNotFoundError(f"{archive} missing, run with --fetch to cache pinned sources")
    with archive.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != expected:
            raise ValueError(f"unexpected source hash for {name}")
        stream.seek(0)
        with tarfile.open(fileobj=stream) as tar:
            tar.extractall(work, filter="data")
    return work / name


def vulkan_client(work):
    """Build identical validated SPIR-V for the guest and the reference host."""
    with (work / "triangle_spv.h").open("w") as out:
        for stage in ("vert", "frag"):
            binary = work / f"triangle.{stage}.spv"
            run("glslangValidator", "-V", "--target-env", "vulkan1.0", "-o", binary,
                HERE / f"triangle.{stage}")
            run("spirv-val", "--target-env", "vulkan1.0", binary)
            out.write(f"static const uint32_t triangle_{stage}[] = {{\n")
            for (word,) in struct.iter_unpack("<I", binary.read_bytes()):
                out.write(f"0x{word:08x},\n")
            out.write("};\n")
    return [f"-I{work}", "userspace/ctests/graphics_vk.c", "userspace/ctests/graphics_vk_render.c"]


def build(work, args):
    mesa, headers, loader = [unpack(name, work, args.fetch) for name in SOURCES]
    run("patch", "--fuzz=0", "-p1", "-i", HERE / "mesa.patch", cwd=mesa)
    run("patch", "--fuzz=0", "-p1", "-i", HERE / "vulkan.patch", cwd=loader / "loader")
    run(sys.executable, "tools/ensure_musl_sysroot.py")
    env = dict(os.environ, DUNIT_HOST_CC=os.environ.get("CC", "cc"),
               CC=str(ROOT / "tools/dunit-native-cc"))
    make = ["make", "-s", f"-j{args.jobs}", f"DCC={CC}", "-f"]
    gl = work / "gl"
    vk = work / "vk"
    run(*make, HERE / "vulkan.mk", f"OUT={vk}", f"HEADERS={headers}/include",
        cwd=loader / "loader", env=env)
    run(*make, HERE / "osmesa.mk", f"OUT={gl}", cwd=mesa / "src/mesa", env=env)
    run(CC, "-shared", "-Wl,-soname,libOSMesa.so.7,-z,defs,-z,noexecstack,-z,relro,-z,now",
        "-o", gl / "libOSMesa.so.7", "-Wl,--whole-archive", gl / "libOSMesa.a",
        "-Wl,--no-whole-archive", "-lm", "-lpthread", "-ldl", env=env)

    dist = work / "graphics"
    lib = dist / "overlay/system/lib"
    apps = dist / "overlay/app"
    notices = dist / "overlay/system/share/licenses/graphics"
    includes = dist / "include"
    for folder in (lib, apps, notices, includes / "GL"):
        folder.mkdir(parents=True)
    shutil.copy(HERE / "dunit_gl.h", includes)
    shutil.copy(HERE / "dunit_gl_display.h", includes)
    for name in ("gl.h", "glext.h", "osmesa.h"):
        shutil.copy(mesa / "include/GL" / name, includes / "GL")
    for folder in ("vulkan", "vk_video"):
        shutil.copytree(headers / "include" / folder, includes / folder)
    shutil.copy(mesa / "docs/license.html", notices / "Mesa.html")
    shutil.copy(loader / "LICENSE.txt", notices / "Vulkan-Loader.txt")
    shutil.copytree(headers / "LICENSES", notices / "Vulkan-Headers")
    shutil.copy(ROOT / "toolchains/dunit-musl/COPYRIGHT", notices / "musl.txt")
    for name in ("libc.so", "ld-musl-x86_64.so.1"):
        shutil.copy(SYSROOT / "lib" / name, lib)
    mesa_lib = shutil.copy(gl / "libOSMesa.so.7", lib)
    vk_lib = shutil.copy(vk / "libvulkan.so.1", lib)
    for api, path in (("gl", mesa_lib), ("glsl", mesa_lib), ("scanout", mesa_lib), ("vk", vk_lib)):
        sources = vulkan_client(work) if api == "vk" else [f"userspace/ctests/graphics_{api}.c"]
        run(CC, "-dynamic", "-O2", "-Wall", "-Wextra", "-Werror", "-Wl,-z,now,-z,relro",
            f"-I{includes}", *sources, f"-L{lib}",
            f"-l:{Path(path).name}", "-o", apps / f"graphics_{api}", env=env)
    run(sys.executable, "tools/check_userspace_elf.py", "--allow-dynamic",
        *sorted(lib.iterdir()), *sorted(apps.iterdir()))
    # Publish only a complete, verified overlay. Never mix old ICDs into this fixture.
    if args.output.exists():
        raise FileExistsError(f"choose an unused --output directory: {args.output}")
    dist.rename(args.output)
    print(f"Native graphics overlay: {args.output}/overlay")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--fetch", action="store_true", help="download missing pinned archives")
    parser.add_argument("--output", type=Path, default=ROOT / "build/graphics")
    parser.add_argument("--jobs", type=int, default=2)
    args = parser.parse_args()
    args.output = args.output.resolve()
    if args.jobs < 1 or args.output.exists():
        parser.error("use positive --jobs and an unused --output directory")
    args.output.parent.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(dir=args.output.parent, prefix="graphics-") as tmp:
        build(Path(tmp), args)

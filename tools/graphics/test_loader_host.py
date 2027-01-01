"""Run the same loader port with an explicit host Vulkan ICD, outside Dunit."""
import argparse
import os
from pathlib import Path
import tempfile

from build import HERE, ROOT, run, unpack, vulkan_client


def check(icd):
    if not icd.is_file():
        raise FileNotFoundError(icd)
    with tempfile.TemporaryDirectory(dir=ROOT / "build", prefix="host-vk-") as workdir:
        work = Path(workdir)
        headers = unpack("Vulkan-Headers-1.4.309", work, False) / "include"
        loader = unpack("Vulkan-Loader-1.4.309", work, False) / "loader"
        run("patch", "--fuzz=0", "-p1", "-i", HERE / "vulkan.patch", cwd=loader)
        run("make", "-s", "-j2", "-f", HERE / "vulkan.mk", f"OUT={work}",
            f"HEADERS={headers}", "DCC=cc", cwd=loader)
        probe = work / "graphics_vk"
        run("cc", "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", f"-I{headers}",
            *vulkan_client(work), f"-L{work}", "-l:libvulkan.so.1", "-o", probe)
        paths = os.environ.get("LD_LIBRARY_PATH")
        env = dict(os.environ, XDG_CACHE_HOME=str(work / "cache"),
                   LD_LIBRARY_PATH=str(work) + (":" + paths if paths else ""))
        for key in ("VK_ADD_DRIVER_FILES", "VK_ICD_FILENAMES", "VK_INSTANCE_LAYERS"):
            env.pop(key, None)
        env["VK_DRIVER_FILES"] = str(work / "absent.json")
        run(probe, "--expect-no-icd", env=env)
        env["VK_DRIVER_FILES"] = str(icd.resolve())
        run(probe, env=env)
        run(probe, "--render", env=env)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("icd", type=Path, help="host ICD manifest, e.g. lvp_icd.json")
    check(parser.parse_args().icd)

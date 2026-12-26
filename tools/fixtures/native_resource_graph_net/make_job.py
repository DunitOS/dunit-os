#!/usr/bin/env python3
"""Private ordinary native SDK graph network scenario (isolated localhost peer)."""
import argparse
import json
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[3]
TOOLS = ROOT / "tools"
sys.path.insert(0, str(TOOLS))
from check_image_profile import read_archive
from pack_initrd import pack


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--fixture", type=Path, required=True)
    p.add_argument("--init", type=Path, required=True)
    p.add_argument("--netd", type=Path, required=True)
    p.add_argument("--baseline-archive", type=Path, required=True)
    p.add_argument("--out-dir", type=Path, required=True)
    args = p.parse_args()
    subprocess.run([sys.executable, str(TOOLS / "check_userspace_elf.py"), "--arch", "x86_64",
                    str(args.fixture), str(args.init), str(args.netd)], check=True)
    entries = read_archive(args.baseline_archive.read_bytes())
    additions = {
        "/app/init": args.init.read_bytes(),
        "/system/libexec/netd": args.netd.read_bytes(),
        "/system/libexec/native_resource_graph_net": args.fixture.read_bytes(),
        "/system/boot-services/netd.toml": (ROOT / "services/boot/netd.toml").read_bytes(),
        "/system/boot-services/net-resource-graph.toml": b'name = "net-resource-graph"\nexec = "/system/libexec/native_resource_graph_net"\nnet_connect = 3\nrestart = "never"\n',
        "/system/boot-services/netd-ipv4.conf": b"192.0.2.12/24\n",
    }
    if entries.keys() & additions.keys():
        raise ValueError("baseline contains private fixture or boot network services")
    entries.update(additions)
    args.out_dir.mkdir(parents=True, exist_ok=True)
    (args.out_dir / "root-archive.bin").write_bytes(pack(list(entries.items())))
    marker = {
        "run": {"net_socket": True, "net_socket_profile": "resource-graph",
                "ready_marker": "[INIT] start: PID 1 userspace service manager",
                "actions": [{"wait_marker": "[INIT] net-resource-graph: exited cleanly (code 0)", "timeout": 90}]},
        "required": [
            "[NETD] IPv4 static bound 192.0.2.12",
            "[GRAPHNET] normal UDP bytes, local error, consuming close and native slot restored",
            "[GRAPHNET] 20 real socket open/close cycles, slot reused, bounded graph omitted only metadata",
            "[GRAPHNET] actual TCP bytes and EOF, grant independent retirement, write shutdown and local close; no held observations",
            "[INIT] net-resource-graph: exited cleanly (code 0)",
        ],
        "forbidden": ["[PANIC]", "[SDK] PANIC", "application failed:", "[INIT] netd: restart", "[INIT] netd: faulted"],
    }
    (args.out_dir / "markers.json").write_text(json.dumps(marker, indent=2) + "\n")


if __name__ == "__main__":
    main()

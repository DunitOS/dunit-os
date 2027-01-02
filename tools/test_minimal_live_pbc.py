#!/usr/bin/env python3
"""Real keyboard, scoped Minimal archive init, isolated TLS, and explicit rescue.
Only the private, pinned test package and fresh regular scratch image are used.
Never embeds public trust roots, a production fetch policy or the package itself.
"""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys
from check_image_profile import check_iso, extract_iso, read_archive
from pack_pbc_network_fixture import make_fixture_iso
from pbc_network_fixture import generate
from test_pbc_network import FETCH, INSTALL, verify_wire

ROOT = Path(__file__).resolve().parents[1]
READY = "[INIT] live-terminal: shell ready"
VOLATILE = "[DUNIT-ROOT] live-terminal persist=volatile; no disk mount"
DENIED = "dsh: blkread nvme0n1 0: diagnostic unavailable (err -1)"
REFUSED = "[PBC-LIVE] refused"
FATAL = ["[PANIC]", "[USER-FAULT]", "[BOOT-GPT] candidate", "Persistent filesystem mounted at /persist"]

def sha(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()

def run(work, iso, data, accel, extra=()):
    work.mkdir(parents=True, exist_ok=True)
    markers = work / "markers.json"
    markers.write_text(json.dumps(data, indent=2) + "\n")
    args = [sys.executable, str(ROOT/"tools/qemu_test.py"), "--iso", str(iso), "--uefi",
            "--accel", accel, "--cpus", "2", "--mem", "1024M", "--qmp-transport", "stdio",
            "--workdir", str(work), "--markers-file", str(markers), "--post-boot-delay", "3",
            "--boot-timeout", "180", "--timeout", "300", "--cmd-timeout", "60", "--json",
            "--screenshot", str(work/"screen.ppm"), *extra]
    with (work/"result.json").open("w") as out, (work/"stderr.log").open("w") as err:
        subprocess.run(args, cwd=ROOT, stdout=out, stderr=err, check=True)
    assert json.loads((work/"result.json").read_text())["ok"]

def action(cmd, marker):
    return [{"type_text": cmd, "key_interval_ms": 70},
            {"wait_marker": marker, "timeout": 60}, {"delay_ms": 500}]

def test(work, stock, stage, review, worker, fetcher, accel):
    check_iso(stock, "minimal")
    stock_entries = read_archive(extract_iso(stock, "/boot/root-archive.bin", work/"archive.bin"))
    kernel = work/"kernel.elf"
    extract_iso(stock, "/boot/kernel.elf", kernel)
    fixture = work/"tls"
    generate(stage, review, fixture)
    # Stock Minimal remains discovery-only until a qualified public route is
    # installed. This separate fixture deliberately replaces its client.
    entries = dict(stock_entries)
    del entries["/app/pbc"]
    extras = {
        "/app/pbc": worker.read_bytes(),
        "/system/libexec/pbc_fetcher": fetcher.read_bytes(),
        "/system/boot-services/pbc-fetcher.toml":
            (ROOT/"images/minimal/installed-network-v1/pbc-fetcher.toml").read_bytes(),
        "/system/boot-services/pbc-fetch.v1": (fixture/"pbc-fetch.v1").read_bytes(),
        "/system/boot-services/pbc-roots.dcrt": (fixture/"roots.dcrt").read_bytes(),
        "/assets/pbc-live/profile.v1": b"DUNIT-PBC-LIVE-V1\n",
    }
    iso, rescue = work/"live.iso", work/"recovery.iso"
    make_fixture_iso(entries, extras, iso, kernel=kernel, console="live-terminal")
    make_fixture_iso(entries, extras, rescue, kernel=kernel, console="recovery")
    live_run = work/"live"
    live_run.mkdir()
    scratch = live_run/"scratch.img"
    with scratch.open("xb") as f:
        f.write(b"Minimal scoped network scratch; never install here\n")
        f.truncate(128*1024*1024)
    before = sha(scratch)
    # Wait until TLS completed with the keyboard idle. Then type through the
    # ordinary DSH, never a service witness or scripted native execution.
    install = "pbc -i bzip2 --network"
    launch = "pbc run bzip2 -h"
    actions = [{"wait_marker": FETCH, "timeout": 120}]
    actions += action(install, INSTALL)
    actions += action(launch, "Version 1.0.8")
    actions += action("lsblk", "nvme0n1")
    actions += action("blkread nvme0n1 0", DENIED)
    actions += action("init --live-terminal-v1", "[INIT] live-terminal: scoped root unavailable")
    actions += action("exit", "[INIT] live-terminal: stopped")
    data = {"run": {"ready_marker": READY, "actions": actions,
                    "net_pbc_https": {"fixture": str(fixture), "mode": "good", "scratch": str(scratch)}},
            "required": [READY, VOLATILE, "[NETD] DHCP bound 192.0.2.12", FETCH, INSTALL,
                         "Version 1.0.8", DENIED, "[INIT] live-terminal: scoped root unavailable", "[INIT] live-terminal: stopped"],
            "forbidden": FATAL + ["[PBC-FETCH] refused","[PBC-NET] refused","gui_server: desktop ready"]}
    run(live_run, iso, data, accel, ("--block-stats-file", str(live_run/"blockstats.json")))
    verify_wire(live_run, "good")
    assert before == sha(scratch)
    stats = json.loads((live_run/"blockstats.json").read_text())
    def writes(phase):
        row, = [r for r in stats[phase] if r.get("device") == "nvm"]
        return row["stats"]["wr_operations"], row["stats"]["wr_bytes"]
    assert writes("before_commands") == writes("after_commands")
    recovery_data = {"run":{"ready_marker":"[TERM-007] Starting main loop",
                            "actions":action("exec /app/init --live-terminal-v1",
                                             "[INIT] live-terminal: scoped root unavailable") +
                                      action("exec /app/pbc -i bzip2 --network", REFUSED)},
                     "required":["[TERM-007] Starting main loop", "[INIT] live-terminal: scoped root unavailable", REFUSED],
                     "forbidden":["[LIVE-TERMINAL] launching archive init", READY,
                                  "[NETD] DHCP bound", FETCH, INSTALL, "[PANIC]", "[USER-FAULT]"]}
    run(work/"recovery", rescue, recovery_data, accel)
    print("[MINIMAL-LIVE-PBC] native isolated TLS, typed install/run, disk hash and recovery refusal PASS", before)

if __name__ == "__main__":
    p=argparse.ArgumentParser(description=__doc__)
    for name in ("stock","stage","review","worker","fetcher","workdir"):
        p.add_argument("--"+name, type=Path, required=True)
    p.add_argument("--accel", choices=("tcg","kvm"), default="tcg")
    args=p.parse_args()
    args.workdir.mkdir(parents=True,exist_ok=False)
    test(args.workdir.resolve(), args.stock.resolve(), args.stage.resolve(), args.review.resolve(),
         args.worker.resolve(), args.fetcher.resolve(), args.accel)

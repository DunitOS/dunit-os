#!/usr/bin/env python3
"""Exercise network usability on the unmodified stock DWM Live release ISO.

Build with the normal release target (`make iso-dwm`). The gate uses the existing
loopback-only E1000 DHCP/route peer, and separately boots with no NIC. It uses
the desktop dock and its regular shell; it never grants network capabilities or
checks access to the Internet, DNS, a TLS service, or physical hardware.
"""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import tomllib

from check_image_profile import check_iso, read_archive
from net_dhcp_transport import CONFLICT_STAGE, DISCOVERY_STAGES, LEASE_STAGES


ROOT = Path(__file__).resolve().parents[1]
DESKTOP_READY = "gui_server: desktop ready"
PRESENT = "gui_terminal: surface presented OK"
PROMPT = "dsh / $"
DIAG = "nmcli diagnose"
DENIAL = "nmcli: network diagnostics unavailable: this session has no network status permission"
FOOTER = "DUNIT_M8_TERMINAL_READY"
NO_NIC = "[NET] no PCI network controller detected"
E1000 = "[NET] packet queue driver=e1000"
LEASE = "[NETD] DHCP bound 192.0.2.2"
VIEWER_APP = "gui_browser"
VIEWER_STATE = "[GUI-BROWSER] surface presented OK state=catalog-absent startup_request=0"
VIEWER_CLOSE = "[GUI-BROWSER] close OK"
VIEWER_DENIAL = "[BROWSER-RENDERER] ambient sockets denied OK"
VIEWER_FORBIDDEN = ("[BROWSER-NETD] ready", "[GUI-BROWSER] HTTPS shared-buffer response rendered",
                    "[GUI-BROWSER] FAIL", "[BROWSER-RENDERER] FAIL")
VIEWER_ABSENT = {"/system/boot-services/browser-netd.toml", "/system/boot-services/browser-netd.conf",
                 "/system/boot-services/browser-netd-fault.conf", "/system/libexec/browser_netd",
                 "/app/browser_netd", "/system/etc/ssl/roots.dcrt"}


def terminal_actions(folder):
    # Same stock 1920x1080 dock target as the DWM window-actions gate.
    # Send ordinary relative mouse packets and native keyboard input, not a
    # shell inject, direct control protocol, added service, or absolute pointer.
    actions = [{"relative_motion": {"x": -127, "y": -127, "repeat": 24, "interval": 0.02}}]
    for axis, coordinate in (("x", 1050), ("y", 1034)):
        count, tail = divmod(coordinate, 127)
        actions.extend(({"relative_motion": {axis: 127, "repeat": count, "interval": 0.03}},
                        {"relative_motion": {axis: tail, "interval": 0.03}}))
    for down in (True, False):
        actions.extend(({"execute": "input-send-event", "arguments": {
            "events": [{"type": "btn", "data": {"button": "left", "down": down}}]}},
            {"delay_ms": 200}))
    return actions + [
        {"wait_marker": PRESENT, "timeout": 90},
        {"wait_marker": PROMPT, "timeout": 90},
        {"type_text": DIAG, "key_interval_ms": 120},
        {"wait_marker": DENIAL, "timeout": 60},
        {"delay_ms": 1500},
        {"type_text": f"echo {FOOTER}", "key_interval_ms": 120},
        {"wait_marker": f"[STDOUT] {FOOTER}", "timeout": 60},
        {"delay_ms": 1200},
        {"execute": "screendump", "arguments": {"filename": str(folder / "terminal.ppm")}},
    ]


def viewer_launcher_index(entries):
    if "/app/gui_browser" not in entries or VIEWER_ABSENT & entries.keys():
        raise RuntimeError("expected the stock viewer without a broker, fixture policy or trust data")
    desktop = tomllib.loads(entries["/system/share/dwm/default.toml"].decode())
    app = desktop["application"][VIEWER_APP]
    launcher = desktop["launcher"]["entries"]
    shortcuts = desktop["shortcuts"]
    # The DWM parser defaults an omitted exec to the bare application ID.
    # The private launcher separately checks the ordinary resolver's actual result.
    if (app.get("arguments") or app.get("exec", VIEWER_APP) not in (VIEWER_APP, f"/app/{VIEWER_APP}")
            or VIEWER_APP in desktop["startup"]["entries"] or launcher.count(VIEWER_APP) != 1
            or shortcuts.get("cmd_mod") != "super" or not shortcuts.get("launcher")
            or not shortcuts.get("win_close")):
        raise RuntimeError("viewer must be a single opt-in launcher entry without arguments")
    return launcher.index(VIEWER_APP)


def stock_viewer_index(iso, workdir):
    with tempfile.TemporaryDirectory(prefix="viewer-inventory-", dir=workdir) as folder:
        archive = Path(folder) / "root.bin"
        subprocess.run(["xorriso", "-osirrox", "on", "-indev", str(iso),
                        "-extract", "/boot/root-archive.bin", str(archive)],
                       check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        return viewer_launcher_index(read_archive(archive.read_bytes()))


def viewer_actions(folder, index):
    def key(*codes):
        return [{"execute": "send-key", "arguments": {
            "keys": [{"type": "qcode", "data": code} for code in codes], "hold-time": 80}},
            {"delay_ms": 180}]

    def wait(marker, occurrence):
        return {"wait_marker": marker, "occurrences": occurrence, "timeout": 12}

    actions = []
    for occurrence in (1, 2):
        actions += key("meta_l", "spc")
        for _ in range(index):
            actions += key("down")
        actions += key("ret")
        actions += [
            wait(VIEWER_STATE, occurrence),
            wait(f"[GUI-PRESENT] app={VIEWER_APP}", occurrence),
            {"delay_ms": 500},
            {"execute": "screendump", "arguments": {"filename": str(folder / f"viewer-{occurrence}.ppm")}},
            *key("meta_l", "q"),
            wait(VIEWER_CLOSE, occurrence),
        ]
    return actions


def verify_viewer(serial):
    records = re.findall(
        r"(?m)^(?:\[STDOUT\] )?(\[GUI-BROWSER\] (?:surface presented OK|close OK)[^\r\n]*)\r?$",
        serial,
    )
    if (records != [VIEWER_STATE, VIEWER_CLOSE] * 2 or serial.count(VIEWER_DENIAL) != 2
            or any(marker in serial for marker in VIEWER_FORBIDDEN)):
        raise RuntimeError("missing exact normal viewer launch/close evidence, or unexpected broker activity")


def manifest(folder, firmware, nic, viewer_index=None):
    result = json.loads((ROOT / "tools/dwm_release_markers.json").read_text(encoding="utf-8"))
    result["description"] = f"Stock DWM network and desktop Terminal: {firmware} {nic}"
    result["run"] = {"actions": terminal_actions(folder)}
    if viewer_index is not None:
        result["run"]["actions"] += viewer_actions(folder, viewer_index)
        result["required"] += [VIEWER_STATE, VIEWER_CLOSE, VIEWER_DENIAL, f"[GUI-PRESENT] app={VIEWER_APP}"]
        result["forbidden"] += list(VIEWER_FORBIDDEN)
    result["required"] += [f"[BOOT] firmware={firmware.upper()}", "[GUI-PRESENT] app=gui_terminal",
                           PRESENT, PROMPT, DENIAL, f"[STDOUT] {FOOTER}"]
    result["forbidden"] += ["gui_terminal: FAIL", "dsh: command not found: nmcli",
                            "network diagnostics unavailable: timed out", "[NETD] injected fault",
                            "DNS and Internet reachability: not tested"]
    if nic == "e1000":
        result["required"] += [E1000, "[INIT] netd: network grant delivered",
                               "[NETD] nic0 DHCPv4 enabled", LEASE,
                               "[NETD] DHCP renewed 192.0.2.2", "[NETD] DHCP lease removed",
                               "[NETD] DHCP bound 192.0.2.3"]
        result["forbidden"] += [NO_NIC, "[NETD] DHCP bound 192.0.2.99"]
    else:
        result["required"].append(NO_NIC)
        result["forbidden"] += ["[NET] pci nic ", "[NET] packet queue driver=",
                                "[NETD] nic0 DHCPv4 enabled", "[NETD] DHCP bound ",
                                "[NETD] dual-stack v2 socket bridge ready"]
    return result


def launch_flags(firmware, nic):
    network = (["--net-dhcp", "--net-nic-model", "e1000"] if nic == "e1000"
               else ["--qemu-arg=-nic", "--qemu-arg=none"])
    if firmware == "uefi" and nic == "e1000":
        # The optional iPXE ROM can emit IPv6 traffic before Dunit starts;
        # this CD boot tests only the OS. Keep the NIC and strict peer intact.
        network += ["--qemu-arg=-global", "--qemu-arg=e1000.romfile="]
    return network + (["--uefi"] if firmware == "uefi" else [])


def verify_peer(peer, nic):
    if nic == "none":
        if peer is not None:
            raise RuntimeError("no-NIC run unexpectedly started a network peer")
        return []
    expected = (*DISCOVERY_STAGES, CONFLICT_STAGE, *LEASE_STAGES)
    if (not peer or peer.get("ok") is not True or peer.get("errors") != []
            or peer.get("transport") != "localhost-tcp-qemu-socket"
            or tuple(peer.get("lease_stages", ())) != expected):
        raise RuntimeError("missing exact localhost DHCP/route peer evidence")
    return list(expected)


def verify_terminal(serial):
    start = serial.find(PRESENT)
    start = serial.find(PROMPT, start + len(PRESENT)) if start >= 0 else -1
    end = re.search(rf"(?m)^\[STDOUT\] {FOOTER}\r?$", serial)
    if start < 0 or end is None or end.start() <= start:
        raise RuntimeError("no normal graphical shell prompt and subsequent echo")
    scene = serial[start:end.start()]
    denial = re.search(rf"(?m)^\[STDOUT\] {re.escape(DENIAL)}\r?$", scene)
    launched = list(re.finditer(r"(?m)^\[SPAWN\] ready pid=([1-9]\d*)\r?$", scene))
    if denial is None or len(launched) != 1 or launched[0].start() >= denial.start():
        raise RuntimeError("nmcli's exact permission denial was not relayed by its graphical shell")
    pid = int(launched[0][1])
    exits = list(re.finditer(rf"(?m)^\[PROCESS-RUN\] exited pid={pid} code=(-?\d+)\r?$", scene))
    waits = list(re.finditer(rf"(?m)^\[WAIT\] pid={pid} kind=(\d+) code=(-?\d+)\r?$", scene))
    if ([event[1] for event in exits] != ["1"] or [event.groups() for event in waits] != [("0", "1")]
            or not launched[0].start() < exits[0].start() < waits[0].start()):
        raise RuntimeError("nmcli did not exit and get reaped normally with diagnostic status 1")
    return pid


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def boot(folder, iso, firmware, nic, accel, viewer_index=None):
    folder.mkdir()
    markers = folder / "markers.json"
    markers.write_text(json.dumps(manifest(folder, firmware, nic, viewer_index), indent=2) + "\n", encoding="utf-8")
    # --iso only: never use --build with a developer image, fixture, overlay,
    # network flags outside the enumerated rows, or profile override.
    command = [sys.executable, "tools/qemu_test.py", "--iso", str(iso), "--accel", accel, "--cpus", "4",
               "--ready-marker", DESKTOP_READY, "--qmp-transport", "stdio", "--markers-file", str(markers),
               "--workdir", str(folder), "--boot-timeout", "180", "--timeout", "360", "--post-boot-delay", "3",
               "--json", *launch_flags(firmware, nic)]
    report = subprocess.run(command, cwd=ROOT, capture_output=True, timeout=390, text=True)
    (folder / "qemu-result.json").write_text(report.stdout, encoding="utf-8")
    (folder / "qemu-stderr.log").write_text(report.stderr, encoding="utf-8")
    if report.returncode:
        raise RuntimeError(f"QEMU qualification failed: {folder}")
    result = json.loads(report.stdout)
    if result.get("ok") is not True or result.get("commands") != []:
        raise RuntimeError(f"unexpected QEMU qualification result: {folder}")
    stages = verify_peer(result.get("network_test"), nic)
    serial = (folder / "qemu-serial.full.log").read_text(encoding="utf-8")
    pid = verify_terminal(serial)
    screenshots = ["terminal"]
    if viewer_index is not None:
        verify_viewer(serial)
        screenshots += ["viewer-1", "viewer-2"]
    hashes = {}
    for name in screenshots:
        screenshot = folder / f"{name}.ppm"
        with screenshot.open("rb") as f:
            if f.read(2) != b"P6" or screenshot.stat().st_size <= 1920 * 1080:
                raise RuntimeError(f"no valid DWM {name} capture")
        hashes[name] = digest(screenshot)
    print(f"[DWM-NET] {firmware}/{nic}: stock terminal exit=1; isolated peer stages={len(stages)}", flush=True)
    report = {"firmware": firmware, "nic": nic, "peer_stages": stages, "nmcli_pid": pid,
              "nmcli_exit": 1, "terminal_screenshot_sha256": hashes["terminal"]}
    if viewer_index is not None:
        report["viewer"] = {"catalog": "absent", "startup_request": False, "clean_closes": 2,
                            "screenshot_sha256": [hashes[f"viewer-{index}"] for index in (1, 2)]}
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--iso", type=Path, default=ROOT / "build/dunit_dwm.iso")
    parser.add_argument("--accel", choices=("kvm", "tcg"), required=True)
    parser.add_argument("--viewer", action="store_true", help="also open, record and close the stock Response Viewer twice")
    parser.add_argument("--firmware", choices=("bios", "uefi", "both"), default="bios")
    parser.add_argument("--run-dir", type=Path, default=ROOT / "build/dwm-release-network")
    args = parser.parse_args()
    iso = args.iso.resolve(strict=True)
    if not iso.is_file():
        parser.error("--iso must name an existing DWM release ISO")
    args.run_dir.mkdir(parents=True, exist_ok=True)
    run = Path(tempfile.mkdtemp(prefix="run-", dir=args.run_dir.resolve()))
    source_hash = digest(iso)
    check_iso(iso, "dwm")
    viewer_index = stock_viewer_index(iso, run) if args.viewer else None
    rows = []
    for firmware in ("bios", "uefi") if args.firmware == "both" else (args.firmware,):
        for nic in ("e1000", "none"):
            rows.append(boot(run / f"{firmware}-{nic}", iso, firmware, nic, args.accel, viewer_index))
    if digest(iso) != source_hash:
        raise RuntimeError("the DWM release ISO changed during qualification")
    (run / "summary.json").write_text(json.dumps({"iso_sha256": source_hash, "accel": args.accel,
                                                "lanes": rows}, indent=2) + "\n", encoding="utf-8")
    print(f"[DWM-NET] evidence: {run}", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

#!/usr/bin/env python3
"""Fresh protected UEFI NVMe install and two isolated DHCP wire exchanges."""
import argparse
import json
from pathlib import Path
import tempfile

from test_protected_installer import (ROOT, MIB, expect_disk, manifest, run_case,
    VERIFIED, COMMITTED, SUCCESS, PREVIEW, INIT, DENY, FSCK, BASE)


def boot_manifest(phase):
    bound = "[NETD] DHCP bound 192.0.2.2"
    denied = "touch: /var/pbc/denied: EACCES"
    clean = "[fsck.dunit] verdict=clean"
    commands = [INIT, DENY, FSCK] if phase == "seed" else [DENY, FSCK]
    waits = {DENY: [denied], FSCK: [clean]}
    required = [BASE, "[INIT] netd: network grant delivered", bound, denied, clean]
    if phase == "seed":
        completed = "pbc: protected transaction completed; no OS activation"
        waits[INIT] = ["[PBC-GEN] new empty control", completed]
        required += waits[INIT]
    data = manifest(commands, waits, required,
                    ["[DUNIT-ROOT] recovery persist=volatile reason=", COMMITTED])
    data["run"]["net_installed_dhcp"] = phase
    data["run"]["ready_marker"] = bound
    # Verify exact wire exchanges before retiring the service and init.
    data["run"]["actions"] = [{"type_text": "exit"},
        {"wait_marker": "[INSTALLED-SESSION] stopped pid=", "timeout": 30}]
    return data


def test(work, iso, bundle, accel):
    with (work / "whole.img").open("xb") as f:
        f.truncate(512 * MIB)
    plan, apply = "install.dunit nvme0n1 --plan-whole", "install.dunit nvme0n1 --apply-whole --yes"
    run_case(work, iso, "whole", "apply", manifest([plan, apply],
        {plan: [PREVIEW], apply: [VERIFIED, COMMITTED, SUCCESS]},
        [PREVIEW, VERIFIED, COMMITTED, SUCCESS], ["Persistent filesystem mounted at /persist"]), accel)
    expect_disk(work, "whole", bundle, True)
    for phase in ("seed", "recover"):
        run_case(work, iso, "whole", phase, boot_manifest(phase), accel, installed=True)
        wire = json.loads((work / (phase + "-run") / "net-peer.json").read_text())
        assert wire["ok"] and wire["lease_stages"] == ["installed_dhcp_acquired", "installed_arp_icmp"]
        assert wire["acd_probes"] == 3 and wire["acd_announcements"] == 2
        expect_disk(work, "whole", bundle, False)
    print("[INSTALLED-NETWORK] exact protected System, cold DHCP lease and ARP/ICMP verified")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--iso", type=Path, required=True)
    p.add_argument("--bundle", type=Path, required=True)
    p.add_argument("--workdir", type=Path, default=ROOT / "build/installed-network")
    p.add_argument("--accel", choices=("tcg", "kvm"), default="tcg")
    a = p.parse_args()
    a.workdir.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="installed-network-", dir=a.workdir.resolve()))
    print("disposable disk and logs:", work, flush=True)
    test(work, a.iso.resolve(strict=True), a.bundle.resolve(strict=True), a.accel)

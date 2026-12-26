#!/usr/bin/env python3
"""Private native x86 modern-only VirtIO PCI block acceptance, through qemu_test.py.

No release-image/device support claims. Creates only fresh disposable raw media;
never follows/changes a real installed disk. Pass a validated terminal ISO.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys

SECTOR = 512
SECTORS = 32768
LBA = 77
TRACE = ["virtio_blk_handle_read", "virtio_blk_handle_write", "virtio_blk_req_complete"]


def marker(text):
    return {"marker": text, "claim": "native terminal/driver operation", "source": "kernel/src/drivers/virtio_blk.rs"}


def hmp(command, expected=None):
    action = {"execute": "human-monitor-command", "arguments": {"command-line": command}}
    if expected is not None:
        action["expect_return_contains"] = expected
    return action


def cmd(text, expected, occurrences=1):
    return [{"type_text": text}, {"wait_marker": expected, "timeout": 40, "occurrences": occurrences}]


def fixture(path):
    data = bytearray(SECTORS * SECTOR)
    for sector, tag in [(0, b"DUNIT-MODERN-BLK-NATIVE"), (76, b"BEFORE-SENTINEL"), (77, b"TARGET-ORIGINAL"), (78, b"AFTER-SENTINEL")]:
        start = sector * SECTOR
        data[start:start+SECTOR] = (tag + b"!" * SECTOR)[:SECTOR]
    with path.open("xb") as f:
        f.write(data[:SECTOR]); f.seek(76*SECTOR); f.write(data[76*SECTOR:79*SECTOR]); f.truncate(len(data))
    return data


def written_sector():
    data = bytearray(SECTOR)
    text = b"DUNIT-BLOCK-STORAGE-V1"
    data[:len(text)] = text
    data[32:34] = b"77"
    return data


def run(root, iso, out, lane, *, uefi=False, readonly=False, legacy=False, fault_command=None):
    work = out / lane
    work.mkdir()
    disk = work / "disk.img"
    expected = fixture(disk)
    before = hashlib.sha256(expected).hexdigest()
    pci_id = 0x10011af4 if legacy else 0x10421af4
    actions = [{"execute": "stop"}, hmp("o/w 0xcf8 0x80002800"), hmp("i/w 0xcfc", f"0x{pci_id:08x}"),
               hmp("o/w 0xcf8 0x80002804"), hmp("i/h 0xcfc", f"0x{fault_command:04x}" if fault_command is not None else "portw[0x0cfc]")]
    # Enable each QEMU trace only after the actual guest is ready, while it is
    # paused. SeaBIOS itself can issue a same-byte sector-zero write and scan
    # the disk before the kernel owns it; those are not guest I/O requests.
    actions += [{"execute":"trace-event-set-state", "arguments":{"name":name,"enable":True}} for name in TRACE]
    actions += [{"execute":"cont"}]
    actions += cmd("blkread vd0 0", "DUNIT-MODERN-BLK")
    required = ["[TERM-007] Starting main loop", f"[VIRTIO-BLK] registered vd0 sectors={SECTORS} mode={'ro' if readonly else 'rw'}", "vd0 lba=0 bytes=512", "DUNIT-MODERN-BLK"]
    forbidden = ["[PANIC]", "[USER-FAULT]", "[VIRTIO-BLK] init failed", "DMA quarantined"]
    if not legacy:
        required += ["[VIRTIO-BLK] modern PCI_CFG transport; VERSION_1; split queue entries=1024", "; cache=no negotiated writeback" if readonly else "; cache=write-through+flush"]
    else:
        forbidden += ["modern PCI_CFG transport"]
    if fault_command is not None:
        off = fault_command & ~4
        actions += [{"execute": "stop"}, hmp("o/w 0xcf8 0x80002804"), hmp("i/h 0xcfc", f"0x{fault_command:04x}"), hmp(f"o/h 0xcfc 0x{off:04x}"), hmp("i/h 0xcfc", f"0x{off:04x}"), {"execute":"cont"}]
        actions += cmd("blkwrite vd0 77", "blkwrite: I/O error")
        actions += cmd("blkread vd0 77", "blkread: I/O error")
        actions += [{"execute":"stop"}, hmp("o/w 0xcf8 0x80002800"), hmp("i/w 0xcfc", f"0x{pci_id:08x}"), hmp("o/w 0xcf8 0x80002804"), hmp("i/h 0xcfc", "portw[0x0cfc]"), {"execute":"cont"}]
        required += ["[VIRTIO-BLK] disk offline; reset complete; DMA released", "blkwrite: I/O error", "blkread: I/O error"]
        forbidden += ["vd0 lba=77 written=512"]
    elif readonly:
        actions += cmd("blkwrite vd0 77", "blkwrite: I/O error")
        actions += cmd("blkread vd0 77", "TARGET-ORIGINAL")
        required += ["blkwrite: I/O error", "TARGET-ORIGINAL"]
        forbidden += ["disk offline", "vd0 lba=77 written=512"]
    else:
        actions += cmd("blkwrite vd0 77", "vd0 lba=77 written=512")
        actions += cmd("blkread vd0 77", "DUNIT-BLOCK-STOR")
        actions += cmd(f"blkread vd0 {SECTORS}", "blkread: lba out of range")
        required += ["vd0 lba=77 written=512", "vd0 lba=77 bytes=512", "DUNIT-BLOCK-STOR", "blkread: lba out of range"]
        forbidden += ["disk offline"]
        expected[LBA*SECTOR:(LBA+1)*SECTOR] = written_sector()
    markers = work / "markers.json"
    markers.write_text(json.dumps({"description": lane, "run": {"actions": actions}, "required": [marker(m) for m in required], "forbidden": forbidden}, indent=2))
    mode = "disable-modern=on,disable-legacy=off" if legacy else "disable-modern=off,disable-legacy=on"
    qemu = [sys.executable, "-B", str(root / "tools/qemu_test.py"), "--iso", str(iso), "--markers-file", str(markers), "--accel", "tcg", "--cpus", "4", "--qmp-transport", "stdio", "--workdir", str(work / "guest"), "--boot-timeout", "120", "--timeout", "200", "--post-boot-delay", "1", "--json",
            "--qemu-arg=-drive", f"--qemu-arg=if=none,id=modernblk,file={disk},format=raw,readonly={'on' if readonly else 'off'}",
            "--qemu-arg=-device", f"--qemu-arg=virtio-blk-pci,drive=modernblk,{mode},addr=05.0"]
    if uefi:
        qemu.append("--uefi")
    with (work / "result.json").open("w") as stdout, (work / "harness.log").open("w") as stderr:
        completed = subprocess.run(qemu, cwd=root, stdout=stdout, stderr=stderr, check=False)
    result = json.loads((work / "result.json").read_text())
    actual = disk.read_bytes()
    assert completed.returncode == 0 and result["ok"], (lane, result.get("reason"), result.get("missing_markers"), result.get("forbidden_hits"))
    assert actual == expected, f"{lane}: disk bytes differ from independent expected whole-image oracle"
    writes = []
    reads = []
    statuses = []
    for line in (work / "guest/qemu-stderr.log").read_text().splitlines():
        match = re.search(r"virtio_blk_handle_(read|write).*sector (\d+) nsectors (\d+)", line)
        if match:
            (reads if match[1] == "read" else writes).append([int(match[2]), int(match[3])])
        status = re.search(r"virtio_blk_req_complete.*status (\d+)", line)
        if status:
            statuses.append(int(status[1]))
    assert reads == ([[0,1]] if fault_command is not None else [[0,1],[77,1]]), (lane, reads)
    assert statuses == [0] * (len(reads) + len(writes)), (lane, "actual QEMU request completion", statuses)
    assert writes == ([] if readonly or fault_command is not None else [[77,1]]), (lane, writes)
    cfg = [int(x,16) for x in re.findall(r"portw\[0x0cfc\] = (0x[0-9a-fA-F]+)", (work / "harness.log").read_text())]
    assert cfg and cfg[0] & 4, (lane, "device must own bus mastering during live I/O", cfg)
    if not legacy:
        assert cfg[0] & 0x400, (lane, "INTx must be masked", cfg)
    if fault_command is not None:
        assert len(cfg) >= 4 and cfg[-1] & 4 == 0, (lane, "external post-reset BME not clear", cfg)
        assert [77,1] not in reads, (lane, "offline request reached actual device")
    proof = {"lane": lane, "ok": True, "disk_before_sha256": before, "disk_after_sha256": hashlib.sha256(actual).hexdigest(), "whole_image_exact": True, "pci_command": [f"0x{x:04x}" for x in cfg], "device_reads": reads, "device_writes": writes, "device_completion_status": statuses, "serial_sha256": hashlib.sha256((work / "guest/qemu-serial.full.log").read_bytes()).hexdigest()}
    (work / "proof.json").write_text(json.dumps(proof, indent=2))
    print(json.dumps(proof), flush=True)
    return proof, cfg[0]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--iso", type=Path, required=True)
    parser.add_argument("--workdir", type=Path, required=True)
    args = parser.parse_args()
    root = Path(__file__).resolve().parent.parent
    out = args.workdir.resolve()
    out.mkdir(parents=True, exist_ok=False)
    iso = args.iso.resolve(strict=True)
    results = []
    p, command = run(root, iso, out, "modern-bios")
    results.append(p)
    for lane, kwargs in [("modern-uefi", {"uefi":True}), ("modern-readonly-uefi", {"uefi":True,"readonly":True}), ("legacy-bios", {"legacy":True}), ("modern-master-lost-bios", {"fault_command":command})]:
        p, _ = run(root, iso, out, lane, **kwargs)
        results.append(p)
    (out / "proof.json").write_text(json.dumps({"iso_sha256": hashlib.sha256(iso.read_bytes()).hexdigest(), "lanes": results}, indent=2))


if __name__ == "__main__":
    main()

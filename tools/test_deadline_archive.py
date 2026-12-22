#!/usr/bin/env python3
"""The retained deadline matrix and malformed evidence rejected at both entry points."""

from copy import deepcopy
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from check_deadline_archive import audit, CPU_FIELDS
from deadline_bench import DEADLINE_STDOUT, EXIT, load_json, verify

ROOT = Path(__file__).resolve().parents[1]
PATH = ROOT / "docs/performance/op2-kvm-2026-12-07.json"
ARCHIVE = load_json(PATH.read_text(encoding="utf-8"))
LANE = "bios-hpet-4cpu"


def serial_for(case):
    boot = ["[SMP] apic_mode=" + case["apic_mode"]]
    boot += ["[SMP] " + " ".join(f"{field}={cpu[field]}" for field in CPU_FIELDS)
             for cpu in case["boot_cpu_rows"]]
    records = [DEADLINE_STDOUT + json.dumps(row) for row in case["trials"]]
    records += [DEADLINE_STDOUT + "all waits delivered and workers joined"]
    return "\n".join(boot + records + [EXIT, "[PROCESS-RUN] VFS handles clean", ""])


class ArchiveTest(unittest.TestCase):
    def test_command_replays_real_retained_reference(self):
        command = [sys.executable, str(ROOT / "tools/check_deadline_archive.py"), str(PATH)]
        result = json.loads(subprocess.check_output(command, cwd=ROOT, text=True))
        self.assertIn("no VM run", result["scope"])
        self.assertEqual(len(result["lanes"]), 8)
        self.assertEqual(result["waits_delivered"], 1544)
        case = result["lanes"]["bios-hpet-1cpu"]
        self.assertEqual(case["waits_delivered"], 193)
        self.assertEqual(case["scenes"]["quiet"], {"samples": 80, "p95_ns": 7256560, "max_ns": 7324900})

    def test_command_rejects_duplicate_json_key_with_nonzero_exit(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "duplicate.json"
            path.write_text('{"cases": {}, "cases": {}}', encoding="utf-8")
            proc = subprocess.run([sys.executable, str(ROOT / "tools/check_deadline_archive.py"), str(path)],
                                  capture_output=True, text=True)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("duplicate key", proc.stderr)
        self.assertEqual(proc.stdout, "")

    def test_rejects_incomplete_duplicated_or_crossed_lanes(self):
        for mutate in (
                lambda archive: archive["cases"].pop(LANE),
                lambda archive: archive["cases"].update(typo=archive["cases"][LANE]),
                lambda archive: archive["cases"][LANE].update(firmware="UEFI"),
                lambda archive: archive["cases"][LANE].update(apic_mode="x2apic-msr"),
                lambda archive: archive["cases"][LANE]["topology"].update(dispatch_cpus=1),
                lambda archive: archive["cases"][LANE]["clock"].update(guest_source="pit"),
                lambda archive: archive["cases"][LANE]["boot_cpu_rows"][1].update(apic=0),
                lambda archive: archive["cases"][LANE]["boot_cpu_rows"][1].update(work=0)):
            case = deepcopy(ARCHIVE)
            mutate(case)
            with self.assertRaises(ValueError):
                audit(case)

    def test_rejects_mislabeled_images_accelerators_and_totals(self):
        for mutate in (
                lambda archive: archive["qemu"].update(machine="q35,accel=tcg"),
                lambda archive: archive["smoke_image"].update(profile="minimal"),
                lambda archive: archive["smoke_image"].update(iso_sha256="unknown"),
                lambda archive: archive["cases"][LANE].update(missed_wakes=1),
                lambda archive: archive["cases"][LANE].update(early_wakes=True),
                lambda archive: archive["cases"][LANE].update(waits_delivered=194),
                lambda archive: archive.update(idle_delay_ms=1000)):
            case = deepcopy(ARCHIVE)
            mutate(case)
            with self.assertRaises(ValueError):
                audit(case)

    def test_runtime_and_archive_reject_the_same_invalid_trials(self):
        for mutate in (
                lambda rows: rows.pop(),
                lambda rows: rows.__setitem__(1, rows[2]),
                lambda rows: rows[0].update(trial=False),
                lambda rows: rows[0].update(span_ns=1),
                lambda rows: rows[0]["worker_chunks"].__setitem__(1, -3),
                lambda rows: rows[0]["lapic"].__setitem__(2, -1),
                lambda rows: rows[0]["lapic"].__setitem__(2, 2),
                lambda rows: rows[0]["overshoot_ns"].__setitem__(0, 0.5),
                lambda rows: rows[0]["overshoot_ns"].__setitem__(0, 500_000_000),
                lambda rows: rows[1].update(pit=True),
                lambda rows: rows[-1]["worker_chunks"].__setitem__(1, 0)):
            archive = deepcopy(ARCHIVE)
            case = archive["cases"][LANE]
            mutate(case["trials"])
            with self.assertRaises(ValueError):
                audit(archive)
            metadata = {"guest": case["topology"], "clock": case["clock"]}
            with self.assertRaises(ValueError):
                verify(serial_for(case), metadata, "hpet", 4)

    def test_runtime_checks_complete_serial_and_cleanup(self):
        case = ARCHIVE["cases"][LANE]
        serial = serial_for(case)
        metadata = {"guest": case["topology"], "clock": case["clock"]}
        self.assertEqual(verify(serial, metadata, "hpet", 4)["trials"], case["trials"])
        for malformed in (
                serial.replace(EXIT, EXIT + "\n" + EXIT),
                serial.replace(EXIT, "[EXEC] /app/waitset_test returned code=1"),
                serial.replace("[PROCESS-RUN] VFS handles clean", "[PROCESS-RUN] VFS handles leaked"),
                serial + DEADLINE_STDOUT + "{}\n",
                serial.replace(EXIT, DEADLINE_STDOUT + "{\"trial\":\n" + EXIT)):
            with self.assertRaises(ValueError):
                verify(malformed, metadata, "hpet", 4)

    def test_existing_masked_policy_accepts_only_lapic_progress(self):
        # Synthetic routing control: this test does not claim a masked boot.
        case = deepcopy(ARCHIVE["cases"][LANE])
        case["apic_mode"] = "x2apic-msr"
        for row in case["trials"]:
            row["lapic"][0], row["pit"] = row["pit"], 0
        metadata = {"guest": case["topology"], "clock": case["clock"]}
        self.assertTrue(verify(serial_for(case), metadata, "hpet", 4, "x2apic", True)["pit_irq0_masked"])
        case["trials"][2]["lapic"][0] = 0
        with self.assertRaisesRegex(ValueError, "missing BSP LAPIC fallback"):
            verify(serial_for(case), metadata, "hpet", 4, "x2apic", True)


if __name__ == "__main__":
    unittest.main()

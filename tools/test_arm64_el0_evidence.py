"""Fail-closed host coverage for the opt-in ARM EL0 evidence orchestrator."""
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
import zipfile

from arm64_el0_evidence import (ROOT, FIXTURES, boot_command, marker_spec,
                                verify_result, verify_config, check_private_symbols,
                                verify_root_archive, ROOT_FILE, ROOT_PAYLOAD, ARCHIVE_EXACT,
                                PRIVATE_QUEUE_EXACT, STATIC_SELECTED, STATIC_QUEUE_EXACT, FSCK_SELECTED, run, zip_evidence)
from pack_initrd import pack


class ArmEl0Evidence(unittest.TestCase):
    def test_exact_nine_external_fixtures_and_gic_contract(self):
        self.assertEqual([x.slot for x in FIXTURES], ["probe", "fault", "timeout", "stack", "clock", "read", "write", "file_meta", "vm_fault"])
        for fixture in FIXTURES:
            self.assertTrue(fixture.manifest(ROOT).is_file())
        image = ROOT / "build/private.img"
        for gic in (2, 3):
            for enabled in (False, True):
                spec = marker_spec(ROOT, enabled, gic)
                self.assertIn(f"[Green Tea] ARM IRQ armed: GICv{gic}", spec["required"])
                self.assertIn("[Green Tea] no ARM archive; bootstrap only", spec["forbidden"])
                self.assertTrue(set(ARCHIVE_EXACT) <= set(spec["required"]))
                self.assertIn("[ARM-EL0-FAIL]", spec["forbidden"])
                if enabled:
                    self.assertIn("[Green Tea] ARM EL0 defined AbiQuery remains unsupported: ENOSYS", spec["required"])
                    self.assertTrue(any("Exit(44)" in marker for marker in spec["required"]))
                    self.assertTrue(any("Exit(45)" in marker for marker in spec["required"]))
                    self.assertIn("[Green Tea] ARM EL0 shared VFS Read: open descriptor and backing handle reclaimed", spec["required"])
                    self.assertIn(PRIVATE_QUEUE_EXACT, spec["required"])
                    self.assertTrue(any("Exit(46)" in marker for marker in spec["required"]))
                    self.assertTrue(any("Exit(47)" in marker for marker in spec["required"]))
                    self.assertTrue(any("ARM EL0 borrowed pin:" in marker for marker in spec["required"]))
                    self.assertIn("[Green Tea] ARM EL0 shared Write: private handles closed; mounted root unchanged", spec["required"])
                else:
                    self.assertIn("[Green Tea] ARM EL0", spec["forbidden"])
                    self.assertFalse(any(any(exit_marker in marker for exit_marker in ("Exit(44)", "Exit(45)", "Exit(46)")) for marker in spec["required"]))
                    self.assertNotIn(PRIVATE_QUEUE_EXACT, spec["required"])
                command = boot_command(ROOT, image, ROOT / "build/work", ROOT / "build/markers.json", gic)
                self.assertEqual(command[command.index("--disk")+1], str(image))
                self.assertNotIn("--iso", command)
                self.assertEqual(command[command.index("--arch")+1], "aarch64")
                self.assertIn("--uefi", command)
                self.assertIn(f"--qemu-arg=gic-version={gic}", command)

    def test_config_rejects_relabelled_reordered_or_missing_modules(self):
        module_lines = [f"    module_path: boot():/boot/{x.slot}.elf\n    module_cmdline: {x.label}\n" for x in FIXTURES]
        archive = "    module_path: boot():/boot/root-archive.bin\n    module_cmdline: dunit-root-archive\n"
        cfg = ("timeout: 0\n/Green Tea EL0 private fixture\n    protocol: limine\n"
               "    path: boot():/boot/kernel.elf\n" + "".join(module_lines[:6]) + archive + "".join(module_lines[6:])).encode()
        verify_config(cfg)
        for bad in (cfg.replace(b"dunit-el0-fault", b"dunit-el0-probe"),
                    cfg.replace(b"boot/clock.elf", b"boot/timeout.elf"),
                    cfg + b"    module_cmdline: extra\n", cfg.split(b"    module_path: boot():/boot/clock.elf")[0],
                    cfg.replace(b"root-archive.bin", b"root-fake.bin"),
                    cfg.replace((archive + module_lines[6]).encode(), (module_lines[6] + archive).encode()),
                    cfg.replace(module_lines[-1].encode(), b""),
                    cfg.replace(b"kernel.elf", b"foreign.elf")):
            with self.assertRaises(RuntimeError):
                verify_config(bad)

    def test_static_selector_config_and_exact_capture(self):
        modules = [f"    module_path: boot():/boot/{x.slot}.elf\n    module_cmdline: {x.label}\n" for x in STATIC_SELECTED]
        arc = "    module_path: boot():/boot/root-archive.bin\n    module_cmdline: dunit-root-archive\n"
        selector = "    module_path: boot():/boot/static-app-selector.txt\n    module_cmdline: dunit-private-static-app\n"
        config = ("timeout: 0\n/Green Tea EL0 private fixture\n    protocol: limine\n    path: boot():/boot/kernel.elf\n" + "".join(modules[:4]) + arc + modules[4] + selector + "".join(modules[5:])).encode()
        verify_config(config, STATIC_SELECTED, static_app=True)
        for bad in (config.replace(selector.encode(), b""), config.replace(b"dunit-private-static-app", b"dunit-el0-probe"), config + selector.encode()):
            with self.assertRaises(RuntimeError):
                verify_config(bad, STATIC_SELECTED, static_app=True)
        image = ROOT / "build/static.img"
        report = {"ok": True, "booted": True, "iso": str(image), "markers_checked": True,
                  "exit_code": 0, "missing_markers": [], "forbidden_hits": [], "commands": []}
        exact = ("[Green Tea] DUNITRD1 archive validated; files=5", "[Green Tea] AArch64 archive ELF map/copy/permissions/destroy: images=4")
        capture = "[ARM-APP-CAPTURE] stdout bytes=3 hex=616263"
        empty = "[ARM-APP-CAPTURE] stderr bytes=0 hex="
        spec = {"required": list(exact) + [STATIC_QUEUE_EXACT, capture, empty], "forbidden": []}
        serial = "\n".join(spec["required"])
        verify_result(report, image, serial, spec, archive_exact=exact, queue_exact=STATIC_QUEUE_EXACT)
        for bad in (serial.replace(capture, capture + "00"), serial + "\n" + capture, serial.replace(empty, empty + "ab")):
            with self.assertRaises(RuntimeError):
                verify_result(report, image, bad, spec, archive_exact=exact, queue_exact=STATIC_QUEUE_EXACT)
        switch_prefix = "[Green Tea] ARM two-root native switches: yields=2/2 timer IRQs="
        witness = switch_prefix + "5/4 post-yield=5/4 register-witness=5/4 handoffs=14 returns=8/7; GPR/SIMD/TLS/RAM Exit(51/52), PMM reclaimed; no scheduler"
        switch_spec = {**spec, "required": spec["required"] + [switch_prefix]}
        verify_result(report, image, serial + "\n" + witness, switch_spec, archive_exact=exact, queue_exact=STATIC_QUEUE_EXACT)
        for bad in (witness.replace("register-witness=5/4", "register-witness=5/0"), witness.replace("timer IRQs=5/4", "timer IRQs=0/4"), witness + "\n" + witness):
            with self.assertRaises(RuntimeError):
                verify_result(report, image, serial + "\n" + bad, switch_spec, archive_exact=exact, queue_exact=STATIC_QUEUE_EXACT)
        fs_modules = [f"    module_path: boot():/boot/{x.slot}.elf\n    module_cmdline: {x.label}\n" for x in FSCK_SELECTED]
        volume = "    module_path: boot():/boot/fsck-volume.bin\n    module_cmdline: dunit-private-fsck-volume\n"
        fs_config = ("timeout: 0\n/Green Tea EL0 private fixture\n    protocol: limine\n    path: boot():/boot/kernel.elf\n" + "".join(fs_modules) + arc + selector + volume).encode()
        verify_config(fs_config, FSCK_SELECTED, static_app=True, fsck_volume=True)
        for bad in (fs_config.replace(volume.encode(), b""), fs_config.replace(b"dunit-private-fsck-volume", b"dunit-root-archive"), fs_config + volume.encode()):
            with self.assertRaises(RuntimeError):
                verify_config(bad, FSCK_SELECTED, static_app=True, fsck_volume=True)

    def test_sleep_requires_three_distinct_non_early_real_deadlines(self):
        image = ROOT / "build/sleep.img"
        report = {"ok": True, "booted": True, "iso": str(image), "markers_checked": True,
                  "exit_code": 0, "missing_markers": [], "forbidden_hits": [], "commands": []}
        exact = ("[Green Tea] DUNITRD1 archive validated; files=5", "[Green Tea] AArch64 archive ELF map/copy/permissions/destroy: images=4")
        prefix = "[Green Tea] ARM native blocked deadlines: Sleep blocks=2/1 wakes=2/1, other entries while A/B blocked="
        summary = prefix + "19/0, real GIC IRQs=15 quantum=13 idle=2 wake-during-peer=1, returns=7/23; guest monotonic elapsed and RAM, Exit(53/54), stale generations rejected, PMM reclaimed; no scheduler"
        wakes = ["[Green Tea] ARM real deadline wake: slot=0 generation=3 deadline=100 observed=101",
                 "[Green Tea] ARM real deadline wake: slot=1 generation=28 deadline=200 observed=201",
                 "[Green Tea] ARM real deadline wake: slot=0 generation=20 deadline=300 observed=301"]
        spec = {"required": list(exact) + [STATIC_QUEUE_EXACT, prefix], "forbidden": []}
        serial = "\n".join(list(exact) + [STATIC_QUEUE_EXACT, summary] + wakes)
        verify_result(report, image, serial, spec, archive_exact=exact, queue_exact=STATIC_QUEUE_EXACT)
        for bad in (serial.replace("observed=301", "observed=299"), serial.replace("generation=20", "generation=3"), serial.replace("wake-during-peer=1", "wake-during-peer=0"), serial.replace(wakes[-1], "")):
            with self.assertRaises(RuntimeError):
                verify_result(report, image, bad, spec, archive_exact=exact, queue_exact=STATIC_QUEUE_EXACT)

    def test_exact_real_root_archive_rejects_replaced_extra_or_malformed_data(self):
        archive = pack([(ROOT_FILE, ROOT_PAYLOAD)])
        verify_root_archive(archive)
        for bad in (archive[:-1], archive + b"\0", pack([(ROOT_FILE, bytes(64))]),
                    pack([("/assets/incorrect.bin", ROOT_PAYLOAD)]),
                    pack([(ROOT_FILE, ROOT_PAYLOAD), ("/app/unexpected", b"ELF")])):
            with self.assertRaises((ValueError, RuntimeError)):
                verify_root_archive(bad)

    def test_fail_closed_on_unverified_result_and_late_private_execution(self):
        image = ROOT / "build/private.img"
        report = {"ok": True, "booted": True, "iso": str(image), "markers_checked": True,
                  "exit_code": 0, "missing_markers": [], "forbidden_hits": [], "commands": []}
        spec = marker_spec(ROOT, False, 2)
        serial = "\n".join(spec["required"])
        verify_result(report, image, serial, spec)
        for key, value in (("ok", False), ("booted", False), ("iso", str(image.with_suffix(".wrong"))),
                           ("markers_checked", False), ("exit_code", False), ("exit_code", 1),
                           ("missing_markers", ["missing"]), ("forbidden_hits", ["bad"]), ("commands", ["cmd"])):
            with self.subTest(key=key), self.assertRaises(RuntimeError):
                verify_result({**report, key: value}, image, serial, spec)
        with self.assertRaises(RuntimeError):
            verify_result(report, image, serial + "\n[Green Tea] ARM EL0 Exit(42)", spec)
        with self.assertRaises(RuntimeError):
            verify_result(report, image, "\n".join(spec["required"][:-1]), spec)
        for original in ARCHIVE_EXACT:
            with self.assertRaises(RuntimeError):
                verify_result(report, image, serial.replace(original, original + "0"), spec)

    def test_exact_private_nine_job_queue_once_and_default_none(self):
        image = ROOT / "build/private.img"
        report = {"ok": True, "booted": True, "iso": str(image), "markers_checked": True,
                  "exit_code": 0, "missing_markers": [], "forbidden_hits": [], "commands": []}
        spec = marker_spec(ROOT, True, 3)
        transcript = "\n".join(spec["required"])
        verify_result(report, image, transcript, spec)
        for bad in (transcript.replace(PRIVATE_QUEUE_EXACT, PRIVATE_QUEUE_EXACT.replace("9 external", "8 external")),
                    transcript.replace(PRIVATE_QUEUE_EXACT, PRIVATE_QUEUE_EXACT.replace("9 external", "10 external")),
                    transcript.replace(PRIVATE_QUEUE_EXACT, PRIVATE_QUEUE_EXACT + " extra"),
                    transcript + "\n" + PRIVATE_QUEUE_EXACT):
            with self.assertRaises(RuntimeError):
                verify_result(report, image, bad, spec)
        default = marker_spec(ROOT, False, 3)
        late_execution = "\n".join(default["required"]) + "\n" + PRIVATE_QUEUE_EXACT
        with self.assertRaises(RuntimeError):
            verify_result(report, image, late_execution, default)

    def test_private_entry_and_continuation_feature_must_match(self):
        path = ROOT / "build/kernel.elf"
        with patch("arm64_el0_evidence.subprocess.check_output", return_value="ffffffff80000000 T green_tea_arm_enter_el0\nffffffff80001000 B GREEN_TEA_ARM_ACTIVE\n"):
            self.assertEqual(len(check_private_symbols(path, True)), 2)
            with self.assertRaises(RuntimeError):
                check_private_symbols(path, False)
        with patch("arm64_el0_evidence.subprocess.check_output", return_value="ffffffff80000000 T _start\n"):
            self.assertEqual(check_private_symbols(path, False), [])
            with self.assertRaises(RuntimeError):
                check_private_symbols(path, True)

    def test_new_build_directory_only_and_evidence_zip(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            with self.assertRaises(ValueError):
                run(root, root / "elsewhere")
            old = root / "build/existing"
            old.mkdir(parents=True)
            (old / "sentinel").write_text("preserve")
            with self.assertRaises(FileExistsError):
                run(root, old)
            self.assertEqual((old / "sentinel").read_text(), "preserve")
            ev = root / "evidence"
            ev.mkdir()
            (ev / "provenance.json").write_text("{}")
            (ev / "private-gicv2").mkdir()
            (ev / "private-gicv2/result.json").write_text("{}")
            output = root / "archive.zip"
            zip_evidence(ev, output)
            with zipfile.ZipFile(output) as archive:
                self.assertEqual(set(archive.namelist()), {"provenance.json", "private-gicv2/result.json"})


if __name__ == "__main__":
    unittest.main()

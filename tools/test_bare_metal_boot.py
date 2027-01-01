import unittest

from check_bare_metal_boot import check_capture


def capture(firmware="UEFI", edition="minimal", utility=True):
    lines = [
        "\x1b[2J\x1b[001;001H[BOOT] START",
        "[BOOT] hhdm OK",
        "[BOOT] memmap START",
        "[BOOT] memmap OK",
        f"[BOOT] firmware={firmware}",
        "[BOOT] framebuffer OK",
        "[BOOT] initrd payload OK",
        "[BOOT] kernel handoff START",
        "[KERNEL] START",
        "[KERNEL] START",
        "[ OK ] Bootloader handoff complete",
        "[KERNEL] OK",
    ]
    if edition == "minimal":
        lines += ["[BOOT] Starting terminal mode", "root@dunit:~# [TERM-007] Starting main loop"]
        if utility:
            lines += ["[EXEC] /app/dufetch returned code=0", "[PROCESS-RUN] VFS handles clean"]
    else:
        lines += [
            "[GUI] launching /app/init (userspace service manager)",
            "[STDOUT] gui_server: shell font loaded (TTF)",
            "[STDOUT] [WELCOME-INSTALLER] private worker ready",
            "[STDOUT] [WELCOME] Live DWM client started",
            "[STDOUT] [WELCOME] native SDK window presented; direct installer denied",
            "[STDOUT] gui_server: desktop ready",
        ]
    return "\r\n".join(lines) + "\r\n"


class BareMetalBootTests(unittest.TestCase):
    def test_both_releases_in_both_firmware_modes(self):
        for firmware in ("BIOS", "UEFI"):
            for edition in ("minimal", "dwm"):
                with self.subTest(firmware=firmware, edition=edition):
                    result = check_capture(capture(firmware, edition), firmware.lower(), edition)
                    self.assertTrue(result["ok"])
                    self.assertTrue(result["serial_ready"])
                    self.assertEqual(result["display_output"], "operator verification required")
                    self.assertEqual(result["physical_input"], "operator verification required")

    def test_wrong_or_unknown_firmware_fails(self):
        for firmware in ("BIOS", "unknown", "UEFI-extra"):
            with self.subTest(firmware=firmware):
                result = check_capture(capture(firmware), "uefi", "minimal")
                self.assertFalse(result["ok"])
                self.assertEqual(result["firmware_records"], [firmware])
                self.assertIn("[BOOT] firmware=UEFI", result["missing_markers"])

    def test_concatenated_boots_cannot_supply_each_others_markers(self):
        result = check_capture(capture(utility=False) + capture(), "uefi", "minimal")
        self.assertFalse(result["ok"])
        self.assertIn("expected one boot start, found 2", result["errors"])

    def test_late_panic_and_fault_fail_even_after_readiness(self):
        for marker in ("[PANIC]", "[USER-FAULT]", "gui_server: FAIL"):
            with self.subTest(marker=marker):
                result = check_capture(capture(edition="dwm") + f"{marker} detail\r\n", "uefi", "dwm")
                self.assertTrue(result["serial_ready"])
                self.assertFalse(result["ok"])
                self.assertIn(marker, result["forbidden_markers"])

    def test_incomplete_boot_and_wrong_edition_fail(self):
        missing_initrd = capture().replace("[BOOT] initrd payload OK", "[BOOT] initrd payload unavailable")
        result = check_capture(missing_initrd, "uefi", "minimal")
        self.assertIn("[BOOT] initrd payload OK", result["missing_markers"])
        self.assertIn("[BOOT] initrd payload unavailable", result["forbidden_markers"])
        result = check_capture(capture(edition="dwm"), "uefi", "minimal")
        self.assertFalse(result["ok"])
        self.assertIn("gui_server: desktop ready", result["forbidden_markers"])

    def test_minimal_readiness_is_separate_from_dufetch_evidence(self):
        for log in (capture(utility=False), capture().replace("code=0", "code=01")):
            with self.subTest(log=log):
                result = check_capture(log, "uefi", "minimal")
                self.assertTrue(result["serial_ready"])
                self.assertFalse(result["dufetch_and_vfs_cleanup_observed"])
                self.assertFalse(result["ok"])

    def test_utility_must_finish_after_terminal_readiness(self):
        log = ("[EXEC] /app/dufetch returned code=0\n[PROCESS-RUN] VFS handles clean\n"
               + capture(utility=False))
        result = check_capture(log, "uefi", "minimal")
        self.assertTrue(result["serial_ready"])
        self.assertFalse(result["ok"])
        self.assertTrue(result["errors"])

    def test_readiness_markers_before_handoff_do_not_count(self):
        log = ("[STDOUT] gui_server: desktop ready\n"
               + capture(edition="dwm").replace("[STDOUT] gui_server: desktop ready", ""))
        result = check_capture(log, "uefi", "dwm")
        self.assertFalse(result["serial_ready"])
        self.assertIn("boot and readiness markers are out of order", result["errors"])


    def test_dwm_welcome_markers_required_after_handoff(self):
        complete = capture(edition="dwm")
        for marker in ("[WELCOME-INSTALLER] private worker ready",
                       "[WELCOME] Live DWM client started",
                       "[WELCOME] native SDK window presented; direct installer denied"):
            with self.subTest(marker=marker):
                record = "[STDOUT] " + marker + "\r\n"
                self.assertIn(record, complete)
                omitted = complete.replace(record, "")
                missing = check_capture(omitted, "uefi", "dwm")
                self.assertFalse(missing["serial_ready"])
                self.assertIn(marker, missing["missing_markers"])
                early = check_capture(record + omitted, "uefi", "dwm")
                self.assertFalse(early["serial_ready"])
                self.assertNotIn(marker, early["missing_markers"])
                self.assertIn("boot and readiness markers are out of order", early["errors"])

    def test_dwm_worker_and_desktop_markers_may_interleave(self):
        base = capture(edition="dwm")
        marker_records = ["[STDOUT] [WELCOME-INSTALLER] private worker ready",
            "[STDOUT] [WELCOME] Live DWM client started",
            "[STDOUT] [WELCOME] native SDK window presented; direct installer denied",
            "[STDOUT] gui_server: desktop ready"]
        for record in marker_records:
            self.assertIn(record + "\r\n", base)
            base = base.replace(record + "\r\n", "")
        for order in ([0,1,2,3], [1,0,3,2], [1,3,2,0]):
            with self.subTest(order=order):
                log = base + "".join(marker_records[i] + "\r\n" for i in order)
                result = check_capture(log, "uefi", "dwm")
                self.assertTrue(result["ok"])
                self.assertTrue(result["serial_ready"])


if __name__ == "__main__":
    unittest.main()

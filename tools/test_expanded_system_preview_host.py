#!/usr/bin/env python3
"""Exercise expanded-preview lane selection without invoking a disk tool or VM."""

import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import test_expanded_system_preview as preview


class ExpandedPreviewLanes(unittest.TestCase):
    def simulate(self, lane=None, *, bad_gpt=False):
        state = {"esp": b"stock", "data": b"empty", "gpt": "initial"}
        calls = []

        def install(image, flags):
            self.assertEqual(preview.EXACT_FLAGS, flags)
            return preview.EXPECTED_PARTS

        def rescue(image, part, private):
            self.assertEqual(part, preview.EXPECTED_PARTS[1])
            (private / "rescue-initrd.img").write_bytes(b"rescue")

        def digest(image, part):
            by_part = {1: state["esp"], 2: b"system", 3: state["data"]}
            return next(by_part[i] for i, span in preview.EXPECTED_PARTS.items() if span == part)

        def scene(log, image, accel, actual_lane, **kwargs):
            calls.append((log.name, image, accel, actual_lane, kwargs))
            if kwargs["mode"] == "stock":
                state["data"] = b"provisioned"
                if bad_gpt:
                    state["gpt"] = "modified"
            else:
                self.assertEqual(state["esp"], b"recovery")

        with tempfile.TemporaryDirectory() as work:
            folder = Path(work) / "evidence"
            with patch.multiple(
                preview, install_new=install, validate_installed_ranges=lambda *a, **k: None,
                require_system_version=lambda *a: None,
                load_installed_system=lambda *a: SimpleNamespace(
                    rescue_archive=b"rescue", system_files={}, system_directories=(), executables=(),
                ),
                require_rescue_inventory=rescue, fixture_witness=lambda files: files,
                format_dunitfs=lambda *a, **k: None, require_late_witness=lambda *a: 366370,
                digest=digest, gpt_digest=lambda image: state["gpt"],
                unchanged=lambda *a: None, boot=scene,
                select_actual_rescue_entry=lambda *a: state.update(esp=b"recovery"),
            ):
                if bad_gpt:
                    with self.assertRaisesRegex(RuntimeError, "Data-only Terminal provisioning"):
                        preview.verify(folder, lane)
                    self.assertFalse((folder / "summary.json").exists())
                    return calls, None
                if lane is None:
                    preview.verify(folder)
                else:
                    # An isolated provenance observer may wrap the same boot contract.
                    preview.verify(folder, lane, scene_runner=scene)
            return calls, json.loads((folder / "summary.json").read_text())

    def test_default_bios_and_explicit_uefi_keep_both_original_actions(self):
        for lane, expected in ((None, preview.BIOSTCG), (preview.UEFITCG, preview.UEFITCG),
                               (preview.UEFI_VIRTIO_TCG, preview.UEFI_VIRTIO_TCG)):
            with self.subTest(lane=expected):
                calls, summary = self.simulate(lane)
                self.assertEqual(len(calls), 2)
                self.assertEqual(calls, [
                    ("terminal", calls[0][1], "tcg", expected, {
                        "mode": "stock", "provisioning": "provisioning complete", "v3_asset": True,
                    }),
                    ("explicit-recovery", calls[0][1], "tcg", expected, {
                        "mode": "rescue", "reason": "explicit-recovery",
                    }),
                ])
                self.assertEqual(summary["lane"], expected)
                self.assertEqual(summary["system_fs_version"], 3)
                self.assertEqual(summary["data_fs_version"], 2)

    def test_uefi_cannot_report_success_or_start_recovery_on_gpt_change(self):
        calls, summary = self.simulate(preview.UEFITCG, bad_gpt=True)
        self.assertEqual([call[0] for call in calls], ["terminal"])
        self.assertIsNone(summary)

    def test_unsupported_lane_is_rejected_before_output(self):
        with tempfile.TemporaryDirectory() as work:
            folder = Path(work) / "never-created"
            with self.assertRaisesRegex(ValueError, "unsupported expanded-preview lane"):
                preview.verify(folder, "bios-virtio")
            self.assertFalse(folder.exists())


if __name__ == "__main__":
    unittest.main()

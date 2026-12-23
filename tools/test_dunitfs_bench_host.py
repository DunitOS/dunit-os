#!/usr/bin/env python3
"""Check OP8 timing samples and scratch-disk QMP accounting without booting QEMU."""

from contextlib import redirect_stderr, redirect_stdout
from copy import deepcopy
from io import StringIO
import json
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, call, patch

import dunitfs_bench as bench
import qemu_test as qemu


def block_snapshot(device, **counters):
    return {
        "device": device, "node-name": f"{device}-raw", "qdev": f"{device}-frontend",
        "stats": dict.fromkeys(bench.BLOCK_STATS_FIELDS, 0) | counters,
        # A backing layer may count the very same operations. Do not sum it.
        "parent": {"stats": {"wr_operations": 100, "flush_total_time_ns": 1_000_000}},
    }


def block_report(device, **after):
    return {
        "before_commands": [block_snapshot(device, rd_operations=3, rd_bytes=1536),
                            block_snapshot("unrelated-disk")],
        "after_commands": [block_snapshot("unrelated-disk", wr_operations=999),
                           block_snapshot(device, rd_operations=9, rd_bytes=4608, **after)],
    }


def sequential_serial(mode, counts):
    return "\n".join(
        f"[DUNITFS-BENCH] mode={mode} chunk={chunk} trial={trial} bytes={bench.FILE_BYTES} "
        f"calls={bench.FILE_BYTES // chunk} ns={200 + trial if trial else 1_000_000} "
        f"fsync_ns={100 + trial if mode == 'write' else 0}"
        for chunk, count in zip(bench.CHUNKS, counts, strict=True)
        for trial in range(count)
    )


class TimingSamples(unittest.TestCase):
    def test_six_trials_per_chunk_and_warmup_excluded(self):
        samples = bench.samples(sequential_serial("write", (6, 6)), "write")
        for chunk in bench.CHUNKS:
            self.assertEqual(len(samples[chunk]["trials"]), 6)
            self.assertEqual(samples[chunk]["median_ns"], 203)
            self.assertEqual(samples[chunk]["median_fsync_ns"], 103)

    def test_rejects_unbalanced_trials_even_with_correct_total(self):
        for counts in ((7, 5), (5, 7), (12, 0)):
            with self.subTest(counts=counts), self.assertRaisesRegex(ValueError, "per chunk size"):
                bench.samples(sequential_serial("read", counts), "read")


class ReadaheadSamples(unittest.TestCase):
    @staticmethod
    def alternated_records():
        records = []
        for trial in range(bench.TRIALS):
            modes = ("serial", "interleaved")
            for mode in modes if trial % 2 == 0 else modes[::-1]:
                elapsed = 1_000_000 if trial == 0 else trial + (200 if mode == "serial" else 300)
                records.append(
                    f"[DUNITFS-READAHEAD] mode={mode} trial={trial} bytes=524288 calls=1024 ns={elapsed}"
                )
        return records

    def test_alternates_and_excludes_warmup_for_each_mode(self):
        scenes = bench.readahead_samples("\r\n".join(self.alternated_records()))
        for mode, expected_median in (("serial", 203), ("interleaved", 303)):
            self.assertEqual(len(scenes[mode]["trials"]), 6)
            self.assertEqual(scenes[mode]["trials"][0]["ns"], 1_000_000)
            self.assertEqual(scenes[mode]["median_ns"], expected_median)

    def test_rejects_reordering_with_all_per_mode_trials_intact(self):
        records = self.alternated_records()
        grouped = [row for mode in ("serial", "interleaved") for row in records if f"mode={mode} " in row]
        odd_trial_reversed = records[:2] + records[2:4][::-1] + records[4:]
        for bad in (grouped, odd_trial_reversed):
            with self.subTest(rows=bad[:4]), self.assertRaisesRegex(ValueError, "read-ahead order"):
                bench.readahead_samples("\n".join(bad))

    def test_rejects_incomplete_or_changed_work(self):
        records = self.alternated_records()
        with self.assertRaisesRegex(ValueError, "complete read-ahead timing records"):
            bench.readahead_samples("\n".join(records[:-1]))
        for before, after in (("bytes=524288", "bytes=524287"), ("calls=1024", "calls=1025"),
                              ("ns=1000000", "ns=0")):
            with self.subTest(after=after), self.assertRaisesRegex(ValueError, "unexpected read-ahead record"):
                bench.readahead_samples("\n".join([records[0].replace(before, after), *records[1:]]))


class BlockAccounting(unittest.TestCase):
    def test_accounts_only_the_requested_backend_and_excludes_boot(self):
        for bus, device in (("ahci", "ide0-hd0"), ("virtio", "dunitscratch")):
            with self.subTest(bus=bus), tempfile.TemporaryDirectory() as temporary:
                folder = Path(temporary)
                report = block_report(device, wr_operations=20, flush_operations=7,
                                      wr_total_time_ns=25, flush_total_time_ns=100)
                raw = folder / bench.BLOCK_STATS_FILE
                raw.write_text(json.dumps(report), encoding="utf-8")
                original = raw.read_bytes()
                summary = bench.phase_block_stats(folder, bus)
                self.assertEqual(summary["device"], device)
                self.assertEqual(summary["snapshots"], raw.name)
                self.assertEqual(summary["delta"]["rd_operations"], 6)
                self.assertEqual(summary["delta"]["rd_bytes"], 3072)
                self.assertEqual(summary["delta"]["wr_operations"], 20)
                self.assertEqual(summary["delta"]["flush_operations"], 7)
                self.assertEqual(summary["delta"]["wr_total_time_ns"], 25)
                self.assertEqual(summary["delta"]["flush_total_time_ns"], 100)
                self.assertEqual(raw.read_bytes(), original)

    def test_refuses_missing_or_ambiguous_device(self):
        report = block_report("dunitscratch")
        with self.assertRaisesRegex(ValueError, "expected one QMP backend"):
            bench.block_stats_delta(report, "ide0-hd0")
        report["after_commands"].append(block_snapshot("dunitscratch"))
        with self.assertRaisesRegex(ValueError, "expected one QMP backend"):
            bench.block_stats_delta(report, "dunitscratch")

    def test_refuses_counter_reset_and_backend_remapping(self):
        device = "ide0-hd0"
        report = block_report(device)
        report["after_commands"][-1]["stats"]["rd_operations"] = 2
        with self.assertRaisesRegex(ValueError, "went backwards"):
            bench.block_stats_delta(report, device)
        report["after_commands"][-1]["qdev"] = "different-frontend"
        with self.assertRaisesRegex(ValueError, "changed identity"):
            bench.block_stats_delta(report, device)

    def test_invalid_or_missing_counter_is_not_silently_zero(self):
        device = "dunitscratch"
        for value in (True, "4", -1, None):
            with self.subTest(value=value), self.assertRaisesRegex(ValueError, "invalid QMP counter"):
                report = block_report(device, flush_total_time_ns=value)
                bench.block_stats_delta(report, device)
        report = block_report(device)
        del report["after_commands"][-1]["stats"]["failed_flush_operations"]
        with self.assertRaisesRegex(ValueError, "invalid QMP counter"):
            bench.block_stats_delta(report, device)

    def test_failed_or_invalid_operations_are_retained(self):
        device = "dunitscratch"
        report = block_report(device, failed_flush_operations=1, invalid_wr_operations=2)
        delta = bench.block_stats_delta(report, device)["delta"]
        self.assertEqual(delta["failed_flush_operations"], 1)
        self.assertEqual(delta["invalid_wr_operations"], 2)

    def test_qemu_harness_collects_only_opt_in_workload_boots(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = SimpleNamespace(bus="ahci", accel="tcg", cpus=4, block_stats=True)
            for name, enabled, disk in (("write", True, root / "scratch.img"),
                                        ("setup", False, None),
                                        ("ordinary", False, root / "scratch.img")):
                folder = root / name
                if name == "ordinary":
                    args.block_stats = False

                def subprocess_fixture(argv, **kwargs):
                    self.assertTrue(kwargs["check"])
                    self.assertEqual("--block-stats-file" in argv, enabled)
                    self.assertNotIn("--block-stats-command-windows", argv)
                    self.assertNotIn("--json", argv)
                    if enabled:
                        index = argv.index("--block-stats-file")
                        self.assertEqual(argv[index + 1], str(folder / bench.BLOCK_STATS_FILE))
                    (folder / "metadata.json").write_text("{}", encoding="utf-8")
                    (folder / "qemu-serial.full.log").write_text("serial", encoding="utf-8")

                with patch.object(bench.subprocess, "run", side_effect=subprocess_fixture):
                    self.assertEqual(bench.run_phase(args, root / "smoke.iso", folder, {}, disk),
                                     ("serial", {}))

    def test_cli_combines_guest_fsync_and_scoped_qmp_deltas(self):
        with tempfile.TemporaryDirectory() as temporary:
            output = Path(temporary) / "results"

            def boot_fixture(argv, **kwargs):
                folder = Path(argv[argv.index("--workdir") + 1])
                mode = folder.name
                serial = "setup success" if mode == "setup" else sequential_serial(mode, (6, 6))
                (folder / "qemu-serial.full.log").write_text(serial, encoding="utf-8")
                (folder / "metadata.json").write_text("{}", encoding="utf-8")
                if mode != "setup":
                    raw = Path(argv[argv.index("--block-stats-file") + 1])
                    raw.write_text(json.dumps(block_report("ide0-hd0", flush_operations=7)),
                                   encoding="utf-8")

            argv = ["dunitfs_bench.py", "--output", str(output), "--block-stats"]
            with patch.object(sys, "argv", argv), patch.object(bench.subprocess, "run", side_effect=boot_fixture):
                bench.main()
            report = json.loads((output / "results.json").read_text(encoding="utf-8"))
            self.assertNotIn("block_stats", report["setup"])
            self.assertEqual(report["write"]["chunks"]["4096"]["median_fsync_ns"], 103)
            for mode in ("write", "read"):
                self.assertEqual(report[mode]["block_stats"]["delta"]["flush_operations"], 7)
                self.assertTrue((output / mode / bench.BLOCK_STATS_FILE).is_file())


class CommandWindowAccounting(unittest.TestCase):
    DEVICE = "ide0-hd0"

    @staticmethod
    def plan(mode="write", resize=True):
        return bench.command_block_plan(bench.contract(mode, "ahci", resize=resize))

    def report(self, plan):
        def snapshot(value, **counters):
            target = block_snapshot(self.DEVICE, wr_operations=value, **counters)
            other = block_snapshot("unrelated", wr_operations=999)
            return [other, target] if value % 2 else [target, other]

        ends = [(2, 4), (5, 11), (11, 12)]
        return {
            "capture_status": "complete", "before_commands": snapshot(0),
            "command_windows_v1": [
                {"ordinal": i, "command": command, "before": snapshot(before),
                 "after": snapshot(after, failed_flush_operations=int(i == 2))}
                for i, ((_, command), (before, after)) in enumerate(zip(plan, ends, strict=True))
            ],
            "after_commands": snapshot(15, failed_flush_operations=1, invalid_rd_operations=2),
        }

    @staticmethod
    def guest_result(plan):
        programs = ("/system/bin/tcc", "/tmp/dunitfs-bench", "/app/musl_persist")
        return {
            "ok": True, "booted": True, "markers_checked": True, "exit_code": 0,
            "missing_markers": [], "forbidden_hits": [],
            "commands": [
                {"command": command, "timed_out": False,
                 "serial_output": f"\n[EXEC] {program} returned code=0\n"}
                for (_, command), program in zip(plan, programs, strict=True)
            ],
        }

    def test_plan_rejects_replaced_or_unscored_nonbenchmark_commands(self):
        markers = bench.contract("read", "ahci")
        self.assertEqual([scope for scope, _ in bench.command_block_plan(markers)],
                         ["fixture_compile", "benchmark", "persistence_check"])
        markers["run"]["cmd"][-1] = "echo not-the-persistence-fixture"
        with self.assertRaisesRegex(ValueError, "exact DunitFS benchmark commands"):
            bench.command_block_plan(markers)

    def test_exact_scopes_preserve_failed_invalid_and_unattributed_activity(self):
        plan = self.plan()
        report = self.report(plan)
        preserved = deepcopy(report)
        summary = bench.command_block_stats_delta(report, self.DEVICE, plan)
        windows = summary["command_windows"]
        self.assertEqual([(w["scope"], w["command"]) for w in windows], list(plan))
        self.assertEqual([w["delta"]["wr_operations"] for w in windows], [2, 6, 1])
        self.assertEqual(summary["aggregate_delta"]["wr_operations"], 15)
        self.assertEqual(summary["unattributed_delta"]["wr_operations"], 6)
        self.assertEqual(windows[-1]["delta"]["failed_flush_operations"], 1)
        self.assertEqual(summary["unattributed_delta"]["invalid_rd_operations"], 2)
        self.assertIs(summary["has_failed_or_invalid_operations"], True)
        self.assertIs(summary["diagnostic_only"], True)
        self.assertEqual(report, preserved)

    def test_rejects_missing_reordered_wrong_or_untyped_ordinals(self):
        plan = self.plan()
        for mutate in (
            lambda w: w.pop(),
            lambda w: w.reverse(),
            lambda w: w[0].update(ordinal=False),
            lambda w: w[0].update(command=plan[-1][1]),
            lambda w: w[1].pop("after"),
        ):
            with self.subTest(mutate=mutate):
                report = self.report(plan)
                mutate(report["command_windows_v1"])
                with self.assertRaises(ValueError):
                    bench.command_block_stats_delta(report, self.DEVICE, plan)

    def test_rejects_backend_identity_ambiguity_and_bad_cross_window_deltas(self):
        plan = self.plan()
        for mutate, error in (
            (lambda rows, target: rows.append(deepcopy(target)), "expected one QMP backend"),
            (lambda rows, target: target.update(qdev=""), "missing or ambiguous QMP qdev"),
            (lambda rows, target: target.update(qdev="new-frontend"), "changed identity"),
            (lambda rows, target: target.pop("node-name"), "missing or ambiguous QMP node-name"),
            (lambda rows, target: rows[0].update({"node-name": target["node-name"]}),
             "missing or ambiguous QMP node-name"),
            (lambda rows, target: target["stats"].update(wr_operations=True), "invalid QMP counter"),
            (lambda rows, target: target["stats"].update(wr_operations=3), "went backwards"),
            (lambda rows, target: target["stats"].pop("failed_wr_operations"), "invalid QMP counter"),
        ):
            with self.subTest(error=error):
                report = self.report(plan)
                before_second = report["command_windows_v1"][1]["before"]
                target = next(row for row in before_second if row["device"] == self.DEVICE)
                mutate(before_second, target)
                with self.assertRaisesRegex(ValueError, error):
                    bench.command_block_stats_delta(report, self.DEVICE, plan)
        report = self.report(plan)
        target = next(row for row in report["after_commands"] if row["device"] == self.DEVICE)
        target["stats"]["wr_operations"] = 10
        with self.assertRaisesRegex(ValueError, "went backwards in after_commands"):
            bench.command_block_stats_delta(report, self.DEVICE, plan)

    def test_guest_completion_is_scoped_exact_unique_and_not_a_timeout(self):
        plan = self.plan()
        with tempfile.TemporaryDirectory() as temporary:
            folder = Path(temporary)
            (folder / bench.BLOCK_STATS_FILE).write_text(json.dumps(self.report(plan)))
            result = folder / "result.json"
            result.write_text(json.dumps(self.guest_result(plan)))
            self.assertEqual(bench.phase_command_block_stats(folder, "ahci", plan)["snapshots"],
                             bench.BLOCK_STATS_FILE)
            for mutate, error in (
                (lambda r: r.update(exit_code=False), "successful guest run"),
                (lambda r: r.update(booted=False), "successful guest run"),
                (lambda r: r.update(booted=1), "successful guest run"),
                (lambda r: r["commands"][1].update(serial_output=(r["commands"][1]["serial_output"]
                  + r["commands"][2]["serial_output"])), "scope"),
                (lambda r: r.update(markers_checked=False), "successful guest run"),
                (lambda r: r.pop("markers_checked"), "successful guest run"),
                (lambda r: r["commands"].reverse(), "incomplete guest command"),
                (lambda r: r["commands"][1].update(timed_out=True), "incomplete guest command"),
                (lambda r: r["commands"][1].update(serial_output="[EXEC] /tmp/dunitfs-bench returned code=10\n"),
                 "scope"),
                (lambda r: r["commands"][1].update(serial_output=r["commands"][1]["serial_output"] * 2),
                 "scope"),
                (lambda r: r["commands"][1].update(serial_output=r["commands"][2]["serial_output"]),
                 "scope"),
            ):
                with self.subTest(error=error):
                    guest = self.guest_result(plan)
                    mutate(guest)
                    result.write_text(json.dumps(guest))
                    with self.assertRaisesRegex(ValueError, error):
                        bench.phase_command_block_stats(folder, "ahci", plan)

    def test_resize_cli_adds_windows_only_to_workload_boots_and_omits_timing_summary(self):
        with tempfile.TemporaryDirectory() as temporary:
            output = Path(temporary) / "results"

            def boot_fixture(argv, **kwargs):
                self.assertIs(kwargs["check"], True)
                folder = Path(argv[argv.index("--workdir") + 1])
                mode = folder.name
                markers = json.loads((folder / "markers.json").read_bytes())
                self.assertEqual("--block-stats-command-windows" in argv, mode != "setup")
                self.assertEqual("--json" in argv, mode != "setup")
                self.assertEqual("stdout" in kwargs, mode != "setup")
                (folder / "metadata.json").write_text("{}")
                serial = ""
                if mode != "setup":
                    plan = self.plan(mode)
                    self.assertEqual(markers["run"]["block_stats_commands"], [command for _, command in plan])
                    (folder / bench.BLOCK_STATS_FILE).write_text(json.dumps(self.report(plan)))
                    kwargs["stdout"].write(json.dumps(self.guest_result(plan)))
                    if mode == "write":
                        serial = "".join(
                            f"[DUNITFS-RESIZE] trial={n} prefix={bench.RESIZE_PREFIX} "
                            f"grown={bench.RESIZE_GROWN} shrink_ns=10 grow_ns=11\n"
                            for n in range(bench.TRIALS)
                        )
                else:
                    self.assertNotIn("block_stats_commands", markers["run"])
                (folder / "qemu-serial.full.log").write_text(serial)

            argv = ["dunitfs_bench.py", "--output", str(output), "--resize", "--iso", "fake.iso",
                    "--block-stats", "--block-stats-command-windows"]
            with patch.object(sys, "argv", argv), patch.object(bench.subprocess, "run", side_effect=boot_fixture):
                bench.main()
            report = json.loads((output / "results.json").read_bytes())
            self.assertEqual(report["measurement_mode"], "command-block-attribution-diagnostic")
            self.assertNotIn("command_block_stats", report["setup"])
            for mode in ("write", "read"):
                self.assertIn("command_block_stats", report[mode])
                self.assertNotIn("resize", report[mode])
                self.assertNotIn("chunks", report[mode])

    def test_cli_rejects_unscoped_or_mixed_diagnostic_modes_before_spawn(self):
        for flags in (["--iso", "fake.iso"], ["--block-stats"],
                      ["--iso", "fake.iso", "--block-stats", "--profile"],
                      ["--iso", "fake.iso", "--block-stats", "--readahead-disk", "unused.img"]):
            with self.subTest(flags=flags), redirect_stderr(StringIO()):
                argv = ["dunitfs_bench.py", "--block-stats-command-windows", *flags]
                with patch.object(sys, "argv", argv), patch.object(bench.subprocess, "run") as run:
                    with self.assertRaises(SystemExit) as failure:
                        bench.main()
                    self.assertEqual(failure.exception.code, 2)
                    run.assert_not_called()


class QmpCommandWindowHarness(unittest.TestCase):
    def test_commands_collect_bounded_queries_before_and_after_without_replacing_legacy_query(self):
        mock = Mock()
        mock.execute.side_effect = [{"return": [{"sequence": n}]} for n in range(8)]
        plan = qemu.block_window_plan(Path("report.json"), ["a", "b", "c"], ["a", "b", "c"])
        checks = qemu.CommandBlockWindows(mock, plan, lambda: 5.0)
        checks.start()
        for command in plan:
            checks.begin(command)
            checks.end()
        raw = checks.finish()
        self.assertEqual(mock.execute.call_args_list, [call("query-blockstats", timeout=5.0)] * 8)
        self.assertEqual(raw["capture_status"], "complete")
        self.assertEqual(raw["before_commands"], [{"sequence": 0}])
        self.assertEqual(raw["after_commands"], [{"sequence": 7}])
        self.assertEqual([(w["ordinal"], w["command"], w["before"][0]["sequence"], w["after"][0]["sequence"])
                          for w in raw["command_windows_v1"]], [(0, "a", 1, 2), (1, "b", 3, 4), (2, "c", 5, 6)])
        mock.reset_mock(side_effect=True)
        mock.execute.return_value = {"return": []}
        self.assertEqual(qemu.query_block_stats(mock), [])
        mock.execute.assert_called_once_with("query-blockstats")

    def test_rejects_missing_flag_contract_excess_duplicates_or_command_overrides(self):
        for output, declared, actual in (
            (None, ["a"], ["a"]), (Path("out"), None, ["a"]),
            (Path("out"), ["a", "a"], ["a", "a"]),
            (Path("out"), ["a", "b", "c", "d"], ["a", "b", "c", "d"]),
            (Path("out"), ["a", "b"], ["b", "a"]),
        ):
            with self.subTest(declared=declared), self.assertRaisesRegex(ValueError, "exact unique ordered"):
                qemu.block_window_plan(output, declared, actual)

    def test_capture_rejects_wrong_next_command_incomplete_windows_and_expired_budget(self):
        mock = Mock()
        mock.execute.return_value = {"return": []}
        with self.assertRaisesRegex(RuntimeError, "deadline exceeded"):
            qemu.CommandBlockWindows(mock, ("a",), lambda: 0.0).start()
        mock.execute.assert_not_called()
        capture = qemu.CommandBlockWindows(mock, ("a", "b"), lambda: 2.0)
        capture.start()
        with self.assertRaisesRegex(RuntimeError, "unexpected command"):
            capture.begin("b")
        capture.begin("a")
        with self.assertRaisesRegex(RuntimeError, "incomplete command"):
            capture.finish()
        capture.end()
        with self.assertRaisesRegex(RuntimeError, "incomplete command"):
            capture.finish()


    def test_active_mixed_or_unbounded_actions_are_rejected_before_launch(self):
        good = {"a": [{"wait_marker": "done", "timeout": 60}]}
        self.assertEqual(qemu.passive_block_window_actions(("a",), good), good)
        with tempfile.TemporaryDirectory() as temporary:
            folder = Path(temporary)
            args = SimpleNamespace(workdir=folder, markers_file=None, require_marker=None,
                                   forbid_marker=None, interactive=False, disk=None, config=qemu.DEFAULT_CONFIG,
                                   build=False, cmd=["a"], block_stats_file=folder / "raw.json",
                                   block_stats_command_windows=True, linger=0, screenshot=None)
            for steps in (
                [{"type_text": "extra command"}],
                [{"wait_marker": "done", "timeout": 60, "execute": "query-blockstats"}],
                [{"delay_ms": 1}], [{"measure_start": "other"}],
                [{"wait_marker": "done", "timeout": True}], [{"wait_marker": "done", "timeout": 91}],
                [{"wait_marker": "done"}], [*good["a"], *good["a"]], [],
            ):
                with self.subTest(steps=steps), patch.object(qemu.subprocess, "Popen") as launch:
                    defaults = {"block_stats_commands": ["a"], "command_actions": {"a": steps}}
                    with patch.object(qemu, "load_markers", return_value=([], [], defaults)):
                        with self.assertRaisesRegex(ValueError, "passive wait"):
                            qemu.run(args)
                    launch.assert_not_called()
            with self.assertRaisesRegex(ValueError, "passive wait"):
                qemu.passive_block_window_actions(("a",), good | {"unrelated": good["a"]})

    def test_mid_run_qmp_failure_preserves_completed_and_open_windows_but_is_never_accepted(self):
        mock = Mock()
        mock.execute.side_effect = [*({"return": [{"sequence": n}]} for n in range(4)),
                                    TimeoutError("mock QMP deadline")]
        capture = qemu.CommandBlockWindows(mock, ("a", "b"), lambda: 3.0)
        capture.start()
        capture.begin("a")
        capture.end()
        capture.begin("b")
        with self.assertRaisesRegex(TimeoutError, "mock QMP deadline"):
            capture.end()
        with tempfile.TemporaryDirectory() as temporary:
            raw = Path(temporary) / "raw.json"
            capture.retain(raw, "mock QMP deadline")
            saved = json.loads(raw.read_bytes())
        self.assertEqual(saved["capture_status"], "not-complete")
        self.assertEqual(saved["capture_error"], "mock QMP deadline")
        self.assertNotIn("after_commands", saved)
        self.assertEqual(saved["command_windows_v1"], [
            {"ordinal": 0, "command": "a", "before": [{"sequence": 1}], "after": [{"sequence": 2}]},
            {"ordinal": 1, "command": "b", "before": [{"sequence": 3}]},
        ])
        for corrupt in (saved, saved | {"capture_status": "complete"}):
            with self.subTest(status=corrupt["capture_status"]), self.assertRaisesRegex(ValueError, "not complete"):
                bench.command_block_stats_delta(corrupt, "ide0-hd0", (("x", "a"), ("y", "b")))


    def test_direct_diagnostic_cli_fails_closed_after_capture(self):
        for exit_code, complete, expected in ((7, True, 1), (-9, True, 1), (False, True, 1),
                                              (None, True, 1), (0, False, 1), (0, True, 0)):
            with self.subTest(exit_code=exit_code, complete=complete), tempfile.TemporaryDirectory() as temporary:
                mock = Mock()
                mock.execute.return_value = {"return": []}
                capture = qemu.CommandBlockWindows(mock, ("a",), lambda: 3.0)
                capture.start()
                capture.begin("a")
                capture.end()
                if complete:
                    capture.finish()
                output = Path(temporary) / "raw.json"

                def run_mock(args):
                    self.assertIs(args.block_stats_command_windows, True)
                    result = qemu.RunResult(True, "completed", True, "fake.iso", exit_code=exit_code)
                    qemu.retain_command_block_windows(capture, args.block_stats_file, result)
                    return result

                argv = ["qemu_test.py", "--iso", "fake.iso", "--block-stats-file", str(output),
                        "--block-stats-command-windows", "--json"]
                with patch.object(sys, "argv", argv), patch.object(qemu, "run", side_effect=run_mock):
                    with redirect_stdout(StringIO()) as stdout:
                        self.assertEqual(qemu.main(), expected)
                result = json.loads(stdout.getvalue())
                self.assertIs(result["ok"], expected == 0)
                saved = json.loads(output.read_bytes())
                self.assertEqual(saved["capture_status"], "complete" if expected == 0 else "not-complete")
                self.assertEqual(len(saved["command_windows_v1"]), 1)
                if expected:
                    reason = "emulator exit code 0" if exit_code != 0 or type(exit_code) is not int else "incomplete"
                    self.assertIn(reason, saved["capture_error"])
                    self.assertIn(reason, result["reason"])
                else:
                    self.assertNotIn("capture_error", saved)


if __name__ == "__main__":
    unittest.main()

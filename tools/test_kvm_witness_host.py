#!/usr/bin/env python3
"""Exercise the optional live KVM witness with mocked Linux host data, not a VM."""

from contextlib import redirect_stderr, redirect_stdout
import io
import json
import os
from pathlib import Path
import stat
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

import kvm_witness as witness
import performance_metadata
import qemu_test
import smp_scaling_bench as scaling


class ProcWitnessTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.proc = Mock(pid=421, returncode=None)
        self.proc.poll.return_value = None
        self.child = self.root / str(self.proc.pid)
        self.fds = self.child / "fd"
        self.tasks = self.child / "task"
        self.fds.mkdir(parents=True)
        self.tasks.mkdir()
        self.exe = self.root / "qemu-system-x86_64"
        self.exe.touch()
        identity = self.exe.stat()
        self.executable = str(self.exe), identity.st_dev, identity.st_ino
        (self.child / "exe").symlink_to(self.exe)
        self.write_stat()
        self.affinities = {421: {3, 5, 7, 9}}
        self.device = SimpleNamespace(st_mode=stat.S_IFCHR, st_rdev=os.makedev(10, 232))
        self.held = self.device
        actual_stat = os.stat

        def proc_stat(path, *args, **kwargs):
            if path == witness.KVM_DEVICE:
                return self.device
            if path == "20" and kwargs.get("dir_fd") is not None:
                return self.held
            return actual_stat(path, *args, **kwargs)

        self.enterContext(patch.object(witness.os, "stat", side_effect=proc_stat))
        self.enterContext(patch.object(witness.os, "sched_getaffinity",
                                      side_effect=lambda tid: self.affinities[tid]))
        self.link(20, witness.KVM_DEVICE)
        self.link(21, witness.KVM_VM)

    def write_stat(self, parent=None, start=1789):
        parent = os.getpid() if parent is None else parent
        fields = ["S", str(parent), *(["0"] * 17), str(start)]
        (self.child / "stat").write_text(f"421 (command with ) bracket) {' '.join(fields)}\n")

    def link(self, fd, target):
        (self.fds / str(fd)).symlink_to(target)

    def configure(self, count):
        command = ["qemu-system-x86_64", "-machine", "q35,accel=kvm",
                   "-cdrom", "/saved image.iso", "-smp", str(count)]
        (self.child / "cmdline").write_bytes(b"\0".join(map(os.fsencode, command)) + b"\0")
        for path in self.tasks.iterdir():
            path.rmdir()
        for path in self.fds.iterdir():
            if int(path.name) >= 30:
                path.unlink()
        self.command = command
        self.placement = [(i, 450 + i) for i in range(count)]
        self.host_cpus = [3 + 2 * i for i in range(count)]
        self.affinities[421] = set(self.host_cpus) | {30}
        for (index, tid), cpu in zip(self.placement, self.host_cpus, strict=True):
            self.link(30 + index, f"{witness.KVM_VCPU}{index}")
            self.link(50 + index, f"anon_inode:kvm-vcpu-stats:{index}")
            (self.tasks / str(tid)).mkdir()
            self.affinities[tid] = {cpu}

    def observe(self):
        return witness.observe_live_kvm(self.proc, self.command, self.executable,
                                        self.placement, self.host_cpus, proc_root=self.root)

    def test_exact_topologies_use_device_vm_and_vcpu_fds(self):
        for count in (1, 2, 4, 8):
            with self.subTest(count=count):
                self.configure(count)
                self.link(80, "/some/other/kvm-vm")
                record = self.observe()
                self.assertEqual(record["schema_version"], 1)
                self.assertEqual(record["pid"], 421)
                self.assertEqual(record["start_ticks"], 1789)
                self.assertEqual(record["fds"]["device"]["fd"], 20)
                self.assertEqual(record["fds"]["vm"]["fd"], 21)
                self.assertEqual(record["fds"]["vcpus"], [
                    {"id": i, "fd": 30 + i, "target": f"{witness.KVM_VCPU}{i}"}
                    for i in range(count)
                ])
                self.assertEqual(record["threads"], [
                    {"index": i, "tid": tid, "host_affinity": [cpu]}
                    for (i, tid), cpu in zip(self.placement, self.host_cpus, strict=True)
                ])
                self.assertEqual(record["leader_affinity"], [*self.host_cpus, 30])

    def test_stats_lookalikes_and_id_prefix_do_not_substitute_for_a_vcpu_fd(self):
        for invalid in ("anon_inode:kvm-vcpu-stats:1", "anon_inode:kvm-vcpu:10",
                        "/tmp/kvm/anon_inode:kvm-vcpu:1", "anon_inode:kvm-vcpu:01"):
            with self.subTest(invalid=invalid):
                self.configure(2)
                (self.fds / "31").unlink()
                self.link(31, invalid)
                with self.assertRaisesRegex(ValueError, "exactly KVM vCPU IDs"):
                    self.observe()

    def test_duplicate_and_extra_ids_fail(self):
        for wrong in (0, 1, 7):
            with self.subTest(wrong=wrong):
                self.configure(1)
                self.link(39, f"{witness.KVM_VCPU}{wrong}")
                with self.assertRaisesRegex(ValueError, "exactly KVM vCPU IDs"):
                    self.observe()

    def test_genuine_vm_fd_required(self):
        for invalid_vm_fd in (None, "/tmp/anon_inode:kvm-vm", "anon_inode:kvm-vm-stats"):
            with self.subTest(invalid_vm_fd=invalid_vm_fd):
                self.configure(1)
                (self.fds / "21").unlink(missing_ok=True)
                if invalid_vm_fd:
                    self.link(21, invalid_vm_fd)
                with self.assertRaisesRegex(ValueError, "one KVM VM"):
                    self.observe()
        (self.fds / "21").unlink()
        self.link(21, witness.KVM_VM)
        self.link(25, witness.KVM_VM)
        with self.assertRaisesRegex(ValueError, "one KVM VM"):
            self.observe()

    def test_kvm_device_fd_must_be_the_actual_character_device(self):
        self.configure(1)
        for replacement in (SimpleNamespace(st_mode=stat.S_IFREG, st_rdev=self.device.st_rdev),
                            SimpleNamespace(st_mode=stat.S_IFCHR, st_rdev=os.makedev(1, 3))):
            with self.subTest(replacement=replacement):
                self.held = replacement
                with self.assertRaisesRegex(ValueError, "does not match"):
                    self.observe()
        (self.fds / "20").unlink()
        with self.assertRaisesRegex(ValueError, "one /dev/kvm"):
            self.observe()

    def test_exact_command_not_iso_substring(self):
        self.configure(1)
        raw = (self.child / "cmdline").read_bytes()
        for wrong in (raw.replace(b"/saved image.iso", b"/saved image.iso.other"),
                      raw.replace(b"accel=kvm", b"accel=kvm:tcg"),
                      raw.replace(b"-smp\x001", b"-smp\x002"), raw[:-1]):
            with self.subTest(wrong=wrong):
                (self.child / "cmdline").write_bytes(wrong)
                with self.assertRaisesRegex(ValueError, "argv"):
                    self.observe()

    def test_matching_name_does_not_override_executable_identity(self):
        self.configure(1)
        self.executable = (*self.executable[:-1], self.executable[-1] + 1)
        with self.assertRaisesRegex(ValueError, "executable"):
            self.observe()

    def test_parent_pid_exit_and_starttime_race_fail_closed(self):
        self.configure(1)
        self.write_stat(parent=os.getpid() + 1)
        with self.assertRaisesRegex(ValueError, "expected live child"):
            self.observe()
        self.write_stat()
        read_stat = witness.child_stat

        def change_start(pid, directory):
            original = read_stat(pid, directory)
            self.write_stat(start=1790)
            return original

        with patch.object(witness, "child_stat", side_effect=change_start), \
             self.assertRaisesRegex(ValueError, "identity changed"):
            self.observe()
        self.proc.poll.return_value = 0
        with self.assertRaisesRegex(ValueError, "exited"):
            self.observe()

    def test_qmp_threads_must_belong_to_child_and_have_singleton_readback(self):
        self.configure(2)
        self.affinities[450] = {3, 5}
        with self.assertRaisesRegex(ValueError, "pinned"):
            self.observe()
        self.affinities[450] = {3}
        (self.tasks / "450").rmdir()
        with self.assertRaises(FileNotFoundError):
            self.observe()
        self.placement = [(0, 451), (1, 451)]
        with self.assertRaisesRegex(ValueError, "distinct vCPU"):
            self.observe()

    def test_permission_and_fd_race_never_fall_back_to_argv(self):
        self.configure(1)
        readlink = os.readlink
        for error in (PermissionError("mock denied proc fd"),
                      FileNotFoundError("mock PID/fd raced")):
            def maybe_fail(name, **kwargs):
                if name == "30":
                    raise error
                return readlink(name, **kwargs)

            with self.subTest(error=error), \
                 patch.object(witness.os, "readlink", side_effect=maybe_fail), \
                 self.assertRaises(type(error)):
                self.observe()

    def test_new_descriptor_during_snapshot_is_not_ignored(self):
        self.configure(1)
        readlink = os.readlink

        def add_unexpected_fd(name, **kwargs):
            if name == "30" and not (self.fds / "39").is_symlink():
                self.link(39, f"{witness.KVM_VCPU}7")
            return readlink(name, **kwargs)

        with patch.object(witness.os, "readlink", side_effect=add_unexpected_fd), \
             self.assertRaisesRegex(ValueError, "descriptor table changed"):
            self.observe()


class HarnessWitnessTests(unittest.TestCase):
    def scenario(self, accel="kvm", required=False, unavailable=False, extra=(), stale=False):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        image, record = root / "exact image.iso", root / "metadata.json"
        image.touch()
        if stale:
            record.write_text("stale")
        args = SimpleNamespace(
            workdir=str(root), markers_file=None, require_marker=[qemu_test.DEFAULT_READY_MARKER],
            forbid_marker=["[PANIC]"], ready_marker=qemu_test.DEFAULT_READY_MARKER,
            config=qemu_test.DEFAULT_CONFIG, build=False, build_disk=False, disk=None, iso=str(image),
            initrd_overlay=None, cmd=["exec sample"], scratch_disk=None, scratch_bus="ahci",
            uefi=False, qemu_arg=list(extra), accel=accel, mem="64M", interactive=False,
            timeout=60, boot_timeout=10, post_boot_delay=0, cmd_timeout=10, settle=0,
            linger=0, screenshot=None, performance_record=record, variant=None, image_profile="full",
            cpus=1, pin_vcpus=[3], idle_vcpu_seconds=5, require_kvm_witness=required,
        )
        serial = Mock(text=qemu_test.DEFAULT_READY_MARKER)
        serial.wait_for_marker.return_value = True
        process = Mock(pid=4242, returncode=0)
        metadata = {"host": {}, "guest": {}, "measurements": {}, "clock": {}}
        vcpus = [(0, 4500)]
        events = []
        identity = ("/qemu", 1, 2)
        self.launch = Mock(return_value=process)

        def observe(proc, command, executable, placements, host_cpus):
            self.assertIs(proc, process)
            self.assertEqual(command, self.launch.call_args.args[0])
            self.assertEqual(executable, identity)
            self.assertEqual(placements, vcpus)
            self.assertEqual(host_cpus, [3])
            self.assertIn("launch_to_ready_wall_ms", metadata["measurements"])
            events.append("witness")
            if unavailable:
                raise PermissionError("procfs access denied")
            return {"schema_version": 1}

        with patch.object(qemu_test, "SerialTail", return_value=serial), \
             patch.object(qemu_test, "Qmp") as qmp, \
             patch.object(qemu_test.subprocess, "Popen", self.launch), \
             patch.object(performance_metadata, "collect", return_value=metadata), \
             patch.object(performance_metadata, "place_vcpus", return_value=vcpus), \
             patch.object(performance_metadata, "idle_vcpu_sample",
                          side_effect=lambda *_: events.append("idle")), \
             patch.object(qemu_test, "type_command", side_effect=lambda *_: events.append("guest")), \
             patch.object(witness, "executable_identity", return_value=identity), \
             patch.object(witness, "observe_live_kvm", side_effect=observe), \
             redirect_stderr(io.StringIO()):
            qmp.return_value.execute.return_value = {"return": [{"cpu-index": 0, "thread-id": 4500}]}
            result = qemu_test.run(args)
        return result, events, json.loads(record.read_text())

    def test_witness_is_opt_in_for_kvm_and_tcg(self):
        for accel in ("kvm", "tcg"):
            with self.subTest(accel=accel):
                result, events, metadata = self.scenario(accel)
                self.assertTrue(result.ok, result.reason)
                self.assertEqual(events, ["idle", "guest"])
                self.assertNotIn("kvm_witness", metadata["host"])

    def test_requested_witness_precedes_idle_and_guest_work(self):
        result, events, metadata = self.scenario(required=True, extra=("-nic", "none"))
        self.assertTrue(result.ok, result.reason)
        self.assertEqual(events, ["witness", "idle", "guest"])
        self.assertEqual(metadata["host"]["kvm_witness"], {"schema_version": 1})

    def test_incomplete_witness_fails_before_the_measured_work(self):
        result, events, metadata = self.scenario(required=True, unavailable=True)
        self.assertFalse(result.ok)
        self.assertIn("required live KVM witness unavailable: procfs access denied", result.reason)
        self.assertEqual(events, ["witness"])
        self.assertNotIn("kvm_witness", metadata["host"])
        self.assertIs(metadata["result"]["ok"], False)

    def test_refuses_wrong_accel_option_overrides_and_stale_record_before_spawn(self):
        for opts, reason in (({"accel": "tcg"}, "automated Linux KVM"),
                             ({"extra": ("-machine", "accel=tcg")}, "no extra QEMU"),
                             ({"stale": True}, "fresh performance record")):
            with self.subTest(opts=opts), self.assertRaisesRegex(ValueError, reason):
                self.scenario(required=True, **opts)
            self.launch.assert_not_called()


class ScalingWitnessTests(unittest.TestCase):
    def test_dispatch_launcher_requires_each_opted_in_boot_to_record_evidence(self):
        for requested, available in ((False, False), (True, True), (True, False)):
            with self.subTest(requested=requested, available=available), \
                 tempfile.TemporaryDirectory() as folder:
                root = Path(folder)
                output, iso = root / "out", root / "saved image.iso"
                iso.touch()
                argv = ["smp_scaling_bench.py", "--accel", "kvm", "--cpus", "1",
                        "--host-cpus", "3", "--iso", str(iso), "--output", str(output)]
                if requested:
                    argv.append("--require-kvm-witness")

                def qemu_runner(command, **_):
                    self.assertEqual("--require-kvm-witness" in command, requested)
                    record = Path(command[command.index("--performance-record") + 1])
                    host = {"kvm_witness": {"schema_version": 1}} if available else {}
                    record.write_text(json.dumps({"host": host, "image": {"sha256": "frozen"}}))
                    (record.parent / "qemu-serial.full.log").write_text("serial")

                with patch.object(sys, "argv", argv), \
                     patch.object(os, "sched_getaffinity", return_value={3}), \
                     patch.object(scaling.subprocess, "run", side_effect=qemu_runner), \
                     patch.object(scaling, "verify", return_value={}) as verify, \
                     patch.object(scaling, "summarize", return_value={1: {
                         "fixed_median_ns": 10, "jobs_per_second": 10,
                     }}), redirect_stdout(io.StringIO()):
                    if requested and not available:
                        with self.assertRaisesRegex(ValueError, "missing required live KVM witness"):
                            scaling.main()
                        verify.assert_not_called()
                    else:
                        scaling.main()
                        verify.assert_called_once()

    def test_tcg_or_implicit_image_cannot_request_live_flags(self):
        for extra in (("--accel", "tcg", "--iso", "/saved.iso"), ("--accel", "kvm")):
            argv = ["smp_scaling_bench.py", "--cpus", "1", "--host-cpus", "3",
                    "--output", "unused", "--require-kvm-witness", *extra]
            with self.subTest(extra=extra), patch.object(sys, "argv", argv), \
                 patch.object(scaling.subprocess, "run") as process, redirect_stderr(io.StringIO()), \
                 self.assertRaises(SystemExit) as stopped:
                scaling.main()
            self.assertEqual(stopped.exception.code, 2)
            process.assert_not_called()


if __name__ == "__main__":
    unittest.main()

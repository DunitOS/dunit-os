"""Read-only, point-in-time KVM evidence for the harness's own QEMU child."""

import os
from pathlib import Path
import shutil
import stat

KVM_DEVICE = "/dev/kvm"
KVM_VM = "anon_inode:kvm-vm"
KVM_VCPU = "anon_inode:kvm-vcpu:"
SCHEMA_VERSION = 1


def executable_identity(command):
    executable = shutil.which(command)
    if executable is None:
        raise ValueError(f"cannot resolve QEMU executable: {command}")
    path = Path(executable).resolve(strict=True)
    identity = path.stat()
    return str(path), identity.st_dev, identity.st_ino


def child_stat(pid, directory):
    # Linux proc stat field 2 (comm) may contain spaces and closing parentheses.
    with os.fdopen(os.open("stat", os.O_RDONLY, dir_fd=directory), "rb") as source:
        raw = source.read()
    prefix, middle, fields = raw.rpartition(b") ")
    fields = fields.split()
    if (not middle or not prefix.startswith(f"{pid} (".encode()) or len(fields) < 20
            or fields[0] in (b"Z", b"X", b"x")):
        raise ValueError("QEMU child stat is malformed or no longer live")
    parent, start_ticks = int(fields[1]), int(fields[19])
    if parent != os.getpid() or start_ticks <= 0:
        raise ValueError("QEMU process is not the expected live child")
    return parent, start_ticks


def kvm_descriptors(directory, online):
    device = os.stat(KVM_DEVICE)
    if not stat.S_ISCHR(device.st_mode):
        raise ValueError("/dev/kvm is not a character device")
    fds = os.open("fd", os.O_RDONLY | os.O_DIRECTORY, dir_fd=directory)
    try:
        # Keep fd numbers and multiplicity: an unrelated file path or a stats
        # inode is not a KVM fd, and duplicate CPU descriptors are ambiguous.
        links = [(name, os.readlink(name, dir_fd=fds)) for name in os.listdir(fds)]
        nodes = [name for name, target in links if target == KVM_DEVICE]
        vms = [name for name, target in links if target == KVM_VM]
        vcpu_links = [(target, int(name)) for name, target in links if target.startswith(KVM_VCPU)]
        expected = [f"{KVM_VCPU}{i}" for i in range(online)]
        if len(nodes) != 1 or len(vms) != 1:
            raise ValueError("expected exactly one /dev/kvm fd and one KVM VM fd")
        if sorted(target for target, _ in vcpu_links) != sorted(expected):
            raise ValueError(f"expected exactly KVM vCPU IDs 0 through {online - 1}")
        held_device = os.stat(nodes[0], dir_fd=fds)
        if not stat.S_ISCHR(held_device.st_mode) or held_device.st_rdev != device.st_rdev:
            raise ValueError("QEMU /dev/kvm fd does not match the host KVM character device")
        # No guessing from a disappeared/reused descriptor during the snapshot.
        if (any(os.readlink(name, dir_fd=fds) != target for name, target in links)
                or set(os.listdir(fds)) != {name for name, _ in links}):
            raise ValueError("QEMU descriptor table changed during KVM observation")
        by_target = dict(vcpu_links)
        return {
            "device": {"fd": int(nodes[0]), "target": KVM_DEVICE},
            "vm": {"fd": int(vms[0]), "target": KVM_VM},
            "vcpus": [{"id": i, "fd": by_target[target], "target": target}
                      for i, target in enumerate(expected)],
        }
    finally:
        os.close(fds)


def observe_live_kvm(proc, command, executable, vcpus, host_cpus, *, proc_root=Path("/proc")):
    """Observe this Popen child after QMP placement; never probe other processes."""
    pid = proc.pid
    online = len(host_cpus)
    if (not online or any(type(cpu) is not int or cpu < 0 for cpu in host_cpus)
            or len(set(host_cpus)) != online):
        raise ValueError("expected distinct nonnegative host CPU IDs")
    if ([index for index, _ in vcpus] != list(range(online))
            or len({tid for _, tid in vcpus}) != online
            or any(type(index) is not int or type(tid) is not int or tid <= 0 or tid == pid
                   for index, tid in vcpus)):
        raise ValueError("QEMU did not supply the expected distinct vCPU threads")
    if proc.poll() is not None:
        raise ValueError("QEMU child exited before KVM observation")
    directory = os.open(proc_root / str(pid), os.O_RDONLY | os.O_DIRECTORY)
    try:
        parent, start_ticks = child_stat(pid, directory)

        def observed_executable():
            identity = os.stat("exe", dir_fd=directory)
            return os.readlink("exe", dir_fd=directory), identity.st_dev, identity.st_ino

        def observed_command():
            with os.fdopen(os.open("cmdline", os.O_RDONLY, dir_fd=directory), "rb") as source:
                return source.read()

        if observed_executable() != executable:
            raise ValueError("QEMU child executable does not match the launcher")
        expected_command = b"\0".join(map(os.fsencode, command)) + b"\0"
        if observed_command() != expected_command:
            raise ValueError("QEMU child argv does not match the launcher")
        descriptors = kvm_descriptors(directory, online)
        leader_affinity = sorted(os.sched_getaffinity(pid))
        if not leader_affinity:
            raise ValueError("QEMU leader affinity is empty")
        threads = []
        for (index, tid), cpu in zip(vcpus, host_cpus, strict=True):
            task = os.stat(f"task/{tid}", dir_fd=directory)
            affinity = sorted(os.sched_getaffinity(tid))
            after = os.stat(f"task/{tid}", dir_fd=directory)
            if (not stat.S_ISDIR(task.st_mode) or not os.path.samestat(task, after)
                    or affinity != [cpu]):
                raise ValueError(f"vCPU {index} is not a QEMU child thread pinned to host CPU {cpu}")
            threads.append({"index": index, "tid": tid, "host_affinity": affinity})
        if (child_stat(pid, directory) != (parent, start_ticks)
                or observed_executable() != executable or observed_command() != expected_command
                or proc.poll() is not None):
            raise ValueError("QEMU child identity changed during KVM observation")
        return {
            "schema_version": SCHEMA_VERSION,
            "pid": pid,
            "parent_pid": parent,
            "start_ticks": start_ticks,
            "executable": executable[0],
            "leader_affinity": leader_affinity,
            "fds": descriptors,
            "threads": threads,
        }
    finally:
        os.close(directory)

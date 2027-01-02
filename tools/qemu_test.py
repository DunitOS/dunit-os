#!/usr/bin/env python3
"""Build Dunit images and verify guest behavior through QEMU/QMP.

Keyboard input uses PS/2 scancodes; the guest has no serial input console.
Serial captures boot diagnostics and userspace stdout/stderr. Kernel-terminal
builtins draw to the framebuffer, so check screenshots for their output.
Marker manifests define commands, input actions and required/forbidden output.
Every automated run shuts down its VM and retains the serial log.

    python3 tools/qemu_test.py --build --markers-file tools/boot_markers.json
    python3 tools/qemu_test.py --build --cmd "exec args_test one two" --json
"""

from __future__ import annotations

import argparse
import json
import os
import selectors
import shutil
import signal
import socket
import stat
import subprocess
import sys
import time
import tempfile
from dataclasses import dataclass, field, asdict
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[1]

OVMF_DIRECTORIES = (
    Path("/usr/share/edk2/x64"),
    Path("/usr/share/edk2-ovmf/x64"),
    Path("/usr/share/ovmf/x64"),
    Path("/usr/share/OVMF"),
)
OVMF_PAIRS = (
    ("OVMF_CODE.4m.fd", "OVMF_VARS.4m.fd"),
    ("OVMF_CODE_4M.fd", "OVMF_VARS_4M.fd"),
    ("OVMF_CODE.fd", "OVMF_VARS.fd"),
)

# Marker the kernel prints right before it enters the interactive terminal
# loop. Once we see it, keystrokes will be accepted.
DEFAULT_READY_MARKER = "[TERM-007] Starting main loop"

# Default LIMINE_CONFIG for --build. A markers manifest may override it.
DEFAULT_CONFIG = "limine_test_terminal.conf"

NET_NIC_MODELS = ("e1000", "e1000-82544gc", "e1000-82545em", "e1000e",
                  "rtl8139", "virtio-net-pci", "virtio-net-pci-modern")

# ---------------------------------------------------------------------------
# ASCII -> QEMU qcode mapping for send-key. Values are (qcode, needs_shift).
# ---------------------------------------------------------------------------
_BASE = {
    "a": "a", "b": "b", "c": "c", "d": "d", "e": "e", "f": "f", "g": "g",
    "h": "h", "i": "i", "j": "j", "k": "k", "l": "l", "m": "m", "n": "n",
    "o": "o", "p": "p", "q": "q", "r": "r", "s": "s", "t": "t", "u": "u",
    "v": "v", "w": "w", "x": "x", "y": "y", "z": "z",
    "0": "0", "1": "1", "2": "2", "3": "3", "4": "4",
    "5": "5", "6": "6", "7": "7", "8": "8", "9": "9",
    " ": "spc", "-": "minus", "=": "equal", "[": "bracket_left",
    "]": "bracket_right", ";": "semicolon", "'": "apostrophe",
    "`": "grave_accent", ",": "comma", ".": "dot", "/": "slash",
    "\\": "backslash",
}
# Characters that require Shift on a US layout, mapped to the un-shifted qcode.
_SHIFTED = {
    "!": "1", "@": "2", "#": "3", "$": "4", "%": "5", "^": "6", "&": "7",
    "*": "8", "(": "9", ")": "0", "_": "minus", "+": "equal",
    "{": "bracket_left", "}": "bracket_right", ":": "semicolon",
    '"': "apostrophe", "~": "grave_accent", "<": "comma", ">": "dot",
    "?": "slash", "|": "backslash",
}


def char_to_keys(ch: str) -> list[str] | None:
    """Return the list of qcodes needed to type `ch`, or None if unsupported."""
    if ch == "\n":
        return ["ret"]
    if ch in _BASE:
        return [_BASE[ch]]
    if "A" <= ch <= "Z":
        return ["shift", _BASE[ch.lower()]]
    if ch in _SHIFTED:
        return ["shift", _SHIFTED[ch]]
    return None


@dataclass
class CommandResult:
    command: str
    serial_output: str
    duration_s: float
    timed_out: bool


@dataclass
class RunResult:
    ok: bool
    reason: str
    booted: bool
    iso: str
    boot_serial: str = ""
    commands: list[CommandResult] = field(default_factory=list)
    screenshot: str | None = None
    full_serial_len: int = 0
    full_serial_log: str | None = None
    exit_code: int | None = None
    guest_shutdown: str | None = None
    host_reset: str | None = None
    # Marker budget (M0): required markers that were missing and forbidden
    # markers that showed up. Empty lists mean the marker budget passed.
    markers_checked: bool = False
    missing_markers: list[str] = field(default_factory=list)
    forbidden_hits: list[str] = field(default_factory=list)
    network_test: dict | None = None


class Qmp:
    """QMP framing over a UNIX socket or the emulator's local stdio pipes."""

    def __init__(self, path: Path, *, reader=None, writer=None):
        self.path = path
        self.sock: socket.socket | None = None
        self.reader = reader
        self.writer = writer
        self._buf = b""
        self._shutdown: dict | None = None

    def connect(self, timeout: float = 20.0) -> None:
        deadline = time.monotonic() + timeout
        if self.reader is not None and self.writer is not None:
            os.set_blocking(self.reader.fileno(), False)
            os.set_blocking(self.writer.fileno(), False)
            self._read_json(timeout)
            self.execute("qmp_capabilities", timeout=max(0.0, deadline - time.monotonic()))
            return
        last_err: Exception | None = None
        while time.monotonic() < deadline:
            s = None
            try:
                s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                s.connect(str(self.path))
                self.sock = s
                break
            except OSError as err:
                if s is not None:
                    s.close()
                last_err = err
                time.sleep(0.1)
        if self.sock is None:
            raise RuntimeError(f"could not connect to QMP socket: {last_err}")
        # Read the greeting then negotiate capabilities.
        self._read_json(max(0.0, deadline - time.monotonic()))
        self.execute("qmp_capabilities", timeout=max(0.0, deadline - time.monotonic()))

    @staticmethod
    def _wait_pipe(stream, event, deadline: float) -> None:
        with selectors.DefaultSelector() as selector:
            selector.register(stream, event)
            if not selector.select(max(0.0, deadline - time.monotonic())):
                raise TimeoutError("QMP pipe timed out")

    def _read_json(self, timeout: float = 20.0) -> dict:
        deadline = time.monotonic() + timeout
        while True:
            nl = self._buf.find(b"\n")
            if nl >= 0:
                line = self._buf[:nl]
                self._buf = self._buf[nl + 1:]
                if line.strip():
                    message = json.loads(line.decode("utf-8", "replace"))
                    if self._shutdown is None and message.get("event") == "SHUTDOWN":
                        data = message.get("data")
                        self._shutdown = data if isinstance(data, dict) else {}
                    return message
                continue
            if self.sock is not None:
                self.sock.settimeout(max(0.0, deadline - time.monotonic()))
                chunk = self.sock.recv(65536)
            else:
                if self.reader is None:
                    raise RuntimeError("QMP is not connected")
                self._wait_pipe(self.reader, selectors.EVENT_READ, deadline)
                chunk = os.read(self.reader.fileno(), 65536)
            if not chunk:
                raise RuntimeError("QMP transport closed")
            self._buf += chunk

    def execute(self, command: str, arguments: dict | None = None, *, timeout: float = 20.0) -> dict:
        deadline = time.monotonic() + timeout
        msg = {"execute": command}
        if arguments:
            msg["arguments"] = arguments
        payload = (json.dumps(msg) + "\n").encode()
        if self.sock is not None:
            self.sock.settimeout(timeout)
            self.sock.sendall(payload)
        else:
            if self.writer is None:
                raise RuntimeError("QMP is not connected")
            remaining = memoryview(payload)
            while remaining:
                self._wait_pipe(self.writer, selectors.EVENT_WRITE, deadline)
                try:
                    written = os.write(self.writer.fileno(), remaining)
                except BlockingIOError:
                    continue
                remaining = remaining[written:]
        # Skip async events until we get a return/error.
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("QMP response timed out")
            reply = self._read_json(remaining)
            if "return" in reply or "error" in reply:
                return reply

    def wait_for_guest_shutdown(self, reason: str, timeout: float) -> None:
        self.wait_for_shutdown(reason, timeout, guest=True)

    def wait_for_shutdown(self, reason: str, timeout: float, *, guest: bool) -> None:
        deadline = time.monotonic() + timeout
        while self._shutdown is None:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError(f"QMP did not report {reason}")
            self._read_json(remaining)
        if self._shutdown.get("guest") is not guest or self._shutdown.get("reason") != reason:
            actor = "guest" if guest else "host"
            raise RuntimeError(f"expected {actor} shutdown {reason}, observed {self._shutdown}")

    def send_key(self, qcodes: list[str], hold_ms: int = 40) -> None:
        keys = [{"type": "qcode", "data": code} for code in qcodes]
        self.execute("send-key", {"keys": keys, "hold-time": hold_ms})

    def screendump(self, path: Path) -> None:
        path.parent.mkdir(parents=True, exist_ok=True)
        descriptor, filename = tempfile.mkstemp(prefix=".capture-", suffix="-" + path.name,
                                                dir=path.parent)
        os.close(descriptor)
        capture = Path(filename)
        try:
            reply = self.execute("screendump", {"filename": str(capture)})
            if "error" in reply:
                raise RuntimeError(f"screendump failed: {reply['error']}")
            if not capture.is_file() or capture.stat().st_size == 0:
                raise RuntimeError(f"screendump produced no image: {path}")
            capture.replace(path)
        finally:
            capture.unlink(missing_ok=True)

    def quit(self) -> None:
        try:
            self.execute("quit")
        except Exception:
            pass

    def close(self) -> None:
        if self.sock is not None:
            try:
                self.sock.close()
            finally:
                self.sock = None
        for stream in (self.reader, self.writer):
            if stream is not None:
                stream.close()
        self.reader = self.writer = None


class SerialTail:
    """Follows the QEMU serial log file and lets callers read incremental text."""

    def __init__(self, path: Path):
        self.path = path
        self._fh = None
        self._data = ""

    def open(self, timeout: float = 20.0) -> None:
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if self.path.exists():
                self._fh = self.path.open("r", encoding="utf-8", errors="replace")
                return
            time.sleep(0.05)
        raise RuntimeError(f"serial log never appeared: {self.path}")

    def pump(self) -> str:
        """Read whatever new text is available, append to buffer, return delta."""
        if self._fh is None:
            return ""
        delta = self._fh.read()
        if delta:
            self._data += delta
        return delta

    @property
    def text(self) -> str:
        return self._data

    def wait_for_marker(self, marker: str, timeout: float) -> bool:
        deadline = time.monotonic() + timeout
        start = len(self._data)
        while time.monotonic() < deadline:
            self.pump()
            if marker in self._data[max(0, start - len(marker)):]:
                return True
            time.sleep(0.05)
        return False

    def collect_until_idle(self, idle_s: float, max_s: float) -> str:
        """Collect output until the serial line is quiet for `idle_s`, or `max_s`."""
        start_len = len(self._data)
        deadline = time.monotonic() + max_s
        last_change = time.monotonic()
        while time.monotonic() < deadline:
            delta = self.pump()
            if delta:
                last_change = time.monotonic()
            elif time.monotonic() - last_change >= idle_s:
                break
            time.sleep(0.05)
        else:
            self.pump()
        return self._data[start_len:]


def load_markers(markers_file: str | None,
                 require: list[str] | None,
                 forbid: list[str] | None) -> tuple[list[str], list[str | dict], dict]:
    """Merge a markers manifest file with CLI --require/--forbid markers.

    Returns (required, forbidden, run_defaults). `run_defaults` carries an
    optional {"config", "cmd"} block from the manifest so a single file both
    describes how to boot and what must be observed.
    """
    required: list[str] = []
    forbidden: list[str | dict] = []
    run_defaults: dict = {}
    if markers_file:
        data = json.loads(Path(markers_file).read_text(encoding="utf-8"))
        if "commands" in data:
            raise ValueError(f"{markers_file}: use run.cmd, required and forbidden instead of commands")
        for entry in data.get("required", []):
            required.append(entry["marker"] if isinstance(entry, dict) else entry)
        for entry in data.get("forbidden", []):
            if isinstance(entry, dict) and "after" in entry:
                if not isinstance(entry["after"], str) or not entry["after"]:
                    raise ValueError("forbidden marker phase must be a nonempty string")
                forbidden.append({"marker": entry["marker"], "after": entry["after"]})
                if entry["after"] not in required:
                    required.append(entry["after"])
            else:
                forbidden.append(entry["marker"] if isinstance(entry, dict) else entry)
        run_defaults = data.get("run", {}) or {}
    required.extend(require or [])
    forbidden.extend(forbid or [])
    return required, forbidden, run_defaults


def forbidden_marker_hits(text: str, markers: list[str | dict]) -> list[str]:
    """Global failures or failures after an explicitly required phase boundary."""
    hits = []
    for entry in markers:
        marker = entry["marker"] if isinstance(entry, dict) else entry
        start = 0
        if isinstance(entry, dict):
            boundary = entry["after"]
            offset = text.find(boundary)
            if offset < 0:  # load_markers also requires the boundary itself
                continue
            start = offset + len(boundary)
        if marker in text[start:]:
            hits.append(marker)
    return hits


def build_iso(config: str, variant: str | None = None, overlay: Path | None = None, profile: str = "full") -> Path:
    """Build the ISO via the Makefile. Returns the ISO path."""
    if shutil.which("make") is None:
        raise RuntimeError("`make` not found; cannot --build")
    selection = f"variant={variant}" if variant else f"LIMINE_CONFIG={config}"
    print(f"[qemu_test] building ISO ({selection}) ...", file=sys.stderr)
    subprocess.run(
        (["make", f"iso-{variant}"] if variant else ["make", "iso", f"LIMINE_CONFIG={config}"])
        + ([f"INITRD_OVERLAY={overlay.resolve()}"] if overlay is not None else [])
        + ([f"IMAGE_PROFILE={profile}"] if not variant else []),
        cwd=REPO_ROOT,
        check=True,
    )
    iso = REPO_ROOT / "build" / (f"dunit_{variant}.iso" if variant else "microkernel.iso")
    if not iso.is_file():
        raise RuntimeError("build succeeded but ISO not found")
    return iso


def network_test_config(config: str, workdir: Path) -> str:
    """Copy a smoke config, preserving the basename that enables its checks."""
    from pack_initrd import SMOKE_CONFIGS

    if Path(config).name not in SMOKE_CONFIGS:
        raise ValueError("--net-test builds require a boot-smoke configuration")
    return config_with_token(config, workdir / "net-config", "net_irq_test=1")


def config_with_token(config: str, destination: Path, token: str) -> str:
    source = REPO_ROOT / config
    lines = source.read_text().splitlines(keepends=True)
    matches = [i for i, line in enumerate(lines) if line.lstrip().startswith("cmdline:")]
    if len(matches) != 1:
        raise ValueError("a test boot override requires exactly one kernel cmdline")
    i = matches[0]
    prefix, command = lines[i].split("cmdline:", 1)
    tokens = command.split()
    key = token.split("=")[0] + "="
    if any(other.startswith(key) and other != token for other in tokens):
        raise ValueError(f"conflicting test boot option {token}")
    if token not in tokens:
        tokens.append(token)
    lines[i] = prefix + "cmdline: " + " ".join(tokens) + "\n"
    output = destination / source.name
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text("".join(lines))
    return str(output.resolve())


def build_disk(config: str, workdir: Path) -> Path:
    """Build a raw BIOS/UEFI bootable disk image via install_disk.py.

    Unlike build_iso(), this path needs NO xorriso: it uses parted, mkfs.fat,
    mtools, and the bundled Limine binary. That makes a fully self-contained,
    automated build, boot, and test loop possible even on hosts without xorriso.
    Returns the disk image path.
    """
    if shutil.which("make") is None:
        raise RuntimeError("`make` not found; cannot --build-disk")
    print(f"[qemu_test] building disk image (config={config}) ...", file=sys.stderr)
    # Compile kernel + userspace artifacts the installer consumes. Pass the
    # config through to `make` so the kernel honours the boot-smoke-tests
    # feature gate for the test configs (the Makefile keys KERNEL_FEATURES off
    # the LIMINE_CONFIG basename). Without this the disk kernel would always be
    # built from the default limine.conf (feature OFF) and the in-kernel
    # DunitFS self-tests — which only run on the disk boot, since /persist is
    # mounted only from a real partition — would never be present.
    subprocess.run(
        ["make", "all", "userspace", f"LIMINE_CONFIG={config}"],
        cwd=REPO_ROOT,
        check=True,
    )
    workdir.mkdir(parents=True, exist_ok=True)
    image = workdir / "dunit-test-disk.img"
    subprocess.run(
        [
            sys.executable,
            str(REPO_ROOT / "tools" / "install_disk.py"),
            str(image),
            "--no-build",
            "--config",
            config,
            "--yes-i-know-this-erases-the-disk",
        ],
        cwd=REPO_ROOT,
        check=True,
    )
    if not image.is_file():
        raise RuntimeError("disk build succeeded but image not found")
    return image


def type_command(qmp: Qmp, text: str, key_interval: float = 0.05, submit: bool = True) -> None:
    sequence = []
    for ch in text:
        keys = char_to_keys(ch)
        if keys is None:
            raise ValueError(f"cannot type {ch!r} with the guest US keyboard layout")
        sequence.append(keys)
    for keys in sequence:
        qmp.send_key(keys)
        # send-key replies before its timed key release. Overlapping the next
        # character can leave Shift held after an underscore/quote and corrupt
        # the command. Let the 40 ms press finish before sending another key.
        time.sleep(key_interval)
    if submit:
        qmp.send_key(["ret"])
        time.sleep(0.05)


def run_command_actions(qmp: Qmp, serial: SerialTail, steps: list[dict],
                        output_start: int, deadline: float) -> None:
    """Execute manifest input actions while a command is running in the guest.

    Marker waits only inspect this command's output. Every wait and injection
    shares the command deadline, so an unresponsive guest cannot hang the run.
    """
    measurements = {}
    for step in steps:
        if time.monotonic() >= deadline:
            raise RuntimeError("command actions exceeded command timeout")
        if "measure_start" in step:
            label = step["measure_start"]
            if not isinstance(label, str) or not label or label in measurements:
                raise ValueError("measurement needs a unique nonempty label")
            measurements[label] = time.perf_counter_ns()
        elif "measure_end" in step:
            label = step["measure_end"]
            if label not in measurements:
                raise ValueError("measurement was not started")
            elapsed = time.perf_counter_ns() - measurements.pop(label)
            print("[INPUT-TIMING] " + json.dumps({"phase": label, "wall_ns": elapsed}), flush=True)
        elif "wait_marker" in step:
            marker = step["wait_marker"]
            occurrences=step.get("occurrences",1)
            if not isinstance(occurrences,int) or not 1<=occurrences<=1024:
                raise ValueError("marker occurrences must be between 1 and 1024")
            poll_ms = step.get("poll_ms", 20)
            if not isinstance(poll_ms, int) or not 1 <= poll_ms <= 20:
                raise ValueError("marker poll interval must be between 1 and 20 ms")
            wait_deadline = min(deadline, time.monotonic() + float(step.get("timeout", 20)))
            while True:
                serial.pump()
                if serial.text[output_start:].count(marker)>=occurrences:
                    break
                if time.monotonic() >= wait_deadline:
                    raise RuntimeError(f"command action marker not seen: {marker!r}")
                time.sleep(poll_ms / 1000)
        elif "wait_drag_ready" in step:
            from dnd_matrix_trace import ready_to_drop
            spec = step["wait_drag_ready"]
            if (not isinstance(spec, dict) or set(spec) != {"case", "target_x"}
                    or type(spec["case"]) is not int or not 1 <= spec["case"] <= 1024
                    or type(spec["target_x"]) is not int or not 0 <= spec["target_x"] <= 4096):
                raise ValueError("invalid native drag readiness check")
            timeout = step.get("timeout", 15)
            if type(timeout) not in (int, float) or not 0 < timeout <= 45:
                raise ValueError("invalid drag readiness timeout")
            marker = f'[MATRIX] case {spec["case"]} ready'
            wait_deadline = min(deadline, time.monotonic() + timeout)
            while True:
                serial.pump()
                output = serial.text[output_start:]
                case_start = output.rfind(marker)
                if case_start >= 0 and ready_to_drop(output[case_start:], spec["target_x"]):
                    break
                if time.monotonic() >= wait_deadline:
                    raise RuntimeError(f"case {spec['case']}: target did not accept live drag at x={spec['target_x']}")
                time.sleep(0.02)
        elif "type_text" in step:
            # Slow software-rendered editors need realistic input pacing; keep
            # the existing terminal default and bound manifest overrides.
            interval = float(step.get("key_interval_ms", 50)) / 1000
            if not 0.05 <= interval <= 1:
                raise ValueError("key interval must be between 50 and 1000 ms")
            submit = step.get("submit", True)
            if not isinstance(submit, bool):
                raise ValueError("type_text submit must be a boolean")
            type_command(qmp, str(step["type_text"]), interval, submit)
        elif "delay_ms" in step:
            delay = float(step["delay_ms"]) / 1000
            if not 0 <= delay <= 5:
                raise ValueError("input action delay must be between 0 and 5000 ms")
            time.sleep(min(delay, max(0, deadline - time.monotonic())))
        elif "execute" in step:
            if step["execute"] == "screendump":
                path = Path(step["arguments"]["filename"])
                qmp.screendump(path if path.is_absolute() else REPO_ROOT / path)
                continue
            reply = qmp.execute(step["execute"], step.get("arguments"))
            if "error" in reply:
                raise RuntimeError(f"command action QMP failed: {reply['error']}")
            if step["execute"] == "set_link":
                if reply.get("return") != {}:
                    raise RuntimeError(f"QMP link command did not return an empty success object: {reply!r}")
                print("[QMP-LINK] " + json.dumps({"command":"set_link", "arguments":step.get("arguments"), "reply":reply["return"]}), file=sys.stderr, flush=True)
            if "expect_return_contains" in step:
                expected = step["expect_return_contains"]
                if not isinstance(expected, str) or not expected:
                    raise ValueError("QMP text assertion needs a nonempty string")
                observed = reply.get("return")
                if not isinstance(observed, str) or expected not in observed:
                    raise RuntimeError(f"QMP text assertion failed: {expected!r}, reply={reply!r}")
                print("[QMP-TEXT] " + json.dumps({"command": step["execute"], "arguments": step.get("arguments"), "reply": observed}), file=sys.stderr, flush=True)
        elif "relative_motion" in step:
            motion = step["relative_motion"]
            dx, dy = int(motion.get("x", 0)), int(motion.get("y", 0))
            repeat = int(motion.get("repeat", 1))
            interval = float(motion.get("interval", 0.03))
            if not (-127 <= dx <= 127 and -127 <= dy <= 127):
                raise ValueError("relative motion must fit a PS/2 packet (-127..127)")
            if not (1 <= repeat <= 1024 and 0 <= interval <= 1):
                raise ValueError("relative motion repeat/interval outside supported bounds")
            events = [{"type": "rel", "data": {"axis": axis, "value": value}}
                      for axis, value in (("x", dx), ("y", dy)) if value]
            for _ in range(repeat):
                if time.monotonic() >= deadline:
                    raise RuntimeError("relative motion exceeded command timeout")
                reply = qmp.execute("input-send-event", {"events": events})
                if "error" in reply:
                    raise RuntimeError(f"relative input injection failed: {reply['error']}")
                serial.pump()
                time.sleep(min(interval, max(0, deadline - time.monotonic())))
        else:
            raise ValueError(f"unknown command action: {step!r}")
    if measurements:
        raise ValueError("unfinished input measurement")


def resolve_ovmf() -> tuple[Path, Path]:
    """Find a same-directory, same-flavor OVMF CODE and VARS template."""
    override = os.environ.get("DUNIT_OVMF_DIR")
    if override == "":
        raise RuntimeError("DUNIT_OVMF_DIR must name a directory containing an OVMF pair")
    directories = (Path(override).expanduser().resolve(),) if override is not None else OVMF_DIRECTORIES
    for directory in directories:
        for code_name, vars_name in OVMF_PAIRS:
            code, vars_template = directory / code_name, directory / vars_name
            if code.is_file() and vars_template.is_file():
                return code, vars_template
    if override is not None:
        raise RuntimeError(f"No matching OVMF CODE/VARS pair in DUNIT_OVMF_DIR: {directories[0]}")
    raise RuntimeError("OVMF firmware not found for --uefi (install edk2-ovmf or set DUNIT_OVMF_DIR)")


def resolve_aavmf() -> tuple[Path, Path]:
    """AArch64 UEFI code and matching variable-store template."""
    directory = Path(os.environ.get("DUNIT_AAVMF_DIR", "/usr/share/AAVMF")).resolve()
    code, vars_template = directory / "AAVMF_CODE.fd", directory / "AAVMF_VARS.fd"
    if not code.is_file() or not vars_template.is_file():
        raise RuntimeError("install qemu-efi-aarch64 or set DUNIT_AAVMF_DIR to an AAVMF pair")
    return code, vars_template


def uefi_drive_arguments(firmware: tuple[Path, Path], workdir: Path) -> list[str]:
    code, vars_template = firmware
    vars_copy = workdir.absolute() / "ovmf-vars.fd"
    # Replace the previous copy rather than following an existing link or
    # retaining a mode inherited from an earlier run.
    with tempfile.TemporaryDirectory(dir=workdir, prefix=".ovmf-vars-") as folder:
        temporary = Path(folder) / "vars.fd"
        shutil.copyfile(vars_template, temporary)
        temporary.replace(vars_copy)
    code_arg, vars_arg = (str(path).replace(",", ",,") for path in (code, vars_copy))
    return [
        "-drive", f"if=pflash,format=raw,unit=0,readonly=on,file={code_arg}",
        "-drive", f"if=pflash,format=raw,unit=1,file={vars_arg}",
    ]


def nvme_drive_arguments(image: Path, block_size: int = 512, *, boot: bool = False) -> list[str]:
    filename = str(image).replace(",", ",,")
    namespace = (f"nvme-ns,bus=nvme0,drive=nvm,nsid=1,logical_block_size={block_size},"
                 "physical_block_size=4096")
    if boot:
        namespace += ",bootindex=1"
    return [
        "-drive", f"file={filename},format=raw,if=none,id=nvm",
        "-device", "nvme,id=nvme0,serial=DUNIT0001",
        "-device", namespace,
    ]


def write_error_config(image: Path, workdir: Path, sector: int) -> Path:
    """Inject one pre-write EIO at a bounded sector on a named test file."""
    info = image.lstat()
    if not stat.S_ISREG(info.st_mode) or image.resolve().is_relative_to("/dev"):
        raise ValueError("--disk-write-error-sector requires a regular image, not a device or symlink")
    if not 0 <= sector < info.st_size // 512:
        raise ValueError("--disk-write-error-sector lies outside the image")
    with tempfile.NamedTemporaryFile(mode="w", encoding="ascii", prefix="blkdebug-",
                                     suffix=".conf", dir=workdir, delete=False) as config:
        config.write('[inject-error]\nevent = "write_aio"\niotype = "write"\n'
                     f'sector = "{sector}"\nerrno = "5"\nonce = "on"\n')
        return Path(config.name).resolve()


def fault_drive_arguments(image: Path, config: Path, bus: str) -> list[str]:
    # Pass a structured block graph rather than embedding filenames in the
    # colon-delimited blkdebug URI or the comma-delimited -drive grammar.
    graph = json.dumps({
        "driver": "raw", "node-name": "dunit-fault",
        "file": {"driver": "blkdebug", "config": str(config),
                 "image": {"driver": "file", "filename": str(image.resolve())}},
    }, separators=(",", ":"))
    device = "ide-hd,bus=ide.0" if bus == "ahci" else "virtio-blk-pci,disable-modern=on,disable-legacy=off"
    return ["-blockdev", graph, "-device", f"{device},drive=dunit-fault,bootindex=1,werror=report"]


def legacy_virtio_drive_arguments(image: Path, drive_id: str, *, boot: bool = False) -> list[str]:
    filename = str(image).replace(",", ",,")
    device = f"virtio-blk-pci,drive={drive_id},disable-modern=on,disable-legacy=off"
    if boot:
        device += ",bootindex=1"
    return ["-drive", f"file={filename},format=raw,if=none,id={drive_id}", "-device", device]


def build_qemu_command(image: Path, is_disk: bool, accel: str, mem: str,
                       qmp_sock: Path, serial_log: Path, extra: list[str],
                       display: str = "none", qmp_transport: str = "unix",
                       vga: str = "std", disk_bus: str = "ahci",
                       write_fault: Path | None = None, arch: str = "x86_64") -> list[str]:
    cmd = [
        "qemu-system-aarch64" if arch == "aarch64" else "qemu-system-x86_64",
        "-no-reboot",
        "-m", mem,
        "-display", display,
        "-serial", f"file:{serial_log}",
        "-qmp", "stdio" if qmp_transport == "stdio" else f"unix:{qmp_sock},server,nowait",
    ]
    if arch == "aarch64":
        # Boot the same EFI medium under ARM firmware. No PC PIC/PS2/VGA.
        cmd += ["-machine", "virt,accel=tcg,acpi=off", "-cpu", "cortex-a72",
                "-nic", "none", "-device", "virtio-gpu-pci"]
        filename = str(image.resolve()).replace(",", ",,")
        if is_disk:
            cmd += ["-drive", f"if=none,id=boot,file={filename},format=raw,readonly=on",
                    "-device", "virtio-blk-pci,drive=boot,bootindex=1"]
        else:
            cmd += ["-device", "virtio-scsi-pci", "-drive",
                    f"if=none,id=boot,file={filename},format=raw,media=cdrom,readonly=on",
                    "-device", "scsi-cd,drive=boot,bootindex=1"]
        return cmd + extra
    if vga == "virtio-vga":
        cmd += ["-vga", "none", "-device", "virtio-vga,xres=1920,yres=1080"]
    elif vga == "virtio-gpu":
        cmd += ["-vga", "std", "-global", "VGA.vgamem_mb=32", "-device", "virtio-gpu-pci"]
    else:
        cmd += ["-vga", "std", "-global", "VGA.vgamem_mb=32"]
    if display != "none":
        # Interactive session: give the guest a smooth absolute pointer so the
        # user can click around without pointer-capture warping. Keyboard is the
        # default i8042 the kernel already drives. q35 has no USB by default, so
        # add an xHCI controller for the tablet to attach to.
        cmd += ["-device", "qemu-xhci", "-device", "usb-tablet"]

    if is_disk:
        if write_fault is not None:
            cmd += fault_drive_arguments(image, write_fault, disk_bus)
        elif disk_bus == "nvme":
            cmd += nvme_drive_arguments(image, boot=True)
        elif disk_bus == "virtio":
            cmd += legacy_virtio_drive_arguments(image, "dunitboot", boot=True)
        else:
            cmd += ["-drive", f"file={image},format=raw,if=ide", "-boot", "c"]
    else:
        cmd += ["-cdrom", str(image), "-boot", "d"]
    if accel == "kvm":
        cmd += ["-machine", "q35,accel=kvm", "-cpu", "host"]
    elif accel == "tcg":
        cmd += ["-machine", "q35,accel=tcg"]
    else:  # auto
        if os.access("/dev/kvm", os.W_OK):
            cmd += ["-machine", "q35,accel=kvm", "-cpu", "host"]
        else:
            cmd += ["-machine", "q35,accel=tcg"]
    cmd += extra
    return cmd


def trusted_entropy_arguments(extra_args: list[str], arch: str) -> list[str]:
    """Explicit host-backed VirtIO RNG for positive crypto test contracts only."""
    if arch != "x86_64":
        raise ValueError("trusted entropy test fixture currently requires x86_64")
    if any("virtio-rng" in arg or "rng-random" in arg or "rng-egd" in arg
           or "dunit-test-entropy" in arg for arg in extra_args):
        raise ValueError("trusted entropy test contract owns its single RNG fixture")
    return extra_args + ["-object", "rng-random,id=dunit-test-entropy,filename=/dev/urandom",
                         "-device", "virtio-rng-pci,rng=dunit-test-entropy"]


def network_peer_arguments(model: str, endpoints: tuple[str, ...]) -> list[str]:
    arguments = ["-nic", "none"]
    for index, endpoint in enumerate(endpoints):
        suffix = str(index) if len(endpoints) > 1 else ""
        network_id = f"dunit-test{suffix}"
        device = "virtio-net-pci" if model == "virtio-net-pci-modern" else model
        if suffix:
            device += f",id=dunit-nic{suffix}"
        device += f",netdev={network_id},mac=52:54:00:12:34:{0x56 + index:02x}"
        if model == "virtio-net-pci":
            device += ",disable-modern=on,disable-legacy=off"
        elif model == "virtio-net-pci-modern":
            device += ",disable-modern=off,disable-legacy=on"
        arguments += ["-netdev", f"socket,id={network_id},connect={endpoint}",
                      "-device", device]
    return arguments


def query_block_stats(qmp: Qmp, *, timeout: float | None = None) -> list[dict]:
    reply = (qmp.execute("query-blockstats") if timeout is None
             else qmp.execute("query-blockstats", timeout=timeout))
    if "return" not in reply:
        raise RuntimeError(f"query-blockstats failed: {reply}")
    return reply["return"]


def block_window_plan(output, declared, commands):
    if (output is None or not isinstance(declared, list) or not 1 <= len(declared) <= 3
            or any(type(command) is not str or not command.strip() for command in declared)
            or len(set(declared)) != len(declared) or declared != commands):
        raise ValueError("command block statistics require --block-stats-file and the exact "
                         "unique ordered block_stats_commands manifest")
    return tuple(declared)


def passive_block_window_actions(commands, actions):
    if not isinstance(actions, dict) or set(actions) != set(commands):
        raise ValueError("command block statistics require one passive wait per declared command")
    bounded = {}
    for command in commands:
        steps = actions[command]
        if not isinstance(steps, list) or len(steps) != 1 or not isinstance(steps[0], dict):
            raise ValueError("command block statistics require one passive wait per declared command")
        step = steps[0]
        marker, timeout = step.get("wait_marker"), step.get("timeout")
        if (set(step) != {"wait_marker", "timeout"} or type(marker) is not str
                or not marker.strip() or len(marker) > 160 or "\n" in marker or "\r" in marker
                or type(timeout) is not int or not 1 <= timeout <= 90):
            raise ValueError("command block statistics permit only a bounded passive wait_marker")
        bounded[command] = [{"wait_marker": marker, "timeout": timeout}]
    return bounded


class CommandBlockWindows:
    """Extra QMP reads for an explicit bounded command plan, never the default."""

    def __init__(self, qmp, commands, remaining):
        self.qmp = qmp
        self.commands = commands
        self.remaining = remaining
        self.windows = []
        self.report = {"capture_status": "not-complete", "command_windows_v1": self.windows}

    def start(self):
        if "before_commands" in self.report:
            raise RuntimeError("command block-statistics sequence already started")
        self.report["before_commands"] = self.snapshot()

    def snapshot(self):
        timeout = min(20.0, self.remaining())
        if timeout <= 0:
            raise RuntimeError("deadline exceeded before a command block-statistics snapshot")
        return query_block_stats(self.qmp, timeout=timeout)

    def begin(self, command):
        ordinal = len(self.windows)
        if ("before_commands" not in self.report or ordinal >= len(self.commands)
                or command != self.commands[ordinal] or (ordinal and "after" not in self.windows[-1])):
            raise RuntimeError("unexpected command block-statistics sequence")
        self.windows.append({"ordinal": ordinal, "command": command, "before": self.snapshot()})

    def end(self):
        if not self.windows or "after" in self.windows[-1]:
            raise RuntimeError("command block-statistics window was not started")
        self.windows[-1]["after"] = self.snapshot()

    def finish(self):
        if not self.windows or len(self.windows) != len(self.commands) or "after" not in self.windows[-1]:
            raise RuntimeError("incomplete command block-statistics sequence")
        if "after_commands" in self.report:
            raise RuntimeError("command block-statistics sequence already finished")
        self.report["after_commands"] = self.snapshot()
        self.report["capture_status"] = "complete"
        return self.report

    def retain(self, output, failure=None):
        report = dict(self.report)
        if failure is not None or report["capture_status"] != "complete":
            report["capture_status"] = "not-complete"
            report["capture_error"] = failure if failure is not None else "incomplete command capture"
        output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


def retain_command_block_windows(capture, output, result):
    if result.ok:
        if type(result.exit_code) is not int or result.exit_code != 0:
            failure = f"command block statistics require emulator exit code 0, got {result.exit_code!r}"
        elif capture.report["capture_status"] != "complete":
            failure = "command block-statistics capture is incomplete"
        else:
            failure = None
        if failure is not None:
            result.ok = False
            result.reason = f"{result.reason}; {failure}" if result.reason else failure
    else:
        failure = result.reason or "guest run did not complete"
    try:
        capture.retain(output, failure)
    except OSError as error:
        result.ok = False
        result.reason += f"; cannot save command block-statistics captures: {error}"


def run(args: argparse.Namespace) -> RunResult:
    if getattr(args, "net_browser_private", None) and not args.workdir:
        raise ValueError("private browser fixture requires an explicit --workdir")
    workdir = Path(args.workdir) if args.workdir else REPO_ROOT / "build"
    workdir.mkdir(parents=True, exist_ok=True)

    required, forbidden, run_defaults = load_markers(
        args.markers_file, args.require_marker, args.forbid_marker)
    expected_shutdown = run_defaults.get("guest_shutdown")
    if expected_shutdown is not None and expected_shutdown not in ("guest-reset", "guest-shutdown"):
        raise ValueError("guest_shutdown must be guest-reset or guest-shutdown")
    if expected_shutdown is not None and args.interactive:
        raise ValueError("guest_shutdown requires an automated run")
    host_reset = run_defaults.get("host_reset", False)
    if type(host_reset) is not bool:
        raise ValueError("host_reset must be boolean")
    if host_reset and (expected_shutdown is not None or args.interactive or not args.disk):
        raise ValueError("host_reset requires an automated disk run without guest_shutdown")
    block_stats_file = getattr(args, "block_stats_file", None)
    if block_stats_file is not None and (args.interactive or expected_shutdown is not None):
        raise ValueError("--block-stats-file requires an automated run stopped by the harness")
    # A markers manifest may define how to boot (config + commands). CLI flags
    # win; the manifest fills gaps so `--markers-file` alone is enough.
    if run_defaults.get("config") and args.config == DEFAULT_CONFIG and args.build:
        args.config = run_defaults["config"]
    if run_defaults.get("cmd") and not args.cmd:
        args.cmd = list(run_defaults["cmd"])
    block_commands = ()
    if getattr(args, "block_stats_command_windows", False):
        if (host_reset or args.interactive or expected_shutdown is not None or args.linger
                or args.screenshot or run_defaults.get("actions")):
            raise ValueError("command block statistics require only automated fixture commands")
        block_commands = block_window_plan(block_stats_file, run_defaults.get("block_stats_commands"), args.cmd)
        block_actions = passive_block_window_actions(block_commands, run_defaults.get("command_actions"))
    if run_defaults.get("scratch_disk_mib") and not args.scratch_disk:
        args.scratch_disk = int(run_defaults["scratch_disk_mib"])
    if run_defaults.get("scratch_bus") and args.scratch_bus == "ahci":
        args.scratch_bus = str(run_defaults["scratch_bus"])
    if run_defaults.get("uefi") and not args.uefi:
        args.uefi = bool(run_defaults["uefi"])
    disk_bus = getattr(args, "disk_bus", "ahci")
    if disk_bus == "nvme" and not ((args.disk or args.build_disk) and args.uefi):
        raise ValueError("--disk-bus nvme requires --disk or --build-disk with UEFI")
    if disk_bus == "virtio" and not (args.disk or args.build_disk):
        raise ValueError("--disk-bus virtio requires --disk or --build-disk")
    if run_defaults.get("vga") and getattr(args, "vga", "std") == "std":
        args.vga = str(run_defaults["vga"])
    fault_sector = getattr(args, "disk_write_error_sector", None)
    if fault_sector is not None and (not args.disk or disk_bus == "nvme" or args.interactive):
        raise ValueError("--disk-write-error-sector requires a regular AHCI/VirtIO --disk in automation")
    net_test = bool(getattr(args, "net_test", False) or run_defaults.get("net_test"))
    net_live = bool(getattr(args, "net_live", False) or run_defaults.get("net_live"))
    net_dhcp = bool(getattr(args, "net_dhcp", False) or run_defaults.get("net_dhcp"))
    installed_dhcp_phase = run_defaults.get("net_installed_dhcp")
    if installed_dhcp_phase not in (None,"seed","recover"):
        raise ValueError("unsupported installed network phase")
    net_installed_dhcp = installed_dhcp_phase is not None
    pbc_https_fixture = run_defaults.get("net_pbc_https")
    net_pbc_https = pbc_https_fixture is not None
    if net_pbc_https and (not isinstance(pbc_https_fixture,dict) or set(pbc_https_fixture) not in ({"fixture","mode"},{"fixture","mode","scratch"})
            or not isinstance(pbc_https_fixture["fixture"],str) or pbc_https_fixture["mode"] not in ("good","corrupt","redirect","source","source-corrupt","source-redirect","source-host-redirect","source-oversize","source-public","zlib-source","zlib-source-corrupt","github-source","github-bundle","github-http","github-host","github-repo","github-duplicate","github-loop","github-corrupt","github-oversize")):
        raise ValueError("unsupported package HTTPS fixture")
    pbc_https_scratch=None
    if net_pbc_https and "scratch" in pbc_https_fixture:
        scratch=pbc_https_fixture["scratch"]
        if not isinstance(scratch,str) or not args.iso or not args.workdir:
            raise ValueError("package HTTPS scratch requires explicit fixture ISO and workdir")
        pbc_https_scratch=Path(scratch)
        if (pbc_https_scratch.is_symlink() or not pbc_https_scratch.is_file()
                or not pbc_https_scratch.resolve().is_relative_to(Path(args.workdir).resolve())
                or not 0<pbc_https_scratch.stat().st_size<=1024*1024*1024):
            raise ValueError("package HTTPS scratch must be a bounded disposable regular file within workdir")

    net_dhcp_dns = run_defaults.get("net_dhcp_dns_handoff") is True
    net_static = bool(getattr(args, "net_static", False) or run_defaults.get("net_static"))
    net_socket = bool(getattr(args, "net_socket", False) or run_defaults.get("net_socket"))
    socket_profile = run_defaults.get("net_socket_profile", "full")
    if socket_profile not in ("full", "resource-graph") or (socket_profile != "full" and not net_socket):
        raise ValueError("unsupported net_socket_profile")
    net_dns = bool(getattr(args, "net_dns", False) or run_defaults.get("net_dns"))
    net_probe = bool(getattr(args, "net_probe", False) or run_defaults.get("net_probe"))
    net_dns_posix = bool(getattr(args, "net_dns_posix", False) or run_defaults.get("net_dns_posix"))
    net_listen = bool(getattr(args, "net_listen", False) or run_defaults.get("net_listen"))
    net_listen_posix = bool(getattr(args, "net_listen_posix", False) or run_defaults.get("net_listen_posix"))
    net_reno = bool(getattr(args, "net_reno", False) or run_defaults.get("net_reno"))
    net_reliability = bool(getattr(args, "net_reliability", False) or run_defaults.get("net_reliability"))
    net_link_recovery = bool(getattr(args, "net_link_recovery", False) or run_defaults.get("net_link_recovery"))
    net_dhcp_link_recovery = bool(getattr(args, "net_dhcp_link_recovery", False) or run_defaults.get("net_dhcp_link_recovery"))
    net_http = bool(getattr(args, "net_http", False) or run_defaults.get("net_http"))
    net_https = bool(getattr(args, "net_https", False) or run_defaults.get("net_https"))
    net_ipv6 = bool(getattr(args, "net_ipv6", False) or run_defaults.get("net_ipv6"))
    net_acceptance = bool(getattr(args, "net_acceptance", False) or run_defaults.get("net_acceptance"))
    net_browser = bool(getattr(args, "net_browser", False) or run_defaults.get("net_browser"))
    browser_private = getattr(args, "net_browser_private", None)
    worker_sha256 = getattr(args, "net_browser_private_worker_sha256", None)
    viewer_identity = getattr(args, "net_browser_private_viewer_identity_sha256", None)
    if (worker_sha256 is not None or viewer_identity is not None) and not browser_private:
        raise ValueError("private fixture digests require --net-browser-private")
    peers = sum((net_test, net_live, net_dhcp, net_installed_dhcp, net_pbc_https, net_dhcp_dns, net_static, net_socket, net_dns, net_probe, net_dns_posix, net_listen, net_listen_posix, net_reno, net_reliability, net_link_recovery, net_dhcp_link_recovery, net_http, net_https, net_ipv6, net_acceptance, net_browser, bool(browser_private)))
    if peers > 1:
        raise ValueError("choose one network test peer")
    if peers and block_commands:
        raise ValueError("command block statistics do not mix with network test peers")
    if net_installed_dhcp or net_pbc_https:
        image_path=Path(args.disk or args.iso) if (args.disk or args.iso) else None
        if (not image_path or not image_path.is_file() or image_path.is_symlink()
                or (net_installed_dhcp and not args.disk) or args.build_disk or args.build
                or args.interactive or args.variant or args.scratch_disk or args.qemu_arg or not args.uefi):
            raise ValueError("installed DHCP or package HTTPS peer requires one explicit regular disposable UEFI image")
    if peers and (args.interactive or args.variant or (args.disk and not (net_installed_dhcp or net_pbc_https)) or args.build_disk):
        raise ValueError("network peers require an automated developer ISO run")
    nic_model = getattr(args, "net_nic_model", None)
    if nic_model is not None and not peers:
        raise ValueError("--net-nic-model requires an isolated network test peer")
    nic_model = nic_model or "e1000"
    if net_test and nic_model != "e1000":
        raise ValueError("--net-test requires the 82540EM (e1000) NIC")
    extra_args = list(args.qemu_arg or [])
    witness_required = getattr(args, "require_kvm_witness", False)
    if witness_required and (
        sys.platform != "linux" or args.accel != "kvm" or args.interactive
        or not args.iso or str(Path(args.iso).resolve()) != args.iso
        or not args.pin_vcpus or not args.performance_record
        or extra_args not in ([], ["-nic", "none"])
        or peers or args.uefi or args.scratch_disk or host_reset or expected_shutdown
    ):
        raise ValueError("KVM witness requires a pinned, automated Linux KVM run of an explicit "
                         "absolute ISO with no extra QEMU arguments except -nic none")
    if witness_required and os.path.lexists(args.performance_record):
        raise ValueError("KVM witness requires a fresh performance record")
    if net_dhcp_dns:
        from net_dhcp_dns_handoff import BOOT
        fixed_overlay = REPO_ROOT / "tests/fixtures/net-dhcp-dns-handoff"
        overlay = args.initrd_overlay or (REPO_ROOT / str(run_defaults.get("initrd_overlay", "")))
        if (not args.workdir or nic_model != "e1000" or extra_args or args.scratch_disk
                or not (args.build or args.iso)):
            raise ValueError("DHCP/DNS handoff requires an explicit workdir, one isolated E1000 and --build or --iso")
        if args.image_profile != "full" or (args.build and
                (args.config != "limine_test_gui.conf" or overlay.resolve() != fixed_overlay.resolve())):
            raise ValueError("DHCP/DNS handoff requires the canonical GUI config and Full developer overlay")
        args.ready_marker = BOOT
    if peers and (
        any(arg.startswith("-") and arg.partition("=")[0].lstrip("-") in ("nic", "netdev", "net")
            for arg in extra_args)
        or any(flag in ("-device", "--device") and device.split(",", 1)[0] in NET_NIC_MODELS
               for flag, device in zip(extra_args, extra_args[1:]))
    ):
        raise ValueError("network peer owns its reference NIC and backend")
    if args.ready_marker == DEFAULT_READY_MARKER and run_defaults.get("ready_marker"):
        args.ready_marker = str(run_defaults["ready_marker"])
    if browser_private:
        from net_browser_private_transport import READY, markers, requires_sealed_iso
        requires_sealed_iso(args, run_defaults)
        private_required, private_forbidden = markers(browser_private)
        required.extend(private_required)
        forbidden.extend(private_forbidden)
        args.ready_marker = READY
    if args.initrd_overlay is None and run_defaults.get("initrd_overlay"):
        args.initrd_overlay = REPO_ROOT / str(run_defaults["initrd_overlay"])

    arch = getattr(args, "arch", "x86_64")
    # Positive entropy contracts must supply a real provider, not timing-only
    # compatibility bytes. Ordinary and explicitly unavailable/throttle lanes
    # are unchanged. TLS test peers exercise real crypto by definition.
    entropy_contract = run_defaults.get("trusted_entropy", False)
    if not isinstance(entropy_contract, bool):
        raise ValueError("trusted_entropy must be a boolean")
    if entropy_contract or net_https or net_pbc_https or net_ipv6 or net_acceptance or net_browser or bool(browser_private):
        if witness_required:
            raise ValueError("trusted entropy fixture cannot change a pinned KVM witness")
        extra_args = trusted_entropy_arguments(extra_args, arch)
        required.append(" trusted=ready source=")
    if arch == "aarch64":
        # Early EL1 only. Never silently reinterpret x86 hardware/session tests.
        if (not (args.disk or args.iso) or not args.uefi or args.accel == "kvm"
                or peers or args.cmd or args.interactive or args.scratch_disk or fault_sector is not None
                or run_defaults.get("actions") or args.ready_marker == DEFAULT_READY_MARKER):
            raise ValueError("AArch64 early boot needs an explicit --disk/--iso, --uefi and ARM readiness marker; no session or x86 peripherals")
        firmware = resolve_aavmf()
    else:
        firmware = resolve_ovmf() if args.uefi else None
    is_disk = False
    if args.build:
        if net_test:
            args.config = network_test_config(args.config, workdir)
        if run_defaults.get("smp_dispatch") is False:
            args.config = config_with_token(args.config, workdir / "up-config", "smp=off")
        image = build_iso(args.config, args.variant, args.initrd_overlay, args.image_profile)
    elif args.build_disk:
        image = build_disk(args.config, workdir)
        is_disk = True
    elif args.disk:
        image = Path(args.disk)
        is_disk = True
        if not image.is_file():
            return RunResult(ok=False, reason=f"disk image not found: {image}",
                             booted=False, iso=str(image))
    else:
        image = Path(args.iso) if args.iso else REPO_ROOT / "build" / "microkernel.iso"
        if not image.is_file():
            return RunResult(ok=False, reason=f"ISO not found: {image}",
                             booted=False, iso=str(image))
    viewer_index, viewer_captures = None, ()
    if browser_private:
        from net_browser_private_transport import verify_iso
        viewer_index = verify_iso(image, browser_private, worker_sha256, viewer_identity)
    qmp_sock = workdir / "qemu-qmp.sock"
    serial_log = workdir / "qemu-serial.log"
    for stale in (qmp_sock, serial_log):
        try:
            stale.unlink()
        except FileNotFoundError:
            pass

    display = args.display if getattr(args, "interactive", False) else "none"
    cpus = getattr(args, "cpus", None)
    if cpus is not None:
        if not 1 <= cpus <= 256:
            raise ValueError("--cpus must be between 1 and 256")
        if any(a == "-smp" or a.startswith("-smp=") for a in extra_args):
            raise ValueError("use --cpus or raw -smp, not both")
        extra_args += ["-smp", str(cpus)]
    # UEFI: prepend an OVMF pflash pair (CODE read-only, a writable VARS copy) so
    # the same image boots through its EFI path instead of SeaBIOS.
    if firmware is not None:
        extra_args += uefi_drive_arguments(firmware, workdir)
        print(f"[qemu_test] UEFI firmware: {firmware[0]}", file=sys.stderr)
    # A blank scratch disk lets the in-kernel installer self-test provision a
    # pristine target. On an ISO boot the CD is ATAPI (the AHCI driver skips it),
    # so an AHCI scratch is the only SATA disk and enumerates as sda; a virtio
    # scratch registers as vd0.
    if args.scratch_disk:
        scratch = workdir / "dunit-scratch.img"
        try:
            scratch.unlink()
        except FileNotFoundError:
            pass
        with open(scratch, "wb") as fh:
            fh.truncate(int(args.scratch_disk) * 1024 * 1024)
        if args.scratch_bus == "virtio":
            extra_args += legacy_virtio_drive_arguments(scratch, "dunitscratch")
        else:
            extra_args += ["-drive", f"file={scratch},format=raw,if=ide"]
        print(f"[qemu_test] blank scratch disk: {scratch} "
              f"({args.scratch_disk} MiB, bus={args.scratch_bus})", file=sys.stderr)
    if pbc_https_scratch is not None:
        extra_args += nvme_drive_arguments(pbc_https_scratch)
    qmp_transport = getattr(args, "qmp_transport", "unix")
    peer = None
    if peers:
        if net_ipv6:
            from net_ipv6_transport import NetIpv6Peer
            peer = NetIpv6Peer(workdir)
            peer.start()
            extra_args += network_peer_arguments(nic_model, (peer.endpoint0, peer.endpoint1))
        else:
            if net_acceptance:
                from net_acceptance_transport import NetAcceptancePeer
                peer = NetAcceptancePeer(workdir)
            elif net_browser:
                from net_browser_transport import NetBrowserPeer
                peer = NetBrowserPeer(workdir)
            elif browser_private:
                from net_browser_private_transport import PrivateBrowserPeer
                peer = PrivateBrowserPeer(workdir, browser_private)
            elif net_https:
                from net_https_transport import NetHttpsPeer
                peer = NetHttpsPeer(workdir)
            elif net_http:
                from net_http_transport import NetHttpPeer
                peer = NetHttpPeer(workdir)
            elif net_dhcp_link_recovery:
                from net_dhcp_link_recovery_transport import NetDhcpLinkRecoveryPeer
                peer = NetDhcpLinkRecoveryPeer(workdir)
            elif net_link_recovery:
                from net_link_recovery_transport import NetLinkRecoveryPeer
                peer = NetLinkRecoveryPeer(workdir)
            elif net_reliability:
                from net_reliability_transport import NetReliabilityPeer
                peer = NetReliabilityPeer(workdir)
            elif net_reno:
                from net_reno_transport import NetRenoPeer
                peer = NetRenoPeer(workdir)
            elif net_listen or net_listen_posix:
                from net_listen_transport import NetListenPeer
                peer = NetListenPeer(workdir)
            elif net_probe:
                from net_probe_transport import NetProbePeer
                peer = NetProbePeer(workdir)
            elif net_dns or net_dns_posix:
                from net_dns_transport import NetDnsPeer
                peer = NetDnsPeer(workdir, posix=net_dns_posix)
            elif net_socket:
                if socket_profile == "resource-graph":
                    from net_resource_graph_transport import ResourceGraphSocketPeer
                    peer = ResourceGraphSocketPeer(workdir)
                else:
                    from net_socket_transport import NetSocketPeer
                    peer = NetSocketPeer(workdir)
            elif net_static:
                from net_static_transport import NetStaticPeer
                peer = NetStaticPeer(workdir)
            elif net_dhcp_dns:
                from net_dhcp_dns_handoff import DhcpDnsPeer
                peer = DhcpDnsPeer(workdir, serial_log)
            elif net_pbc_https:
                if pbc_https_fixture["mode"]=="source-public":
                    from net_pbc_proxy_transport import SourcewareProxyPeer
                    peer=SourcewareProxyPeer(workdir)
                elif pbc_https_fixture["mode"].startswith("github-"):
                    from net_pbc_github_transport import PbcGithubPeer
                    peer=PbcGithubPeer(workdir,Path(pbc_https_fixture["fixture"]),pbc_https_fixture["mode"])
                else:
                    from net_pbc_https_transport import PbcHttpsPeer
                    peer = PbcHttpsPeer(workdir, Path(pbc_https_fixture["fixture"]), pbc_https_fixture["mode"])
            elif net_installed_dhcp:
                from net_installed_dhcp_transport import InstalledDhcpPeer
                peer = InstalledDhcpPeer(workdir, installed_dhcp_phase)
            elif net_dhcp:
                from net_dhcp_transport import NetDhcpPeer, NetDhcpPersistencePeer
                phase = run_defaults.get("dhcp_persistence")
                if phase is None:
                    peer = NetDhcpPeer(workdir, reboot=bool(run_defaults.get("dhcp_reboot")))
                else:
                    peer = NetDhcpPersistencePeer(workdir, phase)
            elif net_live:
                from net_live_transport import NetLivePeer
                peer = NetLivePeer(workdir)
            else:
                from net_test_transport import NetPeer
                peer = NetPeer(workdir)
            peer.start()
            extra_args += network_peer_arguments(nic_model, (peer.endpoint,))
    write_fault = None
    if fault_sector is not None:
        write_fault = write_error_config(image, workdir, fault_sector)
    qemu_cmd = build_qemu_command(image, is_disk, args.accel, args.mem, qmp_sock,
                                  serial_log, extra_args, display, qmp_transport,
                                  getattr(args, "vga", "std"), disk_bus, write_fault, arch)
    print("[qemu_test] launch:", " ".join(qemu_cmd), file=sys.stderr)

    metadata = None
    metadata_path = getattr(args, "performance_record", None)
    result = RunResult(ok=False, reason="", booted=False, iso=str(image))
    try:
        if witness_required:
            from kvm_witness import executable_identity

            witness_executable = executable_identity(qemu_cmd[0])
        if metadata_path:
            from performance_metadata import collect

            metadata = collect(REPO_ROOT, image, qemu_cmd, args.variant or args.image_profile)
        with (workdir / "qemu-stderr.log").open("wb") as qemu_stderr:
            launch_started = time.monotonic()
            proc = subprocess.Popen(
                qemu_cmd, cwd=REPO_ROOT, stderr=qemu_stderr,
                stdout=subprocess.PIPE if qmp_transport == "stdio" else subprocess.DEVNULL,
                stdin=subprocess.PIPE if qmp_transport == "stdio" else subprocess.DEVNULL,
                bufsize=0,
            )
    except BaseException:
        if peer is not None:
            peer.stop()
        raise
    hard_deadline = time.monotonic() + args.timeout
    qmp = (Qmp(qmp_sock, reader=proc.stdout, writer=proc.stdin)
           if qmp_transport == "stdio" else Qmp(qmp_sock))
    serial = SerialTail(serial_log)

    def remaining() -> float:
        return max(0.0, hard_deadline - time.monotonic())

    def force_quit(reason: str) -> None:
        result.reason = result.reason or reason
        try:
            qmp.quit()
        except Exception:
            pass
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.send_signal(signal.SIGKILL)
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            pass

    block_windows = CommandBlockWindows(qmp, block_commands, remaining) if block_commands else None
    try:
        qmp.connect(timeout=min(20.0, args.timeout))
        serial.open(timeout=min(20.0, args.timeout))
        vcpus = None
        if metadata is not None:
            cpus_reply = qmp.execute("query-cpus-fast")
            if isinstance(cpus_reply.get("return"), list):
                metadata["guest"]["emulator_vcpus"] = len(cpus_reply["return"])
            if getattr(args, "pin_vcpus", None):
                from performance_metadata import place_vcpus

                vcpus = place_vcpus(proc.pid, cpus_reply.get("return", []), args.pin_vcpus)
                metadata["guest"]["vcpu_host_cpus"] = args.pin_vcpus

        if args.interactive:
            # Human-in-the-loop mode: a real QEMU window is open on the user's
            # display. Do not inject keystrokes, do not force-quit on a timeout —
            # just keep the serial log flowing and wait until the user closes the
            # window (or Ctrl-C here). The serial log is still persisted for
            # post-session analysis.
            print("[qemu_test] interactive window open — poke the system by hand; "
                  "close the QEMU window (or Ctrl-C) to end.", file=sys.stderr)
            try:
                while proc.poll() is None:
                    serial.pump()
                    time.sleep(0.2)
            except KeyboardInterrupt:
                pass
            force_quit("interactive session ended")
            result.ok = True
            result.booted = True
            result.reason = "interactive session ended"
            return result

        # Wait for the terminal to be ready to accept keystrokes.
        boot_budget = min(args.boot_timeout, remaining())
        booted = serial.wait_for_marker(args.ready_marker, boot_budget)
        result.booted = booted
        result.boot_serial = serial.text
        if metadata is not None and booted:
            metadata["measurements"]["launch_to_ready_wall_ms"] = (
                time.monotonic() - launch_started
            ) * 1000
        if not booted:
            force_quit(
                f"boot marker {args.ready_marker!r} not seen in {boot_budget:.0f}s"
            )
            result.ok = False
            return result

        # The terminal drains its i8042 buffer right before the loop starts, so
        # give it a beat before typing or the first keystrokes get discarded.
        time.sleep(args.post_boot_delay)
        if witness_required:
            from kvm_witness import observe_live_kvm

            try:
                metadata["host"]["kvm_witness"] = observe_live_kvm(
                    proc, qemu_cmd, witness_executable, vcpus, args.pin_vcpus,
                )
            except (OSError, ValueError) as error:
                raise RuntimeError(f"required live KVM witness unavailable: {error}") from error
        if idle_seconds := getattr(args, "idle_vcpu_seconds", None):
            from performance_metadata import idle_vcpu_sample

            if remaining() <= idle_seconds:
                raise RuntimeError("insufficient run budget for idle vCPU measurement")
            metadata["measurements"]["idle_vcpus"] = idle_vcpu_sample(proc.pid, vcpus, idle_seconds)
        serial.pump()
        block_stats = None
        if block_windows is not None:
            block_windows.start()
        elif block_stats_file is not None:
            block_stats = {"before_commands": query_block_stats(qmp)}
        for command in args.cmd or []:
            if remaining() <= 1.0:
                result.reason = "hard timeout before running all commands"
                break
            if block_windows is not None:
                block_windows.begin(command)
            before = len(serial.text)
            type_command(qmp, command)
            cmd_budget = min(args.cmd_timeout, remaining())
            t0 = time.monotonic()
            actions = (block_actions[command] if block_windows is not None
                       else run_defaults.get("command_actions", {}).get(command, []))
            run_command_actions(qmp, serial, actions, before, t0 + cmd_budget)
            serial.collect_until_idle(args.settle, max(0, cmd_budget - (time.monotonic() - t0)))
            out = serial.text[before:]
            dur = time.monotonic() - t0
            result.commands.append(CommandResult(
                command=command,
                serial_output=out,
                duration_s=round(dur, 2),
                timed_out=(dur >= cmd_budget - 0.05),
            ))
            if block_windows is not None:
                block_windows.end()

        # Boot-scene waits can refer to this VM's startup output. Command waits
        # above remain scoped to their own launch.
        # The per-command budget applies only to command_actions above.
        if browser_private:
            if viewer_index is not None:
                from private_viewer_actions import run_scene
                viewer_captures = run_scene(
                    run_command_actions, qmp, serial, workdir=workdir, case=browser_private,
                    index=viewer_index, proof=peer.observation, deadline=hard_deadline,
                )
            run_command_actions(qmp, serial, [{"wait_marker": private_required[-1], "timeout": 60}],
                                0, hard_deadline)
            if not peer.wait_complete(remaining()):
                raise RuntimeError("private browser peer did not verify its expected wire exchange")
        elif net_ipv6 or net_link_recovery or net_dhcp_link_recovery or (net_pbc_https and run_defaults.get("actions")):
            # Carrier recovery and package-on-request peers finish only after
            # actual QMP input actions. Keep the same strict wire oracle.
            run_command_actions(qmp, serial, run_defaults.get("actions", []),
                                0, hard_deadline)
            if not peer.wait_complete(remaining()):
                raise RuntimeError("network peer did not complete the wire exchange")
        else:
            if (net_dhcp or net_installed_dhcp or net_pbc_https or net_dhcp_dns or net_static or net_socket or net_dns or net_probe or net_dns_posix or net_listen or net_listen_posix or net_reno or net_reliability or net_http or net_https or net_acceptance or net_browser) and not peer.wait_complete(remaining()):
                raise RuntimeError("network peer did not complete the wire exchange")
            run_command_actions(qmp, serial, run_defaults.get("actions", []),
                                0, hard_deadline)

        if args.screenshot:
            shot = Path(args.screenshot)
            if not shot.is_absolute():
                shot = workdir / shot
            qmp.screendump(shot)
            result.screenshot = str(shot)

        # Optionally linger until the hard timeout to keep collecting serial.
        if args.linger:
            end = min(hard_deadline, time.monotonic() + args.linger)
            while time.monotonic() < end:
                serial.pump()
                time.sleep(0.1)

        if block_stats is not None:
            block_stats["after_commands"] = query_block_stats(qmp)
            block_stats_file.write_text(json.dumps(block_stats, indent=2) + "\n", encoding="utf-8")
        elif block_windows is not None:
            block_windows.finish()

        if host_reset:
            # -no-reboot turns system_reset into the corresponding host
            # shutdown event. No power-control privilege is granted to the
            # guest, and the next run opens the same disk in a fresh QEMU.
            reset_reason = "host-qmp-system-reset"
            reply = qmp.execute("system_reset", timeout=remaining())
            if "error" in reply:
                raise RuntimeError(f"QMP system_reset failed: {reply['error']}")
            qmp.wait_for_shutdown(reset_reason, remaining(), guest=False)
            if proc.wait(timeout=remaining()) != 0:
                raise RuntimeError("QEMU returned a nonzero exit code after host reset")
            result.host_reset = reset_reason
        elif expected_shutdown is None:
            force_quit("completed")
        else:
            qmp.wait_for_guest_shutdown(expected_shutdown, remaining())
            if proc.wait(timeout=remaining()) != 0:
                raise RuntimeError("QEMU returned a nonzero exit code after guest shutdown")
            result.guest_shutdown = expected_shutdown
        result.ok = True
        if not result.reason:
            result.reason = "completed"
    except Exception as err:
        force_quit(f"error: {err}")
        result.ok = False
        result.reason = f"error: {err}"
    finally:
        kept_block_failure = block_windows is not None and not result.ok
        if kept_block_failure:
            retain_command_block_windows(block_windows, block_stats_file, result)
        if proc.poll() is None:
            force_quit("run stopped")
        serial.pump()
        qmp.close()
        if peer is not None:
            if browser_private:
                # The peer still owns an open reader: consume queued frames to
                # remote EOF before its local stop() builds the final receipt.
                if proc.poll() is None or not peer.wait_drained(2.0):
                    result.ok = False
                    result.reason += "; private peer did not drain within the shutdown budget"
            if net_dhcp_dns and (proc.poll() != 0 or not peer.wait_drained(2.0)):
                result.ok = False
                result.reason += "; DHCP/DNS handoff lacks clean emulator exit and remote EOF"
            if net_pbc_https and pbc_https_fixture["mode"].startswith("github-") and (
                    proc.poll()!=0 or not peer.wait_drained(2.0)):
                result.ok=False
                result.reason+="; release redirect peer did not drain before shutdown"
            result.network_test = peer.stop()
            if not result.network_test.get("ok", False):
                result.ok = False
                result.reason += "; network peer verification failed"
        if viewer_index is not None and result.ok:
            from private_viewer_actions import capture_receipt
            try:
                capture = capture_receipt(viewer_captures, serial.text)
                (workdir / "private-viewer-captures.json").write_text(json.dumps(capture, indent=2) + "\n")
            except (OSError, ValueError) as error:
                result.ok = False
                result.reason += f"; private Viewer captures: {error}"
        if net_dhcp_dns and result.ok:
            from net_dhcp_dns_handoff import verify_serial
            try:
                result.network_test["guest_pid"] = verify_serial(serial.text)
            except ValueError as error:
                result.ok = False
                result.reason += f"; {error}"
        result.full_serial_len = len(serial.text)
        result.exit_code = proc.returncode
        # Persist the full serial log alongside the run for later inspection.
        try:
            full_serial_log = workdir / "qemu-serial.full.log"
            full_serial_log.write_text(serial.text, encoding="utf-8")
            result.full_serial_log = str(full_serial_log)
        except OSError as error:
            result.ok = False
            result.reason += f"; cannot save full serial log: {error}"

        # Marker budget (M0): required markers must all appear and forbidden
        # markers must not. This is what ties a WORKING claim to real evidence.
        if required or forbidden:
            result.markers_checked = True
            text = serial.text
            result.missing_markers = [m for m in required if m not in text]
            result.forbidden_hits = forbidden_marker_hits(text, forbidden)
            if result.missing_markers or result.forbidden_hits:
                marker_reason = (
                    f"marker budget failed: {len(result.missing_markers)} missing, "
                    f"{len(result.forbidden_hits)} forbidden")
                # Keep an existing failure reason (e.g. boot failure) primary.
                if result.ok:
                    result.reason = marker_reason
                else:
                    result.reason = f"{result.reason}; {marker_reason}"
                result.ok = False

        if block_windows is not None and not kept_block_failure:
            retain_command_block_windows(block_windows, block_stats_file, result)

        if metadata is not None:
            if result.network_test is not None:
                metadata["network_test"] = result.network_test
            import re
            from performance_metadata import guest_cpu_state

            metadata["guest"].update(guest_cpu_state(serial.text))
            clock_state = re.search(r"\[CLOCK\] source=(\w+) resolution_ns=(\d+) event=([\w-]+)", serial.text)
            if clock_state:
                metadata["clock"].update(guest_source=clock_state[1], guest_resolution_ns=int(clock_state[2]), guest_timer_event=clock_state[3])
            metadata["measurements"]["run_wall_ms"] = (
                time.monotonic() - launch_started
            ) * 1000
            metadata["result"] = {
                "ok": result.ok,
                "reason": result.reason,
                "missing": result.missing_markers,
                "forbidden": result.forbidden_hits,
            }
            output = Path(metadata_path)
            output.parent.mkdir(parents=True, exist_ok=True)
            output.write_text(json.dumps(metadata, indent=2) + "\n")
    return result


def print_human(result: RunResult) -> None:
    print("=" * 72)
    print(f"ISO       : {result.iso}")
    print(f"Booted    : {result.booted}")
    print(f"Result    : {'OK' if result.ok else 'FAIL'} ({result.reason})")
    if result.guest_shutdown is not None:
        print(f"QMP exit  : {result.guest_shutdown}")
    if result.host_reset is not None:
        print(f"QMP exit  : {result.host_reset}")
    print(f"Serial log: {result.full_serial_log or 'unavailable'} ({result.full_serial_len} bytes)")
    if result.markers_checked:
        if not result.missing_markers and not result.forbidden_hits:
            print("Markers   : OK (marker budget satisfied)")
        else:
            print("Markers   : FAIL")
            for m in result.missing_markers:
                print(f"  MISSING required: {m!r}")
            for m in result.forbidden_hits:
                print(f"  FORBIDDEN seen  : {m!r}")
    if result.screenshot:
        print(f"Screenshot: {result.screenshot}")
    if not result.booted:
        print("-" * 72)
        print("BOOT SERIAL (tail):")
        print("\n".join(result.boot_serial.splitlines()[-40:]))
    for i, cmd in enumerate(result.commands, 1):
        print("-" * 72)
        flag = " [TIMED OUT]" if cmd.timed_out else ""
        print(f"[{i}] $ {cmd.command}  ({cmd.duration_s}s){flag}")
        text = cmd.serial_output.strip("\n")
        if text:
            print(text)
        else:
            print("(no serial output; builtins render to framebuffer only)")
    print("=" * 72)


def main() -> int:
    parser = argparse.ArgumentParser(
        description=__doc__,
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument("--arch", choices=("x86_64", "aarch64"), default="x86_64",
                        help="guest ISA (AArch64 is an early UEFI bring-up, not a desktop/session)")
    src = parser.add_mutually_exclusive_group()
    src.add_argument("--iso", help="path to an existing bootable ISO (cdrom boot)")
    src.add_argument("--disk", help="path to a raw bootable disk image (hdd boot)")
    src.add_argument("--build", action="store_true",
                     help="build the ISO with `make iso` before booting (needs xorriso)")
    src.add_argument("--build-disk", action="store_true",
                     help="build a raw bootable disk image and boot it (no xorriso needed)")
    parser.add_argument("--disk-bus", choices=("ahci", "virtio", "nvme"), default="ahci",
                        help="transport for --disk or --build-disk (NVMe requires --uefi)")
    parser.add_argument("--disk-write-error-sector", type=int, metavar="LBA",
                        help="test only: report a one-shot EIO before a write to this 512-byte disk sector")
    parser.add_argument("--initrd-overlay", type=Path, help="VFS overlay for a development --build")
    parser.add_argument("--variant", choices=("dwm", "minimal"),
                        help="build a release variant with --build, using its own profile and boot config")
    parser.add_argument("--config", default="limine_test_terminal.conf",
                        help="LIMINE_CONFIG for --build (default: terminal test config)")
    parser.add_argument("--cmd", action="append", metavar="COMMAND",
                        help="a terminal command to type (repeatable, in order)")
    parser.add_argument("--timeout", type=float, default=90.0,
                        help="hard wall-clock budget in seconds; VM is force-quit after (default 90)")
    parser.add_argument("--boot-timeout", type=float, default=60.0,
                        help="max seconds to wait for the terminal ready marker (default 60)")
    parser.add_argument("--cmd-timeout", type=float, default=15.0,
                        help="max seconds to collect output per command (default 15)")
    parser.add_argument("--settle", type=float, default=1.5,
                        help="treat a command as done after this many seconds of serial silence (default 1.5)")
    parser.add_argument("--post-boot-delay", type=float, default=1.5,
                        help="seconds to wait after the ready marker before typing (default 1.5)")
    parser.add_argument("--linger", type=float, default=0.0,
                        help="after commands, keep collecting serial for N seconds")
    parser.add_argument("--ready-marker", default=DEFAULT_READY_MARKER,
                        help="serial substring that means the terminal is ready")
    parser.add_argument("--screenshot", metavar="FILE.ppm",
                        help="grab a framebuffer screenshot (PPM) before shutdown")
    parser.add_argument(
        "--accel",
        choices=["auto", "kvm", "tcg"],
        default="auto",
        help="QEMU acceleration (default auto: kvm if /dev/kvm writable)",
    )
    parser.add_argument("--cpus", type=int, help="explicit guest vCPU count (1..256)")
    parser.add_argument("--pin-vcpus", help="host CPU IDs in guest vCPU order (Linux, requires --cpus and --performance-record)")
    parser.add_argument("--idle-vcpu-seconds", type=float,
                        help="sample Linux vCPU runtime before the first terminal command (requires --pin-vcpus)")
    parser.add_argument("--net-test", action="store_true",
                        help="attach the local bounded Ethernet test peer and reference E1000")
    parser.add_argument("--net-nic-model", choices=NET_NIC_MODELS,
                        help="NIC paired with an isolated network test peer (default: e1000)")
    parser.add_argument("--net-live", action="store_true",
                        help="attach the isolated userspace ARP/ICMP/UDP/DNS peer and reference E1000")
    parser.add_argument("--net-dhcp", action="store_true",
                        help="verify DHCP leases against an isolated server and reference E1000")
    parser.add_argument("--net-static", action="store_true",
                        help="verify static IPv4, gateway routing and conflict withdrawal over E1000")
    parser.add_argument("--net-socket", action="store_true",
                        help="verify outbound application UDP and TCP over isolated E1000")
    parser.add_argument("--net-dns", action="store_true",
                        help="verify outbound application DNS resolution over isolated E1000")
    parser.add_argument("--net-probe", action="store_true",
                        help="verify one endpoint operator diagnostics over an isolated local E1000 peer")
    parser.add_argument("--net-dns-posix", action="store_true",
                        help="verify C POSIX getaddrinfo DNS resolution over isolated E1000")
    parser.add_argument("--net-listen", action="store_true",
                        help="verify application TCP listen/accept and UDP bind over isolated E1000")
    parser.add_argument("--net-listen-posix", action="store_true",
                        help="verify C POSIX bind/listen/accept over isolated E1000")
    parser.add_argument("--net-dhcp-link-recovery", action="store_true",
                        help="ordinary virtual carrier loss/reconnect, legitimate DHCP re-acquisition and DNS change")
    parser.add_argument("--net-link-recovery", action="store_true",
                        help="ordinary virtual carrier down/up, active sockets, static route/DNS rebind")
    parser.add_argument("--net-reliability", action="store_true",
                        help="ordinary isolated stock-netd multi-MiB TCP, UDP, DNS and reconnect acceptance")
    parser.add_argument("--net-reno", action="store_true",
                        help="verify TCP Reno slow start and fast retransmit over isolated E1000")
    parser.add_argument("--net-http", action="store_true",
                        help="verify bounded HTTP/1.1 client over isolated E1000")
    parser.add_argument("--net-https", action="store_true",
                        help="verify TLS 1.3 HTTPS client, GetRandom CSPRNG and cert store over E1000")
    parser.add_argument("--net-ipv6", action="store_true",
                        help="verify dual-NIC IPv6 SLAAC/RA/RDNSS/DAD, TLS 1.3, Happy Eyeballs and failover over E1000")
    parser.add_argument("--net-browser", action="store_true",
                        help="verify isolated browser network service, GUI response viewer and crash/restart over E1000")
    parser.add_argument("--net-browser-private", choices=("fetch", "missing-trust", "close", "viewer-fetch", "viewer-close"),
                        help="verify the separately sealed one-session fixture over local E1000 only")
    parser.add_argument("--net-browser-private-worker-sha256",
                        help="exact unstripped fixture worker digest in the private ISO")
    parser.add_argument("--net-browser-private-viewer-identity-sha256",
                        help="exact three-binary identity digest for the real private Viewer cases")
    parser.add_argument("--qmp-transport", choices=("unix", "stdio"), default="unix",
                        help="QMP control channel; stdio uses local pipes without sockets")
    parser.add_argument("--block-stats-file", type=Path,
                        help="write QMP block device counters around the automated commands")
    parser.add_argument("--block-stats-command-windows", action="store_true",
                        help="diagnostic only: also snapshot each declared fixture command")
    parser.add_argument(
        "--performance-record",
        type=Path,
        help="write opt-in reproducibility and wall-time JSON",
    )
    parser.add_argument(
        "--require-kvm-witness", action="store_true",
        help="require a live Linux KVM descriptor and vCPU-affinity snapshot in --performance-record",
    )
    parser.add_argument("--mem", default="512M", help="guest RAM (default 512M)")
    parser.add_argument(
        "--workdir", help="where to place qmp socket / serial log (default build/)"
    )
    parser.add_argument(
        "--qemu-arg",
        action="append",
        help="extra raw argument passed to qemu (repeatable)",
    )
    from image_profile import PROFILES

    parser.add_argument(
        "--image-profile",
        choices=PROFILES,
        default="full",
        help="composition for a developer --build or the known profile of an existing --iso",
    )
    parser.add_argument("--scratch-disk", type=int, metavar="SIZE_MB",
                        help="attach a blank raw AHCI scratch disk of SIZE_MB MiB before "
                             "booting (for the installer self-test; enumerates as sda on an ISO boot)")
    parser.add_argument("--scratch-bus", choices=["ahci", "virtio"], default="ahci",
                        help="bus for --scratch-disk: ahci (if=ide -> sda) or virtio "
                             "(legacy virtio-blk-pci -> vd0); default ahci")
    parser.add_argument("--uefi", action="store_true",
                        help="boot under UEFI firmware (OVMF pflash) instead of the default "
                             "SeaBIOS; set DUNIT_OVMF_DIR to use a local CODE/VARS pair")
    parser.add_argument("--vga", choices=("std", "virtio-vga", "virtio-gpu"), default="std",
                        help="QEMU display device: std (Bochs VGA), virtio-vga, or std + virtio-gpu-pci")
    parser.add_argument("--json", action="store_true",
                        help="print the result as JSON instead of human text")
    parser.add_argument("--interactive", action="store_true",
                        help="open a real QEMU window for hands-on GUI testing: no keystroke "
                             "injection, no force-quit timeout; runs until you close the window")
    parser.add_argument("--display", default="gtk", choices=["gtk", "sdl"],
                        help="QEMU display backend for --interactive (default gtk)")
    parser.add_argument("--markers-file", metavar="FILE.json",
                        help="markers manifest (required/forbidden serial markers + run defaults); "
                             "run FAILS if any required marker is missing or any forbidden one appears")
    parser.add_argument("--require-marker", action="append", metavar="TEXT",
                        help="serial substring that must appear (repeatable); merged with --markers-file")
    parser.add_argument("--forbid-marker", action="append", metavar="TEXT",
                        help="serial substring that must NOT appear (repeatable); merged with --markers-file")
    args = parser.parse_args()

    if args.pin_vcpus is not None:
        if not sys.platform.startswith("linux") or args.interactive or not args.performance_record:
            parser.error("--pin-vcpus requires a Linux automated run with --performance-record")
        try:
            args.pin_vcpus = [int(cpu) for cpu in args.pin_vcpus.split(",")]
        except ValueError:
            parser.error("--pin-vcpus requires comma-separated host CPU IDs")
        if (len(set(args.pin_vcpus)) != args.cpus or len(args.pin_vcpus) != args.cpus
                or not set(args.pin_vcpus).issubset(os.sched_getaffinity(0))):
            parser.error("--pin-vcpus requires one distinct allowed host CPU per --cpus")
    if args.idle_vcpu_seconds is not None and (
        not args.pin_vcpus or not 0 < args.idle_vcpu_seconds <= 60
    ):
        parser.error("--idle-vcpu-seconds requires --pin-vcpus and a time in (0, 60]")
    if args.image_profile != "full" and (not (args.build or args.iso) or args.variant):
        parser.error("--image-profile requires a developer --build or an explicit --iso")
    if args.initrd_overlay and (not args.build or args.variant):
        parser.error("--initrd-overlay requires --build without a release --variant")
    if args.variant and not args.build:
        parser.error("--variant requires --build; use --iso to test an existing release image")
    if (not args.build and not args.build_disk and not args.iso and not args.disk
            and not (REPO_ROOT / "build" / "microkernel.iso").is_file()):
        parser.error("no image: pass --build, --build-disk, --iso, or --disk")

    result = run(args)
    if args.json:
        print(json.dumps(asdict(result), indent=2, ensure_ascii=False))
    else:
        print_human(result)
    return 0 if result.ok else 1


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except KeyboardInterrupt:
        print("\n[qemu_test] interrupted", file=sys.stderr)
        raise SystemExit(130)

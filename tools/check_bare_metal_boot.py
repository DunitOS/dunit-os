#!/usr/bin/env python3
"""Check one saved Dunit OS COM1 boot capture against the release markers."""

import argparse
import json
from pathlib import Path
import re

from qemu_test import DEFAULT_READY_MARKER, forbidden_marker_hits, load_markers


TOOLS = Path(__file__).resolve().parent
CONTRACTS = {"minimal": "minimal_markers.json", "dwm": "dwm_release_markers.json"}
BOOT_START = "[BOOT] START"
FIRMWARE = "[BOOT] firmware="
TERMINAL_MODE = "[BOOT] Starting terminal mode"
GUI_LAUNCH = "[GUI] launching /app/init"
DWM_PREFIX = [GUI_LAUNCH, "gui_server: shell font loaded (TTF)"]
DUFETCH_EXIT = "/app/dufetch returned code=0"
VFS_CLEAN = "[PROCESS-RUN] VFS handles clean"
CSI = re.compile(r"\x1b\[[0-?]*[ -/]*[@-~]")
SERIAL_VARIANTS = {
    "root@dunit:~# " + DEFAULT_READY_MARKER: DEFAULT_READY_MARKER,
    GUI_LAUNCH + " (userspace service manager)": GUI_LAUNCH,
}
BOOT_FAILURES = [
    "[BOOT] hhdm FAIL",
    "[BOOT] memmap FAIL",
    "[BOOT] framebuffer FAIL",
    "[BOOT] initrd payload unavailable",
    "[KERNEL] framebuffer FAIL",
]


def sequence_end(lines, markers, cursor=0):
    for marker in markers:
        try:
            cursor = lines.index(marker, cursor) + 1
        except ValueError:
            return None
    return cursor


def independent_end(lines, markers, cursor):
    # Concurrent workers do not have a fixed order, but every marker must
    # be an exact record after the ordered boot/font prefix.
    end = cursor
    for marker in markers:
        try:
            end = max(end, lines.index(marker, cursor) + 1)
        except ValueError:
            return None
    return end


def check_capture(text, firmware, edition):
    # Firmware terminal control codes can precede the first HAL line.
    lines = []
    for raw_line in text.splitlines():
        line = CSI.sub("", raw_line).strip()
        if line.startswith(("[STDOUT] gui_server:", "[STDOUT] [WELCOME] ", "[STDOUT] [WELCOME-INSTALLER] ")):
            line = line.removeprefix("[STDOUT] ")
        lines.append(SERIAL_VARIANTS.get(line, line))
    lines_present = set(lines)
    expected_firmware = FIRMWARE + firmware.upper()
    boot = [
        BOOT_START,
        "[BOOT] hhdm OK",
        "[BOOT] memmap OK",
        expected_firmware,
        "[BOOT] framebuffer OK",
        "[BOOT] initrd payload OK",
        "[BOOT] kernel handoff START",
        "[KERNEL] START",
        "[ OK ] Bootloader handoff complete",
        "[KERNEL] OK",
    ]
    release, forbidden, _ = load_markers(str(TOOLS / CONTRACTS[edition]), None, None)
    independent = []
    if edition == "minimal":
        ready = boot + [TERMINAL_MODE, DEFAULT_READY_MARKER]
        # The release budget uses a substring. Require the actual exit record
        # as a whole line so other process names or status codes cannot match.
        utility = ["[EXEC] " + DUFETCH_EXIT, VFS_CLEAN]
        release = [utility[0] if marker == DUFETCH_EXIT else marker for marker in release]
    else:
        ready = boot + DWM_PREFIX
        independent = [marker for marker in release if marker not in DWM_PREFIX]
        utility = []
        forbidden.append(TERMINAL_MODE)

    missing = [marker for marker in dict.fromkeys(ready + release) if marker not in lines_present]
    forbidden = forbidden_marker_hits("\n".join(lines), forbidden + BOOT_FAILURES)
    firmware_records = [line.removeprefix(FIRMWARE) for line in lines if line.startswith(FIRMWARE)]
    boot_starts = lines.count(BOOT_START)
    errors = []
    if boot_starts != 1:
        errors.append(f"expected one boot start, found {boot_starts}")
    if firmware_records != [firmware.upper()]:
        errors.append(f"expected one {firmware.upper()} firmware record")
    ready_end = sequence_end(lines, ready)
    if ready_end is not None:
        ready_end = independent_end(lines, independent, ready_end)
    serial_ready = ready_end is not None and not errors
    if ready_end is None and all(marker in lines_present for marker in ready + independent):
        errors.append("boot and readiness markers are out of order")

    utility_passed = None
    if utility:
        utility_passed = serial_ready and sequence_end(lines, utility, ready_end) is not None
        if serial_ready and not utility_passed and all(marker in lines_present for marker in utility):
            errors.append("dufetch exit and VFS cleanup must follow terminal readiness in order")
    return {
        "ok": serial_ready and utility_passed is not False and not (missing or forbidden or errors),
        "edition": edition,
        "expected_firmware": firmware.upper(),
        "firmware_records": firmware_records,
        "serial_ready": serial_ready,
        "dufetch_and_vfs_cleanup_observed": utility_passed,
        "display_output": "operator verification required",
        "physical_input": "operator verification required",
        "missing_markers": missing,
        "forbidden_markers": forbidden,
        "errors": errors,
    }


def main():
    parser = argparse.ArgumentParser(
        description=__doc__,
        epilog=("Capture from before power-on through the observed session. For Minimal, "
                "run 'exec /app/dufetch' at the terminal. Record visible output and "
                "physical input separately for both editions."),
    )
    parser.add_argument("capture", type=Path, help="complete serial log from one boot")
    parser.add_argument("--firmware", choices=("bios", "uefi"), required=True)
    parser.add_argument("--edition", choices=CONTRACTS, required=True)
    args = parser.parse_args()
    try:
        text = args.capture.read_text(encoding="utf-8", errors="replace")
    except OSError as error:
        parser.error(str(error))
    result = check_capture(text, args.firmware, args.edition)
    print(json.dumps(result, indent=2))
    return 0 if result["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())

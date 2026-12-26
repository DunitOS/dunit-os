"""Validate measured compositor counters; never infer work from frame pixels."""
from dataclasses import dataclass
import re

PREFIX = "[SCANOUT-WORK]"
STATS = ("frames", "cursor", "paints", "presents", "accepted", "direct_presents", "logical_pixels")
EVENTS = ("start", "overlay-open", "overlay-close", "promote", "demote", "direct-present")
RECORD = re.compile(
    r"(?:\[STDOUT\] )?\[SCANOUT-WORK\] seq=([0-9]{1,3}) event=([a-z-]+)"
    + "".join(fr" {key}=([0-9]{{1,20}})" for key in STATS)
    + r"(?: timed_presents=([0-9]{1,20}) present_ns=([0-9]{1,20}))?"
    + r"(?: repack_bytes=([0-9]{1,20}) legacy_requested_bytes=([0-9]{1,20}) legacy_accepted_bytes=([0-9]{1,20}))?"
    + r"(?: (rect|rects)=([0-9]{1,10}(?:,[0-9]{1,10}){3}(?:;[0-9]{1,10}(?:,[0-9]{1,10}){3}){0,15}) full=([01]) backing=(initial|replaced|same|retained))?"
)
NO_DRAW = "[SCANOUT-SCENE] 12 pointer moves without client draw"
RESTORED = "[SCANOUT-SCENE] restored 800x600"


@dataclass(frozen=True)
class Report:
    line: int
    event: str
    counts: dict[str, int]
    rect: tuple[int, ...] | None
    rects: tuple[tuple[int, ...], ...]
    full: bool | None
    backing: str | None
    timing: tuple[int, int] | None
    legacy: tuple[int, int, int] | None


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def delta(last, point):
    return {key: point.counts[key] - last.counts[key] for key in STATS}


def parse(serial, geometry):
    reports = []
    direct = overlay = False
    width, height = geometry
    for at, line in enumerate(serial.splitlines()):
        if PREFIX not in line:
            continue
        match = RECORD.fullmatch(line)
        require(match, "malformed scanout work record")
        seq, event, *values = match.groups()
        require(event != "overflow", "scanout work record limit exceeded")
        require(int(seq) == len(reports) < 32 and event in EVENTS, "missing or mixed scanout work records")
        counts = dict(zip(STATS, map(int, values[:len(STATS)])))
        require(all(v < 1 << 64 for v in counts.values()), "scanout work counter is out of range")
        samples, duration = values[len(STATS):len(STATS) + 2]
        timing = None if samples is None else (int(samples), int(duration))
        require(timing is None or all(v < 1 << 64 for v in timing), "scanout timing counter is out of range")
        legacy_fields = values[len(STATS) + 2:len(STATS) + 5]
        legacy = None if legacy_fields[0] is None else tuple(map(int, legacy_fields))
        require(legacy is None or timing is not None and all(v < 1 << 64 for v in legacy),
                "invalid guest legacy-present byte counters")
        fields = values[len(STATS) + 5:]
        if fields[0] is not None:
            kind, encoded, full_flag, backing = fields
            rects = tuple(tuple(map(int, item.split(","))) for item in encoded.split(";"))
            require((kind == "rect" and len(rects) == 1) or
                    (kind == "rects" and 2 <= len(rects) <= 16),
                    "invalid scanout work rectangle count")
            full = full_flag == "1"
            for x,y,w,h in rects:
                require(0 < w <= width - x and 0 < h <= height - y, "invalid scanout work rectangle")
            require(not full or rects == ((0,0,width,height),),
                    "full scanout work rectangle is not full")
            rect = rects[0] if len(rects) == 1 else None
        else:
            rect = full = backing = None
            rects = ()
        report = Report(at, event, counts, rect, rects, full, backing, timing, legacy)
        if reports:
            require(event != "start", "restarted scanout work sequence")
            change = delta(reports[-1], report)
            require(
                all(n >= 0 for n in change.values())
                and change["paints"] <= change["frames"]
                and change["cursor"] <= change["frames"]
                and change["direct_presents"] <= change["accepted"] <= change["presents"],
                "inconsistent scanout work counters",
            )
            previous_timing = reports[-1].timing
            require((timing is None) == (previous_timing is None),
                    "mixed scanout timing records")
            if timing is not None:
                timed = timing[0] - previous_timing[0]
                present_ns = timing[1] - previous_timing[1]
                require(0 <= timed <= change["accepted"] and present_ns >= 0
                        and (timed > 0 or present_ns == 0),
                        "inconsistent scanout timing counters")
            previous_legacy = reports[-1].legacy
            require((legacy is None) == (previous_legacy is None),
                    "mixed guest legacy-present byte records")
            if legacy is not None:
                repack, requested, accepted = (a - b for a, b in zip(legacy, previous_legacy))
                max_bytes = width * height * 4
                require(all(n >= 0 and n % 4 == 0 for n in (repack, requested, accepted))
                        and repack <= requested and accepted <= requested
                        and requested <= (change["presents"] - change["direct_presents"]) * max_bytes
                        and accepted <= (change["accepted"] - change["direct_presents"]) * max_bytes
                        and requested - accepted <= (change["presents"] - change["accepted"]) * max_bytes,
                        "inconsistent guest legacy-present byte counters")
            expected_area = sum(r[2]*r[3] for r in rects)
            require(
                change["direct_presents"] == int(bool(rects))
                and change["logical_pixels"] == expected_area
                and bool(rects) == (event in ("promote", "direct-present")),
                "scanout work transfer lacks a matching accepted submission",
            )
        else:
            require(event == "start" and not any(counts.values()) and not rects,
                    "no initial scanout work record")
            require(timing is None or timing == (0, 0), "nonzero initial scanout timing counters")
            require(legacy is None or legacy == (0, 0, 0), "nonzero initial legacy-present byte counters")
        # Overlay edges are emitted before work; a following demote may
        # therefore share the opening frame, but cannot occur after it closes.
        if event == "overlay-open":
            require(not overlay, "duplicate scanout overlay opening")
            overlay = True
        elif event == "overlay-close":
            require(overlay and not direct, "invalid scanout overlay closing")
            overlay = False
        elif event == "promote":
            require(not direct and not overlay and full and backing == "initial", "invalid scanout promotion")
            direct = True
        elif event == "demote":
            require(direct, "scanout demotion without active direct scanout")
            direct = False
        elif event == "direct-present":
            require(direct and not overlay, "direct presentation outside active scanout")
            require(backing in ("replaced", "same", "retained"), "invalid active scanout backing relation")
        reports.append(report)
    require(reports, "missing opt-in scanout work records")
    require(not direct and not overlay, "unfinished scanout transition")
    return reports


def guest_present_timing(last, point):
    """Describe elapsed time around successful display calls, not scanout."""
    accepted = point.counts["accepted"] - last.counts["accepted"]
    if point.timing is None:
        return {"status": "unmeasured", "accepted_calls": accepted}
    measured = point.timing[0] - last.timing[0]
    duration = point.timing[1] - last.timing[1]
    return {
        "status": "no-calls" if accepted == 0 else "measured" if measured == accepted else "incomplete",
        "accepted_calls": accepted,
        "measured_calls": measured,
        "measured_elapsed_ns": duration,
    }


def guest_legacy_copy(last, point):
    """Report one actual compositor copy site and distinct syscall payloads."""
    if point.legacy is None:
        return {"status": "unmeasured"}
    repack, requested, accepted = (a - b for a, b in zip(point.legacy, last.legacy))
    return {
        "status": "measured",
        "compositor_repack_copy_bytes": repack,
        "legacy_requested_payload_bytes": requested,
        "legacy_accepted_requested_payload_bytes": accepted,
    }


def evidence(serial, backend, scroll, geometry, characterize=False):
    """Capsule reports exact quantities plus explicit open reasons.

    Characterization still demands the measured paint/publication of a real
    overlay and a well-formed trace. Only optional fast-path proof may remain
    open; missing scene evidence cannot become a characterization pass.
    """
    reports = parse(serial, geometry)
    overlay_open = [r for r in reports if r.event == "overlay-open"]
    overlay_close = [r for r in reports if r.event == "overlay-close"]
    promote = [r for r in reports if r.event == "promote"]
    demote = [r for r in reports if r.event == "demote"]
    reasons = []
    timing_phases = {"recorded_window": guest_present_timing(reports[0], reports[-1])}
    copy_phases = {"recorded_window": guest_legacy_copy(reports[0], reports[-1])}
    result = {"events": len(reports), "logical_pixels": reports[-1].counts["logical_pixels"],
              "guest_present_call_timing": timing_phases, "guest_legacy_present_copy": copy_phases,
              "qualification": "open", "open": reasons}

    def check(ok, reason):
        if not ok:
            reasons.append(reason)
            require(characterize, reason)
        return ok

    require(backend in ("bochs", "virtio"), "unknown scanout work backend")
    if backend == "bochs":
        total = reports[-1].counts
        require(not promote and not demote
                and all(total[key] == 0 for key in ("cursor", "direct_presents", "logical_pixels")),
                "Bochs reported direct transfer or hardware cursor")
    require(len(overlay_open) == len(overlay_close) == 1
            and overlay_open[0].line < overlay_close[0].line,
            "no unique ordered overlay work phase")
    opening, closing = overlay_open[0], overlay_close[0]
    overlay_work = delta(opening, closing)
    timing_phases["overlay"] = guest_present_timing(opening, closing)
    copy_phases["overlay"] = guest_legacy_copy(opening, closing)
    require(overlay_work["paints"] > 0 and overlay_work["accepted"] > 0,
            "overlay phase did not paint and publish")
    if backend == "bochs" and closing.legacy is not None:
        require(copy_phases["overlay"]["legacy_accepted_requested_payload_bytes"] > 0,
                "Bochs overlay published without accepted legacy framebuffer payload")
    if backend == "virtio":
        result["same_backing_partial"] = {
            "status": "open",
            "observed": False,
            "reason": "No qualifying same-backing partial transfer was observed.",
        }
        if check(promote and promote[0].line < opening.line,
                 "no initial promotion before the pointer window"):
            pointer = delta(promote[0], opening)
            result["cursor_only"] = pointer
            timing_phases["cursor_only"] = guest_present_timing(promote[0], opening)
            copy_phases["cursor_only"] = guest_legacy_copy(promote[0], opening)
            marker = [i for i, line in enumerate(serial.splitlines()) if NO_DRAW in line]
            check(len(marker) == 1 and promote[0].line < marker[0] < opening.line,
                  "client pointer witness outside the measured window")
            check(pointer["cursor"] > 0 and pointer["frames"] > 0
                  and all(pointer[key] == 0 for key in
                          ("paints", "presents", "accepted", "direct_presents", "logical_pixels")),
                  "pointer-only interval did not prove hardware-only motion")
        if check(len(promote) == 2 and len(demote) == 2
                 and promote[0].line < opening.line < demote[0].line
                 < closing.line < promote[1].line < demote[1].line,
                 "direct scanout did not promote, demote and re-promote in scene order"):
            updates = [r for r in reports if promote[1].line < r.line < demote[1].line
                       and r.event == "direct-present"]
            restored = [i for i, line in enumerate(serial.splitlines()) if RESTORED in line]
            if check(len(updates) == 1 and len(restored) == 1 and updates[0].line < restored[0],
                     "scroll did not submit exactly one direct update before restore"):
                update = updates[0]
                timing_phases["scroll_submission"] = guest_present_timing(promote[1], update)
                copy_phases["scroll_submission"] = guest_legacy_copy(promote[1], update)
                result["scroll_rectangle"] = update.rect
                result["scroll_backing"] = update.backing
                result["scroll_full"] = update.full
                if update.backing == "replaced":
                    width, height = geometry
                    check(update.full is True and update.rect == (0, 0, width, height),
                          "replacement scroll backing did not receive a full transfer")
                    result["same_backing_partial"]["reason"] = (
                        "The observed scroll used a replacement backing; same-backing partial remains unobserved."
                    )
                elif update.backing == "retained":
                    # This scene was specifically designed to qualify a
                    # same-active-resource scroll, not an earlier cached one.
                    check(update.full is False and update.rect == scroll,
                          "retained scroll backing did not receive exactly the expected partial rectangle")
                    result["same_backing_partial"]["reason"] = (
                        "The scroll resumed an earlier mapping; same-active-backing partial remains unobserved."
                    )
                elif check(update.full is False and update.rect == scroll,
                           "retained scroll backing did not receive exactly the expected partial rectangle"):
                    result["same_backing_partial"] = {"status": "passed", "observed": True}
    if not reasons:
        result["qualification"] = "passed"
    return result


def platform(metadata, serial, backend):
    """Match the pinned scene, rather than compare counters from mixed guests."""
    guest = metadata.get("guest", {})
    command = guest.get("qemu_command", [])
    require(isinstance(command, list) and all(isinstance(s, str) for s in command),
            "invalid recorded QEMU command")
    def options(flag):
        return [v for k, v in zip(command, command[1:]) if k == flag]
    qemu = metadata.get("tools", {}).get("qemu")
    mode = guest.get("machine")
    storage = options("-drive")
    code = [d for d in storage if d.startswith("if=pflash,format=raw,unit=0,readonly=on,file=")]
    virtual = [d for d in storage if d.startswith("if=pflash,format=raw,unit=1,file=")]
    devices = ["qemu-xhci", "usb-tablet"]
    if backend == "virtio":
        devices.append("virtio-vga,xres=1920,yres=1080")
    require(
        isinstance(qemu, str) and qemu and mode in ("q35,accel=tcg", "q35,accel=kvm")
        and options("-machine") == [mode] and options("-m") == ["768M"]
        and all(guest.get(key) == 4 for key in
                ("requested_vcpus", "emulator_vcpus", "kernel_online_cpus", "dispatch_cpus"))
        and options("-smp") == ["4"] and len(options("-cdrom")) == 1
        and options("-nic") == ["none"]
        and not any(arg.startswith("-") and arg.split("=", 1)[0].lstrip("-") in ("net", "netdev")
                    for arg in command)
        and options("-vga") == ["std" if backend == "bochs" else "none"]
        and sorted(options("-device")) == sorted(devices)
        and len(storage) == 2 and len(code) == len(virtual) == 1
        and "[BOOT] firmware=UEFI" in serial.splitlines(),
        "scanout work does not match the pinned UEFI/no-network display scene",
    )
    return mode, code[0], qemu

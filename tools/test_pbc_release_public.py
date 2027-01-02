#!/usr/bin/env python3
"""Public HTTPS release qualification on the actual, pinned opt-in stock ISOs.

This is a release gate, not a local fixture or a build recipe. It is allowed
only on the ordinary GitHub-hosted CI runner. No proxy/peer, data disk,
forwarding, package activation, or new trust configuration is involved.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from check_image_profile import check_iso
from image_profile import ROOT
from pbc_github_source_profile import ROUTE, ROOTS, ROOTS_SHA, source_fetch_files
from test_pbc_release import manifest as offline_manifest
from test_dwm_release_network import DESKTOP_READY, PRESENT, PROMPT

PROFILES = ("minimal", "dwm")
RELATIVE_ISOS = {profile: f"build/dunit_{profile}.iso" for profile in PROFILES}
READY = "[INIT] live-terminal: shell ready"
VOLATILE = "[DUNIT-ROOT] live-terminal persist=volatile; no disk mount"
DHCP = "[NETD] DHCP bound 10.0.2.15"
ENTROPY = " trusted=ready source="
NETD_GRANT = "[INIT] netd: network grant delivered"
NETD_SPAWN = "[INIT] netd: spawn pid="
REQUEST = "[PBC-SOURCE] requesting sealed HTTPS fetcher"
ADMIT = "[INIT] pbc-fetcher: Live source requested"
GRANT = "[INIT] pbc-fetcher: network grant delivered"
SPAWN = "[INIT] pbc-fetcher: spawn pid="
OUTBOUND = "[PBC-FETCH] outbound capability only"
REDIRECT = "[PBC-FETCH] reviewed GitHub Release redirect admitted (one hop)"
FETCH = "[PBC-FETCH] HTTPS verified 810029 bytes, fresh /tmp/pbc-net-inbox/bzip2-source.tar.gz; no activation"
RESULT = "[INIT] pbc-fetcher: Live result recorded"
DONE = "pbc: verified source bzip2, 810029 bytes at /tmp/pbc-net-inbox/bzip2-source.tar.gz; not installed"
VERIFY = "pbc: verified bzip2 source archive, 810029 bytes; not installed"
REPEAT = "pbc: Live source inbox not fresh"
DENIED = "pbc: no reviewed HTTPS source route for this package"
STOP = "[INIT] live-terminal: stopped"
INIT_EXIT = "[EXEC] /app/init returned code=0"
CLEAN = "[PROCESS-RUN] VFS handles clean"
DMA_RETIRED = "[NET:e1000] reset, BME off, ring pointers clear; DMA retired"
DWM_AFTER = "[STDOUT] DUNIT_PBC_PUBLIC_DESKTOP_READY"
SOURCE_BYTES = 810029
# Commands are exactly the stock release-discovery CLI, no mutation or
# arbitrary site/URL. The second fetch must fail without another admission.
CASES = (
    ("pbc --fetch-source zlib", DENIED, 1),
    ("pbc --fetch-source bzip2", DONE, 0),
    ("pbc --verify-source bzip2 /tmp/pbc-net-inbox/bzip2-source.tar.gz", VERIFY, 0),
    ("pbc --fetch-source bzip2", REPEAT, 1),
)
COMMON_REQUIRED = (
    DHCP, ENTROPY, NETD_GRANT, NETD_SPAWN, REQUEST, ADMIT, GRANT, SPAWN,
    OUTBOUND, REDIRECT, FETCH, RESULT, DONE, VERIFY, REPEAT, DENIED,
    "[INIT] pbc-fetcher: exited cleanly (code 0)",
    "[INIT] pbc-fetcher: stopped (restart policy)",
)
COMMON_FORBIDDEN = (
    "[PANIC]", "[USER-FAULT]", "[BOOT-GPT] candidate", "[DUNITFS] auto-mounted",
    "Persistent filesystem mounted at /persist", "[PROCESS-RUN] VFS handles leaked",
    "[PBC-FETCH] refused", "[PBC-FETCH] GitHub Release redirect policy refused",
    "[PBC-FETCH] response identity, size or digest refused", "[PBC-LIVE]",
    "[PBC-MANAGED]", "[PBC-NATIVE-BUILD]", "[INSTALL] transaction committed",
    "[INSTALL-PRESERVE] both GPT copies committed", "retirement uncertain",
    "network grant failed", "dsh: command not found: pbc",
)
# Fail closed on any suspected signed query, including URL/JSON encoding.
# Never try to print a substring of a signed asset URL or its parameter values.
SENSITIVE = re.compile(
    rb"release-assets\.githubusercontent\.com[^\r\n \"\\]*(?:\?|%3f|\\u003f)"
    rb"|(?:[?&]|%3f|%26|\\u003f|\\u0026)(?:sig|signature|jwt|x-amz-signature|x-ms-signature)"
    rb"(?:=|%3d|\\u003d)"
    rb"|\b(?:jwt|x-amz-signature|x-ms-signature)(?:=|%3d|\\u003d)",
    re.IGNORECASE,
)
RAW_DIAGNOSTICS = (
    "markers.json", "result.json", "stderr.log",
    "qemu-serial.log", "qemu-serial.full.log",
)


def require(condition, message):
    if not condition:
        raise ValueError(message)


def sha(path: Path) -> str:
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def write_json(path: Path, payload) -> None:
    path.write_text(json.dumps(payload, indent=2, sort_keys=True) + "\n")


def regular(path: Path) -> bool:
    return path.is_file() and not path.is_symlink() and not path.resolve().is_relative_to("/dev")


def release_pins(pins: Path, root: Path) -> dict[str, str]:
    require(regular(pins) and pins.resolve() == root/"build/release-image-pins.txt",
            "expected original release-image-pins.txt")
    values = {}
    for line in pins.read_text(encoding="ascii").splitlines():
        # sha256sum emits exactly two spaces before the relative file name.
        match = re.fullmatch(r"([0-9a-f]{64})  (build/dunit_(minimal|dwm)\.iso)", line)
        require(match is not None, "malformed release pin")
        digest, relative, profile = match.groups()
        require(relative == RELATIVE_ISOS[profile] and profile not in values,
                "duplicate or unexpected release pin")
        values[profile] = digest
    require(set(values) == set(PROFILES), "both release ISO pins are required")
    return values


def verify_release_iso(iso: Path, profile: str, pins: dict[str, str], root: Path) -> str:
    require(profile in PROFILES and regular(iso) and iso.resolve() == root/RELATIVE_ISOS[profile],
            "public gate requires the actual stock release ISO")
    actual = sha(iso)
    require(actual == pins[profile], "stock release ISO digest changed")
    return actual


def source_pin(root: Path) -> dict:
    # The release packer/verifier uses this same exact, digest-pinned route
    # and one-root DCRT; never take a caller-selected URL or different anchor.
    sealed = source_fetch_files(root)
    lines = sealed[ROUTE].decode("ascii").splitlines()
    require(len(lines) == 4 and lines[0] == "DUNIT-PBC-SOURCE-FETCH-V1"
            and lines[1] == "url=https://github.com/DunitOS/Dunit-PB/releases/download/source-bzip2-1.0.8-ab5a0317/bzip2-1.0.8.tar.gz"
            and lines[2] == f"size={SOURCE_BYTES}" and lines[3] ==
            "sha256=ab5a03176ee106d3f0fa90e381da478ddae405918153cca248e682cd0c4a2269",
            "unexpected sealed source pin")
    require(len(sealed[ROOTS]) == 1451 and hashlib.sha256(sealed[ROOTS]).hexdigest() == ROOTS_SHA,
            "unexpected PBC-private X1 trust")
    return {"source_bytes": SOURCE_BYTES, "source_sha256": lines[3][7:],
            "roots_sha256": ROOTS_SHA, "fixed_route": lines[1][4:]}


def entry_prefix(profile: str, work: Path) -> list:
    # Reuse the already-qualified offline gate's ordinary entry actions.
    # This includes the normal Minimal console commands or actual DWM dock
    # click and Terminal prompt. Discard its PBC-specific offline cases only.
    offline = offline_manifest(profile, work, source_fetch=True)["run"]["actions"]
    first = [i for i, action in enumerate(offline) if action.get("type_text") == "pbc -s FFprobe"]
    require(len(first) == 1, "stock PBC entry action boundary changed")
    prefix = offline[:first[0]]
    require(not any(action.get("type_text", "").startswith("pbc ") for action in prefix),
            "unexpected PBC entry action")
    if profile == "dwm":
        wait_markers = [action.get("wait_marker") for action in prefix]
        require(PRESENT in wait_markers and PROMPT in wait_markers,
                "stock DWM Terminal entry missing")
    else:
        require(any(action.get("type_text") == "dufetch" for action in prefix),
                "stock Minimal entry missing")
    return prefix


def type_action(command: str, marker: str, timeout: int = 120) -> list:
    return [{"type_text": command, "key_interval_ms": 90},
            {"wait_marker": marker, "timeout": timeout}, {"delay_ms": 650}]


def marker_plan(profile: str, work: Path) -> dict:
    require(profile in PROFILES, "invalid release profile")
    file = "minimal_live_markers.json" if profile == "minimal" else "dwm_release_markers.json"
    baseline = json.loads((ROOT/"tools"/file).read_text())
    actions = entry_prefix(profile, work)
    actions += [{"wait_marker": DHCP, "timeout": 120}, {"delay_ms": 2500}]
    for command, marker, _ in CASES:
        actions += type_action(command, marker)
    required = baseline["required"] + list(COMMON_REQUIRED)
    forbidden = baseline["forbidden"] + list(COMMON_FORBIDDEN)
    if profile == "minimal":
        actions += type_action("exit", STOP)
        required += [READY, VOLATILE, STOP, INIT_EXIT, CLEAN, DMA_RETIRED]
        ready = READY
    else:
        # Keep the ordinary desktop alive. Reaching a new command in its
        # Terminal after the one-shot fetch is the session outcome, not a
        # fabricated exit of PID 1 or a deliberate netd retirement.
        actions += type_action("echo DUNIT_PBC_PUBLIC_DESKTOP_READY", DWM_AFTER)
        required += [DESKTOP_READY, PRESENT, PROMPT, DWM_AFTER]
        forbidden += ["[GUI] init exited", "[EXEC] /app/init returned", STOP, DMA_RETIRED]
        ready = DESKTOP_READY
    return {"run": {"ready_marker": ready, "actions": actions, "trusted_entropy": True},
            "required": sorted(set(required)), "forbidden": sorted(set(forbidden))}


def qemu_argv(iso: Path, lane: Path, markers: Path, profile: str) -> list[str]:
    return [sys.executable, str(ROOT/"tools/qemu_test.py"), "--iso", str(iso),
            "--uefi", "--accel", "tcg", "--cpus", "2", "--mem", "1024M",
            "--qmp-transport", "stdio", "--workdir", str(lane),
            "--markers-file", str(markers), "--ready-marker",
            READY if profile == "minimal" else DESKTOP_READY,
            "--post-boot-delay", "3", "--boot-timeout", "240", "--timeout", "480",
            "--cmd-timeout", "120", "--json",
            "--qemu-arg=-nic", "--qemu-arg=none",
            "--qemu-arg=-netdev", "--qemu-arg=user,id=pbc-public",
            "--qemu-arg=-device", "--qemu-arg=e1000,netdev=pbc-public",
            "--qemu-arg=-rtc", "--qemu-arg=base=utc"]


def ordered(serial: str, markers: list[str]) -> None:
    require(all(marker in serial for marker in markers), "missing ordered native marker")
    positions = [serial.index(marker) for marker in markers]
    require(positions == sorted(set(positions)), "native evidence ordering mismatch")


def unique_pid(serial: str, marker: str) -> int:
    require(serial.count(marker) == 1, "missing or repeated native spawn")
    match = re.search(re.escape(marker) + r"(\d+)\b", serial)
    require(match is not None and int(match.group(1)) > 0, "invalid native process identity")
    return int(match.group(1))


def unique_wait(serial: str, pid: int, kind: int, code: int) -> re.Match:
    matches = list(re.finditer(rf"\[WAIT\] pid={pid} kind=(\d+) code=(-?\d+)\b", serial))
    require(len(matches) == 1 and tuple(map(int, matches[0].groups())) == (kind, code),
            "missing/duplicate/incorrect native waiter")
    return matches[0]


def unique_exit(serial: str, pid: int, code: int) -> re.Match:
    matches = list(re.finditer(rf"\[PROCESS-RUN\] exited pid={pid} code=(-?\d+)\b", serial))
    require(len(matches) == 1 and int(matches[0].group(1)) == code,
            "missing/duplicate/incorrect native exit")
    return matches[0]


def command_submissions(serial: str) -> tuple[list[str], list[tuple[int, str]]]:
    lines = serial.splitlines()
    submissions = []
    for index, line in enumerate(lines):
        if line.startswith("[STDOUT] \x1b[?2004l") and "\x1b[39m" in line:
            submissions.append((index, line.rsplit("\x1b[39m", 1)[1]))
    return lines, submissions


def verify_cli_outcomes(serial: str, cases=CASES, *, other_pids=()) -> list[dict]:
    # The real DSH redraws partial input many times. Its bracketed-paste
    # disable submit line is visible in both Minimal and DWM Terminal logs.
    # Verify actual command order, exact native child and its exit/wait,
    # even when the two bzip2 fetch commands share identical text.
    lines, submissions = command_submissions(serial)
    pbc = [(i, cmd) for i, cmd in submissions if cmd.startswith("pbc ")]
    require([cmd for _, cmd in pbc] == [cmd for cmd, _, _ in cases],
            "unexpected typed PBC command sequence")
    receipts = []
    seen = set(other_pids)
    for (begin, command), (_, marker, code) in zip(pbc, cases):
        end = next((i for i, _ in submissions if i > begin), len(lines))
        segment = "\n".join(lines[begin+1:end])
        children = [int(pid) for pid in re.findall(r"(?m)^\[SPAWN\] ready pid=(\d+)$", segment)
                    if int(pid) not in other_pids]
        require(len(children) == 1 and children[0] not in seen, "wrong native PBC child")
        pid = children[0]
        seen.add(pid)
        exited = unique_exit(serial, pid, code)
        waited = unique_wait(serial, pid, 0, code)
        require(exited.start() < waited.start(), "child wait before exit")
        spawn_at = segment.find(f"[SPAWN] ready pid={pid}")
        exit_at = segment.find(f"[PROCESS-RUN] exited pid={pid} code={code}")
        wait_at = segment.find(f"[WAIT] pid={pid} kind=0 code={code}")
        require(0 <= spawn_at < exit_at < wait_at and marker in segment[spawn_at:wait_at],
                "typed PBC output or lifecycle ordering not proved")
        receipts.append({"command": command, "pid": pid, "kind": 0, "code": code})
    return receipts


def verify_worker(serial: str) -> dict:
    for marker in (NETD_GRANT, NETD_SPAWN, ADMIT, GRANT, SPAWN, OUTBOUND, REDIRECT,
                   FETCH, RESULT, "[INIT] pbc-fetcher: exited cleanly (code 0)",
                   "[INIT] pbc-fetcher: stopped (restart policy)"):
        require(serial.count(marker) == 1, "not one reviewed source worker/redirect")
    ordered(serial, [NETD_GRANT, NETD_SPAWN, DHCP, REQUEST, ADMIT, GRANT, SPAWN, REDIRECT, FETCH])
    # Parent grant-delivery log and child outbound log may be scheduled on
    # either CPU. Both must follow admission and precede the redirect; the
    # parent's grant and spawn remain strictly ordered above.
    ordered(serial, [ADMIT, OUTBOUND, REDIRECT])
    pid = unique_pid(serial, SPAWN)
    netd = unique_pid(serial, NETD_SPAWN)
    require(pid != netd, "fetcher and network daemon identities overlap")
    exited = unique_exit(serial, pid, 0)
    waited = unique_wait(serial, pid, 0, 0)
    require(serial.index(FETCH) < exited.start() < waited.start() < serial.index(RESULT),
            "worker result before exact exit/reap")
    ordered(serial, [f"[WAIT] pid={pid} kind=0 code=0",
                     "[INIT] pbc-fetcher: exited cleanly (code 0)",
                     "[INIT] pbc-fetcher: stopped (restart policy)", RESULT])
    return {"fetcher_pid": pid, "fetcher_kind": 0, "fetcher_exit": 0,
            "netd_pid": netd, "one_hop": True}


def verify_session(serial: str, profile: str, worker: dict, cli: list[dict]) -> dict:
    netd = worker["netd_pid"]
    lines, submissions = command_submissions(serial)
    if profile == "minimal":
        # The console exit is real: the shell's clean wait and the exact
        # e1000/netd retirement precede init code0 and clean VFS.
        exits = [i for i, cmd in submissions if cmd == "exit"]
        require(len(exits) == 1, "missing/repeated Minimal shell exit")
        tail = "\n".join(lines[exits[0]+1:])
        before_dma = tail.split(DMA_RETIRED, 1)[0]
        shells = re.findall(r"\[PROCESS-RUN\] exited pid=(\d+) code=0\b", before_dma)
        require(len(shells) == 1, "missing/ambiguous clean shell exit")
        shell = int(shells[0])
        require(shell not in {netd, worker["fetcher_pid"], *(item["pid"] for item in cli)},
                "shell identity overlaps another process")
        unique_exit(serial, shell, 0)
        unique_wait(serial, shell, 0, 0)
        unique_wait(serial, netd, 0, -9)
        ordered(serial, [REPEAT, f"[PROCESS-RUN] exited pid={shell} code=0",
                         f"[WAIT] pid={shell} kind=0 code=0", DMA_RETIRED,
                         f"[WAIT] pid={netd} kind=0 code=-9", STOP, INIT_EXIT, CLEAN])
        session = {"shell_pid": shell, "shell_exit": 0, "netd_exit": -9, "init_exit": 0,
                   "dma_retired": True, "vfs_clean": True}
    else:
        require(not any(cmd == "exit" for _, cmd in submissions), "unexpected DWM session exit")
        resumes = [i for i, cmd in submissions if cmd == "echo DUNIT_PBC_PUBLIC_DESKTOP_READY"]
        require(len(resumes) == 1 and DWM_AFTER in "\n".join(lines[resumes[0]+1:]),
                "missing real DWM Terminal continuation")
        require(not re.search(rf"\[WAIT\] pid={netd} kind=", serial),
                "desktop unexpectedly retired its network daemon")
        ordered(serial, [DESKTOP_READY, REQUEST, REPEAT, DWM_AFTER])
        session = {"desktop_continued": True, "netd_still_owned_by_init": True}
    return session


def verify_serial(serial: str, profile: str, plan: dict) -> dict:
    require(all(marker in serial for marker in plan["required"]), "required native marker missing")
    require(not any(marker in serial for marker in plan["forbidden"]), "forbidden native marker")
    ordered(serial, [DENIED, REQUEST, RESULT, DONE, VERIFY, REPEAT])
    worker = verify_worker(serial)
    cli = verify_cli_outcomes(serial, other_pids=(worker["netd_pid"], worker["fetcher_pid"]))
    session = verify_session(serial, profile, worker, cli)
    return {**worker, "cli": cli, "session": session}


def retain_diagnostics(raw: Path, target: Path) -> bool:
    # Inspect the complete approved set before exposing any diagnostics.
    # A suspected signed query withholds the raw set entirely, including the
    # JSON mirror; no token value is printed, uploaded or partially redacted.
    entries = [(name, (raw/name).read_bytes()) for name in RAW_DIAGNOSTICS if (raw/name).is_file()]
    if any(SENSITIVE.search(data) for _, data in entries):
        (target/"diagnostics.withheld").write_text(
            "Signed redirect query redacted: raw diagnostic set withheld; release gate failed.\n")
        return False
    for name, data in entries:
        (target/name).write_bytes(data)
    return True


def hosted_environment() -> Path:
    require(os.environ.get("GITHUB_ACTIONS") == "true"
            and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted",
            "public guest gate requires ordinary GitHub-hosted CI")
    require(not any(os.environ.get(key) for key in
                    ("HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy")),
            "public guest gate requires ordinary direct runner network")
    folder = Path(os.environ["RUNNER_TEMP"]).resolve()
    require(folder.is_dir() and not folder.is_relative_to("/dev"), "invalid runner temp directory")
    return folder


def run_case(iso: Path, profile: str, evidence: Path, pins: dict, runner_temp: Path) -> dict:
    digest = verify_release_iso(iso, profile, pins, ROOT)
    # This real ISO checker independently reads the archive and ESP, verifies
    # opt-in membership and exact X1/route policy, not a hand-built test image.
    check_iso(iso, profile, pbc_github_source_fetch_v1=True)
    source = source_pin(ROOT)
    with tempfile.TemporaryDirectory(prefix=f"pbc-public-{profile}-raw-", dir=runner_temp) as folder:
        raw = Path(folder)
        markers = raw/"markers.json"
        plan = marker_plan(profile, raw)
        write_json(markers, plan)
        proc = None
        try:
            with (raw/"result.json").open("w") as out, (raw/"stderr.log").open("w") as err:
                proc = subprocess.run(qemu_argv(iso, raw, markers, profile), cwd=ROOT,
                                      stdout=out, stderr=err, timeout=600)
        finally:
            safe = retain_diagnostics(raw, evidence)
        require(safe, "raw signed redirect diagnostics withheld")
        require(proc is not None and proc.returncode == 0, "native QEMU gate failed")
        result = json.loads((raw/"result.json").read_text())
        require(result.get("ok") is True and result.get("booted") is True and
                result.get("markers_checked") is True and result.get("exit_code") == 0 and
                result.get("missing_markers") == [] and result.get("forbidden_hits") == [],
                "native QEMU result not clean/qualified")
        serial = (raw/"qemu-serial.full.log").read_text(encoding="utf-8", errors="strict")
        native = verify_serial(serial, profile, plan)
    require(verify_release_iso(iso, profile, pins, ROOT) == digest, "release ISO changed during gate")
    return {"status": "qualified-public-source", "profile": profile, "release_iso_sha256": digest,
            **source, **native}


def verify_release_receipts(pins_path: Path, root: Path = ROOT) -> None:
    """Final publish-stage binding to both immutable, actually checked ISOs."""
    pins = release_pins(pins_path, root)
    source = source_pin(root)
    for profile in PROFILES:
        actual = verify_release_iso(root/RELATIVE_ISOS[profile], profile, pins, root)
        path = root/"build"/f"pbc-public-{profile}"/"proof.json"
        require(regular(path), "missing public release evidence")
        receipt = json.loads(path.read_text())
        require(receipt.get("status") == "qualified-public-source" and receipt.get("profile") == profile
                and receipt.get("release_iso_sha256") == actual
                and all(receipt.get(key) == value for key, value in source.items())
                and receipt.get("one_hop") is True
                and receipt.get("fetcher_kind") == 0 and receipt.get("fetcher_exit") == 0,
                "public release proof does not bind to qualified ISO")
        cli = receipt.get("cli", [])
        require([(entry.get("command"), entry.get("kind"), entry.get("code")) for entry in cli]
                == [(cmd, 0, code) for cmd, _, code in CASES],
                "public release proof lacks exact typed command outcomes")
        ids = [receipt.get("fetcher_pid"), receipt.get("netd_pid")] + [entry.get("pid") for entry in cli]
        require(all(type(pid) is int and pid > 0 for pid in ids) and len(ids) == len(set(ids)),
                "public release proof process identities invalid")
        session = receipt.get("session", {})
        if profile == "minimal":
            require(session.get("shell_exit") == 0 and session.get("netd_exit") == -9
                    and session.get("init_exit") == 0 and session.get("dma_retired") is True
                    and session.get("vfs_clean") is True and type(session.get("shell_pid")) is int
                    and session["shell_pid"] > 0 and session["shell_pid"] not in ids,
                    "Minimal public release proof lacks clean native retirement")
        else:
            require(session.get("desktop_continued") is True and
                    session.get("netd_still_owned_by_init") is True,
                    "DWM public release proof lacks ordinary desktop continuation")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--iso", type=Path, required=True)
    parser.add_argument("--profile", choices=PROFILES, required=True)
    parser.add_argument("--pins", type=Path, required=True)
    parser.add_argument("--workdir", type=Path, required=True)
    args = parser.parse_args()
    evidence = args.workdir.resolve()
    require(not args.workdir.is_symlink() and evidence == ROOT/"build"/f"pbc-public-{args.profile}",
            "expected fresh release public evidence directory")
    evidence.mkdir(parents=True, exist_ok=False)
    receipt = {"status": "not-qualified", "profile": args.profile}
    try:
        runner_temp = hosted_environment()
        pins = release_pins(args.pins, ROOT)
        # Do not resolve the input before screening its original symlink state.
        receipt = run_case(args.iso, args.profile, evidence, pins, runner_temp)
    except (ValueError, OSError, RuntimeError, subprocess.SubprocessError, KeyError) as error:
        # Network/HTTP errors remain failures. Do not copy raw error strings
        # (which could contain signed redirect data) into the release logs.
        receipt["error_type"] = type(error).__name__
        print(f"Native public stock {args.profile} gate failed: {receipt['error_type']}", file=sys.stderr)
    finally:
        write_json(evidence/"proof.json", receipt)
    if receipt["status"] != "qualified-public-source":
        return 1
    print(f"Native public stock {args.profile}: one pinned source verified, worker reaped.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

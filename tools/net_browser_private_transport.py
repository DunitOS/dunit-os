"""Opt-in ordinary HTTPS fixture. Reuses the developer peer's framed transport,
not its policy, fault endpoints, or qualification criteria."""
from __future__ import annotations

import hashlib
import json
import re
from pathlib import Path, PurePosixPath
import shlex
import ssl
import subprocess
from tempfile import TemporaryDirectory
from threading import Event

from check_image_profile import read_archive
from image_profile import load_profile
from net_browser_transport import (
    ARP, BROADCAST_MAC, DNS_HOST, DNS_PORT, GUEST, GUEST_MAC, IPV4, PKI_DIR,
    Q_HTTPS, VIEWER_BODY, NetBrowserPeer, arp, ethernet, parse_udp,
)
from net_test_transport import EthernetPeer
from prepare_net_browser_private_fixture import (
    CASE, CASES, DEVELOPMENT, EXEC, FIXTURE, IPV4 as STATIC_IPV4, MANIFEST, ROOT, ROOTS,
    COMPOSITOR, ORDINARY_GUI_SERVICE, VIEWER, VIEWER_CASES, VIEWER_PROOF, validate_viewer_identity,
)
from test_dwm_release_network import viewer_launcher_index

INIT = "[INIT] browser-private-fixture: "
ARCHIVE = "/boot/root-archive.bin"
LIMINE_CONFIG = "/boot/limine/limine.conf"
READY = "[INIT] start: PID 1 userspace service manager"


def positive(case):
    return case in ("fetch", "viewer-fetch")


def markers(case: str) -> tuple[list[str], list[str]]:
    if case not in CASES:
        raise ValueError("unknown private browser fixture case")
    if case in VIEWER_CASES:
        return [
            INIT + "network grant delivered",
            "[PRIVATE-VIEWER] authorized launch pid=",
            "[PRIVATE-VIEWER] authorized child reaped pid=",
            f"[PRIVATE-VIEWER] worker case={case}",
            "[GUI-BROWSER] surface presented OK state=private-session startup_request=0",
            "[GUI-BROWSER] surface presented OK state=catalog-absent startup_request=0",
            "[BROWSER-RENDERER] ambient sockets denied OK",
            "[GUI-BROWSER] close OK",
            *([ "[PRIVATE-VIEWER] verified HTTP 200 body committed" ] if positive(case) else []),
            INIT + "exited cleanly (code 0)",
        ], [
            "[PANIC]", "[USER-FAULT]", "[PRIVATE-VIEWER] FAIL", "[BROWSER-PRIVATE-FIXTURE] FAIL",
            "[GUI-BROWSER] FAIL", "[BROWSER-RENDERER] FAIL", "[BROWSER-NETD] ready",
            "[GUI-BROWSER] HTTPS shared-buffer response rendered",
            INIT + "faulted", INIT + "exited code=", INIT + "restart",
            *( [] if positive(case) else [ "[PRIVATE-VIEWER] verified HTTP 200 body committed" ]),
        ]
    return [
        INIT + "network grant delivered",
        "[BROWSER-PRIVATE-FIXTURE] ordinary child received no channel or grant",
        f"[BROWSER-PRIVATE-FIXTURE] case={case} worker and bridge complete",
        INIT + "exited cleanly (code 0)",
    ], [
        "[PANIC]", "[USER-FAULT]", "[BROWSER-PRIVATE-FIXTURE] FAIL",
        INIT + "faulted", INIT + "exited code=", INIT + "restart",
        "[INIT] netd: restart", "[BROWSER-NETD] ready",
    ]


def requires_sealed_iso(args, run: dict) -> None:
    if not re.fullmatch(r"[a-f0-9]{64}", args.net_browser_private_worker_sha256 or ""):
        raise ValueError("private browser fixture requires its exact sealed worker SHA-256")
    identity = getattr(args, "net_browser_private_viewer_identity_sha256", None)
    if getattr(args, "net_browser_private", None) in VIEWER_CASES:
        if not re.fullmatch(r"[a-f0-9]{64}", identity or ""):
            raise ValueError("private Viewer requires its exact three-binary fixture identity SHA-256")
    elif identity is not None:
        raise ValueError("the Viewer identity belongs only to a private Viewer case")

    # The generic harness folds a marker's scratch_disk_mib into scratch_disk
    # before preflight. Deny both paths, including a direct preflight caller.
    if args.scratch_disk or run.get("scratch_disk_mib"):
        raise ValueError("private browser fixture does not allow an attached scratch disk")
    if (not args.iso or not args.workdir or args.build or args.disk or args.build_disk or args.variant
            or args.uefi or args.interactive or args.initrd_overlay or args.qemu_arg
            or args.net_nic_model not in (None, "e1000") or args.cmd
            or run.get("initrd_overlay") or run.get("cmd") or run.get("actions")
            or run.get("command_actions") or run.get("host_reset") or run.get("guest_shutdown")):
        raise ValueError("private browser fixture requires a sealed BIOS ISO, explicit workdir, isolated E1000 and no injected actions")


def verify_archive(entries: dict[str, bytes], case: str, worker_sha256: str,
                   identity_sha256: str | None = None) -> int | None:
    def get(path: Path) -> bytes | None:
        return entries.get("/" + path.as_posix())

    expected = {
        Path("system/boot-services/netd.toml"): (ROOT / "services/boot/netd.toml").read_bytes(),
        CASE: (case + "\n").encode("ascii"),
        MANIFEST: (FIXTURE / "net-browser-private" / MANIFEST).read_bytes(),
        STATIC_IPV4: (DEVELOPMENT / "boot-services/netd-ipv4.conf").read_bytes(),
        ROOTS: (DEVELOPMENT / "etc/ssl/roots.dcrt").read_bytes() if positive(case) else None,
    }
    if json.loads(entries.get("/system/share/dunit-image.json", "{}")) != load_profile("dwm"):
        raise ValueError("private fixture ISO must use the exact DWM profile")
    boot_files = {"/" + path.as_posix() for path, data in expected.items() if data is not None}
    if case in VIEWER_CASES:
        validate_viewer_identity(entries, case)
        blob = get(VIEWER_PROOF) or b""
        if hashlib.sha256(blob).hexdigest() != identity_sha256:
            raise ValueError("sealed Viewer fixture identity has unexpected SHA-256")
        boot_files.add("/" + VIEWER_PROOF.as_posix())
        if ORDINARY_GUI_SERVICE in entries or any(name.startswith("/system/services/") for name in entries):
            raise ValueError("a second desktop supervisor must not coexist with the private Viewer")
        if "/persist/config/dwm.toml" in entries:
            raise ValueError("private Viewer requires the packaged desktop launch registry")
    elif any(get(path) for path in (VIEWER_PROOF, COMPOSITOR, VIEWER)):
        raise ValueError("private bridge image must not contain a fixture compositor or Viewer")
    if boot_files != {name for name in entries if name.startswith("/system/boot-services/")}:
        raise ValueError("private fixture ISO contains an unexpected boot catalog or file")
    worker = get(EXEC) or b""
    if not worker.startswith(b"\x7fELF") or hashlib.sha256(worker).hexdigest() != worker_sha256:
        raise ValueError("sealed fixture worker is missing or does not match the given SHA-256")
    if any(get(path) != value for path, value in expected.items()):
        raise ValueError("private fixture catalog, case, network or trust bytes do not match")
    prohibited = {
        "/app/net_browser_private_fixture", "/app/browser_netd",
        "/system/libexec/browser_netd", "/system/etc/ssl/roots.dcrt",
        "/system/boot-services/browser-netd.toml", "/system/boot-services/browser-netd.conf",
        "/system/boot-services/browser-netd-fault.conf",
    }
    if not prohibited.isdisjoint(entries):
        raise ValueError("private fixture ISO contains an unrelated developer broker or trust store")
    return viewer_launcher_index(entries) if case in VIEWER_CASES else None


def verify_boot_config(config: bytes, listing: str) -> None:
    candidates = []
    for line in listing.splitlines():
        fields = shlex.split(line)
        if len(fields) == 1 and fields[0].startswith("/"):
            name = PurePosixPath(fields[0]).name.casefold().split(";", 1)[0]
            if name in {"limine.conf", "limine.cfg"}:
                candidates.append(fields[0])
    if candidates != [LIMINE_CONFIG]:
        raise ValueError("private fixture ISO must have exactly the canonical Limine config")
    if config != (ROOT / "limine_dwm.conf").read_bytes():
        raise ValueError("private fixture boot must use the exact DWM config and root archive module")


def verify_iso(image: Path, case: str, worker_sha256: str,
               identity_sha256: str | None = None) -> int | None:
    with TemporaryDirectory(prefix="dunit-private-iso-") as directory:
        archive = Path(directory) / "root-archive.bin"
        config = Path(directory) / "limine.conf"
        common = ["xorriso", "-osirrox", "on", "-indev", str(image)]
        listing = subprocess.run(common + ["-find", "/", "-exec", "echo", "--"],
                                 check=True, capture_output=True, text=True)
        subprocess.run(common + ["-extract", LIMINE_CONFIG, str(config),
                                 "-extract", ARCHIVE, str(archive)],
                       check=True, capture_output=True)
        verify_boot_config(config.read_bytes(), listing.stdout)
        return verify_archive(read_archive(archive.read_bytes()), case, worker_sha256, identity_sha256)


class Observation:
    def __init__(self, case: str):
        if case not in CASES:
            raise ValueError("unknown private browser fixture case")
        self.case = case
        self.armed = case == "fetch"
        self.link = False
        self.dns = 0
        self.requests = 0
        self.replies = 0

    def arm_viewer_fetch(self) -> None:
        if self.case != "viewer-fetch" or self.armed or self.dns or self.requests or self.replies:
            raise ValueError("private Viewer issued traffic before the one Fetch action")
        self.armed = True

    def observe_dns(self, destination: bytes, port: int, question: bytes) -> None:
        self.dns += 1
        if not self.armed or (destination, port, question) != (DNS_HOST, DNS_PORT, Q_HTTPS):
            raise ValueError("unexpected private-session DNS query")

    def ordinary_response(self, method: str, path: str, host: str) -> bytes:
        self.requests += 1
        if (not self.armed or self.requests != 1
                or (method, path, host) != ("GET", "/viewer", "https.du.net.test")):
            raise ValueError("unexpected private-session HTTP request")
        return (b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nConnection: close\r\n"
                + f"Content-Length: {len(VIEWER_BODY)}\r\n\r\n".encode() + VIEWER_BODY)

    def verify(self) -> dict:
        if not self.link:
            raise ValueError("private-session peer did not see the guest's static Ethernet probe")
        if positive(self.case):
            if self.dns == 0 or self.requests != 1 or self.replies != 1:
                raise ValueError("expected private DNS and exactly one complete HTTPS exchange")
        elif self.dns or self.requests or self.replies:
            raise ValueError("private-session control emitted DNS or HTTP")
        return {"case": self.case, "guest_static_probe": self.link, "dns_queries": self.dns,
                "http_requests": self.requests, "http_replies": self.replies}


STATIC_PROBES = tuple(
    ethernet(BROADCAST_MAC, GUEST_MAC, ARP, arp(1, GUEST_MAC, source, bytes(6), GUEST))
    for source in (bytes(4), GUEST)
)


class _Closed(Exception):
    """Clean EOF between complete Ethernet frames."""


class PrivateBrowserPeer(NetBrowserPeer):
    """One local E1000 link, only the existing positive HTTPS endpoint."""

    def __init__(self, workdir: Path, case: str):
        EthernetPeer.__init__(self, workdir)
        self.observation = Observation(case)
        self._seen = Event()
        self._drained = Event()
        self._stages: set[str] = set()
        self._contexts: dict[int, ssl.SSLContext] = {}
        if positive(case):
            context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            context.minimum_version = ssl.TLSVersion.TLSv1_3
            context.maximum_version = ssl.TLSVersion.TLSv1_3
            context.load_cert_chain(str(PKI_DIR / "valid.pem"), str(PKI_DIR / "valid.key"))
            self._contexts[443] = context

    def _exchange(self, connection) -> None:
        try:
            self._serve(connection)
        except _Closed:
            # Only remote EOF ends the stream cleanly. stop() locally closes
            # sockets for teardown and must not manufacture a passing receipt.
            if not self._stop.is_set():
                self._drained.set()
        finally:
            self._seen.set()

    def _read(self, connection, length):
        data = super()._read(connection, length)
        # EthernetPeer asks for a four-byte frame prefix. All permitted frame
        # bodies are >=60 bytes; a truncated prefix/body remains an error.
        if data is None and length == 4:
            raise _Closed
        return data

    def _receive(self, connection) -> bytes:
        frame = super()._receive(connection)
        if frame in STATIC_PROBES:
            self.observation.link = True
            if not positive(self.observation.case):
                self._seen.set()
        if frame[12:14] == IPV4:
            if frame[23] == 17:
                dst, _, port, dns = parse_udp(frame)
                self.observation.observe_dns(dst, port, dns[12:])
            elif frame[23] == 6 and not self.observation.armed:
                raise ValueError("private-session TCP before a permitted Fetch")
        return frame

    def _pop_http_request(self, buf):
        result = super()._pop_http_request(buf)
        if result is not None and buf:
            raise ValueError("unexpected bytes after the one private HTTP request")
        return result

    def _handle_http(self, method, path, headers):
        return self.observation.ordinary_response(method, path, headers.get("host", "")), True

    def _send_tcp_chunks(self, connection, conn, payload, *, fin=False):
        super()._send_tcp_chunks(connection, conn, payload, fin=fin)
        if fin and payload:
            self.observation.replies += 1
            self._seen.set()

    def wait_complete(self, timeout: float) -> bool:
        if not self._seen.wait(timeout) or self.errors:
            return False
        try:
            self.observation.verify()
        except ValueError:
            return False
        return True

    def wait_drained(self, timeout: float) -> bool:
        return self._drained.wait(timeout)

    def _finish_exchange(self) -> dict:
        drained = self._drained.is_set()
        if not drained:
            self.errors.append("private-session Ethernet stream did not drain to clean EOF")
        try:
            return {**self.observation.verify(), "stream_drained": drained}
        except ValueError as error:
            self.errors.append(str(error))
            return {"case": self.observation.case, "http_requests": self.observation.requests,
                    "http_replies": self.observation.replies, "dns_queries": self.observation.dns,
                    "stream_drained": drained}

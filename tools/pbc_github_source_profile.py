"""Exact, opt-in PBC source acquisition payload, not a general CA store."""
from base64 import b64decode
import hashlib
from pathlib import Path
import struct

SERVICE = "/system/boot-services/pbc-fetch-on-request.policy"
ROUTE = "/system/boot-services/pbc-fetch.v1"
ROOTS = "/system/boot-services/pbc-roots.dcrt"
GLOBAL_BROWSER_ROOTS = "/system/etc/ssl/roots.dcrt"
SERVICE_SHA = "b9d20d2049ee6370cecf61d68ceb9b469eb09b4c5a740762b27ae652b88dd34d"
ROUTE_SHA = "538b6acbea8b18caead67d66154087c3af9b89c70ac6af5b90b882225474d389"
X1_SHA = "96bcec06264976f37460779acf28c5a7cfe8a3c0aae11a8ffcee05c0bddf08c6"
ROOTS_SHA = "1cda571aefdadca3ee42cda9e536071f849aae71a9e2650145d33448bb44d603"


def pinned(data: bytes, digest: str, name: str) -> bytes:
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"{name}: reviewed PBC source-fetch digest changed")
    return data


def source_fetch_files(root: Path) -> dict[str, bytes]:
    """Reuse the reviewed native service/route contracts and encode one root.

    The native cert-store DCRT v1 encoding is unchanged; the official public
    certificate is data, never an ambient browser or netd root. Its DER and the
    complete one-anchor bundle match the native public HTTPS review witness.
    """
    service = pinned((root / "images/minimal/installed-network-v1/pbc-fetcher.toml").read_bytes(),
                     SERVICE_SHA, "on-request service")
    route = pinned((root / "userspace/system_apps/pbc_bzip2_fetch.github.policy").read_bytes(),
                   ROUTE_SHA, "GitHub bzip2 source route")
    lines = (root / "images/pbc-github-source-v1/isrg-root-x1.pem").read_text(encoding="ascii").splitlines()
    if (len(lines) < 3 or lines[0] != "-----BEGIN CERTIFICATE-----"
            or lines[-1] != "-----END CERTIFICATE-----"):
        raise ValueError("invalid single ISRG X1 PEM")
    der = pinned(b64decode("".join(lines[1:-1]), validate=True), X1_SHA, "official ISRG Root X1 DER")
    if len(der) != 1391:
        raise ValueError("unexpected ISRG Root X1 extent")
    body = b"DCRT" + struct.pack("<IIQI", 1, 1, 1, 1) + struct.pack("<I", len(der)) + der
    bundle = pinned(body + hashlib.sha256(body).digest(), ROOTS_SHA, "one-anchor X1 DCRT")
    if len(bundle) != 1451:
        raise ValueError("unexpected PBC trust bundle extent")
    return {SERVICE: service, ROUTE: route, ROOTS: bundle}

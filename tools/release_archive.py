"""Read an initrd from a hash-pinned release ISO without executing it."""

import hashlib
from pathlib import Path
import re
import subprocess
import tempfile

from check_image_profile import read_archive


DEFAULT_ARCHIVE = "/boot/root-archive.bin"


def load_release_archive(iso: Path, sha256: str, archive: str) -> tuple[dict[str, bytes], str]:
    if not re.fullmatch(r"[0-9a-fA-F]{64}", sha256):
        raise ValueError("expected a 64-digit release ISO SHA-256")
    if not iso.is_file():
        raise ValueError(f"release ISO is not a regular file: {iso}")
    with iso.open("rb") as image:
        actual = hashlib.file_digest(image, "sha256").hexdigest()
    if actual != sha256.lower():
        raise ValueError(f"release ISO SHA-256 mismatch: got {actual}")

    with tempfile.TemporaryDirectory(prefix="release-initrd-") as scratch:
        initrd = Path(scratch) / "initrd.img"
        extraction = subprocess.run([
            "xorriso", "-osirrox", "on", "-indev", str(iso),
            "-extract", archive, str(initrd),
        ], stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
        if extraction.returncode:
            detail = extraction.stderr.strip()
            raise ValueError(f"could not extract {archive} from the release ISO:\n{detail}")
        payload = initrd.read_bytes()
    return read_archive(payload), hashlib.sha256(payload).hexdigest()

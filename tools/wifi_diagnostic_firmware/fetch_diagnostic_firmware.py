#!/usr/bin/env python3
"""Review-only host fetch of the exact 75-file diagnostic stage from Linux firmware."""
import argparse
import base64
import binascii
from email.utils import parsedate_to_datetime
import hashlib
import json
import math
import os
from pathlib import Path
import ssl
import time
import urllib.error
import urllib.request

from verify_diagnostic_stage import COMMITS, load_manifest, relative_parts, verify_stage

# This is the single reviewed official kernel repository mirror. The commit
# and relative path are fixed by the independently hashed manifest. Gitiles
# format=TEXT returns an unmodified file's base64 encoding, not an archive.
ORIGIN = "https://kernel.googlesource.com/pub/scm/linux/kernel/git/firmware/linux-firmware/+/"
SOCKET_TIMEOUT = 30
FILE_TIMEOUT = 90
TOTAL_TIMEOUT = 900
REQUEST_INTERVAL = 2
MAX_RETRY_AFTER = 300


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise urllib.error.HTTPError(req.full_url, code, "redirect refused", headers, fp)


def official_url(entry):
    commit, rel = entry["commit"], entry["source_relative"]
    if commit not in COMMITS:
        raise ValueError("unapproved source commit")
    relative_parts(rel)
    if entry["staging_relative"] != commit + "/" + rel:
        raise ValueError("source/stage path mismatch")
    return ORIGIN + commit + "/" + rel + "?format=TEXT"


def official_opener():
    return urllib.request.build_opener(NoRedirect(), urllib.request.HTTPSHandler(context=ssl.create_default_context()))


def fetch_entry(entry, opener, deadline):
    url = official_url(entry)
    size = entry["bytes"]
    if type(size) is not int or not 1 <= size <= 32 * 1024 * 1024:
        raise ValueError("unapproved file size")
    # Bounded by decoded pin and an exact base64 representation; no archives,
    # compressed transfers, arbitrary HTTP body formats or redirect following.
    encoded_size = ((size + 2) // 3) * 4
    end = min(deadline, time.monotonic() + FILE_TIMEOUT)
    if end <= time.monotonic():
        raise TimeoutError("diagnostic fetch deadline")
    request = urllib.request.Request(url, headers={"Accept": "text/plain", "Accept-Encoding": "identity"})
    with opener.open(request, timeout=SOCKET_TIMEOUT) as response:
        if response.status != 200 or response.geturl() != url:
            raise ValueError("unexpected official source URL/status")
        if response.headers.get("X-Gitiles-Object-Type") != "blob" or response.headers.get("X-Gitiles-Path-Mode") != "100644":
            raise ValueError("upstream item is not a regular data blob")
        if response.headers.get("Content-Encoding", "identity").lower() != "identity":
            raise ValueError("unexpected transfer encoding")
        declared = response.headers.get("Content-Length")
        if declared is not None and (not declared.isascii() or not declared.isdigit() or int(declared) != encoded_size):
            raise ValueError("unexpected encoded content length")
        body = bytearray()
        while len(body) <= encoded_size:
            if time.monotonic() >= end:
                raise TimeoutError("diagnostic file deadline")
            chunk = response.read(min(1024 * 1024, encoded_size + 1 - len(body)))
            if not chunk:
                break
            body.extend(chunk)
            if len(body) > encoded_size:
                raise ValueError("overlong official response")
        if len(body) != encoded_size:
            raise ValueError("truncated official response")
    try:
        data = base64.b64decode(body, validate=True)
    except binascii.Error as exc:
        raise ValueError("invalid official base64") from exc
    if len(data) != size or hashlib.sha256(data).hexdigest() != entry["sha256"]:
        raise ValueError("upstream content does not match the reviewed pin")
    return data


def retry_after_seconds(value):
    """Honor a finite server delay; never shorten an excessive/invalid limit."""
    value = value.strip()
    if value.isascii() and value.isdigit() and len(value) <= 6:
        delay = int(value)
    else:
        try:
            date = parsedate_to_datetime(value)
            if date.tzinfo is None:
                raise ValueError("Retry-After date has no timezone")
            delay = max(0, math.ceil(date.timestamp() - time.time()))
        except (ValueError, TypeError, OverflowError) as exc:
            raise ValueError("invalid upstream Retry-After") from exc
    if delay > MAX_RETRY_AFTER:
        raise ValueError("upstream Retry-After exceeds this finite acquisition window")
    return delay


def wait_with_deadline(delay, deadline):
    if time.monotonic() + delay >= deadline:
        raise TimeoutError("diagnostic fetch deadline before wait")
    time.sleep(delay)


def fetch_pinned_with_retry(entry, opener, deadline):
    # Retry only temporary HTTP transport status at the same immutable URL.
    # Never retry a redirect, authentication failure, bad TLS, or bad bytes.
    # HTTP 429 may omit Retry-After; in that case wait conservatively (one,
    # two, four minutes), never change endpoint or client identity. The same
    # global acquisition deadline includes all waiting and download attempts.
    temporary_backoffs = (5, 15, 30)
    rate_limit_backoffs = (60, 120, 240)
    for attempt in range(len(temporary_backoffs) + 1):
        if time.monotonic() >= deadline:
            raise TimeoutError("diagnostic fetch deadline before request")
        try:
            return fetch_entry(entry, opener, deadline)
        except urllib.error.HTTPError as error:
            retry_after = error.headers.get("Retry-After") if error.headers else None
            status = error.code
            error.close()
            if attempt == len(temporary_backoffs) or status not in (429, 502, 503, 504):
                raise
            delay = (rate_limit_backoffs if status == 429 else temporary_backoffs)[attempt]
            if retry_after is not None:
                try:
                    delay = max(delay, retry_after_seconds(retry_after))
                except ValueError:
                    # No guessing around a server's explicit invalid or long delay.
                    raise error
            print(f"Temporary upstream HTTP {status}; retrying exact pinned URL in {delay}s", flush=True)
            wait_with_deadline(delay, deadline)
    raise AssertionError("unreachable retry loop")


def stage_verified(stage):
    manifest = Path(__file__).with_name("diagnostic-firmware-public.json")
    review = load_manifest(manifest)
    stage = stage.absolute()
    # Fresh private stage, not a local service/download root. No overwrites of
    # previous staged output, symlink ancestors, host devices or shared state.
    if (".." in stage.parts or any(p.is_symlink() for p in (stage, *stage.parents))
            or not stage.parent.is_dir()
            or any(stage.is_relative_to(Path(p)) for p in ("/dev", "/proc", "/sys"))):
        raise ValueError("unsafe staging location")
    stage.mkdir(mode=0o700, exist_ok=False)
    opener = official_opener()
    deadline = time.monotonic() + TOTAL_TIMEOUT
    for index, entry in enumerate(review["entries"]):
        data = fetch_pinned_with_retry(entry, opener, deadline)
        output = stage / entry["staging_relative"]
        output.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        with output.open("xb") as stream:
            stream.write(data)
        print(f"Verified {entry['commit']}/{entry['source_relative']} ({len(data)} bytes)", flush=True)
        # Respect the official mirror: sequential requests with a finite gap,
        # even when every response is small and fast. Already verified files
        # stay staged while retrying the next exact entry.
        if index + 1 < len(review["entries"]):
            wait_with_deadline(REQUEST_INTERVAL, deadline)
    return verify_stage(stage, review)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stage", type=Path, help="fresh private output directory; no existing directory is overwritten")
    args = parser.parse_args()
    print(json.dumps(stage_verified(args.stage), indent=2))


if __name__ == "__main__":
    main()

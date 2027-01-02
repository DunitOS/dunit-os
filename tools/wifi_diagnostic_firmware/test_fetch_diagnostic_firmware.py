#!/usr/bin/env python3
import base64
import hashlib
import io
import time
import unittest
import urllib.error
from unittest.mock import patch
from email.message import Message
from fetch_diagnostic_firmware import NoRedirect, fetch_entry, fetch_pinned_with_retry, official_url

A = "397a1b97fc3659ced2f46c7db9ad36c7dbc5ce37"
ENTRY = {"commit": A, "source_relative": "iwlwifi-cc-a0-77.ucode",
         "staging_relative": A + "/iwlwifi-cc-a0-77.ucode", "bytes": 3,
         "sha256": hashlib.sha256(b"abc").hexdigest()}


class Response(io.BytesIO):
    def __init__(self, value, *, url=None, mode="100644", content_encoding=None):
        super().__init__(value)
        self.status = 200
        self.url = url or official_url(ENTRY)
        self.headers = Message()
        self.headers["X-Gitiles-Object-Type"] = "blob"
        self.headers["X-Gitiles-Path-Mode"] = mode
        if content_encoding:
            self.headers["Content-Encoding"] = content_encoding

    def geturl(self):
        return self.url


class Opener:
    def __init__(self, response):
        self.response = response

    def open(self, request, timeout):
        assert request.full_url == official_url(ENTRY)
        return self.response


class FetchGate(unittest.TestCase):
    def fetch(self, body, **kwargs):
        return fetch_entry(ENTRY, Opener(Response(body, **kwargs)), time.monotonic() + 10)

    def test_exact_pinned_content(self):
        self.assertEqual(self.fetch(base64.b64encode(b"abc")), b"abc")

    def test_length_content_mutation_bad_base64(self):
        for data in (b"YWJj!", b"YWJ", b"AAAA", b"****"):
            with self.subTest(data=data), self.assertRaises(ValueError):
                self.fetch(data)

    def test_redirect_nonregular_compressed_refused(self):
        for kw in ({"url": "https://example.com/"}, {"mode": "120000"}, {"content_encoding": "gzip"}):
            with self.subTest(kw=kw), self.assertRaises(ValueError):
                self.fetch(b"YWJj", **kw)
        with self.assertRaises(urllib.error.HTTPError):
            NoRedirect().redirect_request(type("Req", (), {"full_url": official_url(ENTRY)})(), None, 302, "Found", {}, "https://example.com/")

    def test_unapproved_source_and_path(self):
        with self.assertRaises(ValueError):
            official_url({**ENTRY, "commit": "main"})
        with self.assertRaises(ValueError):
            official_url({**ENTRY, "source_relative": "../other"})
        with self.assertRaises(ValueError):
            official_url({**ENTRY, "staging_relative": "bad"})

    def test_retry_only_same_pinned_temporary_status(self):
        err = urllib.error.HTTPError(official_url(ENTRY), 503, "temporary", Message(), None)
        with patch("fetch_diagnostic_firmware.fetch_entry", side_effect=[err, b"abc"]) as fetch:
            with patch("fetch_diagnostic_firmware.time.sleep") as sleep:
                self.assertEqual(fetch_pinned_with_retry(ENTRY, object(), time.monotonic()+120), b"abc")
                self.assertEqual(fetch.call_count, 2)
                self.assertEqual(fetch.call_args_list[0], fetch.call_args_list[1])
                sleep.assert_called_once_with(5)

    def test_no_retry_wrong_content_redirect_or_long_rate_limit(self):
        headers = Message(); headers["Retry-After"] = "3600"
        for exc in (ValueError("bad pin"), urllib.error.HTTPError(official_url(ENTRY), 302, "redirect", Message(), None),
                    urllib.error.HTTPError(official_url(ENTRY), 429, "rate limit", headers, None)):
            with self.subTest(exc=exc), patch("fetch_diagnostic_firmware.fetch_entry", side_effect=exc) as fetch:
                with self.assertRaises(type(exc)):
                    fetch_pinned_with_retry(ENTRY, object(), time.monotonic()+120)
                fetch.assert_called_once()

    def test_expired_deadline(self):
        with self.assertRaises(TimeoutError):
            fetch_entry(ENTRY, Opener(Response(b"YWJj")), time.monotonic() - 1)


if __name__ == "__main__":
    unittest.main()

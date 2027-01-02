# Opt-in PBC GitHub source acquisition v1

The reviewed release mode is x86_64 Minimal/DWM only, defaults off, and adds
one scoped on-request fetcher, the exact existing immutable bzip2 Release
source policy, and an isolated one-anchor DCRT. It is not a package
installation, rolling update, browser trust store, or generic HTTPS source
service. Ordinary PBC retains `release-discovery`; it receives no network
root, package write capability or raw device authority. Existing native init
grants exactly the previously reviewed `net_connect = 2` role to the
one-shot fetcher only after a typed request.

The certificate is the official public ISRG Root X1:
https://letsencrypt.org/certs/isrgrootx1.der . Exact DER SHA256
`96bcec06264976f37460779acf28c5a7cfe8a3c0aae11a8ffcee05c0bddf08c6`;
generated one-anchor 1451-byte DCRT SHA256
`1cda571aefdadca3ee42cda9e536071f849aae71a9e2650145d33448bb44d603`.
The GitHub-hosted Dunit-PB native Minimal guest review run 53290646283 proved the
fixed 810029-byte source acquisition over one HTTPS redirect, independent
digest verification, one-shot repeat refusal, and unrelated-CA
`UntrustedRoot` refusal. This is not a claim about physical Wi-Fi or any
other site/package.

Build explicitly after review:

```sh
make iso-release PBC_GITHUB_SOURCE_FETCH_V1=1
python3 tools/check_image_profile.py build/dunit_minimal.iso minimal --pbc-github-source-fetch-v1
python3 tools/check_image_profile.py build/dunit_dwm.iso dwm --pbc-github-source-fetch-v1
```

The regular release ISO and its embedded installer ESP archive remain
byte-for-byte identical. The direct/managed disk-image construction,
developer overlays and ARM bootstrap do not opt in. Without the explicit
flag the stock profile and staging directory remain unchanged. The ordinary
release verifier rejects the opt-in data unless the opt-in is explicitly
expected. Do not copy this isolated root to `/system/etc/ssl/roots.dcrt`.

After release approval, the normal CI release step can explicitly set
`PBC_GITHUB_SOURCE_FETCH_V1=1` for `bash build_iso.sh` and pass the same
option to the two release profile checks and offline PBC release gates.
Keep other rescue, protected installer, ARM, and developer builds default-off.

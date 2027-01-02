# Optional authenticated Package Base Release transport

This candidate does not grant network rights, select production certificate
roots, change signed release/trust policy, or enable package installation.
It is an optional transport path inside the already supervised one-shot
fetcher. The ordinary sourceware and fixed fixture policies remain direct
HTTPS with no redirects.

## Admission

All three native actors (ordinary PBC CLI, Live init and scoped fetcher) must
be built explicitly with `github-release-fetch`. The PBC CLI also retains
its ordinary `release-discovery` feature. The feature is off by default.

No CLI argument, environment variable or writable request directory chooses
a URL, tag, digest or trust store. The existing immutable
`/system/boot-services/pbc-fetch.v1` may select a canonical
`https://github.com/DunitOS/Dunit-PB/releases/download/<reviewed-tag>/<asset>`
only for one of the previously verified content pins:

* `bzip2-1.0.8.tar.gz`: the same exact extent and SHA-256 as the reviewed
  sourceware source route. PBC independently checks the embedded recipe pin.
* `bzip2.bundle`: the same 275186-byte capsule digest as the reviewed
  closed package bundle; its separate full worker verifies the internal
  manifest and all four payloads. This does not activate or install the bundle.

The official [Dunit-PB repository API](https://api.github.com/repos/DunitOS/Dunit-PB)
reports repository ID 1511547130. On 2027-01-02, the separate Package Base
workflow published the original source-only
[bzip2 1.0.8 mirror](https://github.com/DunitOS/Dunit-PB/releases/tag/source-bzip2-1.0.8-ab5a0317)
from commit `cc12ced75d2b86721da64d1b95fef417ef8d2bd8`. A fresh host HTTPS
download matched all 810029 bytes and the reviewed SHA-256
`ab5a03176ee106d3f0fa90e381da478ddae405918153cca248e682cd0c4a2269`.
The original upstream license is intact. The exact candidate policy
`userspace/system_apps/pbc_bzip2_fetch.github.policy` records this released
asset and is tested as data only. It is not included in any stock boot
profile. No public certificate store, native public route, binary package,
or OS release signature has been qualified by this host evidence.

## One bounded redirect, two fresh TLS requests

The package fetcher only admits a 302 from that original exact URL. It
requires exactly one Location header. The first response has a 4096-byte
body bound, existing 8192-byte header/32-header bound and a common deadline.
The raw Location must be absolute HTTPS and match exactly
`release-assets.githubusercontent.com/github-production-release-asset/1511547130/<uuid>?<signed-query>`.
This is the currently observed public GitHub Release route family; it can
fail closed if GitHub changes the format. Different repository IDs, relative
URLs, wildcard/alternate hosts, explicit ports, fragments, userinfo, malformed
UUIDs, invalid percent escapes, overlong/invalid query strings and duplicate
Location headers are refused.

The next request is a fresh GET over a second independently authenticated TLS
connection. It does not carry the first request headers, cookies, origin token,
Referer or credentials. The only caller-supplied header is `Accept-Encoding:
identity`. The server-supplied signed URL query is passed byte-for-byte, never
logged. The second hop uses the existing exact content length and SHA-256
limits, rejects every further redirect and verifies persisted bytes before
success. All DNS/TCP/TLS/HTTP work shares the existing 60-second monotonic
deadline. The ordinary package command independently verifies the resulting
source archive; no extractor or recipe runs here.

The HTTP core's new `send_once` returns the bounded first response without
resolving Location. Existing HTTP redirect behavior for other clients is not
changed.

## Private compatibility witness

Build the actual x86-64 native actors with the optional feature using the
normal userspace Cargo target/flags. Do not select or publish a production
route. The following test consumes a feature-enabled checked DWM image plus
the matching scoped worker:

```sh
python3 tools/test_pbc_github_redirect.py --stock /path/to/feature-on-test-dwm.iso \
  --fetcher /path/to/feature-on-pbc_fetcher \
  --source /path/to/pinned-bzip2-1.0.8.tar.gz \
  --workdir build/pbc-github-redirect-proof
```

The optional bundle witness additionally takes `--reviewed-bundle` and
`--bundle-worker` and includes `github-bundle` in `--modes`.

The test-only image has no installer modules or disks. It creates a new,
isolated local CA and two distinct TLS certificates. The official hostname
strings are resolved only inside the disconnected emulated TEST-NET peer,
never using a host proxy or a public route. The synthetic fixture tag is
explicitly not a published release. Actual launcher keyboard actions and
PBC commands exercise native TLS/DNS/TCP for both origins. The peer validates
SNI, exact request path/query and complete header inventory, observes one or
two independent flows as appropriate and continues through remote EOF to
reject unauthorized extra DNS or connections. The cases include foreign
host/repository, HTTP downgrade, duplicate Location, second redirect,
oversized reply and corrupted payload; every rejected source leaves the
file absent.

Pure host regression checks:

```sh
rustc --edition 2021 --test userspace/system_apps/pbc_github_release.rs -o /tmp/pbc-route-test
/tmp/pbc-route-test
rustc --edition 2021 --test userspace/system_apps/pbc_fetcher/src/github_redirect.rs -o /tmp/pbc-redirect-test
/tmp/pbc-redirect-test
python3 tools/test_http_core.py
```

No fixture CA or policy is suitable for production. A host HEAD observation
of a real OS release's 302 is not a native public TLS-chain or Package Base
asset qualification.

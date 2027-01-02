# Scoped package source acquisition

A PBC command can express an ordinary, bounded request to download one exact
upstream source archive without obtaining any networking or package mutation
authority. This release candidate adds the native entry point
`pbc --fetch-source bzip2`. It is **not an installer**. The production image
profiles do not yet enable the download service.

## Immutable inputs and responsibilities

- The stock embedded Package Base snapshot pins `bzip2`'s source archive hash.
  The corresponding [public recipe](https://github.com/DunitOS/Dunit-PB/blob/79f9fa0ff27e4170b3fa52a8d7c713ff692ae40e/bzip2/package.toml)
  identifies `https://sourceware.org/pub/bzip2/bzip2-1.0.8.tar.gz`.
  The reviewed extent is 810029 bytes and SHA-256
  `ab5a03176ee106d3f0fa90e381da478ddae405918153cca248e682cd0c4a2269`.
  The public and isolated test routes are exact policy files, shared by the
  client, existing supervisor, and worker. The package snapshot must still
  match the policy pin. Unknown or differently pinned recipes refuse.
- The existing on-request mechanism is deliberately not a package execution
  service. Its writable `/tmp/pbc-source-request` marker never chooses a
  URL, hash, output name, build recipe, trust root or device. The existing
  init admits a one-shot, exact boot-service policy and delivers only a
  scoped outbound grant to `pbc_fetcher`, not to PBC or its shell. A missing,
  malformed or competing policy provides no grant. No retries by reissuing
  the one-shot grant; restart requires a fresh admitted session.
- The worker uses netd, TLS certificate/hostname/clock checks, HTTPS port 443,
  an exact URL, no redirects, 60-second deadline, 5-second transport timeout,
  bounded headers, no transformed content encoding, and the precise payload
  extent and SHA-256. It closes the grant and independently checks written
  bytes before reporting the volatile result. The ordinary PBC command
  independently checks the exact file length and SHA-256 before displaying
  the path. The file remains mutable ordinary inbox data; later verification
  must not be skipped. It is not a trusted package or protected generation.
- No raw disks, package-root handles, generic endpoint selection, build
  scripts, extraction, compiler invocation or installation are involved.
  Existing closed source-install paths and protected worker separation remain.

## Native witness

Use a normal, freshly checked DWM release image that includes the updated
client/init, and the matching separately compiled native `pbc_fetcher`. The
test receives the genuine source archive as an independently obtained regular
host file and rechecks its exact pin:

```sh
python3 tools/test_pbc_release_acquisition.py --stock build/dunit_dwm.iso \
  --fetcher /path/to/qualified/pbc_fetcher \
  --source /path/to/bzip2-1.0.8.tar.gz \
  --workdir build/pbc-release-https-proof
```

The test builds a new private UEFI-only medium without installer modules,
retains normal desktop and CLI programs, and adds only an explicit scoped
worker, source policy, and a fresh isolated fixture CA. The harness uses
ordinary launcher keyboard events and types the command into the real DWM
Terminal. Its peer serves the genuine public source bytes over real TLS 1.3
on a loopback-only emulated NIC. One-byte corruption, a redirect to HTTP, a
redirect to another HTTPS host, and excess Content-Length must refuse. No
test CA, fixture ISO or synthetic trust endpoint belongs in a release.

Ordinary stock Minimal uses `exec /app/pbc --fetch-source bzip2` and
ordinary DWM uses the short command; both refuse until the approved,
authenticated acquisition context exists. The normal stock-image gate
continues to check this refusal without starting the worker.

## Remaining integration

The ordinary Minimal Live kernel terminal never runs the boot-network
supervisor. It cannot inherit the GUI boot supervisor's grant. A reviewed
headless userspace supervisor or the existing protected installed terminal
broker is needed; do not make a kernel-shell process a network authority.
The previously approved installed on-request broker only triggers its
specific protected install transaction, not arbitrary package commands.

No public guest TLS transfer, trusted production CA distribution, generic
recipe/source acquisition, GitHub Release redirect handling, untrusted
script execution or complete package build is proved by this witness. The
existing public-root compatibility witness in tools/fixtures/pbc_public_root
does not qualify a production chain. Keep proxy and fixture roots outside
release payloads. A signed system package and A/B trial boot are still needed
for installing DWM from Minimal.

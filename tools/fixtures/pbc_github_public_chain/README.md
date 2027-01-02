# GitHub Release public CA compatibility audit (review only)

This offline audit is not an authoritative live server-chain observation.
No production CA, profile, route or authority is enabled. The exact public
certificate DER pins are in `pins.rs`; the only output trust-shaped blob has
an explicit review-only name and is never placed in a boot-service or default
browser trust path.

## Public certificate evidence, 2027-01-02

Sectigo's [official CA inventory](https://www.sectigo.com/knowledge-base/detail/Sectigo-Public-Intermediates-and-Roots)
points to the R46 root (CT id 4256644734), DV R36 issuing CA (4267304690),
E46 root (4256644603) and DV E36 issuing CA (4267304693).
Its [migration FAQ](https://www.sectigo.com/knowledge-base/detail/Sectigo-Public-Root-CAs-Migration)
documents migration to the new public server-authentication CAs in 2025.
R46 and E46 DER SHA-256 also match the independent Debian/Mozilla public
root certificates. The certificate bytes are not a proxy root.

A public Certificate Transparency issuance query returned a currently valid
(as of the audit) final certificate for github.com, id 29824981846, issued
2026-10-14 through 2027-01-11, by Sectigo DV R36. Inspection confirms a
4096-bit RSA leaf and SHA-256 certificate signature; R36 has a 3072-bit RSA
key and is signed by R46 (4096-bit RSA) with SHA-384. R46 itself uses
SHA-384. These are certificate issuance facts, not evidence that a specific
TLS connection offered that certificate.

No current exact release-assets.githubusercontent.com leaf could be verified
from the accessible public CT results. Historical wildcard issuance included
id 29813086713, a final RSA-4096 leaf for *.githubusercontent.com issued
2026-09-13 through 2026-12-12 by Let's Encrypt YR1. A local OpenSSL and Dunit
path witness validates it at 2026-09-14, and it is expired at the audit date.
The newest accessible wildcard listing was also already expired. The
[official ISRG inventory](https://letsencrypt.org/certificates/) identifies the
YR1 → Root YR cross-signed by ISRG X1 path. No inference about the present
production asset leaf is made. Do not fetch or trust a CT precertificate.

Fetch the exact public audit inputs using ordinary HTTPS and the issuer's
public links, not a bypass of local network policy:

```sh
mkdir ca-audit
for entry in R46:4256644734 R36:4267304690 E46:4256644603 E36:4267304693 github-leaf:29824981846 wildcard-29813086713:29813086713; do
  name=${entry%:*}; id=${entry#*:}
  curl --fail --location "https://crt.sh/?d=$id" -o "ca-audit/$name.pem"
  openssl x509 -in "ca-audit/$name.pem" -outform DER -out "ca-audit/$name.der"
done
curl --fail --location https://letsencrypt.org/certs/isrgrootx1.der -o ca-audit/X1.der
curl --fail --location https://letsencrypt.org/certs/gen-y/root-yr-by-x1.der -o ca-audit/YR.der
curl --fail --location https://letsencrypt.org/certs/gen-y/int-yr1.der -o ca-audit/YR1.der
cargo run --release --locked --manifest-path tools/fixtures/pbc_github_public_chain/Cargo.toml -- ca-audit
# Explicitly review-only, fresh local output; never install this file:
cargo run --release --locked --manifest-path tools/fixtures/pbc_github_public_chain/Cargo.toml -- ca-audit ca-audit/candidate-review.dcrt
```

All nine public DER inputs are individually pinned. Dunit verifies every
selected root/intermediate/leaf signature, separately checks the actual
github.com chain using an in-time leaf and exact hostname, and checks the
historical wildcard chain only in its validity interval. Every one-byte
signature corruption, expired/wrong-host/unrelated-anchor chain and
corrupted/truncated DCRT is rejected. E46/E36 are tested for algorithm
compatibility only; they are not included in the review DCRT. The two
self-signed roots selected for the review artifact are R46 and ISRG X1
(2877 bytes, SHA-256 b8fb038f8445dd7fbe9c0bcd563885530bc559d96db8e6b94568594c16074eb3);
intermediates/leaf certificates are never elevated to trust anchors.
The blob's SHA-256 trailer checks integrity, not publisher authentication.

## Optional native RSA certificate signature support

The new `rsa-sha384-certs` feature uses exact RustCrypto rsa 0.9.10 and sha2
0.10.9 (with OID support). Only the public-key PKCS#1 v1.5 signature verifier
is called, with a bounded 2048–4096-bit encoded key and exact signature
length. RSA private-key, encryption and decryption operations are outside
scope. The [Marvin timing advisory](https://rustsec.org/advisories/RUSTSEC-2023-0071.html)
concerns private-key operations; this client never performs any RSA private
operation. The 0.9.10 maintenance release also supersedes the older 0.9.9
API-compatible release. No custom RSA or digest implementation is added.

SHA384-with-RSA AlgorithmIdentifier is optional and accepts absent or
canonical NULL parameters, rejecting all others and trailing DER. Both
inner/outer certificate algorithms must agree as before. ClientHello adds
the certificate signature scheme 0x0501 only with the feature; it is not
accepted for TLS 1.3 CertificateVerify. The RSA-PSS SHA-256 CertificateVerify
path and X25519/data cipher-suite/hash choice remain unchanged. No-feature
and P384-only exact ClientHello test bytes remain unchanged.

```sh
cargo test --release --locked --manifest-path userspace/tls-core/Cargo.toml --features p384-certs,rsa-sha384-certs
python3 tools/test_tls_core.py
python3 tools/test_tls_core.py --p384
```

Native DCRT witness using exact historical #827 Minimal and a separate
native audit ELF, no installer payload, no NIC, no persistent disk, no
trust activation:

```sh
cd tools/fixtures/pbc_github_public_chain/native
cargo build --locked --release --target ../../../../userspace/x86_64-unknown-none.json \
  -Z build-std=core,alloc -Z build-std-features=compiler-builtins-mem -Z json-target-spec
cd ../../../..
python3 tools/test_pbc_public_chain_native.py --stock /path/to/verified-build-827-minimal.iso \
  --worker /path/to/native_pbc_public_chain_witness --certs ca-audit \
  --blob ca-audit/candidate-review.dcrt --workdir build/pbc-ca-audit
```

Controlled native acquisition regression reproduces the observed RSA signature
*algorithms* with fresh local private test PKI (RSA4096 SHA384 root, RSA3072
SHA384 intermediate, RSA4096 SHA256 leaf) and an isolated TEST-NET HTTPS peer.
Actual DWM Terminal ordinary package client verifies the first archive and
rejects the corrupted one. It does not enroll any public review root or
claim public network service. Build the actual worker with `rsa-sha384-certs`
in addition to any explicit existing features:

```sh
python3 tools/test_pbc_release_acquisition.py --stock /path/to/compatible-dwm.iso \
  --fetcher /path/to/feature-on-pbc_fetcher --source /path/to/pinned-bzip2-1.0.8.tar.gz \
  --workdir build/pbc-rsa384-acquisition --rsa-sha384 --modes source source-corrupt
```

## Release and activation boundary

The normal DWM and Minimal stock profile include discovery-only PBC and
their corresponding init/network supervisors. No stock profile contains
pbc_fetcher, pbc-fetch-on-request.policy, pbc-fetch.v1 or pbc-roots.dcrt.
The existing fetcher alone reads `/system/boot-services/pbc-roots.dcrt` and
holds the one-shot outbound grant through init. This review material does
not change that authority, route admission or default runtime TLS trust.

On 2027-01-02 the Package Base API confirmed the published pre-release
`source-bzip2-1.0.8-ab5a0317`, commit cc12ced75d2b86721da64d1b95fef417ef8d2bd8,
asset 988862537. Independently downloaded via configured host HTTPS:
HTTP200, one HTTPS redirect, 810029 bytes, SHA-256
ab5a03176ee106d3f0fa90e381da478ddae405918153cca248e682cd0c4a2269; exact byte
match with prior upstream source pin. Both configured host endpoint
connections exposed the development proxy issuer, not the public certificate
chains. No development proxy trust root was collected or embedded.

Before selecting any production profile, qualify the actual current two-host
native TLS handshakes including complete correct public certification paths,
certificate purpose/time validation, and exact asset digest. Only then may a
human-approved, authenticated release profile pin that exact bounded policy,
verified PBC-only roots and separately scoped fetcher. A DCRT checksum, the
host's proxy transfer, or CT issuance does not independently authorize trust
or represent a signed OS update. Preserve the existing sourceware no-redirect
path and exclude all fixture roots/keys from releases. Failure to qualify the
second origin is a blocker, not a license to import all public roots.

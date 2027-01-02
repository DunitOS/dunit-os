# Public P-384 chain compatibility witness (opt-in)

The fixture verifies exact public Let's Encrypt CA certificates, never creates a
production trust store, and never contacts an application endpoint. Download the
DER files listed by the [official chain inventory](https://letsencrypt.org/certificates/)
to a fresh local directory:

```sh
mkdir ca-audit
for f in isrgrootx1.der isrg-root-x2.der \
  gen-y/root-x2-by-x1.der gen-y/root-ye.der gen-y/root-ye-by-x2.der \
  gen-y/int-ye1.der gen-y/int-ye2.der gen-y/int-ye3.der \
  gen-y/root-yr-by-x1.der gen-y/int-yr1.der gen-y/int-yr2.der; do
    curl --fail --location "https://letsencrypt.org/certs/$f" -o "ca-audit/${f##*/}"
done
cargo run --release --locked --manifest-path tools/fixtures/pbc_p384_public_chain/Cargo.toml -- ca-audit
```

All inputs have fixed SHA-256 pins in the witness. It checks the current
default ECDSA CA path (YE1/YE2 → Root YE → ISRG Root X2 → X1), the standby YE3,
self-signatures, and RSA YR1/YR2 regression paths. Cross-signed public key
identity, tampered signatures, malformed/off-curve points, key/algorithm
mismatch and in-memory DCRT integrity are checked using the real TLS core.
The resulting success is **CA signature compatibility only**; a complete
end-entity hostname/time/revocation/trust-chain qualification and a genuinely
public native network transfer are separate. No DER files are included in
the repository's production image profiles.

The optional TLS-core feature `p384-certs` exact-pins RustCrypto p384 0.13.1
and transitive Cargo.lock versions. Existing no-feature behavior and the
public-root negative witness remain unchanged. The P-384 backend uses
RustCrypto's SEC1 point validation, DER ECDSA parser and SHA-384 verifier
for X.509 issuer signatures and TLS 1.3 CertificateVerify scheme 0x0503.
X25519 key agreement and the original SHA-256 AEAD/HKDF suites are unchanged.
Unsupported ECDSA combinations remain rejected.

Run `python3 tools/test_tls_core.py --p384` for the pinned optional
backend's unit tests and real loopback OpenSSL TLS 1.3 handshakes with RSA,
P-256 and P-384 leaf keys, all signed by a fresh P-384 CA with SHA-384.
The suite requires rejection for wrong hostname, expired certificate and
an unrelated CA. It creates no reusable trust or production artifact.

## Native controlled endpoint

Compile the separately selected acquisition worker:

```sh
cd userspace/system_apps/pbc_fetcher
cargo build --locked --release --target ../../../userspace/x86_64-unknown-none.json \
  -Z build-std=core,alloc -Z build-std-features=compiler-builtins-mem \
  -Z json-target-spec --features p384-certs
```

Then use the normal scoped acquisition test with its opt-in local P-384 CA
and leaf certificate (both secp384r1/SHA-384). The stock release has no test
CA, fetch route activation, or new grant. The proof uses the real DWM Terminal
command through the existing userspace init, an ordinary TLS 1.3 session and
the authentic independently pinned 810029-byte source archive.

```sh
python3 tools/test_pbc_release_acquisition.py --stock build/dunit_dwm.iso \
  --fetcher userspace/system_apps/pbc_fetcher/target/x86_64-unknown-none/release/pbc_fetcher \
  --source /path/to/bzip2-1.0.8.tar.gz --workdir build/pbc-p384-proof \
  --p384 --modes source source-corrupt
```

The feature is off by default until the full release TLS matrix is approved.
Do not globally trust new CAs or substitute a test or HTTPS proxy root for the
real public endpoint.

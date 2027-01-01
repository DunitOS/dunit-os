# Public root parser and verifier witness (host-only)

Run from an authorized checkout with the published ISRG X1 and X2 PEM files:

```sh
cargo run --release --offline --locked --manifest-path tools/fixtures/pbc_public_root/Cargo.toml -- /path/to/ISRG_Root_X1.crt /path/to/ISRG_Root_X2.crt
```

The witness pins the exact DER fingerprints published by ISRG in its
[CP/CPS v6.1](https://letsencrypt.org/documents/isrg-cp-cps-v6.1/).
It exercises Dunit's actual TLS certificate parser, RSA-4096 self-signature,
validity/leaf identity rejection, and serialized certificate-store integrity.
X2 (P-384) must remain unsupported by the current verifier.

This is not a production trust store change, public TLS chain qualification,
or authorization for package downloads. No proxy root is accepted or shipped.

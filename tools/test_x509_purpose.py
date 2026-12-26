#!/usr/bin/env python3
"""Real local signed TLS purpose fixtures; no external trust or network."""
from dataclasses import dataclass
import os
from pathlib import Path
import select
import ssl
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
HOST = "purpose.du.net.test"
PROBE = r"""
use std::io::{Read, Write, Stdin, Stdout};
use dunit_tls_core::{ByteStream, Certificate, TlsClient, TlsError};
struct Pipes(Stdin, Stdout);
impl ByteStream for Pipes {
    fn read_bytes(&mut self, data: &mut [u8]) -> Result<usize,TlsError> {
        self.0.read(data).map_err(|_| TlsError::Transport(5))
    }
    fn write_all_bytes(&mut self, data: &[u8]) -> Result<(),TlsError> {
        self.1.write_all(data).and_then(|_| self.1.flush()).map_err(|_| TlsError::Transport(5))
    }
}
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let roots = vec![Certificate::parse(&std::fs::read(&args[2]).unwrap()).unwrap()];
    let now = args[3].parse().unwrap();
    let host = &args[4];
    if args[1] == "chain" {
        let chain = args[5..].iter().map(|p| std::fs::read(p).unwrap()).collect::<Vec<_>>();
        match dunit_tls_core::x509::verify_chain(&chain, &roots, host, now) {
            Ok(_) => eprintln!("CHAIN_OK"),
            Err(TlsError::InvalidCertificate) => { eprintln!("CHAIN_INVALID"); std::process::exit(2); }
            Err(other) => panic!("unexpected verification error: {other}"),
        }
        return;
    }
    let stream = Pipes(std::io::stdin(), std::io::stdout());
    let mut tls = match TlsClient::connect(stream, host, &roots, now, [0x42;32], [0x17;32]) {
        Ok(tls) => tls,
        Err(TlsError::InvalidCertificate) => { eprintln!("TLS_INVALID"); std::process::exit(2); }
        Err(other) => panic!("TLS handshake error: {other}"),
    };
    tls.write_all(b"purpose-ping").unwrap();
    let mut received = Vec::new();
    let mut buf = [0;64];
    loop {
        let len = tls.read(&mut buf).unwrap();
        if len == 0 { break; }
        received.extend_from_slice(&buf[..len]);
    }
    assert_eq!(received, b"purpose-pong");
    let _ = tls.close_notify();
    eprintln!("TLS_OK");
}
"""

@dataclass(frozen=True)
class Cert:
    pem: Path
    der: Path
    key: Path

@dataclass(frozen=True)
class Vector:
    name: str
    valid: bool
    chain: tuple[Cert, ...]
    openssl_valid: bool | None = None

def openssl(*args: object) -> None:
    subprocess.run(["openssl", *(str(a) for a in args)], check=True,
                   stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)

def generate_vectors(work: Path) -> tuple[Cert, list[Vector], int]:
    """Generate an independent, ephemeral .test-only PKI with signed cases."""
    serial = 1

    def issue(name: str, extensions: list[str], issuer: Cert | None = None) -> Cert:
        nonlocal serial
        key, pem, der = (work / f"{name}.{ext}" for ext in ("key", "pem", "der"))
        openssl("ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", key)
        if issuer is None:
            args = ["req", "-x509", "-new", "-key", key, "-sha256", "-days", "30",
                    "-subj", f"/CN={name}", "-set_serial", str(serial), "-out", pem]
            for ext in extensions:
                args.extend(["-addext", ext])
            openssl(*args)
        else:
            csr, extfile = work / f"{name}.csr", work / f"{name}.ext"
            openssl("req", "-new", "-key", key, "-subj", f"/CN={name}", "-out", csr)
            extfile.write_text("\n".join(extensions) + "\n")
            openssl("x509", "-req", "-in", csr, "-CA", issuer.pem, "-CAkey", issuer.key,
                    "-set_serial", str(serial), "-days", "30", "-sha256", "-extfile", extfile, "-out", pem)
        serial += 1
        openssl("x509", "-in", pem, "-outform", "DER", "-out", der)
        return Cert(pem, der, key)

    root = issue("Dunit Purpose Test Root", ["basicConstraints=critical,CA:TRUE", "keyUsage=critical,keyCertSign,cRLSign"])

    def ca(name: str, *, eku: str | None = None, ku: str | None = "keyUsage=critical,keyCertSign,cRLSign",
           issuer: Cert = root, pathlen: int = 0) -> Cert:
        extensions = [f"basicConstraints=critical,CA:TRUE,pathlen:{pathlen}"]
        if ku:
            extensions.append(ku)
        if eku:
            extensions.append(eku)
        return issue(name, extensions, issuer)

    def leaf(name: str, issuer: Cert, *, ku: str | None = "keyUsage=critical,digitalSignature",
             eku: str | None = "extendedKeyUsage=serverAuth") -> Cert:
        extensions = ["basicConstraints=CA:FALSE", f"subjectAltName=DNS:{HOST}"]
        if ku:
            extensions.append(ku)
        if eku:
            extensions.append(eku)
        return issue(name, extensions, issuer)

    unconstrained = ca("unconstrained")
    server = ca("server", eku="extendedKeyUsage=serverAuth")
    any_eku = ca("any-purpose", eku="extendedKeyUsage=anyExtendedKeyUsage")
    client = ca("client-only", eku="extendedKeyUsage=clientAuth")
    no_certsign = ca("ca-no-certsign", ku="keyUsage=critical,digitalSignature")
    bad_ku = ca("ca-malformed-ku", ku="2.5.29.15=DER:03:01:00")
    bad_eku = ca("ca-malformed-eku", eku="2.5.29.37=DER:30:00")
    upper = ca("upper-client-only", eku="extendedKeyUsage=clientAuth", pathlen=1)
    lower = ca("lower-unconstrained", issuer=upper)
    vectors = [
        Vector("direct-signing", True, (leaf("leaf-signing", root),), True),
        Vector("direct-legacy-no-usage", True, (leaf("leaf-no-usage", root, ku=None, eku=None),), True),
        # SSL-server purpose alone permits encipherment for traditional RSA
        # key exchange. TLS 1.3 CertificateVerify requires digitalSignature.
        Vector("leaf-no-digital-signature", False,
               (leaf("leaf-encipherment", root, ku="keyUsage=keyEncipherment"),)),
        Vector("leaf-client-only", False,
               (leaf("leaf-client", root, eku="extendedKeyUsage=clientAuth"),), False),
        # Preserve the existing explicit serverAuth end-entity policy.
        Vector("leaf-any-only", False,
               (leaf("leaf-any", root, eku="extendedKeyUsage=anyExtendedKeyUsage"),)),
        Vector("leaf-malformed-ku", False,
               (leaf("leaf-bad-ku", root, ku="2.5.29.15=DER:03:01:00"),)),
        Vector("leaf-invalid-ku-padding", False,
               (leaf("leaf-bad-padding", root, ku="2.5.29.15=DER:03:02:07:81"),)),
        Vector("leaf-malformed-eku", False,
               (leaf("leaf-bad-eku", root, eku="2.5.29.37=DER:30:00"),)),
        Vector("ca-unrestricted", True, (leaf("leaf-unconstrained", unconstrained), unconstrained), True),
        Vector("ca-server", True, (leaf("leaf-server", server), server), True),
        # RFC 5280's special unrestricted-purpose OID. Some OpenSSL
        # releases deliberately require explicit purpose in their SSL
        # purpose check; do not make Dunit's compatibility rule depend on it.
        Vector("ca-any-purpose", True, (leaf("leaf-any-ca", any_eku), any_eku)),
        Vector("ca-client-only", False, (leaf("leaf-client-ca", client), client), False),
        Vector("ca-no-keycertsign", False, (leaf("leaf-bad-sign-ca", no_certsign), no_certsign), False),
        Vector("ca-malformed-ku", False, (leaf("leaf-bad-ku-ca", bad_ku), bad_ku)),
        Vector("ca-malformed-eku", False, (leaf("leaf-bad-eku-ca", bad_eku), bad_eku)),
        Vector("ca-deep-client-only", False, (leaf("leaf-deep", lower), lower, upper), False),
    ]
    return root, vectors, int(time.time()) + 2

def chain_probe(probe: Path, root: Cert, vector: Vector, now: int, work: Path) -> None:
    result = subprocess.run([str(probe), "chain", str(root.der), str(now), HOST,
                             *(str(cert.der) for cert in vector.chain)],
                            capture_output=True, text=True, timeout=30)
    expected = (0, "CHAIN_OK") if vector.valid else (2, "CHAIN_INVALID")
    assert result.returncode == expected[0] and expected[1] in result.stderr, (vector.name, result.returncode, result.stderr)
    if vector.openssl_valid is not None:
        args = ["openssl", "verify", "-purpose", "sslserver", "-verify_hostname", HOST,
                "-CAfile", str(root.pem), "-attime", str(now)]
        if len(vector.chain) > 1:
            intermediates = work / f"{vector.name}-intermediates.pem"
            intermediates.write_bytes(b"".join(cert.pem.read_bytes() for cert in vector.chain[1:]))
            args += ["-untrusted", str(intermediates)]
        args.append(str(vector.chain[0].pem))
        independent = subprocess.run(args, capture_output=True, text=True, timeout=10)
        assert (independent.returncode == 0) == vector.openssl_valid, (vector.name, independent.stdout, independent.stderr)
    print(f"{vector.name}: {'accepted' if vector.valid else 'rejected'}")

def tls_pipe_probe(probe: Path, root: Cert, vector: Vector, now: int, work: Path) -> None:
    """Actual TlsClient vs OpenSSL TLS1.3 MemoryBIO over stdio; no sockets."""
    chain_pem = work / f"{vector.name}-chain.pem"
    chain_pem.write_bytes(b"".join(cert.pem.read_bytes() for cert in vector.chain))
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.minimum_version = context.maximum_version = ssl.TLSVersion.TLSv1_3
    context.load_cert_chain(str(chain_pem), str(vector.chain[0].key))
    incoming, outgoing = ssl.MemoryBIO(), ssl.MemoryBIO()
    server = context.wrap_bio(incoming, outgoing, server_side=True)
    child = subprocess.Popen([str(probe), "tls", str(root.der), str(now), HOST],
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    assert child.stdin is not None and child.stdout is not None and child.stderr is not None
    handshake = False
    response_sent = False
    request = bytearray()
    deadline = time.monotonic() + 30
    try:
        while child.poll() is None:
            if time.monotonic() >= deadline:
                raise TimeoutError(vector.name)
            try:
                if not handshake:
                    server.do_handshake()
                    handshake = True
                if handshake and not response_sent:
                    request.extend(server.read(64))
                    if len(request) >= len(b"purpose-ping"):
                        assert request == b"purpose-ping", (vector.name, request)
                        server.write(b"purpose-pong")
                        response_sent = True
                if response_sent:
                    server.unwrap()
            except (ssl.SSLWantReadError, ssl.SSLWantWriteError):
                pass
            except ssl.SSLError:
                if vector.valid:
                    raise
            try:
                if outgoing.pending:
                    child.stdin.write(outgoing.read())
                    child.stdin.flush()
            except BrokenPipeError:
                break
            if select.select([child.stdout], [], [], min(0.1, max(0, deadline - time.monotonic())))[0]:
                data = os.read(child.stdout.fileno(), 65536)
                if not data:
                    break
                incoming.write(data)
        code = child.wait(timeout=5)
        stderr = child.stderr.read().decode(errors="replace")
        expected = (0, "TLS_OK") if vector.valid else (2, "TLS_INVALID")
        assert code == expected[0] and expected[1] in stderr, (vector.name, code, stderr)
        assert response_sent == vector.valid, (vector.name, "application data accepted with invalid certificate")
    finally:
        if child.poll() is None:
            child.kill()
            child.wait()
        child.stdin.close()
        child.stdout.close()
        child.stderr.close()
    print(f"TLS 1.3/OpenSSL {vector.name}: {'accepted' if vector.valid else 'rejected'}")

def main() -> None:
    with tempfile.TemporaryDirectory(prefix="dunit-x509-purpose-") as directory:
        work = Path(directory)
        compiler = os.environ.get("RUSTC", "rustc")
        src = ROOT / "userspace/tls-core/src/lib.rs"
        lib, probe = work / "libdunit_tls_core.rlib", work / "probe"
        subprocess.run([compiler, "--edition=2021", "--crate-type=rlib", "--crate-name=dunit_tls_core",
                        "-O", "-Dwarnings", str(src), "-o", str(lib)], check=True)
        probe_rs = work / "probe.rs"
        probe_rs.write_text(PROBE)
        subprocess.run([compiler, "--edition=2021", "-O", "-Dwarnings", "--extern",
                        f"dunit_tls_core={lib}", str(probe_rs), "-o", str(probe)], check=True)
        root, vectors, now = generate_vectors(work)
        for vector in vectors:
            chain_probe(probe, root, vector, now, work)
        for vector in vectors:
            if vector.name in {"direct-signing", "ca-server", "ca-client-only", "ca-deep-client-only"}:
                tls_pipe_probe(probe, root, vector, now, work)
        print(f"X.509 purpose validation: {len(vectors)} signed chains and 4 real TLS 1.3 handshakes OK")

if __name__ == "__main__":
    main()

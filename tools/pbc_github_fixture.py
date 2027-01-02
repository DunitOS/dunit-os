"""Private, disconnected GitHub Release route witness. Never publish its policy or CA."""
import hashlib
from pathlib import Path
import struct
import subprocess
from pbc_network_fixture import SOURCE_SIZE,SOURCE_SHA,BUNDLE_SIZE,BUNDLE_SHA

ORIGIN="github.com"
ASSETS="release-assets.githubusercontent.com"
REPO="1511547130"
TAG="local-fixture-never-publish"
SOURCE_PATH=f"/DunitOS/Dunit-PB/releases/download/{TAG}/bzip2-1.0.8.tar.gz"
BUNDLE_PATH=f"/DunitOS/Dunit-PB/releases/download/{TAG}/bzip2.bundle"
ASSET_PATH=f"/github-production-release-asset/{REPO}/00000000-1111-2222-3333-444444444444?sp=r&sig=fixture%3D&jwt=local-only"
TARGET=f"https://{ASSETS}{ASSET_PATH}"
MODES=("github-source","github-bundle","github-http","github-host","github-repo","github-duplicate",
       "github-loop","github-corrupt","github-oversize")
TWO_HOPS=("github-source","github-bundle","github-loop","github-corrupt","github-oversize")
FIRST_REFUSALS=("github-http","github-host","github-repo","github-duplicate")

def generate(payload:Path,out:Path,*,bundle=False):
    if out.exists() or out.resolve().is_relative_to("/dev"):raise ValueError("private fresh fixture only")
    size,sha,leaf,header,route=((BUNDLE_SIZE,BUNDLE_SHA,"bzip2.bundle","DUNIT-PBC-FETCH-V1",BUNDLE_PATH)
        if bundle else (SOURCE_SIZE,SOURCE_SHA,"bzip2-source.tar.gz","DUNIT-PBC-SOURCE-FETCH-V1",SOURCE_PATH))
    if payload.is_symlink() or not payload.is_file() or payload.stat().st_size!=size:raise ValueError("unexpected payload")
    body=payload.read_bytes()
    if hashlib.sha256(body).hexdigest()!=sha:raise ValueError("unexpected reviewed payload")
    out.mkdir(mode=0o700,parents=True,exist_ok=False)
    (out/leaf).write_bytes(body)
    (out/"pbc-fetch.v1").write_text(f"{header}\nurl=https://{ORIGIN}{route}\nsize={size}\nsha256={sha}\n")
    # These certificates are trusted ONLY by the ephemeral guest fixture.
    # No host lookup/proxy is used; both names resolve in emulated TEST-NET.
    def run(*args):subprocess.run(["openssl",*args],cwd=out,check=True)
    run("ecparam","-name","prime256v1","-genkey","-noout","-out","ca.key")
    run("req","-new","-x509","-key","ca.key","-sha256","-days","3","-subj","/CN=Dunit isolated redirect fixture CA",
        "-addext","basicConstraints=critical,CA:TRUE","-addext","keyUsage=critical,keyCertSign,cRLSign","-out","ca.pem")
    for i,host in enumerate((ORIGIN,ASSETS)):
        run("ecparam","-name","prime256v1","-genkey","-noout","-out",f"server-{i}.key")
        run("req","-new","-key",f"server-{i}.key","-subj",f"/CN={host}","-out",f"server-{i}.csr")
        (out/f"server-{i}.ext").write_text(f"basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\nsubjectAltName=DNS:{host}\n")
        run("x509","-req","-in",f"server-{i}.csr","-CA","ca.pem","-CAkey","ca.key","-CAcreateserial",
            "-days","2","-sha256","-extfile",f"server-{i}.ext","-out",f"server-{i}.pem")
        run("verify","-CAfile","ca.pem","-verify_hostname",host,f"server-{i}.pem")
    run("x509","-in","ca.pem","-outform","DER","-out","ca.der")
    raw=(out/"ca.der").read_bytes()
    blob=b"DCRT"+struct.pack("<IIQI",1,1,1,1)+struct.pack("<I",len(raw))+raw
    (out/"roots.dcrt").write_bytes(blob+hashlib.sha256(blob).digest())

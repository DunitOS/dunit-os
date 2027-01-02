#!/usr/bin/env python3
"""Generate private disposable PBC HTTPS test material from reviewed binaries."""
import argparse
import hashlib
import json
from pathlib import Path
import struct
import subprocess

MANIFEST_PIN="efbed50f87a571fcf3f87874c0819d7c0c328f51d861765ddebb02879b699aac"
BUNDLE_SHA="afdc82b83c000bf9797370eada25a0714f800ea0037a09c6217b914469b4a3e5"
BUNDLE_SIZE=275186
ROUTE="/pbc/bzip2.bundle"
SOURCE_ROUTE="/pbc/bzip2-1.0.8.tar.gz"
SOURCE_SIZE=810029
SOURCE_SHA="ab5a03176ee106d3f0fa90e381da478ddae405918153cca248e682cd0c4a2269"
SOURCE_POLICY=(Path(__file__).resolve().parents[1]/"userspace/system_apps/pbc_bzip2_fetch.policy").read_bytes()
if SOURCE_POLICY!=(f"DUNIT-PBC-SOURCE-FETCH-V1\nurl=https://https.du.net.test{SOURCE_ROUTE}\nsize={SOURCE_SIZE}\nsha256={SOURCE_SHA}\n").encode():
    raise ValueError("fixed bzip2 test policy differs")
ZLIB_SOURCE_ROUTE="/pbc/zlib-99623ef.tar.gz"
ZLIB_SOURCE_SIZE=1569180
ZLIB_SOURCE_SHA="b19d5724a253e50dee58620937ed1ca4e1fa2e6305baa18375afd56f2a2b9355"
ZLIB_SOURCE_POLICY=(Path(__file__).resolve().parents[1]/"userspace/system_apps/pbc_zlib_fetch.policy").read_bytes()
if ZLIB_SOURCE_POLICY!=(f"DUNIT-PBC-ZLIB-SOURCE-FETCH-V1\nurl=https://https.du.net.test{ZLIB_SOURCE_ROUTE}\nsize={ZLIB_SOURCE_SIZE}\nsha256={ZLIB_SOURCE_SHA}\n").encode():
    raise ValueError("fixed zlib test policy differs")
SOURCE_PUBLIC_POLICY=(Path(__file__).resolve().parents[1]/"userspace/system_apps/pbc_bzip2_fetch.public.policy").read_bytes()
if SOURCE_PUBLIC_POLICY!=(f"DUNIT-PBC-SOURCE-FETCH-V1\nurl=https://sourceware.org/pub/bzip2/bzip2-1.0.8.tar.gz\nsize={SOURCE_SIZE}\nsha256={SOURCE_SHA}\n").encode():
    raise ValueError("fixed bzip2 public policy differs")
POLICY=(f"DUNIT-PBC-FETCH-V1\nurl=https://https.du.net.test{ROUTE}\n"
        f"size={BUNDLE_SIZE}\nsha256={BUNDLE_SHA}\n").encode()
EXPECTED={"app/bzip2","system/include/bzlib.h","system/lib/libbz2.a","system/share/licenses/bzip2/LICENSE"}

def read_file(path,limit):
    if path.is_symlink() or not path.is_file() or path.stat().st_size>limit:
        raise ValueError(f"not a bounded regular fixture file: {path}")
    return path.read_bytes()

def capsule(stage,manifest):
    raw=read_file(manifest,128*1024)
    if hashlib.sha256(raw).hexdigest()!=MANIFEST_PIN:raise ValueError("unexpected reviewed bundle manifest")
    package,=json.loads(raw)["packages"]
    if package["name"]!="bzip2" or {f["path"] for f in package["files"]}!=EXPECTED:
        raise ValueError("unexpected reviewed package inventory")
    if any(p.is_symlink() for p in stage.rglob("*")) or {p.relative_to(stage).as_posix() for p in stage.rglob("*") if p.is_file()}!={"bzip2/"+p for p in EXPECTED}:
        raise ValueError("unexpected reviewed stage tree")
    body=bytearray(b"DUNIT-PBC-BUNDLE1\n"+struct.pack("<I",len(raw))+raw)
    for row in sorted(package["files"],key=lambda f:f["path"]):
        data=read_file(stage/"bzip2"/row["path"],row["size"])
        if len(data)!=row["size"] or hashlib.sha256(data).hexdigest()!=row["sha256"]:
            raise ValueError("reviewed payload differs")
        body.extend(data)
    if len(body)!=BUNDLE_SIZE or hashlib.sha256(body).hexdigest()!=BUNDLE_SHA:raise ValueError("capsule identity differs")
    return bytes(body)

def generate(stage,manifest,out):
    body=capsule(stage,manifest)
    if out.exists() or out.is_symlink() or out.resolve().is_relative_to('/dev'):raise ValueError("fresh private fixture directory required")
    out.mkdir(mode=0o700,parents=True)
    (out/'bzip2.bundle').write_bytes(body);(out/'pbc-fetch.v1').write_bytes(POLICY)
    make_pki(out)
    print(f"Private local test fixture: {BUNDLE_SIZE} bytes, SHA-256 {BUNDLE_SHA}")

def make_rsa384_pki(out):
    # A disposable root/intermediate signed with SHA384 and RSA leaf signed
    # with SHA256. Reflect the algorithms observed in public Sectigo R46/R36
    # issuance without using a public root or key in a controlled transport.
    def ssl(*args):
        subprocess.run(["openssl", *args], cwd=out, check=True)
    ssl("genrsa","-out","ca.key","4096")
    ssl("req","-new","-x509","-key","ca.key","-sha384","-days","3",
        "-subj","/CN=Dunit PBC Local RSA384 Root",
        "-addext","basicConstraints=critical,CA:TRUE,pathlen:1",
        "-addext","keyUsage=critical,keyCertSign,cRLSign","-out","ca.pem")
    ssl("genrsa","-out","intermediate.key","3072")
    ssl("req","-new","-key","intermediate.key","-subj","/CN=Dunit PBC Local RSA384 Intermediate","-out","intermediate.csr")
    (out/"intermediate.ext").write_text("basicConstraints=critical,CA:TRUE,pathlen:0\nkeyUsage=critical,keyCertSign,cRLSign\n")
    ssl("x509","-req","-in","intermediate.csr","-CA","ca.pem","-CAkey","ca.key","-CAcreateserial",
        "-days","2","-sha384","-extfile","intermediate.ext","-out","intermediate.pem")
    ssl("genrsa","-out","server.key","4096")
    ssl("req","-new","-key","server.key","-subj","/CN=https.du.net.test","-out","server.csr")
    (out/"server.ext").write_text("basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\nsubjectAltName=DNS:https.du.net.test\n")
    ssl("x509","-req","-in","server.csr","-CA","intermediate.pem","-CAkey","intermediate.key","-CAcreateserial",
        "-days","2","-sha256","-extfile","server.ext","-out","server.pem")
    ssl("verify","-CAfile","ca.pem","-untrusted","intermediate.pem","server.pem")
    with (out/"server.pem").open("ab") as stream:
        stream.write((out/"intermediate.pem").read_bytes())
    ssl("x509","-in","ca.pem","-outform","DER","-out","ca.der")
    raw=(out/'ca.der').read_bytes()
    blob=b'DCRT'+struct.pack('<IIQI',1,1,1,1)+struct.pack('<I',len(raw))+raw
    (out/'roots.dcrt').write_bytes(blob+hashlib.sha256(blob).digest())


def make_pki(out, *, p384=False, rsa_sha384=False):
    if p384 and rsa_sha384:
        raise ValueError("one private certificate fixture per run")
    if rsa_sha384:
        return make_rsa384_pki(out)
    # Private TLS fixtures only. A P-384 leaf requires TLS scheme 0x0503;
    # the P-384 CA signs certificate TBS with SHA-384 as independently tested.
    curve="secp384r1" if p384 else "prime256v1"
    digest="-sha384" if p384 else "-sha256"
    def ssl(*args):subprocess.run(['openssl',*args],cwd=out,check=True)
    ssl('ecparam','-name',curve,'-genkey','-noout','-out','ca.key')
    ssl('req','-new','-x509','-key','ca.key',digest,'-days','3','-subj','/CN=Dunit PBC Local Fixture CA',
        '-addext','basicConstraints=critical,CA:TRUE','-addext','keyUsage=critical,keyCertSign,cRLSign','-out','ca.pem')
    ssl('ecparam','-name',curve,'-genkey','-noout','-out','server.key')
    ssl('req','-new','-key','server.key','-subj','/CN=https.du.net.test','-out','server.csr')
    (out/'server.ext').write_text('basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\nsubjectAltName=DNS:https.du.net.test\n')
    ssl('x509','-req','-in','server.csr','-CA','ca.pem','-CAkey','ca.key','-CAcreateserial','-days','2',digest,'-extfile','server.ext','-out','server.pem')
    ssl('verify','-CAfile','ca.pem','server.pem');ssl('x509','-in','ca.pem','-outform','DER','-out','ca.der')
    raw=(out/'ca.der').read_bytes();blob=b'DCRT'+struct.pack('<IIQI',1,1,1,1)+struct.pack('<I',len(raw))+raw
    (out/'roots.dcrt').write_bytes(blob+hashlib.sha256(blob).digest())


def generate_source(archive,out,*,p384=False,rsa_sha384=False):
    body=read_file(archive,SOURCE_SIZE)
    if len(body)!=SOURCE_SIZE or hashlib.sha256(body).hexdigest()!=SOURCE_SHA:raise ValueError("unreviewed upstream source archive")
    if out.exists() or out.is_symlink() or out.resolve().is_relative_to('/dev'):raise ValueError("fresh private source fixture directory required")
    out.mkdir(mode=0o700,parents=True)
    (out/'bzip2-source.tar.gz').write_bytes(body);(out/'pbc-fetch.v1').write_bytes(SOURCE_POLICY)
    make_pki(out,p384=p384,rsa_sha384=rsa_sha384)
    print(f"Private local source test fixture: {SOURCE_SIZE} bytes, SHA-256 {SOURCE_SHA}")


def generate_zlib_source(archive,out):
    body=read_file(archive,ZLIB_SOURCE_SIZE)
    if len(body)!=ZLIB_SOURCE_SIZE or hashlib.sha256(body).hexdigest()!=ZLIB_SOURCE_SHA:
        raise ValueError("unreviewed zlib upstream archive")
    if out.exists() or out.is_symlink() or out.resolve().is_relative_to('/dev'):
        raise ValueError("fresh private zlib source fixture required")
    out.mkdir(mode=0o700,parents=True)
    (out/'zlib-source.tar.gz').write_bytes(body)
    (out/'pbc-fetch.v1').write_bytes(ZLIB_SOURCE_POLICY)
    make_pki(out)
    print(f"Private local zlib source test fixture: {ZLIB_SOURCE_SIZE} bytes, SHA-256 {ZLIB_SOURCE_SHA}")


def generate_public_source_proxy(out):
    """Use only the configured developer proxy and pre-existing host trust.
    The resulting CA is deliberately local-only and must never ship."""
    import os,re,ssl
    from urllib.parse import urlsplit
    u=urlsplit(os.environ.get('HTTPS_PROXY') or os.environ.get('https_proxy') or '')
    if u.scheme!='http' or not u.hostname or not u.port or u.username or u.password:
        raise ValueError('configured unauthenticated HTTPS proxy required')
    result=subprocess.run(['openssl','s_client','-proxy',f'{u.hostname}:{u.port}',
        '-connect','sourceware.org:443','-servername','sourceware.org','-verify_hostname','sourceware.org','-showcerts','-verify_return_error'],
        input=b'',stdout=subprocess.PIPE,stderr=subprocess.PIPE,timeout=20)
    if result.returncode:raise ValueError('sourceware HTTPS through configured proxy did not verify')
    certs=re.findall(rb'-----BEGIN CERTIFICATE-----.*?-----END CERTIFICATE-----',result.stdout,re.S)
    if len(certs)<2:raise ValueError('configured proxy certificate chain unavailable')
    if out.exists() or out.is_symlink() or out.resolve().is_relative_to('/dev'):raise ValueError('fresh private proxy fixture directory required')
    out.mkdir(mode=0o700,parents=True)
    root=out/'root.pem';root.write_bytes(certs[-1]+b'\n')
    cafile=ssl.get_default_verify_paths().cafile
    if not cafile:raise ValueError('host trust store not available')
    subprocess.run(['openssl','verify','-CAfile',cafile,str(root)],check=True)
    raw=subprocess.check_output(['openssl','x509','-in',str(root),'-outform','DER'])
    blob=b'DCRT'+struct.pack('<IIQI',1,1,1,1)+struct.pack('<I',len(raw))+raw
    (out/'roots.dcrt').write_bytes(blob+hashlib.sha256(blob).digest());(out/'pbc-fetch.v1').write_bytes(SOURCE_PUBLIC_POLICY)
    print('Developer-only configured proxy trust verified; not production.')

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('--stage',type=Path,required=True);p.add_argument('--review',type=Path,required=True);p.add_argument('--out',type=Path,required=True);a=p.parse_args();generate(a.stage,a.review,a.out)

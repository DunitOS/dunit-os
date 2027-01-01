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
    def ssl(*args):subprocess.run(['openssl',*args],cwd=out,check=True)
    ssl('ecparam','-name','prime256v1','-genkey','-noout','-out','ca.key')
    ssl('req','-new','-x509','-key','ca.key','-sha256','-days','3','-subj','/CN=Dunit PBC Local Fixture CA',
        '-addext','basicConstraints=critical,CA:TRUE','-addext','keyUsage=critical,keyCertSign,cRLSign','-out','ca.pem')
    ssl('ecparam','-name','prime256v1','-genkey','-noout','-out','server.key')
    ssl('req','-new','-key','server.key','-subj','/CN=https.du.net.test','-out','server.csr')
    (out/'server.ext').write_text('basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\nsubjectAltName=DNS:https.du.net.test\n')
    ssl('x509','-req','-in','server.csr','-CA','ca.pem','-CAkey','ca.key','-CAcreateserial','-days','2','-sha256','-extfile','server.ext','-out','server.pem')
    ssl('verify','-CAfile','ca.pem','server.pem');ssl('x509','-in','ca.pem','-outform','DER','-out','ca.der')
    raw=(out/'ca.der').read_bytes();blob=b'DCRT'+struct.pack('<IIQI',1,1,1,1)+struct.pack('<I',len(raw))+raw
    (out/'roots.dcrt').write_bytes(blob+hashlib.sha256(blob).digest())
    print(f"Private local test fixture: {BUNDLE_SIZE} bytes, SHA-256 {BUNDLE_SHA}")

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('--stage',type=Path,required=True);p.add_argument('--review',type=Path,required=True);p.add_argument('--out',type=Path,required=True);a=p.parse_args();generate(a.stage,a.review,a.out)

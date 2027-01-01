#!/usr/bin/env python3
"""Build a private second graph from two independently reviewed real packages."""
import argparse
import hashlib
import json
from pathlib import Path

BZIP_PIN='efbed50f87a571fcf3f87874c0819d7c0c328f51d861765ddebb02879b699aac'
ZLIB_PIN='d8a31c66f203f9b772cc891c13afec888ba3da3471c01a78d5c2c6159752bb04'
WITNESS_PIN='b4b238f857d13ec920744c77989a35f830e421d5f5e2075b976a420332e2c660'
SDK_PIN='12955f582754713ff9558d39892664b841eb07593ae1a469f5e8f4fc2e31d650'
ABI_PIN='cc71f26bb443a90817cb52179c141ed136e5bbd4bcfddc232d8bf54894c1bf01'

def canonical(value):
    return (json.dumps(value,sort_keys=True,separators=(',',':'))+'\n').encode()

def sha(data):return hashlib.sha256(data).hexdigest()

def exact(path,expected,size=None):
    if path.is_symlink() or not path.is_file() or path.stat().st_size>4*1024*1024:
        raise ValueError(f'not bounded regular input: {path}')
    data=path.read_bytes()
    if sha(data)!=expected or size is not None and len(data)!=size:
        raise ValueError(f'input differs: {path}')
    return data

def verified_package(stage,review,pin,package):
    raw=exact(review,pin);doc=json.loads(raw)
    row,=doc['packages']
    if doc['kind']!='offline-stage-review' or doc['target']!='x86_64' or row['name']!=package:
        raise ValueError('review identity differs')
    expected={f['path'] for f in row['files']}
    paths={p.relative_to(stage).as_posix() for p in stage.rglob('*') if p.is_file()}
    if paths!=expected or any(p.is_symlink() for p in stage.rglob('*')):
        raise ValueError(f'{package} stage inventory differs')
    return row,{f['path']:exact(stage/f['path'],f['sha256'],f['size']) for f in row['files']}

def make(bzip,zlib,bzip_review,zlib_review,witness,out):
    if out.exists() or out.is_symlink() or out.resolve().is_relative_to('/dev'):
        raise ValueError('fresh private graph directory required')
    bp,bfiles=verified_package(bzip,bzip_review,BZIP_PIN,'bzip2')
    zp,zfiles=verified_package(zlib,zlib_review,ZLIB_PIN,'zlib')
    executable=exact(witness,WITNESS_PIN,87600)
    proof={'name':'zlib-proof','files':[{'path':'app/zlib-proof','size':len(executable),'sha256':WITNESS_PIN,'executable':True}]}
    # These are current combined review inputs, not a claim that the
    # historical zlib artifact was built with the bzip2 SDK.
    context={'format':1,'kind':'combined-fixture-graph-review','original_reviews':{'bzip2':BZIP_PIN,'zlib':ZLIB_PIN},
             'sdk_sha256':SDK_PIN,'abi_sha256':ABI_PIN,'witness_sha256':WITNESS_PIN}
    plan=canonical(context)
    manifest=canonical({'format':1,'kind':'offline-stage-review','target':'x86_64','plan_sha256':sha(plan),
                        'sdk_sha256':SDK_PIN,'abi_sha256':ABI_PIN,'packages':[bp,zp,proof]})
    for package,files in [('bzip2',bfiles),('zlib',zfiles),('zlib-proof',{'app/zlib-proof':executable})]:
        for relative,data in files.items():
            dest=out/'packages'/package/relative
            dest.parent.mkdir(parents=True,exist_ok=True);dest.write_bytes(data)
    (out/'review.json').write_bytes(manifest);(out/'combined-review-context.json').write_bytes(plan)
    print('second graph review',sha(manifest),sum(len(f['files']) for f in [bp,zp,proof]))

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    for arg in ('bzip','zlib','bzip-review','zlib-review','witness','out'):p.add_argument('--'+arg,type=Path,required=True)
    a=p.parse_args();make(a.bzip,a.zlib,a.bzip_review,a.zlib_review,a.witness,a.out)

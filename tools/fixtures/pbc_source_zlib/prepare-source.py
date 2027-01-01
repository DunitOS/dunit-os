#!/usr/bin/env python3
"""Materialize only the exact reviewed zlib source files from a pinned archive."""
from pathlib import Path
import argparse,hashlib,json,tarfile
HERE=Path(__file__).resolve().parent
def sha(data):return hashlib.sha256(data).hexdigest()
def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--archive",required=True,type=Path);p.add_argument("--output",required=True,type=Path)
    a=p.parse_args()
    if a.archive.is_symlink() or not a.archive.is_file() or a.archive.stat().st_size!=1569180:raise ValueError("archive size/type")
    if sha(a.archive.read_bytes())!="b19d5724a253e50dee58620937ed1ca4e1fa2e6305baa18375afd56f2a2b9355":raise ValueError("archive identity")
    inventory=(HERE/"upstream-inventory.json").read_bytes()
    if sha(inventory)!="ecf43a1bd2b851c699dfdc82c022e0b0e992eb709a6a0bd781f717123b0c64b6":raise ValueError("inventory identity")
    rows=json.loads(inventory);selected={}
    with tarfile.open(a.archive,"r:gz") as archive:
        for row in rows:
            name=row["path"];path="madler-zlib-99623ef/"+name
            records=[m for m in archive.getmembers() if m.name==path]
            if len(records)!=1:raise ValueError("missing/duplicate selected member")
            m,=records
            if not m.isfile() or m.size!=row["size"]:raise ValueError("member size/type")
            body=archive.extractfile(m).read()
            git=hashlib.sha1(b"blob "+str(len(body)).encode()+b"\x00"+body).hexdigest()
            if len(body)!=m.size or sha(body)!=row["sha256"] or git!=row["git_blob"]:raise ValueError("member identity")
            selected[name]=body
    a.output.mkdir(parents=True,exist_ok=False)
    for name,body in selected.items():
        dest=a.output/name;dest.parent.mkdir(parents=True,exist_ok=True);dest.write_bytes(body)
    print("31 exact upstream files; configure/Makefile are inspection only")
if __name__=="__main__":main()

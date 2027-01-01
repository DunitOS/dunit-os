#!/usr/bin/env python3
"""Reconstruct the native archive from the bounded diagnostic's serial data."""
import argparse,hashlib,json,re,subprocess,tempfile
from pathlib import Path
HERE=Path(__file__).resolve().parent
UNITS="adler32 crc32 deflate infback inffast inflate inftrees trees zutil compress uncompr gzclose gzlib gzread gzwrite".split()
def sha(data):return hashlib.sha256(data).hexdigest()
def main():
    p=argparse.ArgumentParser(description=__doc__)
    for name in ("serial","host-reference","llvm-ar","output"):p.add_argument("--"+name,type=Path,required=True)
    a=p.parse_args()
    if a.serial.stat().st_size>8*1024*1024:raise ValueError("unexpected serial extent")
    log=a.serial.read_text()
    if log.count("ZLIB_NATIVE_AUDIT_END")!=1:raise ValueError("missing/duplicate audit completion")
    archive_data=bytearray()
    for off,body in re.findall(r"ZLIB_NATIVE_ARCHIVE ([0-9a-f]{8}) ([0-9a-f]+)\r?\n",log):
        if int(off,16)!=len(archive_data) or not 0<len(body)<=96 or len(body)%2:raise ValueError("archive extent")
        archive_data.extend(bytes.fromhex(body))
        if len(archive_data)>512*1024:raise ValueError("archive bound")
    lines=re.findall(r"ZLIB_NATIVE_FILE (\S+) (\d+) ([0-9a-f]{64})",log)
    received={path:(int(size),digest) for path,size,digest in lines}
    expected={f["path"]:(f["size"],f["sha256"]) for f in json.loads((HERE/"review.json").read_bytes())["packages"][0]["files"]}
    if len(lines)!=5 or received!=expected or (len(archive_data),sha(archive_data))!=received["system/lib/libz.a"]:
        raise ValueError("native artifact pins differ")
    with a.output.open("xb") as f:f.write(archive_data)
    members=subprocess.check_output([str(a.llvm_ar),"t",str(a.output)],text=True).splitlines()
    if members!=[name+".o" for name in UNITS]:raise ValueError("archive member order")
    receipt=[]
    with tempfile.TemporaryDirectory() as work:
        w=Path(work)
        for member in members:
            native=w/"native.o"; host=a.host_reference/member
            native.write_bytes(subprocess.check_output([str(a.llvm_ar),"p",str(a.output),member]))
            header=subprocess.check_output(["readelf","-h",str(native)],text=True)
            if "REL (Relocatable file)" not in header or "Advanced Micro Devices X86-64" not in header:raise ValueError("native ELF type")
            nc=subprocess.check_output(["readelf","-p",".comment",str(native)],text=True)
            hc=subprocess.check_output(["readelf","-p",".comment",str(host)],text=True)
            if "clang version 23.1.5" not in nc or "clang version 23.1.5 (https://github.com/llvm/llvm-project 392dfff97d29b59d77e5cac6d4b6ef2585fe7117)" not in hc:
                raise ValueError("compiler identification differs unexpectedly")
            for src,dst in ((native,w/"n.o"),(host,w/"h.o")):
                subprocess.run(["objcopy","--remove-section=.comment",str(src),str(dst)],check=True)
            n=(w/"n.o").read_bytes();h=(w/"h.o").read_bytes()
            if n!=h:raise ValueError("normalized object differs: "+member)
            receipt.append({"member":member,"native_bytes":native.stat().st_size,"native_sha256":sha(native.read_bytes()),"reference_bytes":host.stat().st_size,"normalized_sha256":sha(n)})
    print(json.dumps({"archive_bytes":len(archive_data),"archive_sha256":sha(archive_data),"four_non_archive_artifacts_exact":True,
                      "all_15_object_bytes_equal_after_comment_removal_on_copies":True,"members":receipt},indent=2))
if __name__=="__main__":main()

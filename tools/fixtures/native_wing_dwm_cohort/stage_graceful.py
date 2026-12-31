#!/usr/bin/env python3
"""Stage two isolated developer DWM grace gates from actual pinned predecessor."""
from pathlib import Path
import argparse,hashlib,json,shutil,struct
p=argparse.ArgumentParser(description=__doc__)
for name in ("base","out","init","ui","ui-negative","web","net","net-negative"):
    p.add_argument("--"+name,required=True,type=Path)
a=p.parse_args()
base=a.base.resolve(); out=a.out.resolve()
def need(v,m):
    if not v:raise ValueError(m)
def sha(f):return hashlib.sha256(f.read_bytes()).hexdigest()
def manifest(root):
    fs=sorted(root.rglob("*"))
    need(all(not f.is_symlink() for f in fs),"unexpected symlink")
    return "".join(f"{sha(f)}  {f.relative_to(root).as_posix()}\n" for f in fs if f.is_file())
def static(f):
    b=f.read_bytes();need(b[:9]==b"\x7fELF\x02\x01\x01\x00\x00","not native ELF64")
    kind,machine,_,entry,off,_,_,_,phsize,count=struct.unpack_from("<HHIQQQIHHH",b,16)
    need(kind==2 and machine==62 and entry and phsize==56 and 0<count<=128,"not static ET_EXEC")
    need(off+count*phsize<=len(b),"bad PHDR table")
    need(all(struct.unpack_from("<I",b,off+phsize*i)[0] not in (2,3) for i in range(count)),"interpreter/dynamic role")
need(sha(base/"positive-overlay.sha256")=="6d93e544b32fbf31181f67d6eebed3f7db0b23a4f0e52654bb5ea3b80515ffb7","original overlay SHA")
need(sha(base/"positive-markers.json")=="16bb2bbd01d8fe256e03c1fc80487b117e816034c4d81123db095ba4da727fce","original marker SHA")
need(manifest(base/"positive-overlay")== (base/"positive-overlay.sha256").read_text(),"actual predecessor content mismatch")
for file,pin in (
    (a.init,"063c0acd4a519be1aed675dc28eb0b67735e7b6058d2da0600f56f57a5a60a3b"),
    (a.ui,"4adb0389676ee3818edadb78c89f2fc552edc99fe2f85c66925c955aa91a9518"),
    (a.ui_negative,"9f347e819fbd956b5e5b19db620e2a526c48fecd70b45a1b5d6949ee2bdcd113"),
    (a.web,"bdbdf7a2d57e1c3fbd1fbca5e8ec93b896c7d7701b0361be944e14c7ee91e3cb"),
    (a.net,"c1334b3e26104651e327b2d6ad27d671a7c3f0c894562e798818f1e5a250eb53"),
    (a.net_negative,"581e0f685949636fd96d4a32b231e8166e63071a79f9c65ff01b515117b798c7"),
):
    need(sha(file)==pin,f"changed actual native input {file}")
oldpass="WING_DWM_UI_FIXTURE_PASS actual GUI close and auxiliary retire"
admit="WING-DWM-COHORT: authenticated graceful retirement admitted; actual children live; bounded READY sent"
success="WING-DWM-COHORT: graceful actual Web and Network reaps kind=0 code=0; authenticated RETIRED sent"
failure="WING-DWM-COHORT: graceful retirement failed; canceling remaining actual roles"
netbad="WING_GRACE_FIXTURE NET actual direct shutdown; exit1 intentional negative"
for mode in ("positive","nonzero-network"):
    good=mode=="positive"; root=out/(mode+"-overlay")
    need(not root.exists(),"refusing mutation of prior frozen input")
    shutil.copytree(base/"positive-overlay",root)
    for rel,f in {
        "app/init":a.init,"system/libexec/wing-native-ui":a.ui if good else a.ui_negative,
        "system/libexec/wing-native-web":a.web,"system/libexec/wing-native-network":a.net if good else a.net_negative,
    }.items():
        need(f.is_file() and not f.is_symlink(),f"missing/linked actual input {f}");static(f);shutil.copy2(f,root/rel)
    (out/(mode+"-overlay.sha256")).write_text(manifest(root))
    n=json.loads((base/"positive-markers.json").read_text())
    n["description"]="Actual native DWM/SDK selected grace auxiliary fixture; no WebKit claim ("+mode+")"
    newpass=("WING_GRACE_FIXTURE_PASS actual GUI close and clean auxiliary retire" if good else "WING_GRACE_FIXTURE_NEGATIVE_PASS actual failure retirement and GUI close")
    n["required"]=[m for m in n["required"] if m not in (oldpass,"WING-COHORT: reaped role=Web kind=0 code=","WING-COHORT: reaped role=Network kind=0 code=")]
    n["required"] += [
        "WING_GRACE_FIXTURE WEB actual prepare accepted","WING_GRACE_FIXTURE NET actual prepare accepted",
        "WING_GRACE_FIXTURE both exact selected role prepare replies received",admit,
        "WING_GRACE_FIXTURE authenticated READY matched both actual STARTED PIDs",newpass,
    ]
    n["forbidden"] += ["WING_COHORT_FIXTURE_FAIL","WING-DWM-COHORT: premature or duplicate graceful retirement refused",
        "WING-DWM-COHORT: graceful retirement admission refused; canceling actual roles",
        "WING-DWM-COHORT: graceful READY delivery failed","WING-DWM-COHORT: clean RETIRED delivery failed"]
    if good:
        n["required"] += [success,"WING_GRACE_FIXTURE WEB actual direct shutdown; exit0","WING_GRACE_FIXTURE NET actual direct shutdown; exit0",
            "WING-COHORT: reaped role=Web kind=0 code=0","WING-COHORT: reaped role=Network kind=0 code=0",
            "WING_GRACE_FIXTURE actual zero-status RETIRED received"]
        n["forbidden"] += [failure,netbad,"WING_GRACE_FIXTURE_NEGATIVE_PASS","WING-COHORT: reaped role=Web kind=0 code=-9","WING-COHORT: reaped role=Network kind=0 code=1"]
    else:
        n["required"] += [failure,netbad,"WING-COHORT: reaped role=Network kind=0 code=1","WING-COHORT: reaped role=Web kind=0 code=-9",
            "WING_GRACE_FIXTURE actual nonzero Network retirement rejected; nonzero RETIRED received"]
        n["forbidden"] += [success,"WING_GRACE_FIXTURE_PASS","WING_GRACE_FIXTURE actual zero-status RETIRED received","WING_GRACE_FIXTURE WEB actual direct shutdown; exit0"]
    for act in n["run"]["actions"]:
        if act.get("wait_marker")==oldpass:act["wait_marker"]=newpass
        if act.get("execute")=="screendump":
            suffix=Path(act["arguments"]["filename"]).name.removeprefix("positive-")
            act["arguments"]["filename"]=str(out/(mode+"-"+suffix))
    (out/(mode+"-markers.json")).write_text(json.dumps(n,indent=2)+"\n")
    print(mode,sha(out/(mode+"-overlay.sha256")),sha(out/(mode+"-markers.json")))
# Third exact predecessor replay: only the feature init binary changes. Old
# direct cancellation remains old op3/4 and actual forced teardown, no op6/7.
mode="legacy-retire";root=out/(mode+"-overlay")
need(not root.exists(),"refusing mutation of prior frozen input")
shutil.copytree(base/"positive-overlay",root)
static(a.init);shutil.copy2(a.init,root/"app/init")
(out/(mode+"-overlay.sha256")).write_text(manifest(root))
n=json.loads((base/"positive-markers.json").read_text())
n["description"]="Actual legacy RETIRE replay against new grace-enabled feature init; no new graceful request"
n["required"]=[m for m in n["required"] if m not in ("WING-COHORT: reaped role=Web kind=0 code=","WING-COHORT: reaped role=Network kind=0 code=")]
n["required"] += ["WING-COHORT: reaped role=Web kind=0 code=-9","WING-COHORT: reaped role=Network kind=0 code=-9"]
n["forbidden"] += ["WING_COHORT_FIXTURE_FAIL","WING_GRACE_FIXTURE",admit,success,failure]
for act in n["run"]["actions"]:
    if act.get("execute")=="screendump":
        suffix=Path(act["arguments"]["filename"]).name.removeprefix("positive-")
        act["arguments"]["filename"]=str(out/(mode+"-"+suffix))
(out/(mode+"-markers.json")).write_text(json.dumps(n,indent=2)+"\n")
print(mode,sha(out/(mode+"-overlay.sha256")),sha(out/(mode+"-markers.json")))

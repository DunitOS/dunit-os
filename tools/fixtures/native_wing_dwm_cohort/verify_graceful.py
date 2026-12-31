#!/usr/bin/env python3
"""Check actual role order/status + genuine DWM pixels after official guest run."""
from pathlib import Path
import importlib.util,json,re,sys

old=Path(__file__).parent.parent/"native_wing_cohort/dwm-ui/verify-fixture.py"
spec=importlib.util.spec_from_file_location("dwm_sdk_verifier",old)
m=importlib.util.module_from_spec(spec);spec.loader.exec_module(m)

def verify(mode,serial,mapped,closed):
    log=Path(serial).read_text()
    if mode=="legacy-retire":
        r=m.verify("positive",serial,mapped,closed)
        for role in ("Web","Network"):
            m.exactly(log,rf"WING-COHORT: reaped role={role} kind=0 code=-9","actual legacy "+role+" cancellation")
        m.require("WING_GRACE_FIXTURE" not in log and "graceful retirement admitted" not in log,"legacy invoked new grace")
        return dict(r,mode=mode,actual_web_exit=-9,actual_network_exit=-9)
    m.require(mode in ("positive","nonzero-network"),"unknown mode")
    good=mode=="positive"
    passmark=("WING_GRACE_FIXTURE_PASS actual GUI close and clean auxiliary retire" if good else
        "WING_GRACE_FIXTURE_NEGATIVE_PASS actual failure retirement and GUI close")
    for bad in ("[PANIC]","[USER-FAULT]","WING_COHORT_FIXTURE_FAIL","WING_DWM_UI_FIXTURE_FAIL","UI reap unconfirmed",
        "[WING-DWM-LEASE] failure","gui_server: FAIL","retirement deadline exceeded"):
        m.require(bad not in log,"forbidden "+bad)
    def exact(pattern,why):return m.exactly(log,pattern,why)
    # Actual DWM-owned UI identity, genuine SDK sender, and actual final wait.
    boot=exact(r"WING-DWM-COHORT: actual boot supervisor pid=(\d+); native NET_CONTROL handle verified","actual boot")
    dwm=exact(r"WING-DWM-COHORT: actual sealed DWM child started pid=(\d+)","actual DWM")
    spawn=exact(r"\[WING-DWM-LEASE\] spawned pid=(\d+) conn=(\d+)","one actual DWM UI")
    bootstrap=exact(r"\[WING-DWM-LEASE\] bootstrap pid=(\d+) conn=(\d+) bytes=8","actual Bootstrap")
    report_spawn=exact(r"WING-DWM-COHORT: authenticated actual DWM-owned UI child pid=(\d+)","actual reported UI")
    reg=exact(r"WING-DWM-COHORT: authenticated DWM Bootstrap sent and registered UI pid=(\d+); SELECT permitted only now","actual registered UI")
    sdk=exact(r"\[WING-SDK\] connected expected DWM pid=(\d+)","actual SDK")
    reap=exact(r"\[WING-DWM-LEASE\] reaped pid=(\d+) kind=0 code=0 report=1","actual DWM UI reap")
    report=exact(r"WING-DWM-COHORT: authenticated actual DWM UI reap pid=(\d+) kind=0 code=0; window and connection closed","actual reported UI reap")
    bp=int(boot[1]);dp=int(dwm[1]);ui=int(spawn[1]);ci=int(spawn[2])
    m.require(len({bp,dp,ui})==3 and min(bp,dp,ui)>1 and ci>0,"invalid real roles")
    m.require(all(int(x[1])==ui for x in (bootstrap,report_spawn,reg,reap,report)) and int(bootstrap[2])==ci and int(sdk[1])==dp,"actual DWM owner/SDK mismatch")
    ready=exact(r"WING_DWM_UI_FIXTURE actual SDK ARGB draw and acknowledged frame","SDK draw")
    aux=exact(r"WING_DWM_UI_FIXTURE actual selected Web/Network replies; awaits real close input","actual selected replies")
    close=exact(r"WING_DWM_UI_FIXTURE actual DWM close request","actual user close")
    webprep=exact(r"WING_GRACE_FIXTURE WEB actual prepare accepted","actual Web prepare")
    netprep=exact(r"WING_GRACE_FIXTURE NET actual prepare accepted","actual Network prepare")
    prepare=exact(r"WING_GRACE_FIXTURE both exact selected role prepare replies received","both actual prepare replies")
    admit=exact(r"WING-DWM-COHORT: authenticated graceful retirement admitted; actual children live; bounded READY sent","PID1 admission")
    acknowledged=exact(r"WING_GRACE_FIXTURE authenticated READY matched both actual STARTED PIDs","exact READY receipt")
    webstatus=0 if good else -9;netstatus=0 if good else 1
    web=exact(rf"WING-COHORT: reaped role=Web kind=0 code={webstatus}(?:\r?\n|$)","actual Web WaitStatus")
    net=exact(rf"WING-COHORT: reaped role=Network kind=0 code={netstatus}(?:\r?\n|$)","actual Network WaitStatus")
    # Role reaping markers originate from actual Child::try_wait; independent
    # native WAIT diagnostics are required as well, but ordering of child
    # exits/reaps can vary. No inferred or fabricated process IDs.
    waits=re.findall(r"\[WAIT\] pid=(\d+) kind=0 code=(-?\d+)",log)
    m.require((str(ui),"0") in waits,"missing actual UI WaitStatus")
    m.require(any(pid not in {str(ui),str(bp),str(dp)} and code==str(webstatus) for pid,code in waits),"missing auxiliary Web status diagnostic")
    m.require(any(pid not in {str(ui),str(bp),str(dp)} and code==str(netstatus) for pid,code in waits),"missing auxiliary Network status diagnostic")
    if good:
        wclose=exact(r"WING_GRACE_FIXTURE WEB actual direct shutdown; exit0","actual Web shutdown")
        nclose=exact(r"WING_GRACE_FIXTURE NET actual direct shutdown; exit0","actual Network shutdown")
        terminal=exact(r"WING-DWM-COHORT: graceful actual Web and Network reaps kind=0 code=0; authenticated RETIRED sent","actual both reaps")
        recv=exact(r"WING_GRACE_FIXTURE actual zero-status RETIRED received","actual clean receipt")
        m.require(acknowledged.start()<wclose.start()<web.start()<terminal.start() and acknowledged.start()<nclose.start()<net.start()<terminal.start(),"graceful actual exit and reap order")
        m.require(max(web.start(),net.start())<recv.start() and admit.start()<terminal.start(),"actual waits precede authenticated clean receipt")
        m.require("graceful retirement failed" not in log,"failed grace treated clean")
    else:
        nclose=exact(r"WING_GRACE_FIXTURE NET actual direct shutdown; exit1 intentional negative","actual Network failure")
        terminal=exact(r"WING-DWM-COHORT: graceful retirement failed; canceling remaining actual roles","actual canceled grace")
        recv=exact(r"WING_GRACE_FIXTURE actual nonzero Network retirement rejected; nonzero RETIRED received","actual failure receipt")
        m.require(acknowledged.start()<nclose.start()<net.start()<terminal.start()<web.start()<recv.start() and admit.start()<terminal.start(),"failure and live Web cancellation order")
        m.require("graceful actual Web and Network reaps kind=0 code=0" not in log and "WING_GRACE_FIXTURE WEB actual direct shutdown; exit0" not in log,"failure treated clean")
    passed=exact(re.escape(passmark),"actual fixture close")
    done=exact(r"WING-COHORT: reaped actual roles=3; private endpoints closed \(UI actual DWM reap report\)","actual closure")
    # Send/reply and logging can interleave with other actual processes:
    # role prints after the PREPARED send and UI receive may race, so require
    # preparation/shutdown phase order without imposing their print order.
    m.require(sdk.start()<ready.start()<aux.start()<close.start()<prepare.start()<acknowledged.start()<recv.start()<passed.start()<reap.start()<report.start()<done.start(),"actual selected SDK/grace lifecycle")
    m.require(close.start()<webprep.start()<recv.start() and close.start()<netprep.start()<recv.start(),"actual prepare markers outside close phase")
    a=m.ppm(mapped);b=m.ppm(closed);left=m.region(a,"176c9c");right=m.region(a,"eb9a24")
    m.require(left[0]>=5000 and right[0]>=5000,"genuine SDK surface absent")
    lx,ly,lX,lY=left[1];rx,ry,rX,rY=right[1]
    m.require(lx<lX<rx<rX and rx-lX<=4 and abs(ly-ry)<=4 and abs(lY-rY)<=4,"actual SDK geometry")
    m.require(m.region(b,"176c9c")[0]<500 and m.region(b,"eb9a24")[0]<500,"selected surface survived confirmed close/relaunch refusal")
    return dict(mode=mode,actual_boot_pid=bp,actual_dwm_pid=dp,actual_ui_pid=ui,actual_conn=ci,actual_web_exit=webstatus,
        actual_network_exit=netstatus,owner_ui_reap=0,all_roles_actual_reaped=True,pinned_mapped_ppm_sha256=a[3],pinned_closed_ppm_sha256=b[3],
        note="Actual SDK/OS fixture only; not WebKit or public screenshot")

if __name__=="__main__":
    if len(sys.argv)!=5:raise SystemExit("usage: verify_graceful.py MODE FULL_SERIAL MAPPED_PPM CLOSED_PPM")
    print(json.dumps(verify(*sys.argv[1:]),indent=2))

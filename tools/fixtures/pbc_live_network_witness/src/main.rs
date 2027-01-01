//! Ordinary, unprivileged Live network package witness. No network handle.
#![no_std]
#![no_main]
use dunit::{errno,fs,process::Child,time::{self,Duration,Instant},Error,Result};
const PBC:&str="/app/pbc";
fn run_status(args:&[&str])->Result<bool> {
    let mut child=Child::spawn_with_env(PBC,args,&[])?;
    let timeout=if args==["pbc","-i","bzip2"]{420}else{30};
    if let Some(status)=child.wait_timeout(Duration::from_secs(timeout))?{
        return Ok(status.success())
    }else{let _=child.terminate_and_wait();}
    Err(Error(errno::EIO))
}
fn run(args:&[&str])->Result<()>{if run_status(args)?{Ok(())}else{Err(Error(errno::EIO))}}
#[dunit::main]
fn main()->Result<()> {
    let mut buf=[0;256];
    if dunit::system::terminal_diagnostic("install.dunit non-existent --plan-whole",&mut buf)!=Err(Error(errno::EPERM)){
        return Err(Error(errno::EACCES))
    }
    dunit::println!("[PBC-LIVE-NET] ordinary witness system-control denied")?;
    let source=fs::read_bounded("/assets/pbc-live/source-origin.v1",64).ok().as_deref()==Some(b"DUNIT-PBC-NET-SOURCE-V1\n");
    let (download,size)=if source{("/tmp/pbc-net-inbox/bzip2-source.tar.gz",810029)}else{("/tmp/pbc-net-inbox/bzip2.bundle",275186)};
    if fs::metadata(download).is_ok(){return Err(Error(errno::EEXIST))}
    let start=Instant::now()?;
    if fs::read_bounded("/assets/pbc-live/expect-refusal",32).ok().as_deref()==Some(b"REFUSE\n"){
        while start.elapsed()?<Duration::from_secs(25){
            if fs::metadata("/tmp/pbc-net-inbox").is_ok() || fs::metadata("/tmp/pbc-live-store").is_ok(){return Err(Error(errno::EIO))}
            time::sleep(Duration::from_millis(100))?;
        }
        if run_status(&["pbc","--verify-network-bundle"])?{return Err(Error(errno::EIO))}
        return dunit::println!("[PBC-LIVE-NET] rejected response left no inbox or package store PASS")
    }
    loop{
        if let Ok(meta)=fs::metadata(download){
            if meta.len==size{break}
        }
        if start.elapsed()? >= Duration::from_secs(70){return Err(Error(errno::EAGAIN))}
        time::sleep(Duration::from_millis(100))?;
    }
    if source&&fs::read_bounded("/assets/pbc-live/tamper-fetched-source.v1",64).ok().as_deref()==Some(b"TAMPER-TEST\n"){
        // Developer-only negative witness. Wait for fetcher readback and
        // change one verified byte in the ordinary volatile inbox.
        time::sleep(Duration::from_secs(2))?;
        let mut file=fs::OpenOptions::new().write(true).open(download)?;
        file.seek(fs::SeekFrom::Start(0))?;
        use dunit::io::Write;
        file.write_all(&[0])?;file.sync_all()?;file.close()?;
        if run_status(&["pbc","-i","bzip2"])?||fs::metadata("/bzip2-src").is_ok()||fs::metadata("/tmp/pbc-build-bzip2").is_ok()||fs::metadata("/tmp/pbc-live-store").is_ok(){return Err(Error(errno::EIO))}
        return dunit::println!("[PBC-LIVE-NET-SOURCE] post-fetch source tamper rejected before extraction/build PASS")
    }
    if source{run(&["pbc","-i","bzip2"])?;}else{
        run(&["pbc","--verify-network-bundle"])?;
        run(&["pbc","-i","bzip2","--network"])?;
    }
    run(&["pbc","run","bzip2","-h"])?;
    fs::write("/tmp/pbc-input",b"native-network-live-roundtrip\n")?;
    run(&["pbc","run","bzip2","--output","/tmp/pbc-compressed","--","-1","-c","/tmp/pbc-input"])?;
    run(&["pbc","run","bzip2","-t","/tmp/pbc-compressed"])?;
    run(&["pbc","run","bzip2","--output","/tmp/pbc-roundtrip","--","-d","-c","/tmp/pbc-compressed"])?;
    if fs::read_bounded("/tmp/pbc-roundtrip",64)?!=b"native-network-live-roundtrip\n" {return Err(Error(errno::EIO))}
    if source{dunit::println!("[PBC-LIVE-NET-SOURCE] verified network source, real native build and compression roundtrip PASS")}else{dunit::println!("[PBC-LIVE-NET] real TLS download, independent package verification, volatile install and compression roundtrip PASS")}
}

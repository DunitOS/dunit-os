//! Ordinary, unprivileged Live network package witness. No network handle.
#![no_std]
#![no_main]
use dunit::{errno,fs,process::Child,time::{self,Duration,Instant},Error,Result};
const PBC:&str="/app/pbc";
fn run_status(args:&[&str])->Result<bool> {
    let mut child=Child::spawn_with_env(PBC,args,&[])?;
    if let Some(status)=child.wait_timeout(Duration::from_secs(30))?{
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
    if fs::metadata("/tmp/pbc-net-inbox/bzip2.bundle").is_ok(){return Err(Error(errno::EEXIST))}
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
        if let Ok(meta)=fs::metadata("/tmp/pbc-net-inbox/bzip2.bundle"){
            if meta.len==275186{break}
        }
        if start.elapsed()? >= Duration::from_secs(70){return Err(Error(errno::EAGAIN))}
        time::sleep(Duration::from_millis(100))?;
    }
    run(&["pbc","--verify-network-bundle"])?;
    run(&["pbc","-i","bzip2","--network"])?;
    run(&["pbc","run","bzip2","-h"])?;
    fs::write("/tmp/pbc-input",b"native-network-live-roundtrip\n")?;
    run(&["pbc","run","bzip2","--output","/tmp/pbc-compressed","--","-1","-c","/tmp/pbc-input"])?;
    run(&["pbc","run","bzip2","-t","/tmp/pbc-compressed"])?;
    run(&["pbc","run","bzip2","--output","/tmp/pbc-roundtrip","--","-d","-c","/tmp/pbc-compressed"])?;
    if fs::read_bounded("/tmp/pbc-roundtrip",64)?!=b"native-network-live-roundtrip\n" {return Err(Error(errno::EIO))}
    dunit::println!("[PBC-LIVE-NET] real TLS download, independent package verification, volatile install and compression roundtrip PASS")
}

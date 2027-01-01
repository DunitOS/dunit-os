//! Ordinary, unprivileged Live network package witness. No network handle.
#![no_std]
#![no_main]
use dunit::{errno,fs,process::Child,time::{self,Duration,Instant},Error,Result};
const LEGACY_PBC:&str="/app/pbc";
const SEALED_PBC:&str="/system/libexec/pbc-tools/pbc";
fn sealed()->bool{fs::read_bounded("/system/libexec/pbc-context/profile.v1",64).ok().as_deref()==Some(b"DUNIT-PBC-LIVE-V1\n")}
fn source_origin()->&'static str{if sealed(){"/system/libexec/pbc-context/source-origin.v1"}else{"/assets/pbc-live/source-origin.v1"}}
fn verify_sealed_context()->Result<()>{
    if !sealed(){return Ok(())}
    let denied=|result:dunit::Result<()>|matches!(result,Err(Error(errno::EACCES)));
    let refused_write=match fs::OpenOptions::new().write(true).open("/system/libexec/pbc-tools/clang"){
        Err(Error(errno::EACCES))=>true,
        Ok(file)=>{file.close()?;false},
        _=>false,
    };
    if !refused_write||!denied(fs::create_dir("/system/libexec/pbc-context/forbidden"))||
        !denied(fs::rename("/system/libexec/pbc-context/clang-sdk","/tmp/forbidden-sdk")){
        return Err(Error(errno::EIO))
    }
    dunit::println!("[PBC-LIVE-NET-SOURCE] ordinary compiler/SDK mutation denied")
}
fn run_status(args:&[&str])->Result<bool> {
    let mut child=Child::spawn_with_env(if sealed(){SEALED_PBC}else{LEGACY_PBC},args,&[])?;
    let timeout=if args==["pbc","-i","bzip2"]||args==["pbc","-i","zlib"]{550}else{30};
    if let Some(status)=child.wait_timeout(Duration::from_secs(timeout))?{
        return Ok(status.success())
    }else{let _=child.terminate_and_wait();}
    Err(Error(errno::EIO))
}
fn run(args:&[&str])->Result<()>{if run_status(args)?{Ok(())}else{Err(Error(errno::EIO))}}
const ZLIB_REVIEW:&str="a7cd265be4021cd8eaed90f96cc57889b10fd71fff5624efe8fdf86e1c675026";
fn absent(paths:&[&str])->Result<()> {
    for path in paths{
        match fs::metadata(path){Err(Error(errno::ENOENT))=>{},_=>return Err(Error(errno::EIO))}
    }
    Ok(())
}
fn zlib_on_request()->Result<()>{
    if !sealed()||fs::metadata("/system/boot-services/pbc-fetch-on-request.policy").is_err(){
        return Err(Error(errno::EIO))
    }
    const CANDIDATES:&[&str]=&["/tmp/pbc-net-inbox","/zlib-src","/tmp/pbc-zlib-work","/tmp/pbc-build-zlib","/tmp/pbc-live-store"];
    time::sleep(Duration::from_secs(2))?;
    absent(CANDIDATES)?;absent(&["/tmp/pbc-source-request"])?;
    if run_status(&["pbc","-i","bzip2"])?||run_status(&["pbc","-i","zlib","--binary"])?{
        return Err(Error(errno::EIO))
    }
    absent(CANDIDATES)?;absent(&["/tmp/pbc-source-request"])?;
    dunit::println!("[PBC-ZLIB-NET] no boot prefetch or wrong-package/binary request PASS")?;
    let context_failure=fs::read_bounded("/assets/pbc-live/expect-zlib-context-failure.v1",64).ok().as_deref()==Some(b"REFUSE-CONTEXT\n");
    let fetch_failure=fs::read_bounded("/assets/pbc-live/expect-request-failure.v1",64).ok().as_deref()==Some(b"REFUSE-REQUEST\n");
    if context_failure{
        if run_status(&["pbc","-i","zlib"])?{return Err(Error(errno::EIO))}
        absent(CANDIDATES)?;absent(&["/tmp/pbc-source-request"])?;
        return dunit::println!("[PBC-ZLIB-NET] changed SDK refused before request PASS")
    }
    if fetch_failure{
        if run_status(&["pbc","-i","zlib"])?{return Err(Error(errno::EIO))}
        absent(CANDIDATES)?;
        if fs::metadata("/tmp/pbc-source-request").is_err()||run_status(&["pbc","-i","zlib"])?{
            return Err(Error(errno::EIO))
        }
        absent(CANDIDATES)?;
        return dunit::println!("[PBC-ZLIB-NET] requested source refused, duplicate blocked, no candidate PASS")
    }
    run(&["pbc","-i","zlib"])?;
    if fs::metadata("/tmp/pbc-net-inbox/zlib-source.tar.gz")?.len!=1569180{
        return Err(Error(errno::EIO))
    }
    run(&["pbc","--verify-stage","/tmp/pbc-live-store/pbc-stage-zlib/packages",
        "/tmp/pbc-live-store/pbc-stage-zlib/review.json",ZLIB_REVIEW])?;
    if run_status(&["pbc","-i","zlib"])?||run_status(&["pbc","run","zlib","-h"])?{
        return Err(Error(errno::EIO))
    }
    dunit::println!("[PBC-ZLIB-NET] real HTTPS source, native build, exact five-file stage, duplicate and library-only PASS")
}
#[dunit::main]
fn main()->Result<()> {
    let mut buf=[0;256];
    if dunit::system::terminal_diagnostic("install.dunit non-existent --plan-whole",&mut buf)!=Err(Error(errno::EPERM)){
        return Err(Error(errno::EACCES))
    }
    dunit::println!("[PBC-LIVE-NET] ordinary witness system-control denied")?;
    verify_sealed_context()?;
    if fs::read_bounded("/system/libexec/pbc-context/zlib-source-profile.v1",64).ok().as_deref()==Some(b"DUNIT-PBC-ZLIB-SOURCE-NET-LIVE-V1\n"){
        return zlib_on_request()
    }
    let source=fs::read_bounded(source_origin(),64).ok().as_deref()==Some(b"DUNIT-PBC-NET-SOURCE-V1\n");
    let on_request=fs::metadata("/system/boot-services/pbc-fetch-on-request.policy").is_ok();
    if on_request {
        if !source||!sealed(){return Err(Error(errno::EIO))}
        // Witness only: ensure init is idle before issuing the real command.
        time::sleep(Duration::from_secs(2))?;
        for path in ["/tmp/pbc-net-inbox","/tmp/pbc-source-request","/bzip2-src","/tmp/pbc-live-store"]{
            match fs::metadata(path){Err(Error(errno::ENOENT))=>{},_=>return Err(Error(errno::EIO))}
        }
        dunit::println!("[PBC-LIVE-NET-SOURCE] no fetch before install request")?;
        let expect_failure=fs::read_bounded("/assets/pbc-live/expect-request-failure.v1",64).ok().as_deref()==Some(b"REFUSE-REQUEST\n");
        if expect_failure {
            if run_status(&["pbc","-i","bzip2"])?||
                fs::metadata("/bzip2-src").is_ok()||fs::metadata("/tmp/pbc-build-bzip2").is_ok()||
                fs::metadata("/tmp/pbc-live-store").is_ok(){return Err(Error(errno::EIO))}
            return dunit::println!("[PBC-LIVE-NET-SOURCE] requested source refused without candidate PASS")
        }
        run(&["pbc","-i","bzip2"])?;
    }else{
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
    }
    run(&["pbc","run","bzip2","-h"])?;
    fs::write("/tmp/pbc-input",b"native-network-live-roundtrip\n")?;
    run(&["pbc","run","bzip2","--output","/tmp/pbc-compressed","--","-1","-c","/tmp/pbc-input"])?;
    run(&["pbc","run","bzip2","-t","/tmp/pbc-compressed"])?;
    run(&["pbc","run","bzip2","--output","/tmp/pbc-roundtrip","--","-d","-c","/tmp/pbc-compressed"])?;
    if fs::read_bounded("/tmp/pbc-roundtrip",64)?!=b"native-network-live-roundtrip\n" {return Err(Error(errno::EIO))}
    if source{dunit::println!("[PBC-LIVE-NET-SOURCE] verified network source, real native build and compression roundtrip PASS")}else{dunit::println!("[PBC-LIVE-NET] real TLS download, independent package verification, volatile install and compression roundtrip PASS")}
}

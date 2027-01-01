//! Opt-in volatile Live package proof. It never targets /persist or /system.
//! Fixed independently reviewed native source and binary fixtures only;
//! source recipes remain the default and do not silently fall back.
use super::{cap,copy_stage,d,digest,manifest,read_manifest,verify_tree,Handle,Result};
use alloc::{format,vec::Vec};
pub(super) const SEALED_CONTEXT:&str="/system/libexec/pbc-context";
const LEGACY_CONTEXT:&str="/assets/pbc-live";
pub(super) fn context_root()->Result<&'static str>{
    let mut stat=d::FileStat::default();
    let raw=d::stat("/system/libexec/pbc-context/profile.v1",&mut stat);
    if raw==d::ENOENT{Ok(LEGACY_CONTEXT)}else if raw>=0{Ok(SEALED_CONTEXT)}else{Err(d::error_name(raw))}
}
const MARKER:&[u8]=b"DUNIT-PBC-LIVE-V1\n";
const INPUT:&str="/assets/pbc-live/reviewed-stage";
const REVIEW:&str="/assets/pbc-live/review.json";
const PIN:&str=super::network_bundle::PIN;
const STAGE:&str="/tmp/pbc-live-store/pbc-stage-bzip2";
const INSTALLED:&str="/tmp/pbc-live-store/pbc-stage-bzip2/packages";
const EXE:&str="/tmp/pbc-live-store/pbc-stage-bzip2/packages/bzip2/app/bzip2";
const RW:u32=d::RIGHT_READ|d::RIGHT_WRITE;
fn profile()->Result<()>{
    let f=Handle::open_read(&format!("{}/profile.v1",context_root()?))?;
    if f.regular_size()?!=MARKER.len() as u64{return Err("not a dedicated Live PBC profile")}
    let mut bytes=[0;MARKER.len()];
    if f.read_at(0,&mut bytes)?!=bytes.len() || bytes!=MARKER{return Err("not a dedicated Live PBC profile")}
    f.finish_read(MARKER.len() as u64)
}
pub(super) fn target()->&'static str{
    #[cfg(target_arch="x86_64")] { "x86_64" }
    #[cfg(target_arch="aarch64")] { "aarch64" }
}
fn install()->Result<i32>{
    if d::arg(2)==Some("zlib"){return super::source_zlib_live::install()}
    if d::arg(2)!=Some("bzip2"){return Err("package not in this Live catalog")}
    if d::argc()==3{return super::source_live::install()}
    if context_root()?==SEALED_CONTEXT{return Err("sealed source profile has no binary fallback")}
    if d::argc()!=4{return Err("usage: pbc -i bzip2 --binary | --network")}
    if d::arg(3)==Some("--network"){
        let bundle=super::network_bundle::Bundle::read()?;
        let review=bundle.review()?;
        let pin=digest(PIN)?;
        copy_stage::check_destination_leaf("pbc-stage-bzip2","tmp/pbc-live-store".len(),&review.tree)?;
        let tmp=Handle::new(cap::open("/tmp",RW))?;
        let parent=copy_stage::create(&tmp,"pbc-live-store",d::FILE_TYPE_DIRECTORY)?;
        let input=bundle.extract(&review)?;
        copy_stage::copy_to_new_at(&parent,&input,&review.tree,bundle.raw(),pin,"pbc-stage-bzip2")?;
        d::println(&format!("[PBC-LIVE] network bundle installed: bzip2, {} files, {} bytes; volatile only",review.files,review.bytes));
        return Ok(0)
    }
    if d::arg(3)!=Some("--binary"){return Err("usage: pbc -i bzip2 --binary | --network")}
    let pin=digest(PIN)?;
    let raw=read_manifest(REVIEW,&pin)?;
    let review=manifest::parse(&raw,target())?;
    let input=Handle::open_read(INPUT)?;
    verify_tree(&input,&review.tree)?;
    copy_stage::check_destination_leaf("pbc-stage-bzip2","tmp/pbc-live-store".len(),&review.tree)?;
    // Exclusive parent: never overwrite/reuse an earlier installed candidate.
    let tmp=Handle::new(cap::open("/tmp",RW))?;
    let parent=copy_stage::create(&tmp,"pbc-live-store",d::FILE_TYPE_DIRECTORY)?;
    copy_stage::copy_to_new_at(&parent,&input,&review.tree,&raw,pin,"pbc-stage-bzip2")?;
    d::println(&format!("[PBC-LIVE] binary installed: bzip2, {} files, {} bytes; volatile only",review.files,review.bytes));
    d::println("[PBC-LIVE] source build not performed; no OS activation");
    Ok(0)
}
fn volatile_file(path:&str)->bool{
    path.strip_prefix("/tmp/").is_some_and(|leaf|!leaf.is_empty()&&leaf.len()<=64
        &&leaf.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'|b'.'))
        &&!matches!(leaf,"."|".."))
}
pub(super) fn wait_child(child:u32,timeout:u64)->Result<i32>{
    use d::wait_set::{self,Interest,Event};
    let mut status=d::WaitStatus::empty();
    let mut raw=d::wait(child,&mut status);
    if raw==d::EAGAIN{
        let result=wait_set::wait(&[Interest::process(child,0)],&mut[Event::default()],timeout);
        if matches!(result,Ok(n) if n!=0){raw=d::wait(child,&mut status)}
        if raw==d::EAGAIN{
            let _=d::kill(child);
            let _=wait_set::wait(&[Interest::process(child,0)],&mut[Event::default()],5_000_000_000);
            let _=d::wait(child,&mut status);
            return Err("Live package deadline exceeded")
        }
    }
    if raw!=child as isize||!status.exited(){return Err("Live package did not exit normally")}
    Ok(status.code)
}
fn launch()->Result<i32>{
    if d::arg(2)!=Some("bzip2")||d::argc()>16{return Err("usage: pbc run bzip2 [args...]")}
    let pin=digest(PIN)?;
    let root=Handle::open_read(STAGE)?;
    if root.stat()?.file_type!=d::FILE_TYPE_DIRECTORY{return Err("Live package not installed")}
    let raw=super::read_manifest_handle(&root.child("review.json")?,&pin)?;
    let review=manifest::parse(&raw,target())?;
    let installed=Handle::open_read(INSTALLED)?;verify_tree(&installed,&review.tree)?;
    let (path,first)=if d::arg(3)==Some("--output"){
        let path=d::arg(4).ok_or("missing output path")?;
        if !volatile_file(path)||d::arg(5)!=Some("--"){return Err("Live output must be a fresh /tmp file")}
        (Some(path),6)
    }else{(None,3)};
    let mut argv=Vec::new();argv.push("bzip2");
    for i in first..d::argc(){argv.push(d::arg(i).ok_or("invalid argument")?)}
    // First reviewed test package is stream-only. Do not let regular bzip2
    // named-file mode modify a mounted Data file adjacent to its input.
    let input=match(argv.as_slice(),path){
        (["bzip2","-h"],None)=>None,
        (["bzip2","-t",input],None)=>Some(*input),
        (["bzip2","-1"|"-d","-c",input],Some(output)) if *input!=output=>Some(*input),
        _=>return Err("Live test only supports -h, -t, and stream -1/-d -c with /tmp files"),
    };
    if let Some(input)=input{
        if !volatile_file(input)||Handle::open_read(input)?.regular_size()?>2*1024*1024{
            return Err("Live input must be a bounded regular /tmp file")
        }
    }
    let output=if let Some(path)=path{
        let fd=d::open(path,d::OPEN_WRITE|d::OPEN_CREATE|(1<<5));if fd<0{return Err(d::error_name(fd))}
        Some(fd as u32)
    }else{None};
    let env=["BZIP=","BZIP2="];
    let child=if let Some(fd)=output{
        use d::process::SpawnAction;
        if fd<=2{let _=d::close(fd as usize);return Err("invalid output descriptor")}
        d::process::spawn_args_env_actions(EXE,&argv,&env,&[SpawnAction::Dup{src:fd,dst:1},SpawnAction::Close(fd)])
    }else{d::process::spawn_args_env(EXE,&argv,&env)};
    if child<0{if let Some(fd)=output{let _=d::close(fd as usize);}return Err(d::error_name(child))}
    let child=u32::try_from(child).map_err(|_|"invalid spawned pid")?;
    let result=wait_child(child,30_000_000_000);
    if let Some(fd)=output{let synced=d::fsync(fd as usize);let closed=d::close(fd as usize);
        if synced<0||closed<0{return Err("Live output sync/close failed")}}
    result
}
pub(super) fn is_command(arg:Option<&str>)->bool{matches!(arg,Some("-i"|"run"))}
pub(super) fn run()->Result<i32>{
    profile().map_err(|_|"only available in the dedicated volatile Live PBC profile")?;
    // The marker is present only in an explicitly built recovery archive.
    // The store is never /persist, even if an existing disk is attached.
    match d::arg(1){Some("-i")=>install(),Some("run")=>launch(),_=>Err("unknown Live PBC operation")}
}

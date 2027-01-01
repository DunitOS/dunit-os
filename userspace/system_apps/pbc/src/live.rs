//! Opt-in volatile Live package proof. It never targets /persist or /system.
//! Only the independently reviewed native-built binary lane is available;
//! source recipes remain the default and do not silently fall back.
use super::{cap,copy_stage,d,digest,manifest,read_manifest,verify_tree,Handle,Result};
use alloc::{format,vec::Vec};
const PROFILE:&str="/assets/pbc-live/profile.v1";
const MARKER:&[u8]=b"DUNIT-PBC-LIVE-V1\n";
const INPUT:&str="/assets/pbc-live/reviewed-stage";
const REVIEW:&str="/assets/pbc-live/review.json";
const PIN:&str="efbed50f87a571fcf3f87874c0819d7c0c328f51d861765ddebb02879b699aac";
const STAGE:&str="/tmp/pbc-live-store/pbc-stage-bzip2";
const INSTALLED:&str="/tmp/pbc-live-store/pbc-stage-bzip2/packages";
const EXE:&str="/tmp/pbc-live-store/pbc-stage-bzip2/packages/bzip2/app/bzip2";
const RW:u32=d::RIGHT_READ|d::RIGHT_WRITE;
fn profile()->Result<()>{
    let f=Handle::open_read(PROFILE)?;
    if f.regular_size()?!=MARKER.len() as u64{return Err("not a dedicated Live PBC profile")}
    let mut bytes=[0;MARKER.len()];
    if f.read_at(0,&mut bytes)?!=bytes.len() || bytes!=MARKER{return Err("not a dedicated Live PBC profile")}
    f.finish_read(MARKER.len() as u64)
}
fn target()->&'static str{
    #[cfg(target_arch="x86_64")] { "x86_64" }
    #[cfg(target_arch="aarch64")] { "aarch64" }
}
fn install()->Result<i32>{
    if d::arg(2)!=Some("bzip2"){return Err("package not in this Live catalog")}
    if d::argc()==3{return Err("source install not available in this Live profile; use explicit --binary")}
    if d::argc()!=4||d::arg(3)!=Some("--binary"){return Err("usage: pbc -i bzip2 --binary")}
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
fn launch()->Result<i32>{
    if d::arg(2)!=Some("bzip2")||d::argc()>16{return Err("usage: pbc run bzip2 [args...]")}
    let pin=digest(PIN)?;
    let root=Handle::open_read(STAGE)?;
    if root.stat()?.file_type!=d::FILE_TYPE_DIRECTORY{return Err("Live package not installed")}
    let raw=super::read_manifest_handle(&root.child("review.json")?,&pin)?;
    let review=manifest::parse(&raw,target())?;
    let installed=Handle::open_read(INSTALLED)?;
    verify_tree(&installed,&review.tree)?;
    let mut argv=Vec::new();argv.push("bzip2");
    let (output,first)=if d::arg(3)==Some("--output"){
        let path=d::arg(4).ok_or("missing output path")?;
        let leaf=path.strip_prefix("/tmp/").ok_or("Live output must be a fresh /tmp file")?;
        if leaf.is_empty() || leaf.len()>64 || !leaf.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'|b'.'))
            || matches!(leaf,"."|"..") || d::arg(5)!=Some("--"){
            return Err("usage: pbc run bzip2 --output /tmp/FILE -- [args...]")
        }
        let fd=d::open(path,d::OPEN_WRITE|d::OPEN_CREATE|(1<<5));
        if fd<0{return Err(d::error_name(fd))}
        (Some(fd as u32),6)
    }else{(None,3)};
    for i in first..d::argc(){
        let Some(arg)=d::arg(i)else{if let Some(fd)=output{let _=d::close(fd as usize);}return Err("invalid argument")};
        argv.push(arg);
    }
    // This is a controlled volatile Live test, not a protected execution
    // namespace. The installed production service is separate.
    let child=if let Some(fd)=output{
        use d::process::SpawnAction;
        if fd<=2{let _=d::close(fd as usize);return Err("invalid output descriptor")}
        d::process::spawn_args_env_actions(EXE,&argv,&[],&[
            SpawnAction::Dup{src:fd,dst:1},SpawnAction::Close(fd)])
    }else{d::process::spawn_args(EXE,&argv)};
    if child<0{
        if let Some(fd)=output{let _=d::close(fd as usize);}
        return Err(d::error_name(child))
    }
    let child=u32::try_from(child).map_err(|_|"invalid spawned pid")?;
    let result=loop{
        let mut status=d::WaitStatus::empty();
        let raw=d::wait(child,&mut status);
        if raw==d::EAGAIN{d::sleep_ms(10);continue;}
        if raw!=child as isize || !status.exited(){break Err("Live package did not exit normally")}
        break Ok(status.code)
    };
    if let Some(fd)=output{
        let synced=d::fsync(fd as usize);
        let closed=d::close(fd as usize);
        if synced<0||closed<0{return Err("Live output sync/close failed")}
    }
    result
}
pub(super) fn is_command(arg:Option<&str>)->bool{matches!(arg,Some("-i"|"run"))}
pub(super) fn run()->Result<i32>{
    profile().map_err(|_|"only available in the dedicated volatile Live PBC profile")?;
    // The marker is present only in an explicitly built recovery archive.
    // The store is never /persist, even if an existing disk is attached.
    match d::arg(1){Some("-i")=>install(),Some("run")=>launch(),_=>Err("unknown Live PBC operation")}
}

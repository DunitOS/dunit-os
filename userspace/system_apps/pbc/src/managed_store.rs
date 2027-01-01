//! One serialized, init-authorized PBC transaction using a scoped store grant.
//! No ambient write opens, no external calls or system activation.
use super::{cap,d,copy_stage,generation,manifest,read_manifest_handle,verify_tree,Handle,Result};
use alloc::{format,vec::Vec};
const RW:u32=d::RIGHT_READ|d::RIGHT_WRITE;
const READY:&[u8]=b"PBC-READY-1";
const ROOT_TAG:&[u8;8]=b"PBCROOT1";
const SRC_TAG:&[u8;8]=b"PBCSRC01";
const MAN_TAG:&[u8;8]=b"PBCMAN01";
const PACKET:usize=12;
struct Store { parent:Handle, parent_len:usize }
fn root_path_len(path:&str)->Result<usize>{
    let relative=path.strip_prefix("/persist/").ok_or("managed root must use canonical /persist path")?;
    if relative.is_empty() || relative.len()>copy_stage::DEST_PATH_LIMIT || relative.split('/').any(|p|{
        p.is_empty() || p.len()>64 || !p.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||matches!(b,b'-'|b'_'))
    }) {return Err("invalid managed root path");}
    Ok(relative.len())
}
impl Store {
    fn new(parent:Handle,path:&str)->Result<Self>{
        let parent_len=root_path_len(path)?;
        if d::handle_rights(parent.0)!=RW as isize || parent.stat()?.file_type!=d::FILE_TYPE_DIRECTORY {
            return Err("expected attenuated writable store directory grant");
        }
        let named=Handle::open_read(path)?;
        if copy_stage::relation(&parent,&named)?!=cap::Relation::Same {return Err("store grant identity mismatch");}
        drop(named);
        let raw=cap::open(path,RW);
        if raw>=0 {drop(Handle::new(raw)?); return Err("ambient store writes are not fenced");}
        if raw!=d::EACCES {return Err("cannot establish protected store boundary");}
        Ok(Self{parent,parent_len})
    }
    fn outside_read(&self,h:&Handle)->Result<()> {
        if d::handle_rights(h.0)!=d::RIGHT_READ as isize {return Err("expected read-only input grant");}
        match copy_stage::relation(h,&self.parent)? {
            cap::Relation::Unrelated|cap::Relation::DifferentBackend=>Ok(()),
            _=>Err("input overlaps protected store"),
        }
    }
    fn stage(&self,source:&Handle,review:&Handle,leaf:&str,pin:&str)->Result<()> {
        self.outside_read(source)?; self.outside_read(review)?;
        let expected=manifest::digest(pin)?;
        let raw=read_manifest_handle(review,&expected)?;
        #[cfg(target_arch="x86_64")] let target="x86_64";
        #[cfg(target_arch="aarch64")] let target="aarch64";
        let parsed=manifest::parse(&raw,target)?;
        copy_stage::check_destination_leaf(leaf,self.parent_len,&parsed.tree)?;
        verify_tree(source,&parsed.tree)?;
        if let Err(e)=copy_stage::copy_to_new_at(&self.parent,source,&parsed.tree,&raw,expected,leaf){
            d::println("[PBC-MANAGED] no activation; fresh failed candidate may remain"); return Err(e);
        }
        d::println(&format!("[PBC-MANAGED] protected candidate synced/read back: {} files, {} bytes; no OS activation",parsed.files,parsed.bytes));
        Ok(())
    }
    fn generation(&self,args:&[&str])->Result<()> {
        generation::run_at(&self.parent,self.parent_len,args)
    }
}
fn receive(parent:u32,tag:&[u8;8])->Result<Handle>{
    let mut packet=[0u8;PACKET]; let mut sender=0u32; let mut attached=0u32;
    let n=d::ipc_recv_handle_blocking(&mut packet,&mut sender,&mut attached,10000);
    // Own/close any received handle even if the request is malformed.
    let handle=if attached!=0 {Some(Handle(attached))}else{None};
    if n!=PACKET as isize||sender!=parent||&packet[..8]!=tag||
       u32::from_le_bytes(packet[8..].try_into().map_err(|_|"invalid grant packet")?)!=attached {
        return Err("unexpected init grant packet");
    }
    handle.ok_or("missing attached grant")
}
pub(super) fn run()->Result<()> {
    if !(6..=9).contains(&d::argc()) {return Err("invalid managed transaction arguments");}
    let parent=d::arg(2).and_then(|v|v.parse::<u32>().ok()).filter(|p|*p!=0&&*p!=d::get_pid()).ok_or("invalid init PID")?;
    let path=d::arg(3).ok_or("missing store path")?; root_path_len(path)?;
    let mut args=Vec::new();
    for i in 4..d::argc(){args.push(d::arg(i).ok_or("missing transaction argument")?);}
    let stage=matches!(args.as_slice(),["--stage",_,_]);
    if !stage && !generation::is_command(args.first().copied()) {return Err("unknown managed operation");}
    // Receiver opts into attached IPC before init may enqueue a grant.
    let mut packet=[0u8;PACKET];let mut sender=0;let mut attached=0;
    let first=d::ipc_recv_handle(&mut packet,&mut sender,&mut attached);
    if attached!=0 {drop(Handle(attached));}
    if first!=d::EAGAIN {return Err("unexpected queued message before init grant");}
    if d::ipc_send(parent,READY)!=READY.len() as isize {return Err("init readiness failed");}
    let store=Store::new(receive(parent,ROOT_TAG)?,path)?;
    if stage {
        let source=receive(parent,SRC_TAG)?; let review=receive(parent,MAN_TAG)?;
        store.stage(&source,&review,args[1],args[2])
    } else {store.generation(&args)}
}

pub(super) fn current_read_only()->Result<()> {
    if d::argc()!=5{return Err("usage: pbc --managed-current ROOT CONTROL HEAD");}
    let path=d::arg(2).ok_or("missing root")?;
    let len=root_path_len(path)?;
    let root=Handle::open_read(path)?;
    generation::run_at(&root,len,&["--current",d::arg(3).ok_or("missing control")?,d::arg(4).ok_or("missing head")?])
}

/// Ordinary read-only execution from an externally pinned, protected selection.
/// The native loader, not the review's declaration, validates executable bytes.
pub(super) fn run_selected()->Result<i32>{
    if !matches!(d::argc(),6|7){return Err("usage: pbc --managed-run ROOT CONTROL HEAD PACKAGE [-h]")}
    let path=d::arg(2).ok_or("missing root")?;root_path_len(path)?;
    let control=d::arg(3).ok_or("missing control")?;
    let head=d::arg(4).ok_or("missing trusted head")?;
    let package=d::arg(5).ok_or("missing package")?;
    let root=Handle::open_read(path)?;
    if root.stat()?.file_type!=d::FILE_TYPE_DIRECTORY{return Err("not a protected package root")}
    let raw=cap::open(path,RW);
    if raw>=0{drop(Handle::new(raw)?);return Err("ambient store writes are not fenced")}
    if raw!=d::EACCES{return Err("cannot establish protected store boundary")}
    let exe=generation::selected_program(&root,path,control,head,package)?;
    let mut argv=Vec::new();argv.push(package);
    if d::argc()==7{
        if d::arg(6)!=Some("-h"){return Err("unsupported package argument")}
        argv.push("-h");
    }
    d::println(&format!("[PBC-GEN] launching declared executable {}",package));
    let child=d::process::spawn_args_env(&exe,&argv,&["BZIP=","BZIP2="]);
    if child<0{return Err(d::error_name(child))}
    super::live::wait_child(child as u32,20_000_000_000)
}

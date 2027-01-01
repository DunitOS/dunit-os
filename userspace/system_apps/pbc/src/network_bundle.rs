//! Bounded transport capsule for the independently pinned reviewed Live package.
//! No archive paths, scripts, or authority are supplied by the network.
use super::{cap,copy_stage,d,manifest,verify_tree,Handle,Node,Result,Tree};
use alloc::{vec,vec::Vec};
use dunit_tls_core::crypto::sha256;

const MAGIC:&[u8]=b"DUNIT-PBC-BUNDLE1\n";
const MAX_BYTES:usize=2*1024*1024;
const PATH:&str="/tmp/pbc-net-inbox/bzip2.bundle";
pub(super) const PIN:&str="efbed50f87a571fcf3f87874c0819d7c0c328f51d861765ddebb02879b699aac";
const RW:u32=d::RIGHT_READ|d::RIGHT_WRITE;

pub(super) struct Bundle { bytes:Vec<u8>, head:usize, end:usize }
impl Bundle {
    pub(super) fn read()->Result<Self>{
        let file=Handle::open_read(PATH)?;
        let size=usize::try_from(file.regular_size()?).map_err(|_|"network bundle size")?;
        if size>MAX_BYTES || size<MAGIC.len()+4{return Err("network bundle size")}
        let mut bytes=vec![0;size];let mut at=0;
        while at<size{
            let end=(at+4096).min(size);
            let n=file.read_at(at as u64,&mut bytes[at..end])?;
            if n==0{return Err("short network bundle")};at+=n;
        }
        file.finish_read(size as u64)?;
        if !bytes.starts_with(MAGIC){return Err("network bundle magic")}
        let head=MAGIC.len()+4;
        let len=u32::from_le_bytes(bytes[MAGIC.len()..head].try_into().unwrap()) as usize;
        let end=head.checked_add(len).filter(|&n|n<=bytes.len()).ok_or("network manifest extent")?;
        if len==0 || len>manifest::MAX_MANIFEST || sha256(&bytes[head..end])!=manifest::digest(PIN)?{
            return Err("network manifest pin mismatch")
        }
        Ok(Self{bytes,head,end})
    }
    pub(super) fn raw(&self)->&[u8]{&self.bytes[self.head..self.end]}
    pub(super) fn review(&self)->Result<manifest::Review<'_>>{
        let review=manifest::parse(self.raw(),super::live::target())?;
        if review.tree.len()!=1||!review.tree.contains_key("bzip2")||review.files!=4{return Err("network package inventory")}
        let mut at=self.end;
        self.visit(&review.tree,&mut at,None)?;
        if at!=self.bytes.len(){return Err("network bundle trailing content")}
        Ok(review)
    }
    fn visit(&self,tree:&Tree<'_>,at:&mut usize,parent:Option<&Handle>)->Result<()> {
        for (&name,node) in tree{
            match node{
                Node::Dir(children)=>{
                    let child=parent.map(|p|copy_stage::create(p,name,d::FILE_TYPE_DIRECTORY)).transpose()?;
                    self.visit(children,at,child.as_ref())?;
                    if let Some(h)=child{copy_stage::sync(&h)?}
                }
                Node::File(file)=>{
                    let len=usize::try_from(file.size).map_err(|_|"network payload size")?;
                    let end=at.checked_add(len).filter(|&n|n<=self.bytes.len()).ok_or("network payload extent")?;
                    let data=&self.bytes[*at..end];
                    if sha256(data)!=file.sha{return Err("network payload digest mismatch")}
                    if let Some(p)=parent{
                        let out=copy_stage::create(p,name,d::FILE_TYPE_FILE)?;
                        copy_stage::write_all(&out,0,data)?;copy_stage::sync(&out)?;
                        super::verify_file(&out,file)?;
                    }
                    *at=end;
                }
            }
        }
        Ok(())
    }
    pub(super) fn extract(&self,review:&manifest::Review<'_>)->Result<Handle>{
        // Review verifies every byte before any write. Only a fresh volatile
        // tree is ever created; interrupted candidates are never reused.
        let dir=Handle::new(cap::open("/tmp",RW))?;
        let root=copy_stage::create(&dir,"pbc-network-extracted",d::FILE_TYPE_DIRECTORY)?;
        let mut at=self.end;
        self.visit(&review.tree,&mut at,Some(&root))?;
        if at!=self.bytes.len(){return Err("network bundle trailing content")}
        copy_stage::sync(&root)?;verify_tree(&root,&review.tree)?;
        Ok(root)
    }
    pub(super) fn prepare(&self,review:&manifest::Review<'_>)->Result<()> {
        // The installed /tmp is a distinct volatile mount whose synthetic
        // root intentionally has no inode capability. Pin an exclusive child.
        let path="/tmp/pbc-network-prepared";
        let r=d::mkdir(path);if r<0{return Err(d::error_name(r))}
        let root=Handle::new(cap::open(path,RW))?;
        let packages=copy_stage::create(&root,"packages",d::FILE_TYPE_DIRECTORY)?;
        let mut at=self.end;self.visit(&review.tree,&mut at,Some(&packages))?;
        if at!=self.bytes.len(){return Err("network bundle trailing content")}
        copy_stage::sync(&packages)?;verify_tree(&packages,&review.tree)?;
        let manifest=copy_stage::create(&root,"review.json",d::FILE_TYPE_FILE)?;
        copy_stage::write_all(&manifest,0,self.raw())?;copy_stage::sync(&manifest)?;
        super::verify_file(&manifest,&super::File{size:self.raw().len()as u64,sha:super::digest(PIN)?})?;
        copy_stage::sync(&root)?;
        d::println("[PBC-NET] fresh volatile package input prepared; no protected write");Ok(())
    }

}

pub(super) fn verify()->Result<()> {
    if d::argc()!=2{return Err("usage: pbc --verify-network-bundle")}
    let bundle=Bundle::read()?;let review=bundle.review()?;
    d::println(&alloc::format!("[PBC-NET] independently pinned bundle verified: {} files, {} bytes; no activation",review.files,review.bytes));
    Ok(())
}

pub(super) fn prepare()->Result<()> {
    if d::argc()!=2{return Err("usage: pbc --prepare-network-bundle")}
    let bundle=Bundle::read()?;let review=bundle.review()?;bundle.prepare(&review)
}

//! Validated ACPI advertisement inventory, never live DMA proof; no mapper.
//! Existing ACPI owner selects and supplies root table. Strict unreadable or
//! corrupt child is an error, and valid empty inventory still Unknown.
use alloc::vec::Vec;
const HEADER:usize=36;const MAX_ENTRIES:usize=256;const MAX_TABLE:usize=2*1024*1024;const MAX_TOTAL:usize=16*1024*1024;const PHYS_LIMIT:u64=1<<52;
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(super) enum Error{Root,Bounds,Read,Checksum,Duplicate,Unstable,RemapperFraming}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(super) enum RuntimeDomain{Unknown}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(super) struct Advertisement{pub(super) tables:usize,pub(super) dmar_tables:usize,pub(super) dmar_units:usize,pub(super) ivrs_tables:usize,pub(super) ivrs_units:usize}
impl Advertisement{pub(super) fn domain(&self)->RuntimeDomain{RuntimeDomain::Unknown}}
fn u16_at(b:&[u8],o:usize)->Option<u16>{Some(u16::from_le_bytes(b.get(o..o.checked_add(2)?)?.try_into().ok()?))}
fn u32_at(b:&[u8],o:usize)->Option<u32>{Some(u32::from_le_bytes(b.get(o..o.checked_add(4)?)?.try_into().ok()?))}
fn u64_at(b:&[u8],o:usize)->Option<u64>{Some(u64::from_le_bytes(b.get(o..o.checked_add(8)?)?.try_into().ok()?))}
fn length(b:&[u8])->Result<usize,Error>{let n=u32_at(b,4).ok_or(Error::Bounds)?as usize;if !(HEADER..=MAX_TABLE).contains(&n){return Err(Error::Bounds);}Ok(n)}
fn full(b:&[u8])->Result<(),Error>{if length(b)?!=b.len(){return Err(Error::Bounds);}if b.iter().fold(0u8,|a,&x|a.wrapping_add(x))!=0{return Err(Error::Checksum);}Ok(())}
fn extent(a:u64,n:usize)->Result<u64,Error>{if a==0{return Err(Error::Bounds);}a.checked_add(n as u64).filter(|&e|e<=PHYS_LIMIT).ok_or(Error::Bounds)}
/// Count framed hardware records, not distinct units; scopes and runtime
/// state remain unknown. Unknown valid-framed types infer no permission.
fn units(b:&[u8],dmar:bool)->Result<usize,Error>{
    if b.len()<48{return Err(Error::RemapperFraming);}let mut at=48;let mut count=0;
    while at<b.len(){
        let ty=if dmar{u16_at(b,at).ok_or(Error::RemapperFraming)?}else{u16::from(*b.get(at).ok_or(Error::RemapperFraming)?)};
        let n=u16_at(b,at+2).ok_or(Error::RemapperFraming)?as usize;
        let min=if dmar{match ty{0=>16,1=>24,_=>4}}else{match ty{0x10=>24,0x11|0x40=>40,0x20|0x21|0x22=>32,_=>6}};
        if n<min||at.checked_add(n).is_none_or(|e|e>b.len()){return Err(Error::RemapperFraming);}
        if dmar&&ty==0||!dmar&&matches!(ty,0x10|0x11|0x40){let base=u64_at(b,at+8).ok_or(Error::RemapperFraming)?;if base==0||base&0xfff!=0||base>=PHYS_LIMIT||count>=256{return Err(Error::RemapperFraming);}count+=1;}
        at+=n;
    }Ok(count)
}
/// Recheck complete root, bounded child address extents, checksums and two
/// byte-identical complete copies. No native read function or domain token.
pub(super) fn observe(root_phys:u64,root:&[u8],mut read:impl FnMut(u64,usize)->Option<Vec<u8>>)->Result<Advertisement,Error>{
    full(root)?;let root_end=extent(root_phys,root.len())?;
    let stride=match root.get(..4){Some(b"XSDT")=>8,Some(b"RSDT")=>4,_=>return Err(Error::Root)};
    if (root.len()-HEADER)%stride!=0{return Err(Error::Root);}let n=(root.len()-HEADER)/stride;if n>MAX_ENTRIES{return Err(Error::Bounds);}
    let mut spans=[(0u64,0u64);MAX_ENTRIES];let mut total=root.len();let mut out=Advertisement{tables:n,dmar_tables:0,dmar_units:0,ivrs_tables:0,ivrs_units:0};
    for (i,p) in root[HEADER..].chunks_exact(stride).enumerate(){
        let a=if stride==8{u64_at(p,0).ok_or(Error::Bounds)?}else{u64::from(u32_at(p,0).ok_or(Error::Bounds)?)};let _=extent(a,HEADER)?;
        if a>=root_phys&&a<root_end||spans[..i].iter().any(|&(s,e)|a>=s&&a<e){return Err(Error::Duplicate);}
        let h=read(a,HEADER).ok_or(Error::Read)?;if h.len()!=HEADER{return Err(Error::Read);}let n=length(&h)?;let end=extent(a,n)?;
        if a<root_end&&root_phys<end||spans[..i].iter().any(|&(s,e)|a<e&&s<end){return Err(Error::Duplicate);}spans[i]=(a,end);
        total=total.checked_add(n).ok_or(Error::Bounds)?;if total>MAX_TOTAL{return Err(Error::Bounds);}
        let b=read(a,n).ok_or(Error::Read)?;if b.len()!=n||b.get(..HEADER)!=Some(h.as_slice()){return Err(Error::Unstable);}full(&b)?;
        if read(a,n).ok_or(Error::Read)?!=b{return Err(Error::Unstable);}
        match &b[..4]{b"XSDT"|b"RSDT"=>return Err(Error::Root),b"DMAR"=>{out.dmar_tables+=1;out.dmar_units+=units(&b,true)?;},b"IVRS"=>{out.ivrs_tables+=1;out.ivrs_units+=units(&b,false)?;},_=>{},}
    }Ok(out)
}

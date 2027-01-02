//! Read-only bounded conventional PCI configuration evidence for one exact
//! cached type-0 wireless identity. No BAR sizing, MMIO or authority.
use super::{wifi_report::{self, WirelessIdentity},pci_ea::{self,AssignedMemory,DeviceKey},PciDevice};

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(crate) struct WirelessResources {
    pub command:u16,
    pub power:Option<u8>,
    pub flr:Option<bool>,
    pub pending:Option<bool>,
    pub bar_index:u8,
    pub bar_address:Option<u64>,
    pub ea_extent:Option<u64>,
}
/// A selected *conventional assignment* for evidence, not a functional BAR
/// claim: the reviewed rtw89/rtw88 path uses BAR2; other families use BAR0
/// as diagnostic slot. Unknown models never claim this is their radio BAR.
pub(super) fn diagnostic_bar(id:WirelessIdentity)->u8 {if id.vendor==0x10ec{2}else{0}}

/// Restrict conventional capability walk to known, disjoint spans. Legal
/// backward links are allowed only outside every previously observed span.
/// Unknown/malformed chains return unknown without chasing an indirect data
/// window. EA's independent extent proof remains deliberately forward-only.
fn capabilities(command_status:u32,read:&mut impl FnMut(u8)->u32)->Option<(Option<u8>,Option<bool>,Option<bool>)>{
    if command_status&(1<<20)==0{return Some((None,None,None));}
    let ptr=read(0x34);if ptr==u32::MAX{return None;}
    let mut at=(ptr&255)as usize;let mut pm=None;let mut pci=None;
    let mut occupied=0u64;
    while at!=0 {
        if !(0x40..=0xfc).contains(&at)||at&3!=0||occupied&(1u64<<(at/4))!=0{return None;}
        let cap=read(at as u8);if cap==u32::MAX{return None;}
        let next=((cap>>8)&255)as usize;
        if next!=0&&(!(0x40..=0xfc).contains(&next)||next&3!=0){return None;}
        // EA contains a variable-length list; do not jump over it here.
        // If it is terminal, no later capability header is accessed.
        if cap as u8==0x14 {if next!=0{return None;}break;}
        let end=at+pci_ea::capability_span(cap).ok()?;
        if end>256||next>=at&&next<end{return None;}
        let mut span=0u64;for i in at/4..end/4{span|=1u64<<i;}
        if occupied&span!=0{return None;}
        occupied|=span;
        match cap as u8{
            1=>{if pm.is_some(){return None;}let v=read((at+4)as u8);if v==u32::MAX{return None;}pm=Some((v&3)as u8);},
            0x10=>{if pci.is_some(){return None;}let c=read((at+4)as u8);let s=read((at+8)as u8);if c==u32::MAX||s==u32::MAX{return None;}pci=Some((c&(1<<28)!=0,s&(1<<21)!=0));},
            _=>{},
        }at=next;
    }
    let (flr,pending)=pci.map_or((None,None),|(f,p)|(Some(f),Some(p)));
    Some((pm,flr,pending))
}

/// Parent owns CONFIG lock; BAR is read using the existing assigned-memory
/// decoder before and after this pure observation. Recheck exact identity
/// and compare complete bounded read traces; no stale values on a changed
/// function. EA presence/extent isn't exclusive ownership or DMA proof.
pub(super) fn observe(dev:PciDevice,id:WirelessIdentity,bar:Option<AssignedMemory>,mut read:impl FnMut(u8)->u32)->Option<WirelessResources>{
    fn sample(dev:PciDevice,id:WirelessIdentity,bar:Option<AssignedMemory>,r:&mut impl FnMut(u8)->u32)->Option<(WirelessResources,[u32;64],u64)>{
        let mut words=[0;64];let mut seen=0u64;let mut changed=false;
        let mut read=|o:u8|{
            if o&3!=0{changed=true;return u32::MAX;}
            let i=usize::from(o/4);let bit=1u64<<i;let v=r(o);
            if seen&bit!=0&&words[i]!=v{changed=true;return u32::MAX;}
            words[i]=v;seen|=bit;v
        };
        if wifi_report::read_identity(dev,&mut read)!=Some(id){return None;}
        let cs=read(4);if cs==u32::MAX{return None;}
        let command=cs as u16;
        let (power,flr,pending)=capabilities(cs,&mut read).unwrap_or((None,None,None));
        let bar_index=diagnostic_bar(id);
        let key=DeviceKey{bus:dev.bus,slot:dev.device,function:dev.function,vendor:id.vendor,device:id.device,
            class:(u32::from(dev.class_code)<<16)|(u32::from(dev.subclass)<<8)|u32::from(dev.prog_if),header:dev.header_type};
        let ea_extent=bar.and_then(|b|pci_ea::observe(key,bar_index,b,&mut read).ok()
            .filter(|w|w.command()==command && w.key()==key && w.bar()==bar_index
                && w.base()==b.base && w.entry_offset()>w.capability_offset())
            .map(|w|w.size()));
        if changed{return None;}
        Some((WirelessResources{command,power,flr,pending,bar_index,bar_address:bar.map(|b|b.base),ea_extent},words,seen))
    }
    let a=sample(dev,id,bar,&mut read)?;let b=sample(dev,id,bar,&mut read)?;
    (a==b).then_some(a.0)
}

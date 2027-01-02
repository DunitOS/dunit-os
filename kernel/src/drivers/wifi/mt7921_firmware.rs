//! Read-only MediaTek MT7921 (MT7961) WM and ROM-patch container inspection.
//! Formats: Linux v6.15 mt76_connac_mcu.h, mt76_connac_mcu.c and mt792x.h.
//! A structurally bounded image is not authenticated, compatible with the
//! observed silicon, or ready to download. No register or DMA operation here.

#[path = "mt7921_transfer.rs"]
pub(crate) mod transfer;

#[cfg(any(test, feature = "private-mt7921-native-adapter"))]
#[path = "mt7921_tx.rs"]
pub(crate) mod tx;
#[cfg(any(test, feature = "private-mt7921-native-adapter"))]
#[path = "mt7921_rx.rs"]
pub(crate) mod rx;
#[cfg(any(test, feature = "private-mt7921-native-adapter"))]
#[path = "mt7921_boot.rs"]
pub(crate) mod boot;
#[cfg(any(test,feature="private-mt7921-native-adapter"))]
#[path="mt7921_capability.rs"]
pub(crate) mod capability;
#[cfg(any(test,feature="private-mt7921-native-adapter"))]
#[path="mt7921_runtime_rx.rs"]
mod runtime_rx;

#[cfg(all(target_arch = "x86_64", feature = "private-mt7921-native-adapter"))]
#[path = "mt7921_native.rs"]
pub(super) mod native;
#[cfg(any(test, feature = "private-mt7921-native-adapter"))]
#[path = "mt7921_native_layout.rs"]
mod native_layout;



const MAX_BYTES:usize=8*1024*1024;
const MAX_REGIONS:usize=32;
const PATCH_HEADER:usize=96;
const PATCH_REGION:usize=64;
const WM_TRAILER:usize=36;
const WM_REGION:usize=40;
const NON_DOWNLOAD:u8=1<<6;

pub(crate) const PATCH_PATH:&str="/system/firmware/mediatek/WIFI_MT7961_patch_mcu_1_2_hdr.bin";
pub(crate) const WM_PATH:&str="/system/firmware/mediatek/WIFI_RAM_CODE_MT7961_1.bin";
const PATCH_7922:&str="/system/firmware/mediatek/WIFI_MT7922_patch_mcu_1_1_hdr.bin";
const WM_7922:&str="/system/firmware/mediatek/WIFI_RAM_CODE_MT7922_1.bin";
// Exact vendor PCI table, Linux v6.15 mt7921/pci.c. MT7920 has a separate
// silicon bound and is deliberately not admitted by this adapter.
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(crate) enum Chip { Mt7961, Mt7922 }
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(crate) struct ImagePin {pub(crate) path:&'static str,pub(crate) bytes:usize,pub(crate) sha256:[u8;32]}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(crate) struct FirmwarePair {pub(crate) patch:ImagePin,pub(crate) wm:ImagePin}
impl Chip{
    pub(crate) fn from_pci(vendor:u16,device:u16)->Option<Self>{match (vendor,device){
        (0x14c3,0x0608|0x7961)=>Some(Self::Mt7961),
        (0x14c3,0x0616|0x7922)|(0x0b48,0x7922)=>Some(Self::Mt7922),
        _=>None,
    }}
    pub(crate) fn name(self)->&'static str{match self{Self::Mt7961=>"MT7921",Self::Mt7922=>"MT7922"}}
    #[cfg(any(test,feature="private-mt7921-native-adapter"))]
    pub(crate) fn hw_chip(self)->u32{match self{Self::Mt7961=>0x7961,Self::Mt7922=>0x7922}}
    // Container chip field is not a PCI/silicon identity; use exact pinned
    // observed firmware format and actual post-owner ASIC ID independently.
    pub(crate) fn pair(self)->FirmwarePair{match self{
        Self::Mt7961=>FirmwarePair{
            patch:ImagePin{path:PATCH_PATH,bytes:92_192,sha256:[0xa9,0xe0,0x40,0xe2,0x47,0x97,0x31,0x0c,0x53,0x8f,0x2d,0xdf,0x13,0x9f,0x4c,0x0e,0x7a,0xb0,0x66,0xd3,0x79,0x61,0xff,0xc1,0xd7,0x0b,0xe3,0xcc,0x28,0xbb,0x1c,0xe1]},
            wm:ImagePin{path:WM_PATH,bytes:791_652,sha256:[0x09,0x71,0x3a,0x36,0xb1,0x64,0x59,0x72,0xcd,0x77,0x30,0xbe,0xeb,0xf3,0xf7,0x53,0xc7,0xee,0x64,0x9c,0x9d,0xac,0x18,0x10,0x53,0xcc,0x6c,0x42,0xcf,0xd0,0xc6,0xd4]},
        },
        Self::Mt7922=>FirmwarePair{
            patch:ImagePin{path:PATCH_7922,bytes:137_632,sha256:[0xbe,0x18,0xda,0x57,0x21,0x47,0xc0,0x75,0xa1,0x95,0x1e,0xb2,0x4d,0x82,0xf9,0xc2,0xd4,0x4d,0xe7,0xcf,0x37,0x62,0xb4,0xb5,0x43,0xfd,0xba,0x55,0x65,0xcb,0x91,0xe0]},
            wm:ImagePin{path:WM_7922,bytes:1_018_820,sha256:[0xa3,0x4a,0xc1,0xc7,0x6b,0x71,0x08,0xb8,0x67,0x35,0xad,0xf0,0x05,0x6d,0x99,0x4e,0xe2,0x5a,0x61,0x62,0x36,0x8a,0x7d,0xf9,0x68,0xa0,0x3e,0x8b,0x6f,0x9d,0x4e,0xa6]},
        },
    }}
}


#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(crate) enum Error { TooLarge, Truncated, Regions, Section, Unsupported, Overlap }

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(crate) struct PatchInfo {
    pub(crate) regions:usize,
    pub(crate) download_bytes:usize,
    pub(crate) hw_sw_version:u32,
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(crate) struct WmInfo {
    pub(crate) regions:usize,
    pub(crate) downloadable:usize,
    pub(crate) download_bytes:usize,
    pub(crate) unparsed_tail_bytes:usize,
    pub(crate) chip_id:u8,
    pub(crate) format_version:u8,
}

#[cfg(test)]
pub(crate) fn matches_pci(vendor:u16, device:u16)->bool {
    vendor==0x14c3 && matches!(device,0x0608|0x7961)
}
fn bounded(bytes:&[u8],min:usize)->Result<(),Error>{
    if bytes.len()>MAX_BYTES {return Err(Error::TooLarge)}
    if bytes.len()<min {return Err(Error::Truncated)}
    Ok(())
}
fn be32(b:&[u8],off:usize)->u32 {
    u32::from_be_bytes(b[off..off+4].try_into().unwrap())
}
fn le32(b:&[u8],off:usize)->u32 {
    u32::from_le_bytes(b[off..off+4].try_into().unwrap())
}
fn count(n:usize)->Result<usize,Error>{
    if n==0 || n>MAX_REGIONS {Err(Error::Regions)} else {Ok(n)}
}
fn checked_end(off:usize,len:usize,limit:usize)->Result<usize,Error>{
    if len==0 {return Err(Error::Section)}
    let end=off.checked_add(len).ok_or(Error::Section)?;
    if end>limit {return Err(Error::Truncated)}
    Ok(end)
}

pub(crate) fn inspect_patch(bytes:&[u8])->Result<PatchInfo,Error>{
    visit_patch(bytes, |_, _, _| {})
}

// Private visitors may observe a prefix of a bad image. Public plan builders
// publish nothing until this full-file validation succeeds.
fn visit_patch<'a>(bytes: &'a [u8], mut visit: impl FnMut(u32, u32, &'a [u8])) -> Result<PatchInfo, Error> {
    bounded(bytes,PATCH_HEADER)?;
    let regions=count(be32(bytes,44) as usize)?;
    let table_end=PATCH_HEADER+regions*PATCH_REGION;
    if table_end>bytes.len() {return Err(Error::Truncated)}
    let mut seen=[(0usize,0usize);MAX_REGIONS];
    let mut total=0usize;
    for (i,region) in bytes[PATCH_HEADER..table_end].chunks_exact(PATCH_REGION).enumerate(){
        if be32(region,0)&0xffff!=2 {return Err(Error::Unsupported)}
        let offset=be32(region,4) as usize;
        let extent=be32(region,8) as usize;
        let len=be32(region,16) as usize;
        let address=be32(region,12);
        let key=be32(region,20);
        if offset<table_end || len==0 || len>extent || address.checked_add(len as u32).is_none() {
            return Err(Error::Section)
        }
        if key!=u32::MAX && key>>24>2 {return Err(Error::Unsupported)}
        let end=checked_end(offset,extent,bytes.len())?;
        if seen[..i].iter().any(|&(first,last)|offset<last && first<end){
            return Err(Error::Overlap)
        }
        seen[i]=(offset,end);
        // len <= extent was checked; bounds and declared-extent overlap are
        // validated independently. Alignment/padding is not a scatter payload.
        visit(address, key, &bytes[offset..offset+len]);
        total=total.checked_add(len).ok_or(Error::Section)?;
    }
    Ok(PatchInfo{regions,download_bytes:total,hw_sw_version:be32(bytes,20)})
}

pub(crate) fn inspect_wm(bytes:&[u8])->Result<WmInfo,Error>{
    visit_wm(bytes, |_, _, _| {})
}

fn visit_wm<'a>(bytes: &'a [u8], mut visit: impl FnMut(u32, u8, &'a [u8])) -> Result<WmInfo, Error> {
    bounded(bytes,WM_TRAILER)?;
    let trailer_at=bytes.len()-WM_TRAILER;
    let trailer=&bytes[trailer_at..];
    let regions=count(usize::from(trailer[2]))?;
    let table_at=trailer_at.checked_sub(regions*WM_REGION).ok_or(Error::Truncated)?;
    let mut payload_at=0usize;
    let mut total=0usize;
    let mut downloadable=0usize;
    for region in bytes[table_at..trailer_at].chunks_exact(WM_REGION){
        let len=le32(region,20) as usize;
        let start=payload_at;
        payload_at=checked_end(start,len,table_at)?;
        if region[24]&NON_DOWNLOAD==0 {
            let address=le32(region,16);
            if address.checked_add(len as u32).is_none(){return Err(Error::Section)}
            total=total.checked_add(len).ok_or(Error::Section)?;
            downloadable+=1;
            visit(address, region[24], &bytes[start..payload_at]);
        }
    }
    // The pinned MT7961 WM has 152 additional bytes before the region table.
    // Upstream downloads only the consecutive region extents: report but never
    // interpret the remaining trailer-adjacent data as a region or payload.
    if downloadable==0 {return Err(Error::Section)}
    Ok(WmInfo{regions,downloadable,download_bytes:total,unparsed_tail_bytes:table_at-payload_at,chip_id:trailer[0],
        format_version:trailer[3]})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;
    use std::vec::Vec;
    fn be(b:&mut [u8],off:usize,v:u32){b[off..off+4].copy_from_slice(&v.to_be_bytes())}
    fn le(b:&mut [u8],off:usize,v:u32){b[off..off+4].copy_from_slice(&v.to_le_bytes())}
    pub(crate) fn patch()->Vec<u8>{
        let table=PATCH_HEADER+2*PATCH_REGION;
        let mut b=vec![0;table+12];
        be(&mut b,20,0x1234);
        be(&mut b,44,2);
        for (i,(off,len)) in [(table,4),(table+4,8)].into_iter().enumerate(){
            let r=&mut b[PATCH_HEADER+i*PATCH_REGION..][..PATCH_REGION];
            be(r,0,2);be(r,4,off as u32);be(r,8,len);be(r,12,0x1000+i as u32*0x100);
            be(r,16,len);be(r,20,if i==0{u32::MAX}else{0x01000001});
        }
        b
    }
    pub(crate) fn wm()->Vec<u8>{
        let mut b=vec![0;12+2*WM_REGION+WM_TRAILER];
        let r=&mut b[12..][..WM_REGION];
        le(r,16,0x1000);le(r,20,4);
        let r=&mut b[12+WM_REGION..][..WM_REGION];
        le(r,20,8);r[24]=NON_DOWNLOAD;
        let end=b.len()-WM_TRAILER;
        b[end]=0x61;b[end+2]=2;b[end+3]=1;
        b
    }
    #[test]
    fn mt7921_exact_pci_and_bounded_containers(){
        assert!(matches_pci(0x14c3,0x0608));
        assert!(matches_pci(0x14c3,0x7961));
        for (v,d) in [(0x14c3,0x7920),(0x14c3,0x7922),(0x14c3,0x7925),(0x8086,0x0608)]{
            assert!(!matches_pci(v,d));
        }
        assert_eq!(inspect_patch(&patch()),Ok(PatchInfo{regions:2,download_bytes:12,hw_sw_version:0x1234}));
        assert_eq!(inspect_wm(&wm()),Ok(WmInfo{regions:2,downloadable:1,download_bytes:4,unparsed_tail_bytes:0,chip_id:0x61,format_version:1}));
    }
    #[test]
    fn mt792x_exact_family_pins_and_aliases(){
        for (v,d) in [(0x14c3,0x7961),(0x14c3,0x0608)] {assert_eq!(Chip::from_pci(v,d),Some(Chip::Mt7961));}
        for (v,d) in [(0x14c3,0x7922),(0x14c3,0x0616),(0x0b48,0x7922)] {assert_eq!(Chip::from_pci(v,d),Some(Chip::Mt7922));}
        for (v,d) in [(0x14c3,0x7920),(0x14c3,0x7925),(0x0b48,0x7961),(0x8086,0x7922)] {assert_eq!(Chip::from_pci(v,d),None);}
        let a=Chip::Mt7961.pair();let b=Chip::Mt7922.pair();
        assert_eq!((a.patch.bytes,a.wm.bytes,a.wm.path),(92_192,791_652,WM_PATH));
        assert_eq!((b.patch.bytes,b.wm.bytes,b.wm.path),(137_632,1_018_820,WM_7922));
        let hex=|bytes:[u8;32]|bytes.iter().map(|b|std::format!("{b:02x}")).collect::<std::string::String>();
        assert_eq!(hex(a.patch.sha256),"a9e040e24797310c538f2ddf139f4c0e7ab066d37961ffc1d70be3cc28bb1ce1");
        assert_eq!(hex(a.wm.sha256),"09713a36b1645972cd7730beebf3f753c7ee649c9dac181053cc6c42cfd0c6d4");
        assert_eq!(hex(b.patch.sha256),"be18da572147c075a1951eb24d82f9c2d44de7cf3762b4b543fdba5565cb91e0");
        assert_eq!(hex(b.wm.sha256),"a34ac1c76b7108b86735adf0056d994ee25a6162368a7df968a03e8b6f9d4ea6");
        assert_eq!((Chip::Mt7961.hw_chip(),Chip::Mt7922.hw_chip()),(0x7961,0x7922));
    }
    #[test]
    fn mt7921_patch_rejects_bad_tables_ranges_and_overlap(){
        let good=patch();
        for n in 0..good.len(){ assert!(inspect_patch(&good[..n]).is_err()); }
        let mut bad=good.clone();be(&mut bad,44,0);
        assert_eq!(inspect_patch(&bad),Err(Error::Regions));
        be(&mut bad,44,u32::MAX);
        assert_eq!(inspect_patch(&bad),Err(Error::Regions));
        let mut bad=good.clone();be(&mut bad,PATCH_HEADER,1);
        assert_eq!(inspect_patch(&bad),Err(Error::Unsupported));
        let mut bad=good.clone();be(&mut bad,PATCH_HEADER+4,0);
        assert_eq!(inspect_patch(&bad),Err(Error::Section));
        let mut bad=good.clone();be(&mut bad,PATCH_HEADER+8,3);
        assert_eq!(inspect_patch(&bad),Err(Error::Section));
        let mut bad=good.clone();be(&mut bad,PATCH_HEADER+8,u32::MAX);
        assert_eq!(inspect_patch(&bad),Err(Error::Truncated));
        let mut bad=good.clone();be(&mut bad,PATCH_HEADER+12,u32::MAX);
        assert_eq!(inspect_patch(&bad),Err(Error::Section));
        let mut bad=good.clone();be(&mut bad,PATCH_HEADER+20,0x03000000);
        assert_eq!(inspect_patch(&bad),Err(Error::Unsupported));
        let mut bad=good.clone();be(&mut bad,PATCH_HEADER+PATCH_REGION+4,(PATCH_HEADER+2*PATCH_REGION) as u32);
        assert_eq!(inspect_patch(&bad),Err(Error::Overlap));
    }
    #[test]
    fn mt7921_wm_rejects_bad_lengths_and_non_download_only(){
        let good=wm();
        let mut bad=good.clone();let trailer=bad.len()-WM_TRAILER;bad[trailer+2]=0;
        assert_eq!(inspect_wm(&bad),Err(Error::Regions));
        bad[trailer+2]=33;assert_eq!(inspect_wm(&bad),Err(Error::Regions));
        let mut bad=good.clone();le(&mut bad,12+20,u32::MAX);
        assert_eq!(inspect_wm(&bad),Err(Error::Truncated));
        let mut bad=good.clone();le(&mut bad,12+20,3);
        assert_eq!(inspect_wm(&bad).unwrap().unparsed_tail_bytes,1);
        let mut bad=good.clone();bad[12+24]=NON_DOWNLOAD;
        assert_eq!(inspect_wm(&bad),Err(Error::Section));
        let mut bad=good.clone();le(&mut bad,12+16,u32::MAX);
        assert_eq!(inspect_wm(&bad),Err(Error::Section));
        assert_eq!(inspect_wm(&good[..35]),Err(Error::Truncated));
        assert_eq!(inspect_wm(&vec![0;MAX_BYTES+1]),Err(Error::TooLarge));
    }

    #[test]
    fn mt7921_download_plan_is_atomic_and_ignores_padding() {
        use transfer::Plan;
        let mut bytes=patch();
        be(&mut bytes,PATCH_HEADER+16,2);
        let table=PATCH_HEADER+2*PATCH_REGION;
        bytes[table..].copy_from_slice(&[1,2,0xa5,0xa5,5,6,7,8,9,10,11,12]);
        let plan=Plan::patch(&bytes).unwrap();
        assert_eq!(plan.regions().len(),2);
        for (reg, expected) in plan.regions().iter().zip([&[1,2][..], &bytes[table+4..]]) {
            let init=reg.begin(15).unwrap().try_queue(|_| Ok::<_,()>(())).ok().unwrap();
            let init=init.on_init_response(14).err().unwrap();
            let mut cursor=init.on_init_response(15).ok().unwrap();
            assert_eq!(cursor.try_queue(|data| {assert_eq!(data,expected); Ok::<_,()>(())}),Ok(true));
            assert_eq!(cursor.try_queue(|_| panic!("repeat")), Ok::<_,()>(false));
        }
        let second=PATCH_HEADER+PATCH_REGION;
        be(&mut bytes,second+4,(table+1) as u32);
        assert!(matches!(Plan::patch(&bytes),Err(Error::Overlap)));
        let mut bytes=wm();
        le(&mut bytes,12+WM_REGION+20,0xffff);
        assert!(matches!(Plan::wm(&bytes),Err(Error::Truncated)));
    }

    #[test]
    fn mt7921_pcie_modes_address_routing_and_sequence() {
        use transfer::Plan;
        let mut bytes=patch();
        for (key,mode) in [(0u32,0u32),(u32::MAX,0),(0x010000fe,13),(0x020000ff,73)] {
            be(&mut bytes,PATCH_HEADER+20,key);
            for (addr,cmd) in [(0x20_0000,5),(0x90_0000,5),(0x900001,1),(0x1000,1)] {
                be(&mut bytes,PATCH_HEADER+12,addr);
                let r=Plan::patch(&bytes).unwrap().regions()[0];
                assert!(r.begin(0).is_none());
                assert!(r.begin(16).is_none());
                let init=r.begin(9).unwrap();
                let (init,err)=init.try_queue(|_|Err(7)).err().unwrap();
                assert_eq!(err,7);
                let _pending=init.try_queue(|req| {
                assert_eq!((req.command,req.sequence),(cmd,9));
                assert_eq!(&req.body[..4],addr.to_le_bytes());
                assert_eq!(&req.body[4..8],4u32.to_le_bytes());
                assert_eq!(&req.body[8..],(0x80000000|mode).to_le_bytes());
                Ok::<_,()>(())
                }).ok().unwrap();
            }
        }
        let mut bytes=wm();
        bytes[12+24]=0x37;
        bytes[12+WM_REGION+24]=NON_DOWNLOAD|0x20;
        le(&mut bytes,12+WM_REGION+16,0xdeadbeef);
        let plan=Plan::wm(&bytes).unwrap();
        assert_eq!(plan.regions().len(),1);
        assert_eq!(plan.wm_override.unwrap().get(),0x1000);
        let _pending=plan.regions()[0].begin(1).unwrap().try_queue(|req| {
            assert_eq!(&req.body[8..],0x8000004fu32.to_le_bytes());Ok::<_,()>(())
        }).ok().unwrap();
        bytes[12+WM_REGION+24]=0x20;
        le(&mut bytes,12+WM_REGION+16,0);
        assert_eq!(Plan::wm(&bytes).unwrap().wm_override,None);
    }

    #[test]
    fn mt7921_non_download_in_middle_and_opaque_tail_are_never_transferred() {
        use transfer::Plan;
        let mut b=vec![0;20+3*WM_REGION+WM_TRAILER];
        for (i,v) in b[..20].iter_mut().enumerate() {*v=i as u8;}
        for (i,(len,f)) in [(4,0x20),(8,NON_DOWNLOAD),(5,0)].into_iter().enumerate() {
            let rr=20+i*WM_REGION;
            le(&mut b,rr+16,0x7000+0x100*i as u32);
            le(&mut b,rr+20,len);
            b[rr+24]=f;
        }
        let t=b.len()-WM_TRAILER;b[t+2]=3;
        let plan=Plan::wm(&b).unwrap();
        let mut got=Vec::new();
        for region in plan.regions() {
            let mut s=region.begin(1).unwrap().try_queue(|_| Ok::<_,()>(())).ok().unwrap().on_init_response(1).ok().unwrap();
            while s.try_queue(|d| {got.extend_from_slice(d);Ok::<_,()>(())}).unwrap() {}
        }
        assert_eq!(got,[0,1,2,3,12,13,14,15,16]);
        assert_eq!(inspect_wm(&b).unwrap().unparsed_tail_bytes,3);
    }
}

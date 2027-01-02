//! Read-only MediaTek MT7921 (MT7961) WM and ROM-patch container inspection.
//! Formats: Linux v6.15 mt76_connac_mcu.h, mt76_connac_mcu.c and mt792x.h.
//! A structurally bounded image is not authenticated, compatible with the
//! observed silicon, or ready to download. No register or DMA operation here.

const MAX_BYTES:usize=8*1024*1024;
const MAX_REGIONS:usize=32;
const PATCH_HEADER:usize=96;
const PATCH_REGION:usize=64;
const WM_TRAILER:usize=36;
const WM_REGION:usize=40;
const NON_DOWNLOAD:u8=1<<6;

pub(crate) const PATCH_PATH:&str="/system/firmware/mediatek/WIFI_MT7961_patch_mcu_1_2_hdr.bin";
pub(crate) const WM_PATH:&str="/system/firmware/mediatek/WIFI_RAM_CODE_MT7961_1.bin";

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
        total=total.checked_add(len).ok_or(Error::Section)?;
    }
    Ok(PatchInfo{regions,download_bytes:total,hw_sw_version:be32(bytes,20)})
}

pub(crate) fn inspect_wm(bytes:&[u8])->Result<WmInfo,Error>{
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
        payload_at=checked_end(payload_at,len,table_at)?;
        if region[24]&NON_DOWNLOAD==0 {
            let address=le32(region,16);
            if address.checked_add(len as u32).is_none(){return Err(Error::Section)}
            total=total.checked_add(len).ok_or(Error::Section)?;
            downloadable+=1;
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
}


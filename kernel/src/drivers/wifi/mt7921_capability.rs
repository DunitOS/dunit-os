//! Exact read-only connac2 CE GET_NIC_CAPAB after fresh MCU READY.
//! Data is firmware capability evidence only, never country/channel/power
//! permission, scanning or association. No arbitrary command builder.
const RXD:usize=36;
const MAX_TLVS:usize=64;
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(crate) struct Capabilities{pub(crate) mac:[u8;6],pub(crate) chain_count:u8,pub(crate) band_2g:bool,pub(crate) band_5g:bool,pub(crate) band_6g:bool,pub(crate) chip_cap:Option<u64>}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(crate) enum Error{Envelope,Tlv,Duplicate,Missing,Mac,Phy}
pub(super) fn command(sequence:u8)->Option<[u8;64]>{
    if !(1..=15).contains(&sequence){return None;}
    let mut b=[0;64];let dw0=64u32|(2<<23)|(0x20<<25);let dw1=(1u32<<31)|(1<<16);
    b[..4].copy_from_slice(&dw0.to_le_bytes());b[4..8].copy_from_slice(&dw1.to_le_bytes());
    b[32..34].copy_from_slice(&32u16.to_le_bytes());b[34..36].copy_from_slice(&0x8000u16.to_le_bytes());
    // MCU_CE_CMD(GET_NIC_CAPAB), not MCU_CE_QUERY: Linux puts Q_SET=1.
    b[36]=0x8a;b[37]=0xa0;b[38]=1;b[39]=sequence;Some(b)
}
fn valid_mac(mac:[u8;6])->bool{mac[0]&1==0&&mac!=[0;6]&&mac!=[0xff;6]}
fn payload(mut b:&[u8])->Result<Capabilities,Error>{
    if b.len()<4{return Err(Error::Tlv);}
    let count=u16::from_le_bytes(b[..2].try_into().unwrap())as usize;
    if !(1..=MAX_TLVS).contains(&count){return Err(Error::Tlv);}
    b=&b[4..];let(mut mac,mut phy,mut six,mut chip)=(None,None,None,None);
    for _ in 0..count{
        if b.len()<8{return Err(Error::Tlv);}
        let kind=u32::from_le_bytes(b[..4].try_into().unwrap());
        let len=u32::from_le_bytes(b[4..8].try_into().unwrap())as usize;
        b=&b[8..];if len==0||len>b.len(){return Err(Error::Tlv);}
        let (v,rest)=b.split_at(len);b=rest;
        match kind{
            7=>{if mac.is_some(){return Err(Error::Duplicate);}if !(6..=8).contains(&len){return Err(Error::Mac);}let m:[u8;6]=v[..6].try_into().unwrap();if !valid_mac(m){return Err(Error::Mac);}mac=Some(m);}
            8=>{if phy.is_some(){return Err(Error::Duplicate);}if !(12..=64).contains(&len)||!(1..=2).contains(&v[4])||v[10]&3==0{return Err(Error::Phy);}phy=Some((v[4],v[10]&1!=0,v[10]&2!=0));}
            0x18=>{if six.is_some(){return Err(Error::Duplicate);}if !(1..=4).contains(&len)||v[0]>1{return Err(Error::Tlv);}six=Some(v[0]!=0);}
            0x20=>{if chip.is_some(){return Err(Error::Duplicate);}if !(8..=16).contains(&len){return Err(Error::Tlv);}chip=Some(u64::from_le_bytes(v[..8].try_into().unwrap()));}
            _=>{} // bounded unknown capability; never an enable instruction
        }
    }
    if b.len()>3||b.iter().any(|&v|v!=0){return Err(Error::Tlv);}
    let mac=mac.ok_or(Error::Missing)?;let(chain_count,band_2g,band_5g)=phy.ok_or(Error::Missing)?;
    Ok(Capabilities{mac,chain_count,band_2g,band_5g,band_6g:six.unwrap_or(false),chip_cap:chip})
}
/// Linux v6.15 mt7921_mcu_rx_event dispatch: EID6 is explicitly solicited,
/// known unsolicited events/option/rate report and seq0 never complete a
/// command. No invented fixed EID for NIC_CAPAB; unique non-reused sequence
/// + strict capability TLVs are required, not a generic status response.
pub(super) fn response(packet:&[u8],sequence:u8)->Result<Option<Capabilities>,Error>{
    if !(1..=15).contains(&sequence)||packet.len()<4{return Err(Error::Envelope);}
    let dw0=u32::from_le_bytes(packet[..4].try_into().unwrap());
    if dw0>>27!=7||(dw0>>16)&15==1{return Ok(None);}
    if packet.len()<RXD{return Err(Error::Envelope);}
    let eid=packet[28];let seq=packet[29];
    if packet[30]&4!=0||seq==0||seq!=sequence{return Ok(None);}
    if eid!=6&&(packet[32]==0x87||matches!(eid,0x07|0x0d|0x0f|0x13|0x23|0x27|0x96|0xf0)){return Ok(None);}
    payload(&packet[RXD..]).map(Some)
}
#[cfg(test)]
pub(crate) mod tests{
    use super::*;use std::vec::Vec;
    pub(crate) fn fixture(sequence:u8)->Vec<u8>{let mut b=std::vec![0;RXD];b[..4].copy_from_slice(&(7u32<<27).to_le_bytes());b[28]=6;b[29]=sequence;b.extend_from_slice(&[4,0,0,0]);
        for (kind,v) in [(7,&[2,3,4,5,6,7][..]),(8,&[1,1,1,2,2,0,0,0,0,0,3,1][..]),(0x18,&[1][..]),(0x20,&[1,2,3,4,5,6,7,8][..])]{b.extend_from_slice(&(kind as u32).to_le_bytes());b.extend_from_slice(&(v.len()as u32).to_le_bytes());b.extend_from_slice(v);}b}
    #[test]fn exact_capability_command_and_owned_response(){let c=command(10).unwrap();assert_eq!(&c[..8],&[64,0,0,0x41,0,0,1,0x80]);assert_eq!(&c[32..40],&[32,0,0,0x80,0x8a,0xa0,1,10]);assert!(c[40..].iter().all(|&x|x==0));assert!(command(0).is_none()&&command(16).is_none());
        let b=fixture(10);let r=response(&b,10).unwrap().unwrap();assert_eq!(r,Capabilities{mac:[2,3,4,5,6,7],chain_count:2,band_2g:true,band_5g:true,band_6g:true,chip_cap:Some(0x0807060504030201)});assert_eq!(response(&b,11),Ok(None));
        for n in 0..b.len(){assert!(response(&b[..n],10).is_err());}let mut x=b.clone();x[30]=4;assert_eq!(response(&x,10),Ok(None));x=b.clone();x[28]=0x0d;assert_eq!(response(&x,10),Ok(None));
        x=b.clone();x[48]=1;assert_eq!(response(&x,10),Err(Error::Mac));x=b.clone();x[48..54].fill(0);assert_eq!(response(&x,10),Err(Error::Mac));
        x=b.clone();x[36]=5;assert_eq!(response(&x,10),Err(Error::Tlv));x=b.clone();x[54..58].copy_from_slice(&7u32.to_le_bytes());assert_eq!(response(&x,10),Err(Error::Duplicate));
        x=b.clone();x[66]=0;assert_eq!(response(&x,10),Err(Error::Phy));x=b.clone();x.push(1);assert_eq!(response(&x,10),Err(Error::Tlv));
    }
}

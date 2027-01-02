#[path = "../kernel/src/drivers/wifi/rtw89_firmware.rs"]
mod rtw89_firmware;
#[path = "../kernel/src/drivers/wifi/rtw89_fwdl.rs"]
mod rtw89_fwdl;
#[path = "../kernel/src/drivers/wifi/rtw89_resource.rs"]
mod rtw89_resource;
#[path = "../kernel/src/drivers/wifi/rtw89_fwcmd.rs"]
mod rtw89_fwcmd;

use rtw89_firmware::{Catalogue, NORMAL_CE};
use rtw89_fwdl::{Image, PacketKind, Phase, SecurityMode, TransportFacts, CHUNK_BYTES};
use rtw89_resource::{inspect, AssignedBar, Candidate, Error as ResourceError};
use rtw89_fwcmd::{Adapter, Error, Layout, Prepared, Quiescence, StopSample, FRAME_BYTES,
    QUARANTINE, RING_ENTRIES, SLOTS, TXBD_BYTES, TXWD_BYTES};

fn base_bar() -> AssignedBar { AssignedBar {base:0xd000_0000,wide:false} }
fn config(device:u16)->[u32;64] {
    let mut c=[0u32;64];
    c[0]=(u32::from(device)<<16)|0x10ec;
    c[1]=0x0010_0002; // capabilities + memory decode, bus master off.
    c[2]=0x0280_00ab; // revision deliberately not the silicon cut.
    c[0x34/4]=0x40;
    c[0x40/4]=0x0000_4801; // PM capability then separate MSI capability.
    c[0x44/4]=0;
    c[0x48/4]=5;
    c
}
fn probe(c:&[u32;64],bar:Option<AssignedBar>)->Result<Candidate,ResourceError> {
    inspect(0x10ec,0xb852,|off|c[off as usize/4],||bar)
}
fn candidate()->Candidate {probe(&config(0xb852),Some(base_bar())).unwrap()}
fn packet_pages()->[u64;SLOTS] {core::array::from_fn(|i|0x0030_0000+i as u64*4096)}
fn layout()->Layout {Layout::validate(candidate(),0x10000,0x0020_0000,packet_pages()).unwrap()}
fn facts(cut:u8)->TransportFacts {
    // All ownership/security observations are emulated for CPU tests only.
    TransportFacts {vendor:0x10ec,device:0xb852,class:0x0280,header_type:0,
        observed_cut:Some(cut),owned_bar2_and_transport:true,source_verified:true,
        security:Some(SecurityMode::NotEnabledByDevice),epoch:456,h2c_sequence:0x12}
}
fn w(b:&[u8],at:usize)->u32 {u32::from_le_bytes(b[at..at+4].try_into().unwrap())}
fn set(b:&mut [u8],at:usize,v:u32) {b[at..at+4].copy_from_slice(&v.to_le_bytes());}

fn synthetic(code_bytes:usize)->Vec<u8> {
    // Bounded V0 synthetic image, not genuine firmware.
    let mut s=vec![0u8;64+code_bytes+28];
    set(&mut s,4,u32::from_le_bytes([0,29,29,8])); set(&mut s,8,0x11223344);
    set(&mut s,24,2<<8); set(&mut s,28,1);
    set(&mut s,32,0xb8001234); set(&mut s,36,0x0200_0000|code_bytes as u32);
    set(&mut s,48,0xb8005678); set(&mut s,52,0x0900_0000|28);
    for (i,b) in s[64..].iter_mut().enumerate(){*b=(i%251)as u8;}

    let mut m=vec![0u8;32];m[0]=255;m[1]=1;m[4..8].copy_from_slice(&[0,29,29,8]);
    m[16]=1;m[17]=NORMAL_CE;set(&mut m,20,32);set(&mut m,24,s.len() as u32);
    m.extend_from_slice(&s);m
}
fn new_adapter<'a>(c:&Catalogue<'a>,cut:u8)->Adapter<'a> {
    let l=layout();
    let witness=l.observe_chip_cut(|off|{assert_eq!(off,0xf0);Some((u32::from(cut)<<12)|0x123)}).unwrap();
    assert_eq!(witness.cut(),cut);
    Adapter::new(c,facts(cut),l,witness,0).unwrap()
}
fn idx(host:u16,hardware:u16)->u32 {u32::from(host)|(u32::from(hardware)<<16)}
fn stopped()->StopSample { StopSample {
    command:2,init_cfg1:0x0000_0020,dma_stop1:0x001f_0f00,dma_busy1:0
}}

#[test]
fn pci_preflight_is_exact_read_only_and_refuses_inherited_dma() {
    let c=config(0xb852);
    let r=probe(&c,Some(base_bar())).unwrap();
    assert_eq!((r.vendor,r.device,r.class,r.header_type,r.bar2),(0x10ec,0xb852,0x0280,0,base_bar()));
    let reads=std::cell::Cell::new(0);
    assert_eq!(inspect(0x10ec,0xc852,|_|{reads.set(reads.get()+1);0},||None),
        Err(ResourceError::WrongDevice));
    assert_eq!(reads.get(),0);
    let c2=config(0xb85b);
    assert!(inspect(0x10ec,0xb85b,|o|c2[o as usize/4],||Some(base_bar())).is_ok());

    let mut b=c; b[1]|=4;assert_eq!(probe(&b,Some(base_bar())),Err(ResourceError::InheritedMaster));
    let mut b=c; b[1]&=!2;assert_eq!(probe(&b,Some(base_bar())),Err(ResourceError::MemoryDecodeDisabled));
    let mut b=c; b[0]=u32::MAX;assert_eq!(probe(&b,Some(base_bar())),Err(ResourceError::ConfigurationUnavailable));
    let mut b=c; b[2]=0x0200_00ab;assert_eq!(probe(&b,Some(base_bar())),Err(ResourceError::WrongDevice));
    let mut b=c; b[3]=0x0001_0000;assert_eq!(probe(&b,Some(base_bar())),Err(ResourceError::WrongDevice));
    let mut b=c; b[1]&=!(1<<20);assert_eq!(probe(&b,Some(base_bar())),Err(ResourceError::PowerUnknown));
    let mut b=c; b[0x44/4]=3;assert_eq!(probe(&b,Some(base_bar())),Err(ResourceError::NotD0));
    let mut b=c; b[0x48/4]=0x4005;assert_eq!(probe(&b,Some(base_bar())),Err(ResourceError::PowerUnknown));
    let mut b=c; b[0x40/4]=0x4401;assert_eq!(probe(&b,Some(base_bar())),Err(ResourceError::PowerUnknown));
    let mut b=c; b[0x34/4]=0xff;assert_eq!(probe(&b,Some(base_bar())),Err(ResourceError::PowerUnknown));
    let mut b=c; b[0x48/4]=1;assert_eq!(probe(&b,Some(base_bar())),Err(ResourceError::PowerUnknown));
    assert_eq!(probe(&c,None),Err(ResourceError::InvalidBar2));
    assert_eq!(probe(&c,Some(AssignedBar{base:0x12345,wide:false})),Err(ResourceError::InvalidBar2));
    assert_eq!(probe(&c,Some(AssignedBar{base:1<<32,wide:false})),Err(ResourceError::InvalidBar2));
    let mut reads=0;
    assert_eq!(inspect(0x10ec,0xb852,|o| {
        if o==0 {reads+=1;if reads>1{return 0xffff_ffff;}} c[o as usize/4]
    },||Some(base_bar())),Err(ResourceError::Unstable));
    let mut reads=0;
    assert_eq!(inspect(0x10ec,0xb852,|o|c[o as usize/4],||{
        reads+=1; Some(AssignedBar{base:base_bar().base+((reads-1)*4096),wide:false})
    }),Err(ResourceError::Unstable));
}

#[test]
fn validates_independently_owned_aperture_and_disjoint_below4g_frames() {
    let l=layout();assert_eq!(l.extent,0x10000);assert_eq!(l.ring_dma,0x200000);
    assert_eq!(l.packets_dma[0],0x300000);assert_eq!(TXBD_BYTES*RING_ENTRIES,2048);
    assert_eq!(FRAME_BYTES,2044);
    for bad in [0,0x1000,0x3000,0x100000000] {
        assert_eq!(Layout::validate(candidate(),bad,0x200000,packet_pages()).unwrap_err(),Error::Aperture);
    }
    for bad in [0,0x200001,0x1_0000_0000,0xffff_ffff] {
        assert_eq!(Layout::validate(candidate(),0x10000,bad,packet_pages()).unwrap_err(),Error::DmaFrame);
    }
    assert!(Layout::validate(candidate(),0x10000,0xffff_f000,packet_pages()).is_ok());
    let mut p=packet_pages();p[1]=p[0];
    assert_eq!(Layout::validate(candidate(),0x10000,0x200000,p).unwrap_err(),Error::Overlap);
    let mut p=packet_pages();p[0]=0x200000;
    assert_eq!(Layout::validate(candidate(),0x10000,0x200000,p).unwrap_err(),Error::Overlap);
    let mut p=packet_pages();p[0]=base_bar().base;
    assert_eq!(Layout::validate(candidate(),0x10000,0x200000,p).unwrap_err(),Error::Overlap);
}

#[test]
fn cut_is_stable_bar_observation_not_pci_revision() {
    let l=layout();let mut reads=0;
    let witness=l.observe_chip_cut(|o|{assert_eq!(o,0xf0);reads+=1;Some(0x5212)}).unwrap();
    assert_eq!(reads,2);assert_eq!(witness.cut(),5);
    for bad in [0,0xffff_ffff,0xdead_beef] {
        assert_eq!(l.observe_chip_cut(|_|Some(bad)).unwrap_err(),Error::CutUnavailable);
    }
    assert_eq!(l.observe_chip_cut(|_|None).unwrap_err(),Error::CutUnavailable);
    let mut n=0;
    assert_eq!(l.observe_chip_cut(|_|{n+=1;Some(0x1000+n)}).unwrap_err(),Error::CutUnavailable);
    let b=synthetic(3000);let c=Catalogue::parse(&b).unwrap();
    let cut=l.observe_chip_cut(|_|Some(0x1123)).unwrap();
    assert_eq!(Adapter::new(&c,facts(2),l,cut,0).unwrap_err(),Error::CutUnavailable);
    let mut f=facts(1); f.device=0xb85b;
    assert_eq!(Adapter::new(&c,f,l,cut,0).unwrap_err(),Error::Identity);
    assert_eq!(Adapter::new(&c,facts(1),l,cut,idx(1,1)).unwrap_err(),Error::UnexpectedIndex);
    assert_eq!(Adapter::new(&c,facts(1),l,cut,u32::MAX).unwrap_err(),Error::InvalidIndex);
    let mut f=facts(1); f.security=Some(SecurityMode::EnabledByDevice);
    assert_eq!(Adapter::new(&c,f,l,cut,0).unwrap_err(),Error::Firmware(rtw89_fwdl::Error::SecureBootUnsupported));
    let mut f=facts(1); f.security=None;
    assert_eq!(Adapter::new(&c,f,l,cut,0).unwrap_err(),Error::Firmware(rtw89_fwdl::Error::SecurityUnknown));
    let mut f=facts(1); f.owned_bar2_and_transport=false;
    assert_eq!(Adapter::new(&c,f,l,cut,0).unwrap_err(),Error::Firmware(rtw89_fwdl::Error::TransportUnverified));
    let mut f=facts(1); f.source_verified=false;
    assert_eq!(Adapter::new(&c,f,l,cut,0).unwrap_err(),Error::Firmware(rtw89_fwdl::Error::FirmwareUnverified));
}

fn check_frame(p:&Prepared,payload:&[u8]) {
    assert_eq!(p.receipt.packet.length,payload.len());
    assert_eq!(p.frame_len,TXWD_BYTES+payload.len());
    let flags=(12u32<<16)|if matches!(p.receipt.packet.kind,PacketKind::Section{..}){1<<20}else{0};
    assert_eq!(w(&p.frame,0),flags);
    assert_eq!(w(&p.frame,4),0);
    assert_eq!(w(&p.frame,8),payload.len() as u32);
    assert_eq!(w(&p.frame,12),u32::from(u16::from_le_bytes([payload[22],payload[23]])>>4));
    assert_eq!(&p.frame[16..24],&[0;8]);
    assert_eq!(&p.frame[24..p.frame_len],payload);
    assert!(p.frame[p.frame_len..].iter().all(|&b|b==0));
    assert_eq!(u16::from_le_bytes(p.descriptor[..2].try_into().unwrap()) as usize,p.frame_len);
    assert_eq!(u16::from_le_bytes(p.descriptor[2..4].try_into().unwrap()),0x4000);
    assert_eq!(w(&p.descriptor,4),p.dma_address);
    assert_eq!(p.dma_address,layout().packets_dma[p.receipt.slot]);
}

fn expected_header(bytes:&[u8],base:usize)->Vec<u8> {
    let mut h=vec![0;8];set(&mut h,0,0x1200_000d);set(&mut h,4,(base+8)as u32);
    h.extend_from_slice(&bytes[..base]);
    h[36..38].copy_from_slice(&(CHUNK_BYTES as u16).to_le_bytes());h
}

fn consume(a:&mut Adapter<'_>,p:&Prepared,history:&mut Vec<usize>,ordinal:usize) {
    assert_eq!(a.ring_dma(),0x200000);
    assert_eq!(p.receipt.packet.ordinal as usize,ordinal);
    assert_eq!(p.receipt.descriptor_index as usize,ordinal%RING_ENTRIES);
    assert_eq!(p.receipt.next_host_index as usize,(ordinal+1)%RING_ENTRIES);
    assert!(!history.contains(&p.receipt.slot),"prefetched frame reused too early");
    assert_eq!(a.retained_slots(),history.len()+1);
    assert_eq!(a.prepare().unwrap_err(),Error::Pending);
    assert_eq!(a.observe_index(idx(p.receipt.next_host_index,p.receipt.next_host_index)),Err(Error::NotPublished));
    let mut bad=p.receipt;bad.slot=(bad.slot+1)%SLOTS;
    assert_eq!(a.confirm_publication(bad,0),Err(Error::WrongReceipt));
    a.confirm_publication(p.receipt,idx(p.receipt.next_host_index,p.receipt.descriptor_index)).unwrap();
    assert_eq!(a.retained_slots(),history.len()+1);
    assert_eq!(a.prepare().unwrap_err(),Error::Pending);
    a.observe_index(idx(p.receipt.next_host_index,p.receipt.next_host_index)).unwrap();
    if history.len()==QUARANTINE {history.remove(0);}
    history.push(p.receipt.slot);
    assert_eq!(a.retained_slots(),history.len());
    assert!(!a.can_release_arena());
    assert_eq!(a.observe_index(idx(p.receipt.next_host_index,p.receipt.next_host_index)),Err(Error::NoPending));
}

fn exhaust(c:&Catalogue<'_>,cut:u8)->usize {
    let selected=c.select_normal(Some(cut)).unwrap();
    let image=Image::inspect(selected).unwrap();
    // Exercise the existing V0 inspection API as canonical dependency.
    assert_eq!(image.version,[0,29,29,8]);
    assert_ne!(image.commit,0); assert_eq!(image.idmem_share_mode,0);
    let (base,dyn_bytes,payload,nominal_chunks,_mssc)=image.summary();
    let mut a=new_adapter(c,cut);
    assert_eq!(a.prepare().unwrap_err(),Error::Firmware(rtw89_fwdl::Error::WrongPhase));
    a.observe_control(2).unwrap();
    let mut history=Vec::new();
    let h=a.prepare().unwrap();
    check_frame(&h,&expected_header(selected.bytes,base));
    consume(&mut a,&h,&mut history,0);
    assert_eq!(a.phase(),Phase::AwaitFwdlPath);
    a.observe_control(0x24).unwrap();
    let mut n=1;let mut pos=base+dyn_bytes;let mut total=0;
    for i in 0..image.count() {
        let s=image.section(i).unwrap();
        assert_eq!(s.image_offset,pos);assert!(s.kind==1||s.kind==2||s.kind==9);
        assert!(s.download_addr<0x2000_0000);assert!(!s.checksum && !s.redownload);
        assert_eq!(s.declared_bytes,s.data.len());pos+=s.data.len();total+=s.data.len();
        for (off,payload) in s.data.chunks(CHUNK_BYTES).enumerate() {
            let p=a.prepare().unwrap();
            assert_eq!(p.receipt.packet.kind,PacketKind::Section{index:i,offset:off*CHUNK_BYTES});
            check_frame(&p,payload);
            consume(&mut a,&p,&mut history,n);
            n+=1;
        }
    }
    assert_eq!(total,payload);assert_eq!(pos,selected.bytes.len());
    assert_eq!(n,nominal_chunks+1);
    assert_eq!(a.phase(),Phase::AwaitFirmwareInit);
    assert_eq!(a.retained_slots(),QUARANTINE);
    assert!(!a.can_release_arena());
    // No fabricated firmware INIT, no inferred arena retirement.
    n
}

#[test]
fn exact_descriptor_encoding_ring_wrap_and_eight_buffer_quarantine() {
    let b=synthetic(CHUNK_BYTES*260+28);
    let c=Catalogue::parse(&b).unwrap();
    assert_eq!(c.version(),[0,29,29,8]);assert_eq!(c.count(),1);
    assert_eq!(exhaust(&c,1),263);
}

#[test]
fn actual_hardware_index_progress_cannot_release_on_invalid_or_uncertain_observation() {
    let b=synthetic(3000);let c=Catalogue::parse(&b).unwrap();
    for (raw,error) in [
        (u32::MAX,Error::InvalidIndex),(0xdead_beef,Error::InvalidIndex),
        (idx(256,0),Error::InvalidIndex),(idx(1,256),Error::InvalidIndex),
        (idx(0,0),Error::UnexpectedIndex),(idx(1,2),Error::UnexpectedIndex),
    ] {
        let mut a=new_adapter(&c,1);a.observe_control(2).unwrap();
        let p=a.prepare().unwrap();
        assert_eq!(a.confirm_publication(p.receipt,raw),Err(error));
        assert_eq!(a.retained_slots(),1);assert!(!a.can_release_arena());
        assert_eq!(a.prepare().unwrap_err(),Error::Faulted);
        assert_eq!(a.observe_index(idx(1,1)),Err(Error::Faulted));
        a.abort();assert_eq!(a.retained_slots(),1);
    }
}

#[test]
fn short_unqualified_packet_fails_closed_before_dma_reservation() {
    let b=synthetic(2021);let c=Catalogue::parse(&b).unwrap();
    let mut a=new_adapter(&c,1);a.observe_control(2).unwrap();
    let h=a.prepare().unwrap();
    a.confirm_publication(h.receipt,idx(1,1)).unwrap();a.observe_control(0x24).unwrap();
    let p=a.prepare().unwrap();a.confirm_publication(p.receipt,idx(2,2)).unwrap();
    assert_eq!(a.prepare().unwrap_err(),Error::PacketLength);
    assert_eq!(a.retained_slots(),2);assert!(!a.can_release_arena());
}

#[test]
fn only_same_epoch_verified_stop_can_release_quarantine_and_pending() {
    let s=stopped();
    assert_eq!(Quiescence::validate(0,true,s,s).unwrap_err(),Error::StopUnproven);
    assert_eq!(Quiescence::validate(456,false,s,s).unwrap_err(),Error::StopUnproven);
    let mut b=s;b.command|=4;
    assert_eq!(Quiescence::validate(456,true,b,b).unwrap_err(),Error::StopUnproven);
    let mut b=s;b.init_cfg1|=1<<11;
    assert_eq!(Quiescence::validate(456,true,b,b).unwrap_err(),Error::StopUnproven);
    let mut b=s;b.dma_busy1|=1<<18;
    assert_eq!(Quiescence::validate(456,true,b,b).unwrap_err(),Error::StopUnproven);
    let mut b=s;b.dma_stop1=0;
    assert_eq!(Quiescence::validate(456,true,b,b).unwrap_err(),Error::StopUnproven);
    let mut b=s;b.dma_busy1=0xdead_beef;
    assert_eq!(Quiescence::validate(456,true,b,b).unwrap_err(),Error::StopUnproven);
    let mut b=s;b.init_cfg1^=0x10;
    assert_eq!(Quiescence::validate(456,true,s,b).unwrap_err(),Error::StopUnproven);
    let b=synthetic(CHUNK_BYTES*20+28);let c=Catalogue::parse(&b).unwrap();
    let mut a=new_adapter(&c,1);a.observe_control(2).unwrap();
    let p=a.prepare().unwrap();a.confirm_publication(p.receipt,idx(1,1)).unwrap();
    a.observe_control(0x24).unwrap();
    for n in 2..=10 {
        let p=a.prepare().unwrap();a.confirm_publication(p.receipt,idx(n,n)).unwrap();
    }
    assert_eq!(a.retained_slots(),8);
    let p=a.prepare().unwrap();a.confirm_publication(p.receipt,idx(11,10)).unwrap();
    assert_eq!(a.retained_slots(),9);
    a.abort();assert_eq!(a.retained_slots(),9);
    let wrong=Quiescence::validate(999,true,s,s).unwrap();
    assert_eq!(a.retire_after_stop(wrong),Err(Error::StopUnproven));
    assert_eq!(a.retained_slots(),9);assert!(!a.can_release_arena());
    let proof=Quiescence::validate(456,true,s,s).unwrap();
    a.retire_after_stop(proof).unwrap();
    assert_eq!(a.retained_slots(),0);assert!(a.can_release_arena());
    assert_eq!(a.prepare().unwrap_err(),Error::Faulted);
}

#[test]
#[ignore="exact authenticated official source is checked by canonical host runner"]
fn exact_ce_images_build_all_ax_fwcmd_descriptors_without_reclaiming_last8() {
    let path=std::env::var_os("DUNIT_TEST_RTW89_FIRMWARE_FILE").expect("verified pin");
    let b=std::fs::read(path).unwrap();assert_eq!(b.len(),1_244_784);
    let c=Catalogue::parse(&b).unwrap();assert_eq!(c.count(),5);
    for cut in [1,2] {
        let p=exhaust(&c,cut);assert_eq!(p,164);
        println!("CE{cut}: 164 exact AX FWCMD CPU frames and descriptors; last 8 DMA buffer reservations retained; submitted=false");
    }
}

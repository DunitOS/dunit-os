#[path = "../kernel/src/drivers/wifi/rtw89_firmware.rs"]
mod rtw89_firmware;
#[path = "../kernel/src/drivers/wifi/rtw89_fwdl.rs"]
mod rtw89_fwdl;

use rtw89_firmware::{Catalogue, Entry, NORMAL, NORMAL_CE};
use rtw89_fwdl::{Error, Image, Packet, PacketKind, Phase, SecurityMode, Stager, TransportFacts, CHUNK_BYTES};

fn set_word(b: &mut [u8], at: usize, v: u32) {
    b[at..at+4].copy_from_slice(&v.to_le_bytes());
}
fn word(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at+4].try_into().unwrap())
}

fn entry(bytes: &[u8]) -> Entry<'_> {
    Entry { cut: 1, kind: NORMAL_CE, mp: 0, offset: 0, bytes }
}

// Synthetic secure-section container; this is only an immutable host
// geometry/ownership fixture, never authentic device firmware.
fn fixture(dynamic: bool, checksum: bool, mssc: u32) -> Vec<u8> {
    let count = 2;
    let base = 32 + count*16;
    let full = base + if dynamic { 16 } else { 0 };
    let code_len = 2021usize + if checksum { 8 } else { 0 };
    let mut b = vec![0u8; full + code_len + 24 + 512*mssc as usize];
    set_word(&mut b, 4, u32::from_le_bytes([0,29,29,8]));
    set_word(&mut b, 8, 0x12345678);
    set_word(&mut b, 12, (full as u32) << 16);
    set_word(&mut b, 24, (count as u32) << 8);
    set_word(&mut b, 28, 1 | if dynamic {1<<16} else {0});
    set_word(&mut b, 32, 0xb8001234);
    set_word(&mut b, 36, 0x02000000 | 2021 | if checksum {1<<28} else {0} | 1<<29);
    set_word(&mut b, 48, 0xb8005678);
    set_word(&mut b, 52, 0x09000000 | 24);
    set_word(&mut b, 56, mssc);
    if dynamic {
        set_word(&mut b, base, 16);
        set_word(&mut b, base+4, 1);
        b[base+8..full].fill(0xdd);
    }
    b[full..full+code_len].fill(0x11);
    if checksum {
        b[full+2021..full+code_len].fill(0x22);
    }
    b[full+code_len..full+code_len+24].fill(0x33);
    b[full+code_len+24..].fill(0x44);
    b
}

fn wrap(suit: &[u8], kind: u8, cut: u8) -> Vec<u8> {
    let mut b = vec![0u8;32];
    b[0]=255; b[1]=1; b[4..8].copy_from_slice(&[0,29,29,8]);
    b[16]=cut; b[17]=kind;
    set_word(&mut b, 20, 32);
    set_word(&mut b, 24, suit.len() as u32);
    b.extend_from_slice(suit);
    b
}

fn evidence() -> TransportFacts {
    // All these observations are emulated only inside this host test.
    // No actual hardware owner has supplied this evidence.
    TransportFacts {
        vendor: 0x10ec, device: 0xb852, class: 0x0280, header_type: 0,
        observed_cut: Some(1), owned_bar2_and_transport: true, source_verified: true,
        security: Some(SecurityMode::NotEnabledByDevice), epoch: 123, h2c_sequence: 0x12,
    }
}

fn expect_error(b: &[u8], expected: Error) {
    assert_eq!(Image::inspect(entry(b)).unwrap_err(), expected);
}

#[test]
fn section_geometry_checks_checksum_dynamic_and_signature_pool_distinctions() {
    let b=fixture(true,true,1);
    let im=Image::inspect(entry(&b)).unwrap();
    assert_eq!(im.summary(),(64,16,2029+24,3,1));
    assert_eq!(im.count(),2);
    assert_eq!(im.version,[0,29,29,8]);
    assert_eq!(im.commit,0x12345678);
    assert_eq!(im.idmem_share_mode,0);
    let code=im.section(0).unwrap();
    assert_eq!((code.kind,code.download_addr,code.image_offset,code.declared_bytes),(2,0x18001234,80,2021));
    assert!(code.checksum && code.redownload);
    assert_eq!(&code.data[2021..],&[0x22;8]);
    let sec=im.section(1).unwrap();
    assert_eq!((sec.kind,sec.download_addr,sec.declared_bytes,sec.data,sec.mssc_count),
        (9,0x18005678,24,&[0x33u8;24][..],1));
    assert_eq!(b.len()-(sec.image_offset+sec.data.len()),512);
    assert!(im.section(2).is_none());
    let plain=fixture(false,false,0);
    assert_eq!(Image::inspect(entry(&plain)).unwrap().summary(),(64,0,2021+24,3,0));
}

#[test]
fn rejects_bad_header_and_malformed_images() {
    let good=fixture(true,false,0);
    for n in 0..32 { expect_error(&good[..n],Error::HeaderTruncated); }
    for n in 32..64 { expect_error(&good[..n],Error::SectionTableTruncated); }
    let mut b=good.clone(); b[15]=1; expect_error(&b,Error::HeaderVersion);
    let mut b=good.clone(); b[25]=0; expect_error(&b,Error::SectionCount);
    let mut b=good.clone(); b[25]=11; expect_error(&b,Error::SectionCount);
    let mut b=good.clone(); b[14]=63; expect_error(&b,Error::DynamicLength);
    let mut b=good.clone(); b[14]=64; expect_error(&b,Error::DynamicLength);
    let mut b=good.clone(); set_word(&mut b,64,15); expect_error(&b,Error::DynamicLength);
    let mut b=good.clone(); b[39]=0x27; expect_error(&b,Error::UnsupportedSection);
    let mut b=good.clone(); set_word(&mut b,36,0x02000000); expect_error(&b,Error::EmptySection);
    let mut b=good.clone(); set_word(&mut b,36,0x02ffffff); expect_error(&b,Error::SectionExtent);
    let mut b=good.clone(); set_word(&mut b,36,word(&good,36)|(1<<28)); expect_error(&b,Error::SectionExtent);
    expect_error(&good[..good.len()-1],Error::SectionExtent);
    let mut b=good.clone(); set_word(&mut b,56,255); expect_error(&b,Error::FormattedMsscUnsupported);
    let mut b=good.clone(); set_word(&mut b,56,u32::MAX-1); expect_error(&b,Error::SectionExtent);
    let mut b=good.clone(); set_word(&mut b,52,0x01000018); expect_error(&b,Error::MissingOrDuplicateSecuritySection);
    let mut b=good.clone(); set_word(&mut b,36,0x09000000|2021); expect_error(&b,Error::MissingOrDuplicateSecuritySection);
    let mut b=good.clone(); b.push(0); expect_error(&b,Error::TrailingBytes);
    let mut e=entry(&good); e.mp=1; assert_eq!(Image::inspect(e).unwrap_err(),Error::ImageType);
    let mut e=entry(&good); e.kind=3; assert_eq!(Image::inspect(e).unwrap_err(),Error::ImageType);
}

#[test]
fn admission_never_infers_hardware_security_or_cut() {
    let b=wrap(&fixture(false,false,0),NORMAL,1);
    let c=Catalogue::parse(&b).unwrap();
    assert_eq!(c.version(),[0,29,29,8]);
    assert_eq!(c.count(),1);
    let mut e=evidence();
    e.vendor=0x8086; assert_eq!(Stager::admit(&c,e).unwrap_err(),Error::WrongDevice);
    let mut e=evidence(); e.device=0xc852; assert_eq!(Stager::admit(&c,e).unwrap_err(),Error::WrongDevice);
    let mut e=evidence(); e.class=0x0200; assert_eq!(Stager::admit(&c,e).unwrap_err(),Error::WrongDevice);
    let mut e=evidence(); e.header_type=1; assert_eq!(Stager::admit(&c,e).unwrap_err(),Error::WrongDevice);
    let mut e=evidence(); e.owned_bar2_and_transport=false; assert_eq!(Stager::admit(&c,e).unwrap_err(),Error::TransportUnverified);
    let mut e=evidence(); e.source_verified=false; assert_eq!(Stager::admit(&c,e).unwrap_err(),Error::FirmwareUnverified);
    let mut e=evidence(); e.observed_cut=None; assert_eq!(Stager::admit(&c,e).unwrap_err(),Error::CutUnknown);
    let mut e=evidence(); e.observed_cut=Some(16); assert_eq!(Stager::admit(&c,e).unwrap_err(),Error::CutUnknown);
    let mut e=evidence(); e.security=None; assert_eq!(Stager::admit(&c,e).unwrap_err(),Error::SecurityUnknown);
    let mut e=evidence(); e.security=Some(SecurityMode::EnabledByDevice);
    assert_eq!(Stager::admit(&c,e).unwrap_err(),Error::SecureBootUnsupported);
    let mut e=evidence(); e.epoch=0; assert_eq!(Stager::admit(&c,e).unwrap_err(),Error::InvalidEpoch);
    let mut e=evidence(); e.observed_cut=Some(0); assert_eq!(Stager::admit(&c,e).unwrap_err(),Error::NoMatchingImage);
    let mut e=evidence(); e.device=0xb85b; e.header_type=0x80;
    assert_eq!(Stager::admit(&c,e).unwrap().phase(),Phase::AwaitH2cPath);
}

fn stage_header(s: &mut Stager<'_>, image: &[u8]) -> Packet {
    let mut out=[0xee;CHUNK_BYTES];
    assert_eq!(s.stage(&mut out),Err(Error::WrongPhase));
    s.observe_control(0).unwrap();
    assert_eq!(s.phase(),Phase::AwaitH2cPath);
    s.observe_control(0x02).unwrap();
    assert_eq!(s.phase(),Phase::Header);
    let mut too_short=[0xee;8];
    assert_eq!(s.stage(&mut too_short),Err(Error::BufferTooSmall));
    assert_eq!(too_short,[0xee;8]);
    assert!(!s.has_outstanding());
    let base=32+16*image[25] as usize;
    let h=s.stage(&mut out).unwrap();
    assert_eq!(h.kind,PacketKind::Header);
    assert_eq!(h.length,8+base);
    assert_eq!(word(&out,0),0x1200000d);
    assert_eq!(word(&out,4),h.length as u32);
    let mut expected=image[..base].to_vec();
    expected[28..30].copy_from_slice(&(CHUNK_BYTES as u16).to_le_bytes());
    assert_eq!(&out[8..h.length],expected.as_slice());
    assert!(out[h.length..].iter().all(|&b|b==0xee));
    h
}

#[test]
fn exact_stage_order_requires_matching_retirement_and_separate_path_gates() {
    let im=fixture(true,true,1);
    let b=wrap(&im,NORMAL_CE,1);
    let c=Catalogue::parse(&b).unwrap();
    let mut s=Stager::admit(&c,evidence()).unwrap();
    let h=stage_header(&mut s,&im);
    let mut out=[0x99;CHUNK_BYTES];
    assert_eq!(s.stage(&mut out),Err(Error::PacketOutstanding));
    assert!(out.iter().all(|&x|x==0x99));
    assert_eq!(s.retire(Packet{epoch:h.epoch+1,..h},true),Err(Error::WrongCompletion));
    assert!(s.has_outstanding());
    assert_eq!(s.observe_control(0xe4),Err(Error::WrongPhase));
    s.retire(h,true).unwrap();
    assert_eq!(s.phase(),Phase::AwaitFwdlPath);
    s.observe_control(0x02).unwrap();
    assert_eq!(s.stage(&mut out),Err(Error::WrongPhase));
    s.observe_control(0x24).unwrap();
    let p0=s.stage(&mut out).unwrap();
    assert_eq!((p0.ordinal,p0.kind,p0.length),(1,PacketKind::Section{index:0,offset:0},2020));
    assert_eq!(&out[..],&[0x11;2020]);
    s.retire(p0,true).unwrap();
    let p1=s.stage(&mut out).unwrap();
    assert_eq!((p1.ordinal,p1.kind,p1.length),(2,PacketKind::Section{index:0,offset:2020},9));
    assert_eq!(&out[..9],&[0x11,0x22,0x22,0x22,0x22,0x22,0x22,0x22,0x22]);
    assert_eq!(s.retire(p0,true),Err(Error::WrongCompletion));
    s.retire(p1,true).unwrap();
    let p2=s.stage(&mut out).unwrap();
    assert_eq!((p2.ordinal,p2.kind,p2.length),(3,PacketKind::Section{index:1,offset:0},24));
    assert_eq!(&out[..24],&[0x33;24]);
    s.retire(p2,true).unwrap();
    assert_eq!(s.phase(),Phase::AwaitFirmwareInit);
    assert!(!s.has_outstanding());
    s.observe_control(0xc0).unwrap(); // FWDL done differs from INIT done.
    assert_eq!(s.phase(),Phase::AwaitFirmwareInit);
    s.observe_control(0xe0).unwrap();
    assert_eq!(s.phase(),Phase::FirmwareInitObserved);
    assert_eq!(s.stage(&mut out),Err(Error::WrongPhase));
}

#[test]
fn abort_retains_pending_buffer_obligation_until_retired() {
    let im=fixture(false,false,0);
    let b=wrap(&im,NORMAL_CE,1);
    let c=Catalogue::parse(&b).unwrap();
    let mut s=Stager::admit(&c,evidence()).unwrap();
    let h=stage_header(&mut s,&im);
    s.abort();
    assert_eq!(s.phase(),Phase::Fault);
    assert!(s.has_outstanding());
    let mut out=[0x77;CHUNK_BYTES];
    assert_eq!(s.stage(&mut out),Err(Error::PacketOutstanding));
    assert_eq!(s.retire(Packet{ordinal:123,..h},false),Err(Error::WrongCompletion));
    assert!(s.has_outstanding());
    assert_eq!(s.retire(h,false),Err(Error::TransportFailed));
    assert!(!s.has_outstanding());
    assert_eq!(s.stage(&mut out),Err(Error::WrongPhase));
    let mut s=Stager::admit(&c,evidence()).unwrap();
    let h=stage_header(&mut s,&im);
    assert_eq!(s.retire(h,false),Err(Error::TransportFailed));
    assert_eq!(s.phase(),Phase::Fault);
}

#[test]
fn status_errors_and_stale_init_never_signal_success() {
    let im=fixture(false,false,0);
    let b=wrap(&im,NORMAL_CE,1);
    let c=Catalogue::parse(&b).unwrap();
    for (status,error) in [
        (0xff,Error::InvalidControl),(0xe2,Error::InvalidControl),
        (0x42,Error::FirmwareChecksum),(0x62,Error::FirmwareSecurity),
        (0x82,Error::FirmwareCut),(0xa2,Error::FirmwareReserved),
    ] {
        let mut s=Stager::admit(&c,evidence()).unwrap();
        assert_eq!(s.observe_control(status),Err(error));
        assert_eq!(s.phase(),Phase::Fault);
        assert!(s.observe_control(0xe0).is_err());
    }
}

#[test]
fn deterministic_mutations_never_expose_unchecked_section_extents() {
    let original=fixture(true,true,1);
    for at in 0..80 {
        for replacement in 0u8..=255 {
            let mut mutated=original.clone();
            mutated[at]=replacement;
            if let Ok(im)=Image::inspect(entry(&mutated)) {
                let (base,dynamic,payload,chunks,_)=im.summary();
                assert!(base+dynamic<=mutated.len());
                let mut expected_payload=0;
                let mut expected_chunks=0;
                let mut end=base+dynamic;
                for i in 0..im.count() {
                    let sec=im.section(i).unwrap();
                    assert_eq!(sec.image_offset,end);
                    assert_eq!(sec.data,&mutated[sec.image_offset..sec.image_offset+sec.data.len()]);
                    end=sec.image_offset+sec.data.len()+512*sec.mssc_count as usize;
                    expected_payload+=sec.data.len();
                    expected_chunks+=sec.data.len().div_ceil(CHUNK_BYTES);
                }
                assert_eq!(end,mutated.len());
                assert_eq!((payload,chunks),(expected_payload,expected_chunks));
            }
        }
    }
}

#[test]
#[ignore = "requires exact upstream fixture verified by test_wifi_rtw89_fwdl.py"]
fn pinned_ce_images_have_exact_geometry_and_ordered_packet_bytes() {
    let path=std::env::var_os("DUNIT_TEST_RTW89_FIRMWARE_FILE").expect("verified fixture");
    let b=std::fs::read(path).unwrap();
    assert_eq!(b.len(),1_244_784);
    let c=Catalogue::parse(&b).unwrap();
    assert_eq!(c.version(),[0,29,29,8]); assert_eq!(c.count(),5);
    for (cut,lengths,third_addr) in [
        (1,[309976,13392,2048],0x18e11928),
        (2,[309960,13328,2048],0x18e11920)
    ] {
        let en=c.select_normal(Some(cut)).unwrap();
        assert_eq!((en.cut,en.kind),(cut,NORMAL_CE));
        let im=Image::inspect(en).unwrap();
        let data_len:usize=lengths.iter().sum();
        assert_eq!(im.summary(),(80,64,data_len,163,0));
        assert_eq!((im.version,im.commit,im.idmem_share_mode),([0,29,29,8],0x39dbf50f,0));
        let mut expected_offset=144;
        for (index,(kind,addr)) in [(2,0x18970000),(1,0x18e12400),(9,third_addr)].into_iter().enumerate() {
            let sec=im.section(index).unwrap();
            assert_eq!((sec.kind,sec.download_addr,sec.image_offset,sec.declared_bytes,sec.data.len(),sec.mssc_count),
                (kind,addr,expected_offset,lengths[index],lengths[index],0));
            assert!(!sec.checksum && !sec.redownload);
            expected_offset+=lengths[index];
        }
        assert_eq!(expected_offset,en.bytes.len());

        // Test the same admission refusal on real data. Successful staging
        // below uses emulated transport facts solely to prove CPU byte order.
        let mut facts=evidence(); facts.observed_cut=Some(cut); facts.security=None;
        assert_eq!(Stager::admit(&c,facts).unwrap_err(),Error::SecurityUnknown);
        facts.security=Some(SecurityMode::EnabledByDevice);
        assert_eq!(Stager::admit(&c,facts).unwrap_err(),Error::SecureBootUnsupported);
        facts.security=Some(SecurityMode::NotEnabledByDevice);
        let mut s=Stager::admit(&c,facts).unwrap();
        let h=stage_header(&mut s,en.bytes);
        s.retire(h,true).unwrap();
        s.observe_control(0x24).unwrap();
        let mut ordinal=1;
        let mut out=[0u8;CHUNK_BYTES];
        for i in 0..im.count() {
            let sec=im.section(i).unwrap();
            for (chunk,expected) in sec.data.chunks(CHUNK_BYTES).enumerate() {
                let packet=s.stage(&mut out).unwrap();
                assert_eq!((packet.ordinal,packet.kind,packet.length),
                    (ordinal,PacketKind::Section{index:i,offset:chunk*CHUNK_BYTES},expected.len()));
                assert_eq!(&out[..packet.length],expected);
                s.retire(packet,true).unwrap();
                ordinal+=1;
            }
        }
        assert_eq!(ordinal,164);
        assert_eq!(s.phase(),Phase::AwaitFirmwareInit);
        assert!(!s.has_outstanding());
        // Deliberately do not inject a fake INIT event in the real-blob test.
        println!("CE{cut}: 80-byte static header, 64-byte dynamic metadata, {data_len} raw payload bytes / 163 chunks; no hardware submission");
    }
}

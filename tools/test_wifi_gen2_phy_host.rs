//! Host-only test for the bounded Gen2 PHY/RLC serialization candidate.
//! No command queue submission, PCI access, device mappings or RF activation.

#![allow(dead_code)]

#[path = "../kernel/src/drivers/wifi/gen2_command.rs"]
mod command;
#[path = "../kernel/src/drivers/wifi/gen2_context.rs"]
mod context;
#[path = "../kernel/src/drivers/wifi/firmware.rs"]
mod firmware;
#[path = "../kernel/src/drivers/wifi/gen2_nvm.rs"]
mod nvm;
#[path = "../kernel/src/drivers/wifi/gen2_phy.rs"]
mod phy;
#[path = "../kernel/src/drivers/wifi/gen2_radio.rs"]
mod radio;
#[path = "../kernel/src/drivers/wifi/gen2_scan.rs"]
mod scan;

use firmware::{gen2_sections, PhyLayoutWitness};
use phy::{ContextKey, Error, RxChains, SurveyPlan};
use std::path::PathBuf;

const KEY: ContextKey = ContextKey { id: 2, color: 0xa5 };
const ONE: RxChains = RxChains { idle: 1, active: 1 };
const ONE_TWO: RxChains = RxChains { idle: 1, active: 2 };

fn word(data: &mut [u8], offset: usize, n: u32) {
    data[offset..offset+4].copy_from_slice(&n.to_le_bytes());
}

fn tlv(fw: &mut Vec<u8>, kind: u32, payload: &[u8]) {
    fw.extend_from_slice(&kind.to_le_bytes());
    fw.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    fw.extend_from_slice(payload);
    fw.resize(fw.len().next_multiple_of(4), 0);
}

fn section(fw: &mut Vec<u8>, offset: u32, payload: &[u8]) {
    let mut body = offset.to_le_bytes().to_vec();
    body.extend_from_slice(payload);
    tlv(fw, 19, &body);
}

fn indexed(fw: &mut Vec<u8>, kind: u32, ix: u32, bits: u32) {
    let mut body = [0; 8];
    word(&mut body, 0, ix);
    word(&mut body, 4, bits);
    tlv(fw, kind, &body);
}

// Synthetic TLV fixture, not device firmware. Real metadata is tested
// independently by pinned_firmware_images_match_and_serialize below.
fn layout_image(
    phy_ver: Option<u8>,
    rlc_ver: Option<u8>,
    uhb: bool,
    cdb: bool,
    sku: u32,
) -> Vec<u8> {
    let mut fw = vec![0; 88];
    word(&mut fw, 4, 0x0a4c_5749);
    word(&mut fw, 72, 77);
    word(&mut fw, 76, 1);
    tlv(&mut fw, 27, &2u32.to_le_bytes());
    tlv(&mut fw, 32, &4096u32.to_le_bytes());
    tlv(&mut fw, 36, &[77,0,0,0,1,0,0,0,0,0,0,0]);
    section(&mut fw, 0x0040_0000, &[6,0,0,0]);
    section(&mut fw, 0xffff_cccc, &[0;4]);
    section(&mut fw, 0x8040_0000, &[6,0,0,0]);
    section(&mut fw, 0xaaaa_bbbb, &[0;4]);
    section(&mut fw, 0, &[6,0,0,0]);
    section(&mut fw, 0x0100_0000, &[0;4096]);

    tlv(&mut fw, 23, &sku.to_le_bytes());
    tlv(&mut fw, 31, &67u32.to_le_bytes());
    indexed(&mut fw, 29, 0, 1<<9);
    indexed(&mut fw, 29, 1, 1 | (1<<16) | (1<<24) | (1<<26));
    indexed(&mut fw, 30, 0, (1<<1) | (1<<2));
    indexed(&mut fw, 30, 1,
        (1<<5) | (1<<18) | (u32::from(uhb)<<16) | (u32::from(cdb)<<8));
    indexed(&mut fw, 30, 2, (1<<3) | (1<<10) | (1<<11) | (1<<25));
    let mut versions = vec![
        1,0,99,6,
        0x98,1,1,0, 0x9b,1,6,0, 0x01,2,2,0, 0x04,4,1,0,
        0x77,1,6,0, 0xc8,1,1,5, 0x0c,1,5,0, 0xd2,1,4,0,
        0x0d,1,15,0, 0xc1,0,99,4,
    ];
    if let Some(v) = phy_ver { versions.extend_from_slice(&[0x08,1,v,0]); }
    if let Some(v) = rlc_ver { versions.extend_from_slice(&[0x08,5,v,0]); }
    tlv(&mut fw, 48, &versions);
    fw
}

fn good_image() -> Vec<u8> {
    layout_image(Some(4), Some(2), true, false, 0x0033_0018)
}

fn factory_payload() -> [u8;nvm::MAX_INFO_BYTES] {
    let mut bytes = [0; nvm::MAX_INFO_BYTES];
    word(&mut bytes, 8, 3);  // supports 2.4 and 5 GHz
    word(&mut bytes, 12, 3); // antennas A/B
    word(&mut bytes, 16, 3);
    word(&mut bytes, 20, 1); // LAR enabled
    word(&mut bytes, 24, 4);
    for slot in [0,5,14,16] {
        word(&mut bytes, 28+slot*4, 1);
    }
    bytes
}

fn factory() -> nvm::Info {
    nvm::parse_info(&factory_payload(), true, true).unwrap()
}

fn domain_from(nvm: &nvm::Info) -> scan::Domain {
    let mut mcc = [0;20+17*4];
    mcc[4..6].copy_from_slice(b"SU");
    word(&mut mcc, 16, 17);
    // 1 and 36 valid in both; 2 absent from NVM; 6 and 44 absent from MCC.
    for slot in [0,1,14] { word(&mut mcc, 20+slot*4, 1); }
    scan::parse_domain(nvm, &mcc).unwrap()
}

#[test]
fn command_ids_and_2ghz_golden_bytes() {
    assert_eq!(phy::PHY_CONTEXT, command::CommandId { opcode: 8, group: 0, version: 0 });
    assert_eq!(phy::RLC_CONFIG, command::CommandId { opcode: 8, group: 5, version: 2 });
    let bytes = good_image();
    let fw = gen2_sections(&bytes,77).unwrap();
    let factory = factory();
    let domain = domain_from(&factory);
    let plan = SurveyPlan::new(&fw,&factory,&domain,KEY,1,ONE_TWO).unwrap();
    // Independently transcribed from the packed v6.15 layouts:
    // id_color=0xa502; action=ADD; 32-bit ch=1; band=1; 20 MHz,
    // center offset=0; LMAC=0; v4 reserved rxchain, DSP and pad=0.
    // RLC: phy_id=2, valid_mask=3, idle=1, active=2 -> 0x2406.
    let (add,rlc) = plan.setup();
    assert_eq!(add, [
        2,0xa5,0,0, 1,0,0,0, 1,0,0,0, 1,0,0,0,
        0,0,0,0, 0,0,0,0, 0,0,0,0, 0,0,0,0,
    ]);
    assert_eq!(rlc, [
        2,0,0,0, 6,0x24,0,0, 0,0,0,0, 0,0,0,0,
        0,0,0,0, 0,0,0,0, 0,0,0,0, 0,0,0,0,
    ]);
    assert_eq!(plan.removal(), [
        2,0xa5,0,0, 3,0,0,0, 1,0,0,0, 1,0,0,0,
        0,0,0,0, 0,0,0,0, 0,0,0,0, 0,0,0,0,
    ]);
}

#[test]
fn five_ghz_stays_lmac_zero_and_masks_follow_nvm() {
    let bytes = good_image();
    let fw = gen2_sections(&bytes,77).unwrap();
    let mut data = factory_payload();
    word(&mut data,16,2); // Only antenna B survives the factory mask.
    let factory = nvm::parse_info(&data,true,true).unwrap();
    let domain = domain_from(&factory);
    let key = ContextKey{id:0,color:0xff};
    let plan = SurveyPlan::new(&fw,&factory,&domain,key,36,ONE).unwrap();
    let (add,rlc) = plan.setup();
    assert_eq!(add,[
        0,0xff,0,0, 1,0,0,0, 36,0,0,0, 0,0,0,0,
        0,0,0,0, 0,0,0,0, 0,0,0,0, 0,0,0,0,
    ]);
    assert_eq!(rlc,[
        0,0,0,0, 4,0x14,0,0, 0,0,0,0, 0,0,0,0,
        0,0,0,0, 0,0,0,0, 0,0,0,0, 0,0,0,0,
    ]);
    assert_eq!(SurveyPlan::new(&fw,&factory,&domain,key,36,ONE_TWO),
        Err(Error::InvalidRxChains));
}

#[test]
fn requires_exact_unique_layout_versions_and_capabilities() {
    let factory = factory();
    let domain = domain_from(&factory);
    let mut duplicate = good_image();
    tlv(&mut duplicate,48,&[8,1,4,0]); // Even an identical duplicate is ambiguous.
    let mut duplicate_rlc = good_image();
    tlv(&mut duplicate_rlc,48,&[8,5,2,0]);
    for bytes in [
        layout_image(None,Some(2),true,false,0x0033_0018),
        layout_image(Some(3),Some(2),true,false,0x0033_0018),
        layout_image(Some(4),None,true,false,0x0033_0018),
        layout_image(Some(4),Some(3),true,false,0x0033_0018),
        layout_image(Some(4),Some(99),true,false,0x0033_0018),
        layout_image(Some(4),Some(2),false,false,0x0033_0018),
        layout_image(Some(4),Some(2),true,true,0x0033_0018),
        duplicate, duplicate_rlc,
    ] {
        let fw = gen2_sections(&bytes,77).unwrap();
        assert_eq!(fw.phy_layout_witness(),None);
        assert_eq!(SurveyPlan::new(&fw,&factory,&domain,KEY,1,ONE),
            Err(Error::UnsupportedFirmware));
    }
}

#[test]
fn requires_both_domain_and_factory_channel_evidence() {
    let bytes=good_image();
    let fw=gen2_sections(&bytes,77).unwrap();
    let factory=factory();
    let domain=domain_from(&factory);
    assert_eq!(domain.channels(),[1,36]);
    for channel in [0,2,6,14,15,44,255] {
        assert_eq!(SurveyPlan::new(&fw,&factory,&domain,KEY,channel,ONE),
            Err(Error::InvalidSurveyChannel));
    }
    // A domain computed for a different factory must not authorize its old
    // channel once the current NVM's band/slot evidence excludes it.
    let mut data=factory_payload();
    word(&mut data,8,2);
    let new_factory=nvm::parse_info(&data,true,true).unwrap();
    assert_eq!(SurveyPlan::new(&fw,&new_factory,&domain,KEY,1,ONE),
        Err(Error::InvalidSurveyChannel));
    word(&mut data,8,3);
    word(&mut data,28,0);
    let new_factory=nvm::parse_info(&data,true,true).unwrap();
    assert_eq!(SurveyPlan::new(&fw,&new_factory,&domain,KEY,1,ONE),
        Err(Error::InvalidSurveyChannel));
}

#[test]
fn rejects_empty_or_unregulated_factory_context_id_and_masks() {
    let bytes=good_image();
    let fw=gen2_sections(&bytes,77).unwrap();
    let normal=factory();
    let domain=domain_from(&normal);
    for id in [3,0xfe,0xff] {
        assert_eq!(SurveyPlan::new(&fw,&normal,&domain,ContextKey{id,color:0},1,ONE),
            Err(Error::InvalidContext));
    }
    for (offset,value) in [(0,1),(20,0)] {
        let mut data=factory_payload();
        word(&mut data,offset,value);
        let factory=nvm::parse_info(&data,true,true).unwrap();
        assert_eq!(SurveyPlan::new(&fw,&factory,&domain,KEY,1,ONE),
            Err(Error::UnprovenNvm));
    }
    for offset in [12,16] {
        let mut data=factory_payload();
        word(&mut data,offset,4); // no intersection with firmware A/B
        let factory=nvm::parse_info(&data,true,true).unwrap();
        assert_eq!(SurveyPlan::new(&fw,&factory,&domain,KEY,1,ONE),
            Err(Error::InvalidAntennaMask));
    }
    let unknown_mask=layout_image(Some(4),Some(2),true,false,0x0088_0018);
    let unknown=gen2_sections(&unknown_mask,77).unwrap();
    let mut data=factory_payload();
    word(&mut data,12,8);
    word(&mut data,16,8);
    let invalid=nvm::parse_info(&data,true,true).unwrap();
    assert_eq!(SurveyPlan::new(&unknown,&invalid,&domain,KEY,1,ONE),
        Err(Error::InvalidAntennaMask));
}

#[test]
fn enforces_chain_counts_and_existing_zero_mask_fallback() {
    let bytes=good_image();
    let fw=gen2_sections(&bytes,77).unwrap();
    let mut data=factory_payload();
    word(&mut data,12,0);
    word(&mut data,16,0);
    let factory=nvm::parse_info(&data,true,true).unwrap();
    let domain=domain_from(&factory);
    for chains in [
        RxChains{idle:0,active:0}, RxChains{idle:0,active:1},
        RxChains{idle:2,active:1}, RxChains{idle:1,active:3},
        RxChains{idle:1,active:255},
    ] {
        assert_eq!(SurveyPlan::new(&fw,&factory,&domain,KEY,1,chains),
            Err(Error::InvalidRxChains));
    }
    let plan=SurveyPlan::new(&fw,&factory,&domain,KEY,1,ONE_TWO).unwrap();
    assert_eq!(&plan.setup().1[4..8], [6,0x24,0,0]);
}

// Run ONLY with the separately hash-validated pinned four official blobs.
// The standalone focused runner verifies SHA256, blob hash and size before
// launching this real-metadata host test; it is deliberately not automatic.
#[test]
#[ignore = "requires pinned, locally supplied Intel firmware containers"]
fn pinned_firmware_images_match_and_serialize() {
    let directory = PathBuf::from(std::env::var_os("DUNIT_TEST_PHY_FIRMWARE_DIR").unwrap());
    for name in [
        "iwlwifi-cc-a0-77.ucode",
        "iwlwifi-Qu-b0-hr-b0-77.ucode",
        "iwlwifi-Qu-c0-hr-b0-77.ucode",
        "iwlwifi-QuZ-a0-hr-b0-77.ucode",
    ] {
        let bytes=std::fs::read(directory.join(name)).unwrap();
        let image=gen2_sections(&bytes,77).unwrap();
        assert_eq!(image.phy_config(),0x0033_0018,"{name}");
        assert!(image.nvm_v4(),"{name}");
        assert!(image.lar_supported(),"{name}");
        assert!(image.supports_passive_scan(),"{name}");
        assert_eq!(image.phy_layout_witness(),Some(PhyLayoutWitness::V4WideSingleLmacRlc2),
            "{name}");
        let factory=factory();
        let domain=domain_from(&factory);
        let plan=SurveyPlan::new(&image,&factory,&domain,KEY,36,ONE_TWO).unwrap();
        assert_eq!(plan.setup().0,[2,0xa5,0,0,1,0,0,0,36,0,0,0,0,0,0,0,
            0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0],"{name}");
        assert_eq!(plan.setup().1,[2,0,0,0,6,0x24,0,0,0,0,0,0,0,0,0,0,
            0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0],"{name}");
        println!("{name}: actual metadata selector matched; PHY v4 and RLC v2 bodies verified");
    }
}

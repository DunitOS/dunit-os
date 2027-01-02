//! Host-only fixtures for exact API 77 TX metadata and descriptor ownership.
//! No device access or DMA publication. Firmware data only read as TLV metadata.

#![allow(dead_code)]

#[path = "../kernel/src/drivers/wifi/gen2_alive.rs"]
mod alive;
#[path = "../kernel/src/drivers/wifi/firmware.rs"]
mod firmware;
#[path = "../kernel/src/drivers/wifi/gen2_tx_complete.rs"]
mod tx_complete;

use alive::Packet;
use firmware::{gen2_sections,TxLayoutWitness};
use tx_complete::{Ledger,Error,Observation,Retired,TxOutcome};

const LAYOUT: Option<TxLayoutWitness> = Some(TxLayoutWitness::V7SingleFrameQueueV2);
const CMD_INDEX: u8 = 19;
const QID: u16 = 257;
const TX: [u8;4] = [0x1c,1,9,7];
const SCD: [u8;4] = [0x17,5,3,2];

fn tlv(fw: &mut Vec<u8>, kind: u32, payload: &[u8]) {
    fw.extend_from_slice(&kind.to_le_bytes());
    fw.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    fw.extend_from_slice(payload);
    fw.resize(fw.len().next_multiple_of(4),0);
}

fn section(fw: &mut Vec<u8>, offset: u32, bytes: &[u8]) {
    let mut body=offset.to_le_bytes().to_vec();
    body.extend_from_slice(bytes);
    tlv(fw,19,&body);
}

fn image(versions: &[[u8;4]], mld: bool) -> Vec<u8> {
    let mut fw=vec![0;88];
    fw[4..8].copy_from_slice(&0x0a4c_5749u32.to_le_bytes());
    fw[72..76].copy_from_slice(&77u32.to_le_bytes());
    fw[76..80].copy_from_slice(&1u32.to_le_bytes());
    tlv(&mut fw,27,&2u32.to_le_bytes());
    tlv(&mut fw,32,&4096u32.to_le_bytes());
    tlv(&mut fw,36,&[77,0,0,0,1,0,0,0,0,0,0,0]);
    section(&mut fw,0x0040_0000,&[6,0,0,0]);
    section(&mut fw,0xffff_cccc,&[0;4]);
    section(&mut fw,0x8040_0000,&[6,0,0,0]);
    section(&mut fw,0xaaaa_bbbb,&[0;4]);
    section(&mut fw,0,&[6,0,0,0]);
    section(&mut fw,0x0100_0000,&[0;4096]);
    tlv(&mut fw,23,&0x0033_0018u32.to_le_bytes());
    tlv(&mut fw,48,&[1,0,99,6]); // ALIVE v6
    for v in versions { tlv(&mut fw,48,v); }
    if mld { tlv(&mut fw,30,&[3,0,0,0,0,0x40,0,0]); }
    fw
}

fn alloc_header(len: usize) -> Packet {
    Packet{opcode:0x17,group:5,sequence:u16::from(CMD_INDEX),payload_len:len}
}

fn tx_header(len: usize) -> Packet {
    // Deliberately unrelated header sequence: actual Gen2 data queue ID
    // comes from the u16 field at offset 36, not a 5-bit header queue.
    Packet{opcode:0x1c,group:0,sequence:0x8004,payload_len:len}
}

fn alloc_body(queue:u16, start:u16) -> [u8;8] {
    [
        queue as u8,(queue>>8) as u8,0,0,
        start as u8,(start>>8) as u8,0,0,
    ]
}

fn tx_body(queue:u16, next:u32, status:u16) -> [u8;48] {
    let mut body=[0;48];
    body[0]=1;
    body[3]=3;
    body[28..30].copy_from_slice(&0xbeefu16.to_le_bytes()); // unrelated seq_ctl
    body[36..38].copy_from_slice(&queue.to_le_bytes());
    body[40..42].copy_from_slice(&status.to_le_bytes());
    body[42..44].copy_from_slice(&0x8fedu16.to_le_bytes()); // not SCD SSN
    body[44..48].copy_from_slice(&next.to_le_bytes());
    body
}

fn ledger(start:u8) -> Ledger {
    Ledger::from_allocation_reply(LAYOUT,CMD_INDEX,alloc_header(8),
        &alloc_body(QID,u16::from(start))).unwrap()
}

fn observe(q:&mut Ledger,body:&[u8]) -> Result<Observation,Error> {
    q.observe(tx_header(body.len()),body)
}

#[test]
fn exact_metadata_uses_long_group_tx_and_scd_response_versions() {
    // Group-0 metadata is not the version used for TX reply even though
    // TX packets arrive through the legacy group-0 receive dispatch.
    let bytes=image(&[TX,SCD,[0x1c,0,99,4]],true);
    let fw=gen2_sections(&bytes,77).unwrap();
    assert_eq!(fw.tx_layout_witness(),LAYOUT);
    assert!(fw.mld_api_advertised());
    let bytes=image(&[TX,SCD],false);
    let fw=gen2_sections(&bytes,77).unwrap();
    assert_eq!(fw.tx_layout_witness(),LAYOUT);
    assert!(!fw.mld_api_advertised());

    for rows in [
        vec![SCD],vec![TX],
        vec![[0x1c,0,9,7],SCD],
        vec![[0x1c,1,9,6],SCD],
        vec![[0x1c,1,8,7],SCD],
        vec![[0x1c,1,99,7],SCD],
        vec![TX,[0x17,5,3,99]],
        vec![TX,[0x17,5,2,2]],
        vec![TX,[0x17,1,3,2]],
        vec![TX,SCD,TX],
        vec![TX,SCD,[0x17,5,3,2]],
    ] {
        let bytes=image(&rows,false);
        let fw=gen2_sections(&bytes,77).unwrap();
        assert_eq!(fw.tx_layout_witness(),None,"{rows:?}");
        assert_eq!(Ledger::from_allocation_reply(fw.tx_layout_witness(),CMD_INDEX,
            alloc_header(8),&alloc_body(QID,0)).err(),Some(Error::UnsupportedFirmware));
    }
}

#[test]
fn allocation_reply_requires_exact_transaction_and_bounded_result() {
    // 8-byte layout fixture: LE queue=257, flags=0, write_pointer=221, reserved=0.
    let body=[1,1,0,0,221,0,0,0];
    let mut q=Ledger::from_allocation_reply(LAYOUT,CMD_INDEX,alloc_header(8),&body).unwrap();
    assert_eq!(q.reserve_for_publication(),Ok(221));
    assert_eq!(q.pinned_index(),Some(221));
    for header in [
        Packet{group:0,..alloc_header(8)},
        Packet{opcode:0x1c,..alloc_header(8)},
        Packet{group:0x45,..alloc_header(8)},
        Packet{sequence:u16::from(CMD_INDEX)+1,..alloc_header(8)},
        Packet{sequence:u16::from(CMD_INDEX)|0x8000,..alloc_header(8)},
    ] {
        assert_eq!(Ledger::from_allocation_reply(LAYOUT,CMD_INDEX,header,&body).err(),
            Some(Error::AllocationHeader));
    }
    for length in 0..8 {
        assert_eq!(Ledger::from_allocation_reply(LAYOUT,CMD_INDEX,alloc_header(length),
            &body[..length]).err(),Some(Error::AllocationLength(length)));
    }
    assert_eq!(Ledger::from_allocation_reply(LAYOUT,CMD_INDEX,alloc_header(7),&body).err(),
        Some(Error::AllocationLength(8)));
    for (queue,start,expected) in [
        (0,0,Error::InvalidQueue(0)),
        (512,0,Error::InvalidQueue(512)),
        (u16::MAX,0,Error::InvalidQueue(u16::MAX)),
        (1,256,Error::InvalidIndex(256)),
        (1,0xffff,Error::InvalidIndex(0xffff)),
    ] {
        assert_eq!(Ledger::from_allocation_reply(LAYOUT,CMD_INDEX,alloc_header(8),
            &alloc_body(queue,start)).err(),Some(expected));
    }
    let mut flags=body;
    flags[2]=1;
    assert_eq!(Ledger::from_allocation_reply(LAYOUT,CMD_INDEX,alloc_header(8),&flags).err(),
        Some(Error::AllocationFlags(1)));
    let mut reserved=body;
    reserved[6]=1;
    assert_eq!(Ledger::from_allocation_reply(LAYOUT,CMD_INDEX,alloc_header(8),&reserved).err(),
        Some(Error::AllocationReserved(1)));
}

#[test]
fn golden_nonaggregate_response_returns_only_matching_single_slot() {
    let mut q=ledger(221);
    assert_eq!(q.reserve_for_publication(),Ok(221));
    assert_eq!(q.reserve_for_publication(),Err(Error::Busy));
    // Independently transcribed 48-byte Linux v7 packed body; queue u16=257
    // at 36, TX status u16 at 40, SCD next index u32=222 at 44.
    let response=[
        1,0,0,3, 0x11,0,0,0, 0,0,0,0, 0,0,0,0,
        0,0,0,0, 0,0,0,0, 0,0,0,0, 0xef,0xbe,0,0,
        0,0,0,0, 1,1,0,0, 1,0,0xed,0x8f, 222,0,0,0,
    ];
    // Other packets and queue completions must not free this reservation.
    assert_eq!(q.observe(Packet{group:1,..tx_header(48)},&response),
        Ok(Observation::OtherPacket));
    assert_eq!(observe(&mut q,&tx_body(1,222,1)),Ok(Observation::OtherPacket));
    assert_eq!(q.pinned_index(),Some(221));
    assert_eq!(observe(&mut q,&response),Ok(Observation::Retired(Retired{
        index:221,outcome:TxOutcome::Success,retries:3})));
    assert_eq!(q.pinned_index(),None);
    assert_eq!(q.reserve_for_publication(),Ok(222));
    assert_eq!(observe(&mut q,&tx_body(QID,223,2)),Ok(Observation::Retired(Retired{
        index:222,outcome:TxOutcome::DirectDone,retries:3})));
}

#[test]
fn terminal_failed_tx_retires_but_is_not_success() {
    for status in 0x81u16..=0x92 {
        let mut q=ledger(5);
        q.reserve_for_publication().unwrap();
        // Upper bits are mode flags; the status is the low 8 bits.
        assert_eq!(observe(&mut q,&tx_body(QID,6,status|0x100)),
            Ok(Observation::Retired(Retired{
                index:5,outcome:TxOutcome::Failed(status as u8),retries:3})));
        assert_eq!(q.pinned_index(),None);
    }
}

#[test]
fn malformed_completion_never_releases_descriptor() {
    let good=tx_body(QID,6,1);
    let mut cases:Vec<(Vec<u8>,Error)>=Vec::new();
    for length in 0..48 { cases.push((good[..length].to_vec(),Error::CompletionLength(length))); }
    let mut trailing=good.to_vec();
    trailing.push(0);
    cases.push((trailing,Error::CompletionLength(49)));
    for count in [0,2,255] {
        let mut data=good;
        data[0]=count;
        cases.push((data.to_vec(),Error::FrameCount(count)));
    }
    for status in [0,0x40,0x41,0x44,0x80,0x93,0xff] {
        cases.push((tx_body(QID,6,status).to_vec(),Error::NonterminalStatus(status as u8)));
    }
    for next in [256,0x106,0x1006,u32::MAX] {
        cases.push((tx_body(QID,next,1).to_vec(),Error::InvalidIndex(next)));
    }
    for id in [0,512,0xffff] {
        cases.push((tx_body(id,6,1).to_vec(),Error::InvalidQueue(id)));
    }
    for (bytes,expected) in cases {
        let mut q=ledger(5);
        q.reserve_for_publication().unwrap();
        assert_eq!(observe(&mut q,&bytes),Err(expected));
        assert_eq!(q.pinned_index(),Some(5));
        assert_eq!(q.reserve_for_publication(),Err(Error::Poisoned));
        assert_eq!(observe(&mut q,&good),Err(Error::Poisoned));
        assert_eq!(q.pinned_index(),Some(5));
    }
    let mut q=ledger(5);
    q.reserve_for_publication().unwrap();
    assert_eq!(q.observe(tx_header(47),&good),Err(Error::CompletionLength(48)));
    assert_eq!(q.pinned_index(),Some(5));
}

#[test]
fn duplicate_stale_future_or_unexpected_replies_never_reclaim() {
    for next in [0,5,7,255] {
        let mut q=ledger(5);
        q.reserve_for_publication().unwrap();
        assert_eq!(observe(&mut q,&tx_body(QID,next,1)),
            Err(Error::UnexpectedSsn{expected:6,observed:next as u8}));
        assert_eq!(q.pinned_index(),Some(5));
    }
    // A prior successful completion cannot retire a different new slot.
    let mut q=ledger(5);
    q.reserve_for_publication().unwrap();
    let former=tx_body(QID,6,1);
    observe(&mut q,&former).unwrap();
    q.reserve_for_publication().unwrap();
    assert_eq!(observe(&mut q,&former),Err(Error::UnexpectedSsn{expected:7,observed:6}));
    assert_eq!(q.pinned_index(),Some(6));

    let mut q=ledger(5);
    q.reserve_for_publication().unwrap();
    observe(&mut q,&former).unwrap();
    assert_eq!(observe(&mut q,&former),Err(Error::NoPendingDescriptor));
    assert_eq!(q.reserve_for_publication(),Err(Error::Poisoned));
}

#[test]
fn timeout_and_one_epoch_wrap_are_conservative() {
    let mut q=ledger(255);
    assert_eq!(q.reserve_for_publication(),Ok(255));
    q.poison(); // external hardware timeout/failed publication
    assert_eq!(q.pinned_index(),Some(255));
    assert_eq!(observe(&mut q,&tx_body(QID,0,1)),Err(Error::Poisoned));
    assert_eq!(q.pinned_index(),Some(255));

    // Cover every logical starting pointer and full wrap; no repeated
    // completion index or descriptor reuse is allowed in one ledger.
    for start in 0..=u8::MAX {
        let mut q=ledger(start);
        for n in 0..256u16 {
            let slot=start.wrapping_add(n as u8);
            assert_eq!(q.reserve_for_publication(),Ok(slot));
            assert_eq!(observe(&mut q,&tx_body(QID,u32::from(slot.wrapping_add(1)),1)),
                Ok(Observation::Retired(Retired{index:slot,outcome:TxOutcome::Success,retries:3})));
        }
        assert_eq!(q.reserve_for_publication(),Err(Error::IndexSpaceExhausted));
        assert_eq!(q.pinned_index(),None);
    }
}

/// Independently inspect only documented TLV 48 version tuples in the four
/// genuine containers. No firmware executable sections are decoded.
fn declared_group3_context_commands(bytes:&[u8])->usize {
    let mut pos=88usize;
    let mut count=0;
    while pos<bytes.len() {
        let kind=u32::from_le_bytes(bytes[pos..pos+4].try_into().unwrap());
        let n=u32::from_le_bytes(bytes[pos+4..pos+8].try_into().unwrap()) as usize;
        let payload=&bytes[pos+8..pos+8+n];
        if kind==48 {
            for entry in payload.chunks_exact(4) {
                if entry[1]==3 && matches!(entry[0],8|9|10) { count+=1; }
            }
        }
        pos+=8+n.next_multiple_of(4);
    }
    assert_eq!(pos,bytes.len());
    count
}

// The separate runner enforces the upstream Git and SHA256 pins before this
// real-metadata test. No test here claims a hardware-captured TX response.
#[test]
#[ignore = "requires locally supplied pinned Intel firmware containers"]
fn exact_firmware_metadata_selects_tx_layout_but_not_station_abi() {
    let dir=std::path::PathBuf::from(std::env::var_os("DUNIT_TEST_TX_FIRMWARE_DIR").unwrap());
    for name in [
        "iwlwifi-cc-a0-77.ucode",
        "iwlwifi-Qu-b0-hr-b0-77.ucode",
        "iwlwifi-Qu-c0-hr-b0-77.ucode",
        "iwlwifi-QuZ-a0-hr-b0-77.ucode",
    ] {
        let bytes=std::fs::read(dir.join(name)).unwrap();
        let image=gen2_sections(&bytes,77).unwrap();
        assert_eq!(image.tx_layout_witness(),LAYOUT,"{name}");
        assert!(image.mld_api_advertised(),"{name}");
        assert_eq!(declared_group3_context_commands(&bytes),0,"{name}");
        assert!(image.supports_passive_scan(),"{name}");
        assert_eq!(image.phy_layout_witness(),Some(firmware::PhyLayoutWitness::V4WideSingleLmacRlc2));
        let mut q=Ledger::from_allocation_reply(image.tx_layout_witness(),CMD_INDEX,
            alloc_header(8),&alloc_body(QID,12)).unwrap();
        assert_eq!(q.reserve_for_publication(),Ok(12));
        assert_eq!(observe(&mut q,&tx_body(QID,13,1)),Ok(Observation::Retired(Retired{
            index:12,outcome:TxOutcome::Success,retries:3})));
        println!("{name}: TX command v9 / LONG reply v7; SCD v3 / reply v2; MLD bit set, group3 contexts lack version witnesses");
    }
}

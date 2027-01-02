//! Independent AX synthetic descriptor witnesses; no physical access.
#[path = "../kernel/src/drivers/wifi/rtw89_rx.rs"]
mod rx;
use rx::{available,buffer_descriptor,Command,Error,Event,PendingCommand,Rx,TxReport,BUFFER_BYTES};

fn put(b: &mut [u8], at: usize, n: u32) { b[at..at + 4].copy_from_slice(&n.to_le_bytes()); }
fn packet(kind: u8, long: bool, driver_words: usize, payload: &[u8]) -> Vec<u8> {
    let off = 4 + if long { 32 } else { 16 } + driver_words * 8;
    let mut b = vec![0; off + payload.len()];
    let written = b.len() as u32;
    put(&mut b, 0, (0x1234 << 16) | 0xc000 | written);
    put(&mut b, 4, ((long as u32) << 31) | ((driver_words as u32) << 28)
        | (u32::from(kind) << 24) | payload.len() as u32);
    put(&mut b, 8, (2 << 30) | (0x122 << 16));
    b[off..].copy_from_slice(payload);
    b
}

#[test]
fn exact_legacy_rx_descriptor_and_wrapped_indices() {
    assert_eq!(buffer_descriptor(0x1234_5000), Ok([0xea, 0x2c, 0, 0, 0, 0x50, 0x34, 0x12]));
    assert_eq!(BUFFER_BYTES, 11498);
    for address in [0, 0x200001, 0xffff_f000, 1 << 32, u64::MAX] {
        assert_eq!(buffer_descriptor(address), Err(Error::DmaAddress));
    }
    assert_eq!(available(0x0080_0080,128), Ok(0));
    assert_eq!(available(0x0001_00ff,255), Ok(2));
    assert_eq!(available(0x00ff_0000,0), Ok(255));
    for bad in [0xdead_beef, u32::MAX, 0x0100_0000, 0x1000_0000, 0x0007_1000, 0x0007_0001] {
        assert_eq!(available(bad,0), Err(Error::InvalidIndex));
    }
    assert_eq!(available(0,256),Err(Error::InvalidIndex));
}

#[test]
fn native_layout_short_and_long_padding_accounting() {
    let payload = [0x42; 48];
    for long in [false,true] {
        for units in 0..8 {
            let b = packet(0,long,units,&payload);
            let result = Rx::parse(&b).unwrap();
            assert_eq!(result.tag,0x1234);
            assert_eq!(result.kind,0);
            assert_eq!(result.long,long);
            assert_eq!(result.payload,&payload);
            assert_eq!(result.rate,0x122);
            assert_eq!(result.bandwidth,2);
            assert!(!result.hardware_decrypted && !result.software_decrypted);
            for truncated in 0..b.len() {
                assert!(Rx::parse(&b[..truncated]).is_err());
            }
        }
    }
}

#[test]
fn management_delivery_is_narrow_not_link_or_scan() {
    let mut mgmt = [0u8;36];
    mgmt[0] = 0x80; // Beacon, protocol/type zero.
    let b = packet(0,true,1,&mgmt);
    assert_eq!(Rx::parse(&b).unwrap().management(), Ok(&mgmt[..]));
    for invalid_fc in [0x08u16,0x0100,0x0200,0x0400,0x4000,1] {
        let mut m = mgmt;
        m[..2].copy_from_slice(&invalid_fc.to_le_bytes());
        let b = packet(0,true,0,&m);
        assert_eq!(Rx::parse(&b).unwrap().management(),Err(Error::WrongKind));
    }
    mgmt[22] = 1;
    let b = packet(0,true,0,&mgmt);
    assert_eq!(Rx::parse(&b).unwrap().management(),Err(Error::WrongKind));
    mgmt[22] = 0;
    assert_eq!(Rx::parse(&packet(0,false,0,&mgmt)).unwrap().management(),Err(Error::WrongKind));
    for (offset, mask) in [(16,2), (16,4), (16,1<<5), (16,1<<6), (20,2), (32,1<<21)] {
        let mut b = packet(0,true,0,&mgmt);
        put(&mut b,offset,mask);
        assert_eq!(Rx::parse(&b).unwrap().management(),Err(Error::WrongKind));
    }
}

#[test]
fn reject_malformed_buffer_extent_shift_kind_and_integrity() {
    let mut b=packet(10,false,0,&[0;12]);
    let initial=u32::from_le_bytes(b[0..4].try_into().unwrap());
    for bd in [0,0x4000 | 30,0x8000 | 30] {
        put(&mut b,0,bd);
        assert_eq!(Rx::parse(&b),Err(Error::MultiSegment));
    }
    for len in [0,3,4,19,20,31,33] {
        put(&mut b,0,0xc000 | len);
        assert_eq!(Rx::parse(&b),Err(Error::Extent));
    }
    put(&mut b,0,initial);
    let initial_desc=u32::from_le_bytes(b[4..8].try_into().unwrap());
    put(&mut b,4,initial_desc | 0x4000);
    assert_eq!(Rx::parse(&b),Err(Error::ShiftUnsupported));
    for kind in [1,2,3,4,5,6,8,9,11,12,13,14,15] {
        put(&mut b,4,(kind<<24) | 12);
        assert_eq!(Rx::parse(&b),Err(Error::PacketType));
    }
    put(&mut b,4,initial_desc);
    for flag in [1<<9,1<<10] {
        put(&mut b,16,flag);
        assert_eq!(Rx::parse(&b),Err(Error::Integrity));
    }
    assert_eq!(Rx::parse(&vec![0;BUFFER_BYTES+1]),Err(Error::Extent));
}

fn ack(done:bool, command: Command,status:u8)->Vec<u8> {
    let mut b=[0;12];
    put(&mut b,0,1|((done as u32)<<8));
    put(&mut b,4,12);
    let mut a=u32::from(command.category) | (u32::from(command.class)<<2)
        | (u32::from(command.function)<<8);
    if done { a|=u32::from(status)<<16 | u32::from(command.sequence)<<24; }
    else { a|=u32::from(command.sequence)<<16; }
    put(&mut b,8,a); packet(10,false,0,&b)
}

#[test]
fn command_completion_requires_exact_epoch_identity_and_done_not_receive() {
    let cmd=Command{category:1,class:5,function:3,sequence:255};
    let rec=Rx::parse(&ack(false,cmd,0)).unwrap().event().unwrap();
    let done=Rx::parse(&ack(true,cmd,7)).unwrap().event().unwrap();
    assert_eq!(rec,Event::Received(cmd));
    assert_eq!(done,Event::Done{command:cmd,status:7});
    assert!(PendingCommand::new(0,cmd).is_err());
    let mut pending=PendingCommand::new(42,cmd).unwrap();
    assert_eq!(pending.observe(41,rec),Err(Error::StaleCompletion));
    assert_eq!(pending.observe(42,Event::Done{command:Command{sequence:0,..cmd},status:0}),Err(Error::WrongCompletion));
    assert_eq!(pending.observe(42,rec),Ok(None));
    assert_eq!(pending.observe(42,rec),Err(Error::WrongCompletion));
    assert_eq!(pending.observe(42,done),Ok(Some(7))); // nonzero is firmware failure code, not success.
    assert_eq!(pending.observe(42,done),Err(Error::StaleCompletion));
    let mut b=ack(true,cmd,0); put(&mut b,24,11);
    assert_eq!(Rx::parse(&b).unwrap().event(),Err(Error::EventLength));
    let mut b=ack(true,cmd,0); put(&mut b,20,2);
    assert_eq!(Rx::parse(&b).unwrap().event(),Err(Error::EventType));
}

#[test]
fn ax_scan_event_dissection_does_not_infer_completion_or_band() {
    let mut p=[0u8;24]; put(&mut p,0,1 | (1<<2) | (9<<8)); put(&mut p,4,24);
    put(&mut p,8,36 | (5<<16) | (1<<20) | (100<<24));
    put(&mut p,20,3 | (1<<26));
    let b=packet(10,false,0,&p);
    let event=Rx::parse(&b).unwrap().event().unwrap();
    assert_eq!(event,Event::Scan{channel:36,reason:5,status:1,period:100,tx_fail:3,mac:1});
    let mut pending=PendingCommand::new(1,Command{category:1,class:0,function:0,sequence:0}).unwrap();
    assert_eq!(pending.observe(1,event),Err(Error::WrongCompletion));
    for d in [10<<16,3<<20] {
        put(&mut p,8,d);
        assert_eq!(Rx::parse(&packet(10,false,0,&p)).unwrap().event(),Err(Error::EventValue));
    }
    let mut longer=p.to_vec(); longer.resize(36,0); put(&mut longer,4,36);
    assert_eq!(Rx::parse(&packet(10,false,0,&longer)).unwrap().event(),Err(Error::EventLength));
}

#[test]
fn rpq_release_fields_bounded_and_not_a_dma_retirement() {
    let mut p=[0u8;8]; put(&mut p,0,(511<<16)|(3<<13)|(18<<8)|42);
    put(&mut p,4,(1<<16)|(0<<13)|(16<<8)|1);
    let b=packet(7,false,0,&p); let r=Rx::parse(&b).unwrap();
    assert_eq!(r.report(0),Ok(TxReport{sequence:511,status:3,queue:18,mac_id:42}));
    assert_eq!(r.report(1),Ok(TxReport{sequence:1,status:0,queue:16,mac_id:1}));
    assert_eq!(r.report(2),Err(Error::Extent)); assert_eq!(r.report(usize::MAX),Err(Error::Extent));
    for (bad, expected) in [(1<<31,Error::Polluted),(512<<16,Error::EventValue),(4<<13,Error::EventValue)] {
        put(&mut p,0,bad);
        assert_eq!(Rx::parse(&packet(7,false,0,&p)).unwrap().report(0),Err(expected));
    }
    assert_eq!(Rx::parse(&packet(7,false,0,&[0;5])).unwrap().report(0),Err(Error::WrongKind));
}

#[test]
fn deterministic_mutation_has_no_panic_or_out_of_extent() {
    let seed_packet = packet(10,true,3,&[0x80; 36]);
    for i in 0..seed_packet.len() {
        for bit in 0..8 {
            let mut mutated=seed_packet.clone(); mutated[i]^=1<<bit;
            if let Ok(frame)=Rx::parse(&mutated) {
                let begin=mutated.as_ptr() as usize;
                let ptr=frame.payload.as_ptr() as usize;
                assert!(ptr>=begin && ptr+frame.payload.len()<=begin+mutated.len());
                let _=frame.management(); let _=frame.event(); let _=frame.report(0);
            }
        }
    }
}

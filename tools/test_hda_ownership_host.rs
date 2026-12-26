//! Test the actual HDA retirement algorithm against a bounded register model.
#[path = "../kernel/src/drivers/audio/ownership.rs"]
mod ownership;
use ownership::*;
use std::cell::Cell;

const GCAP: u16 = 0x4401;
struct Model {
    bytes: [u8; 4096],
    now: Cell<u64>,
    master: bool,
    disable_attempts: usize,
    reset_attempts: usize,
    address_clears: usize,
    stuck_reset: bool,
    stuck_master: bool,
    stuck_ring: bool,
    stuck_base: bool,
    vanished: bool,
}
impl Model {
    fn live() -> Self {
        let mut m = Self {
            bytes: [0; 4096], now: Cell::new(0), master: true,
            disable_attempts: 0, reset_attempts: 0, address_clears: 0,
            stuck_reset: false, stuck_master: false, stuck_ring: false,
            stuck_base: false, vanished: false,
        };
        m.bytes[..2].copy_from_slice(&GCAP.to_le_bytes());
        m.bytes[GCTL] = 1;
        m.bytes[CORB_CTL] = 2;
        m.bytes[RIRB_CTL] = 3;
        m.raw32(CORB_BASE, 0x1234_5000); m.raw32(CORB_BASE+4, 1);
        m.raw32(RIRB_BASE, 0xabcd_0000); m.raw32(RIRB_BASE+4, 2);
        m.raw32(POSITION_BASE, 0x1234_5881); m.raw32(POSITION_BASE+4, 1);
        for i in 0..8 {
            let s=STREAM_BASE+i*STREAM_STRIDE;
            m.bytes[s]=STREAM_RUN;
            m.raw32(s+STREAM_BDL_BASE,0x1000+i as u32*128);
            m.raw32(s+STREAM_BDL_BASE+4,2);
            m.raw32(s+STREAM_LENGTH,4096);m.bytes[s+STREAM_LAST_VALID]=3;
        }
        m
    }
    fn raw32(&mut self, offset: usize, value: u32) {
        self.bytes[offset..offset+4].copy_from_slice(&value.to_le_bytes());
    }
}
impl Registers for Model {
    fn read8(&mut self, o: usize) -> u8 { if self.vanished { 0xff } else { self.bytes[o] } }
    fn read16(&mut self, o: usize) -> u16 {
        if self.vanished { u16::MAX } else { u16::from_le_bytes(self.bytes[o..o+2].try_into().unwrap()) }
    }
    fn read32(&mut self, o: usize) -> u32 {
        if self.vanished { u32::MAX } else { u32::from_le_bytes(self.bytes[o..o+4].try_into().unwrap()) }
    }
    fn write8(&mut self, o: usize, v: u8) {
        if o==CORB_CTL && self.stuck_ring { return; }
        self.bytes[o]=v;
    }
    fn write16(&mut self, o: usize, v: u16) { self.bytes[o..o+2].copy_from_slice(&v.to_le_bytes()); }
    fn write32(&mut self, o: usize, v: u32) {
        if o==GCTL && v==0 { self.reset_attempts+=1; if self.stuck_reset {return;} }
        let clear_base=[CORB_BASE,CORB_BASE+4,RIRB_BASE,RIRB_BASE+4,POSITION_BASE+4].contains(&o)
            || (o>=STREAM_BASE && matches!((o-STREAM_BASE)%STREAM_STRIDE,STREAM_BDL_BASE|0x1c));
        if clear_base && v==0 {
            assert!(!self.master, "DMA pointer clear before BME-off");
            assert_eq!(self.bytes[GCTL]&1,0,"DMA pointer clear before global reset");
            self.address_clears+=1;
            if o==CORB_BASE && self.stuck_base { return; }
        }
        self.raw32(o,v);
    }
    fn disable_master(&mut self) -> bool {
        self.disable_attempts+=1;
        if self.stuck_master { return false; }
        self.master=false;true
    }
    fn now_ns(&self) -> u64 { let v=self.now.get();self.now.set(v+1_000_000);v }
}

#[test]
fn actual_global_reset_then_master_off_then_clear_all_owned_dma_addresses() {
    let mut m=Model::live();
    assert!(reset_and_clear(&mut m,GCAP));
    assert_eq!(m.reset_attempts,1);assert_eq!(m.disable_attempts,1);
    assert_eq!(m.address_clears,21);assert!(!m.master);
    assert_eq!(m.read32(GCTL),0);assert_eq!(m.read32(CORB_BASE),0);
    for i in 0..8 {
        let s=STREAM_BASE+i*STREAM_STRIDE;
        assert_eq!(m.read32(s+STREAM_BDL_BASE),0);assert_eq!(m.read32(s+STREAM_BDL_BASE+4),0);
        assert_eq!(m.read32(s+STREAM_LENGTH),0);assert_eq!(m.read16(s+STREAM_LAST_VALID),0);
    }
}
#[test]
fn uncertain_reset_or_master_off_never_clears_published_ring_addresses() {
    for (reset, master) in [(true,false),(false,true)] {
        let mut m=Model::live();m.stuck_reset=reset;m.stuck_master=master;
        assert!(!reset_and_clear(&mut m,GCAP));
        assert_eq!(m.reset_attempts,1);assert_eq!(m.disable_attempts,1);
        assert_eq!(m.address_clears,0);assert_ne!(m.read32(CORB_BASE),0);
    }
}
#[test]
fn stopped_engines_and_exact_pointer_readback_both_required() {
    let mut m=Model::live();m.stuck_ring=true;
    assert!(!reset_and_clear(&mut m,GCAP));assert_eq!(m.address_clears,0);
    let mut m=Model::live();m.stuck_base=true;
    assert!(!reset_and_clear(&mut m,GCAP));assert_ne!(m.read32(CORB_BASE),0);
    assert_eq!(m.reset_attempts,1);assert!(!m.master);
}
#[test]
fn vanished_or_changed_hardware_cannot_qualify_zero_or_all_ones_readback() {
    let mut m=Model::live();m.vanished=true;
    assert!(!reset_and_clear(&mut m,GCAP));assert_eq!(m.address_clears,0);
    assert_eq!(m.disable_attempts,1);
    for wrong in [0,u16::MAX,0x3301] {
        let mut m=Model::live();m.bytes[..2].copy_from_slice(&wrong.to_le_bytes());
        assert!(!reset_and_clear(&mut m,GCAP));assert_eq!(m.reset_attempts,0);
        assert_eq!(m.address_clears,0);assert_eq!(m.disable_attempts,1);
    }
    let mut m=Model::live();m.bytes[..2].fill(0);
    assert!(!reset_and_clear(&mut m,0));assert_eq!(m.address_clears,0);
}

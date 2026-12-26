//! Bounded HDA global and DMA-pointer retirement. The fixed register header
//! fits one page; the controller owner disables BME before destructive BAR
//! sizing and may release published DMA only after this sequence succeeds.

pub(super) const GCTL: usize = 0x08;
pub(super) const INTCTL: usize = 0x20;
pub(super) const CORB_BASE: usize = 0x40;
pub(super) const CORB_WP: usize = 0x48;
pub(super) const CORB_RP: usize = 0x4a;
pub(super) const CORB_CTL: usize = 0x4c;
pub(super) const RIRB_BASE: usize = 0x50;
pub(super) const RIRB_WP: usize = 0x58;
pub(super) const RIRB_CTL: usize = 0x5c;
pub(super) const POSITION_BASE: usize = 0x70;
pub(super) const STREAM_BASE: usize = 0x80;
pub(super) const STREAM_STRIDE: usize = 0x20;
pub(super) const STREAM_RUN: u8 = 2;
pub(super) const STREAM_LENGTH: usize = 8;
pub(super) const STREAM_LAST_VALID: usize = 0x0c;
pub(super) const STREAM_BDL_BASE: usize = 0x18;
const BUDGET_NS: u64 = 100_000_000;
const POLL_LIMIT: usize = 30_000_000;

pub(super) trait Registers {
    fn read8(&mut self, offset: usize) -> u8;
    fn read16(&mut self, offset: usize) -> u16;
    fn read32(&mut self, offset: usize) -> u32;
    fn write8(&mut self, offset: usize, value: u8);
    fn write16(&mut self, offset: usize, value: u16);
    fn write32(&mut self, offset: usize, value: u32);
    fn disable_master(&mut self) -> bool;
    fn now_ns(&self) -> u64;
}

/// GCAP declares all output/input/bidirectional stream descriptor registers.
/// Even the largest legal count fits the standard first register page.
fn stream_count(gcap: u16) -> Option<usize> {
    if gcap == u16::MAX || gcap == 0 { return None; }
    let total = usize::from((gcap >> 12) & 15)
        + usize::from((gcap >> 8) & 15) + usize::from((gcap >> 3) & 31);
    (total != 0 && STREAM_BASE + total * STREAM_STRIDE <= 4096).then_some(total)
}

fn stopped(io: &mut impl Registers, streams: usize) -> bool {
    io.read32(INTCTL) == 0 && io.read8(CORB_CTL) & 2 == 0 && io.read8(RIRB_CTL) & 2 == 0
        && io.read32(POSITION_BASE) & 1 == 0
        && (0..streams).all(|i| io.read8(STREAM_BASE + i * STREAM_STRIDE) & STREAM_RUN == 0)
}

fn wait(io: &mut impl Registers, mut ready: impl FnMut(&mut dyn Registers) -> bool) -> bool {
    let deadline = io.now_ns().saturating_add(BUDGET_NS);
    for _ in 0..POLL_LIMIT {
        if ready(io) { return true; }
        if io.now_ns() >= deadline { break; }
        core::hint::spin_loop();
    }
    false
}

/// Reset must be observed even if an individual DMA engine fails to stop.
/// Disable PCI mastering independently, then clear every possible DMA base
/// and verify its exact readback. A failed gate does not clear backing ownership.
pub(super) fn reset_and_clear(io: &mut impl Registers, gcap: u16) -> bool {
    let Some(streams) = stream_count(gcap).filter(|_| io.read16(0) == gcap) else {
        let _ = io.disable_master();
        return false;
    };
    io.write32(INTCTL, 0);
    io.write8(CORB_CTL, 0);
    io.write8(RIRB_CTL, 0);
    for index in 0..streams {
        io.write8(STREAM_BASE + index * STREAM_STRIDE, 0);
    }
    let position = io.read32(POSITION_BASE);
    if position != u32::MAX { io.write32(POSITION_BASE, position & !1); }
    // Global reset is the required retirement fence, including a failed
    // individual stream/ring stop. Do not retry an uncertain global reset.
    io.write32(GCTL, 0);
    let reset = wait(io, |io| io.read32(GCTL) & 1 == 0);
    let master_off = io.disable_master();
    if !reset || !master_off || io.read16(0) != gcap || !stopped(io, streams) {
        return false;
    }
    for base in [CORB_BASE, RIRB_BASE, POSITION_BASE] {
        io.write32(base, 0);
        io.write32(base + 4, 0);
    }
    for index in 0..streams {
        let stream = STREAM_BASE + index * STREAM_STRIDE;
        io.write32(stream + STREAM_BDL_BASE, 0);
        io.write32(stream + STREAM_BDL_BASE + 4, 0);
        io.write32(stream + STREAM_LENGTH, 0);
        io.write16(stream + STREAM_LAST_VALID, 0);
    }
    // A final posted read confirms that no engine was restarted while any
    // old physical pointer was being removed. All-ones readback fails exact
    // zero checks, including on an absent PCI function.
    io.read32(GCTL) & 1 == 0 && stopped(io, streams)
        && [CORB_BASE, RIRB_BASE, POSITION_BASE].iter().all(|&base| {
            io.read32(base) == 0 && io.read32(base + 4) == 0
        }) && (0..streams).all(|index| {
            let stream = STREAM_BASE + index * STREAM_STRIDE;
            io.read32(stream + STREAM_BDL_BASE) == 0
                && io.read32(stream + STREAM_BDL_BASE + 4) == 0
                && io.read32(stream + STREAM_LENGTH) == 0
                && io.read16(stream + STREAM_LAST_VALID) == 0
        })
}

use core::sync::atomic::{fence, Ordering};

use crate::clock::{self, Deadline};
use crate::drivers::pci::{self, PciBar, PciDevice};
use crate::drivers::dma::DmaRegion as SharedDmaRegion;
use crate::memory::vmm;

use super::{codec, ownership, Error, Playback, AMD_VENDOR_ID, CHANNELS, MAX_SAMPLES, OFFLINE, RATE};
use ownership::{CORB_BASE, CORB_CTL, CORB_RP, CORB_WP, GCTL, POSITION_BASE, RIRB_BASE,
    RIRB_CTL, RIRB_WP, STREAM_BASE, STREAM_BDL_BASE, STREAM_LAST_VALID, STREAM_LENGTH,
    STREAM_RUN, STREAM_STRIDE};

const PAGE_SIZE: usize = 4096;
const PCI_IO_SPACE: u16 = 1;
const PCI_MEMORY_SPACE: u16 = 1 << 1;
const PCI_BUS_MASTER: u16 = 1 << 2;
const PCI_DISABLE_INTX: u16 = 1 << 10;
const WAKEEN: usize = 0x0c;
const STATESTS: usize = 0x0e;
const CORB_STS: usize = 0x4d;
const CORB_SIZE: usize = 0x4e;
const RIRB_INT_COUNT: usize = 0x5a;
const RIRB_STS: usize = 0x5d;
const RIRB_SIZE: usize = 0x5e;

const STREAM_RESET: u8 = 1;
const STREAM_COMPLETED: u8 = 1 << 2;
const STREAM_ERRORS: u8 = (1 << 3) | (1 << 4);
const STREAM_TAG: u8 = 1;
const STREAM_FORMAT: u16 = 0x0011; // 48 kHz, 16-bit, two channels.
const STREAM_STATUS: usize = 3;
const STREAM_POSITION: usize = 4;
const STREAM_FMT: usize = 0x12;

// One page contains the CORB, RIRB, 32 descriptors and 64 position slots.
const RESPONSE_OFFSET: usize = 1024;
const BDL_OFFSET: usize = 3072;
const DMA_POSITION_OFFSET: usize = 3584;
const DMA_POSITION_STRIDE: usize = 8;
const POSITION_ENABLE: u32 = 1;
const SILENCE_BYTES: usize = 4 * PAGE_SIZE;
const POLL_LIMIT: usize = 30_000_000;

// Keep HDA's little-endian register-page helpers, but use the shared DMA
// ownership implementation: ordinary Drop cannot reclaim published pages.
struct DmaRegion(SharedDmaRegion);
impl DmaRegion {
    fn new(bytes: usize, address_limit: usize) -> Result<Self, Error> {
        SharedDmaRegion::allocate_below(bytes, address_limit).map(Self).ok_or(Error::OutOfMemory)
    }
    fn bus_address(&self, offset: usize) -> u64 {
        (self.0.physical() + offset) as u64
    }
    fn ptr(&self, offset: usize) -> *mut u8 {
        (self.0.virtual_address() + offset) as *mut u8
    }
    fn write(&self, offset: usize, value: u32) {
        unsafe { self.ptr(offset).cast::<u32>().write_volatile(value.to_le()) };
    }
    fn read(&self, offset: usize) -> u32 {
        unsafe { u32::from_le(self.ptr(offset).cast::<u32>().read_volatile()) }
    }
    fn publish(&mut self) { self.0.publish(); }
    unsafe fn retire_after_reset(&mut self) { self.0.retire_after_reset(); }
}

pub(super) struct Controller {
    device: PciDevice,
    command: u16, // original command with BME permanently stripped
    claimed_command: u16,
    assigned: PciBar,
    base: usize,
    validated_bar: bool,
    quarantined: bool,
    gcap: u16,
    control: Option<DmaRegion>,
    pcm: Option<DmaRegion>,
    stream: Option<usize>,
    corb_entries: u16,
    rirb_entries: u16,
    corb_write: u16,
    rirb_read: u16,
    output_stream: usize,
    address_limit: usize,
}

impl Controller {
    pub(super) fn play(device: PciDevice, samples: &[i16]) -> Result<Playback, Error> {
        let (mut controller, mut playback) = Self::prepare(device)?;
        let sample_bytes = core::mem::size_of_val(samples);
        let padded = sample_bytes.next_multiple_of(128);
        let descriptors = [padded, SILENCE_BYTES, SILENCE_BYTES, SILENCE_BYTES];
        controller.configure_stream(&descriptors, Some(2))?;
        // Drain two silent descriptors before the destructive global reset:
        // a DMA completion alone need not mean the final samples have left
        // the codec FIFO. The final silent descriptor prevents ring wrap.
        controller.copy_pcm(0, unsafe {
            core::slice::from_raw_parts(samples.as_ptr().cast::<u8>(), sample_bytes)
        });
        controller.start_stream()?;
        playback.frames = samples.len() / CHANNELS;
        let timeout = (playback.frames as u64 * 1000).div_ceil(RATE as u64) + 1000;
        let completed = wait(timeout, "playback", || {
            controller.status() & (STREAM_COMPLETED | STREAM_ERRORS) != 0
        });
        let status = controller.status();
        controller.stop_stream()?;
        completed?;
        if status & STREAM_ERRORS != 0 {
            return Err(Error::ControllerFault);
        }
        Ok(playback)
    }

    pub(super) fn prepare(device: PciDevice) -> Result<(Self, Playback), Error> {
        let mut controller = Self::open(device)?;
        let state = controller.reset()?;
        let gcap = controller.read16(0);
        let inputs = ((gcap >> 8) & 15) as usize;
        if gcap == u16::MAX || (gcap >> 12) == 0 || state == 0 {
            return Err(Error::NoOutput);
        }
        controller.address_limit = if gcap & 1 == 0 {
            1usize << 32
        } else if device.vendor_id == AMD_VENDOR_ID {
            // AMD HDA controllers with the 64OK bit can have a 40-bit DMA limit.
            1usize << 40
        } else {
            usize::MAX
        };
        controller.output_stream = STREAM_BASE + STREAM_STRIDE * inputs;
        controller.control = Some(DmaRegion::new(PAGE_SIZE, controller.address_limit)?);
        controller.start_rings()?;
        let route = codec::find_route(&mut controller, state)?;
        route.configure(&mut controller, STREAM_TAG, STREAM_FORMAT)?;

        let playback = Playback {
            device,
            codec_id: route.codec_id,
            pin: route.pin(),
            converter: route.converter(),
            frames: 0,
        };
        Ok((controller, playback))
    }

    fn open(device: PciDevice) -> Result<Self, Error> {
        // A firmware message-interrupt owner cannot be silently replaced by
        // this polled backend. Read the assigned fixed register header only;
        // no BAR mask write before actual reset and BME-off.
        if !pci::message_interrupts_disabled(device) { return Err(Error::InvalidBar); }
        let assigned = pci::read_assigned_memory_bar(device, 0).ok_or(Error::InvalidBar)?;
        let physical = match assigned {
            PciBar::Memory32(address) => address as usize,
            PciBar::Memory64(address) => usize::try_from(address).map_err(|_| Error::InvalidBar)?,
            _ => return Err(Error::InvalidBar),
        };
        if physical == 0 || physical & (PAGE_SIZE - 1) != 0
            || physical.checked_add(PAGE_SIZE).is_none() {
            return Err(Error::InvalidBar);
        }
        let original = pci::command(device);
        if original == u16::MAX { return Err(Error::InvalidBar); }
        let command = original & !PCI_BUS_MASTER;
        let claimed_command = command | PCI_MEMORY_SPACE | PCI_DISABLE_INTX;
        let base = vmm::map_mmio_region(physical, PAGE_SIZE).ok_or(Error::InvalidBar)?;
        if !pci::set_command_checked(device, claimed_command) {
            let _ = pci::set_command_checked(device, (command | PCI_DISABLE_INTX) & !(PCI_IO_SPACE | PCI_MEMORY_SPACE));
            OFFLINE.store(true, Ordering::Relaxed);
            let _ = vmm::unmap_mmio_region(base, PAGE_SIZE);
            return Err(Error::Offline);
        }
        Ok(Self {
            device, command, claimed_command, assigned, base,
            validated_bar: false,
            quarantined: false,
            gcap: 0,
            control: None,
            pcm: None,
            stream: None,
            corb_entries: 0,
            rirb_entries: 0,
            corb_write: 0,
            rirb_read: 0,
            output_stream: 0,
            address_limit: 0,
        })
    }

    fn quarantine(&mut self) {
        if self.quarantined { return; }
        self.quarantined = true;
        let _ = pci::set_command_checked(self.device,
            (self.command | PCI_DISABLE_INTX) & !(PCI_IO_SPACE | PCI_MEMORY_SPACE | PCI_BUS_MASTER));
        OFFLINE.store(true, Ordering::Relaxed);
        crate::serial_write("[HDA] DMA quarantined after unconfirmed ownership retirement\r\n");
    }

    fn reset(&mut self) -> Result<u16, Error> {
        if self.read8(3) != 1 { return Err(Error::InvalidBar); }
        let gcap = self.read16(0);
        if gcap == 0 || gcap == u16::MAX { return Err(Error::InvalidBar); }
        self.gcap = gcap;
        if !ownership::reset_and_clear(self, gcap) {
            self.quarantine();
            return Err(Error::Offline);
        }
        // The global reset fence and exact BME-off readback precede the BAR
        // mask transaction. A failed restoration may leave MMIO undecodable.
        if !pci::probe_quiesced_memory_bar(self.device, 0, self.assigned)
            .is_some_and(|info| info.size >= PAGE_SIZE as u64) {
            self.quarantine();
            return Err(Error::Offline);
        }
        self.validated_bar = true;
        crate::serial_write("[HDA] verified BAR after global reset; BME off\r\n");
        // The reset pulse must last at least 100 us. Round up from a PIT tick
        // when HPET is absent so a clock tick cannot shorten the pulse.
        delay(1)?;
        self.write32(GCTL, 1);
        wait(100, "reset release", || {
            let state = self.read32(GCTL);
            state != u32::MAX && state & 1 != 0
        })?;
        delay(2)?;
        self.write16(WAKEEN, 0);
        if wait(100, "codec presence", || {
            let state = self.read16(STATESTS);
            state != u16::MAX && state & 0x7fff != 0
        }).is_err() { return Ok(0); }
        let state = self.read16(STATESTS);
        if state == u16::MAX { return Err(Error::ControllerFault); }
        let state = state & 0x7fff;
        self.write16(STATESTS, state);
        Ok(state)
    }

    fn start_rings(&mut self) -> Result<(), Error> {
        let corb = self.choose_ring(CORB_SIZE)?;
        let rirb = self.choose_ring(RIRB_SIZE)?;
        let control = self.control.as_mut().ok_or(Error::ControllerFault)?;
        control.publish(); // before any address can become visible to hardware
        let corb_address = control.bus_address(0);
        let rirb_address = control.bus_address(RESPONSE_OFFSET);
        self.write_address(CORB_BASE, corb_address);
        self.write_address(RIRB_BASE, rirb_address);
        if self.read_address(CORB_BASE) != corb_address || self.read_address(RIRB_BASE) != rirb_address {
            return Err(Error::ControllerFault);
        }
        self.write16(CORB_WP, 0);
        self.write16(CORB_RP, 1 << 15);
        // Some ICH variants self-clear the reset bit. The pointer must be zero.
        wait(100, "command ring reset", || {
            self.read16(CORB_RP) & 0xff == 0
        })?;
        self.write16(CORB_RP, 0);
        wait(100, "command ring ready", || self.read16(CORB_RP) == 0)?;
        self.write16(RIRB_WP, 1 << 15);
        wait(100, "response ring reset", || {
            self.read16(RIRB_WP) & 0xff == 0
        })?;
        self.write16(RIRB_INT_COUNT, 1);
        self.write8(CORB_STS, 1);
        self.write8(RIRB_STS, 5);
        self.corb_entries = corb;
        self.rirb_entries = rirb;
        fence(Ordering::SeqCst);
        if !pci::set_command_checked(self.device, self.claimed_command | PCI_BUS_MASTER) {
            return Err(Error::ControllerFault);
        }
        // The response status latch is enabled for polling, with global IRQs
        // disabled at the controller.
        self.write8(RIRB_CTL, 3);
        self.write8(CORB_CTL, 2);
        if self.read8(RIRB_CTL) != 3 || self.read8(CORB_CTL) != 2 {
            return Err(Error::ControllerFault);
        }
        Ok(())
    }

    fn choose_ring(&self, offset: usize) -> Result<u16, Error> {
        let sizes = self.read8(offset);
        if sizes == u8::MAX { return Err(Error::ControllerFault); }
        let (code, count) = [(2, 256), (1, 16), (0, 2)]
            .into_iter()
            .find(|(code, _)| sizes & (1 << (4 + code)) != 0)
            .ok_or(Error::ControllerFault)?;
        self.write8(offset, code);
        if self.read8(offset) & 3 != code { return Err(Error::ControllerFault); }
        Ok(count)
    }

    pub(super) fn verb(&mut self, address: u8, node: u8, payload: u32) -> Result<u32, Error> {
        let control = self.control.as_ref().ok_or(Error::ControllerFault)?;
        self.corb_write = (self.corb_write + 1) % self.corb_entries;
        let verb = (u32::from(address) << 28) | (u32::from(node) << 20) | payload;
        control.write(usize::from(self.corb_write) * 4, verb);
        fence(Ordering::SeqCst);
        self.write16(CORB_WP, self.corb_write);
        let deadline = Deadline::after_ms(120);
        for _ in 0..POLL_LIMIT {
            let raw = self.read16(RIRB_WP);
            let write = raw & 0xff;
            if raw == u16::MAX || write >= self.rirb_entries
                || self.read8(CORB_STS) & 1 != 0 || self.read8(RIRB_STS) & 4 != 0 {
                return Err(Error::ControllerFault);
            }
            if self.rirb_read != write {
                self.rirb_read = (self.rirb_read + 1) % self.rirb_entries;
                let offset = RESPONSE_OFFSET + usize::from(self.rirb_read) * 8;
                fence(Ordering::SeqCst);
                let response = control.read(offset);
                let flags = control.read(offset + 4);
                self.write8(RIRB_STS, 1);
                if flags & 0x1f == u32::from(address) {
                    return Ok(response);
                }
            }
            if deadline.expired() {
                break;
            }
            core::hint::spin_loop();
        }
        Err(Error::Timeout("codec response"))
    }

    pub(super) fn power_up(&mut self, address: u8, node: u8) -> Result<(), Error> {
        self.verb(address, node, 0x70500)?;
        let deadline = Deadline::after_ms(500);
        loop {
            // Bits 7:4 report actual power state. Bit 8 signals a power error.
            let state = self.verb(address, node, 0xf0500)?;
            if state & 0x100 != 0 {
                return Err(Error::ControllerFault);
            }
            if state & 0xf0 == 0 {
                return Ok(());
            }
            if deadline.expired() {
                return Err(Error::Timeout("codec power state"));
            }
            delay(1)?;
        }
    }

    pub(super) fn configure_stream(
        &mut self,
        lengths: &[usize],
        completion: Option<usize>,
    ) -> Result<(), Error> {
        if !(2..=(DMA_POSITION_OFFSET - BDL_OFFSET) / 16).contains(&lengths.len()) {
            return Err(Error::InvalidPcm);
        }
        let length = lengths.iter().try_fold(0usize, |total, &size| {
            if size == 0 || size & 127 != 0 || size > u32::MAX as usize { return None; }
            total.checked_add(size)
        }).filter(|&length| length <= MAX_SAMPLES * 2 + 3 * SILENCE_BYTES)
            .ok_or(Error::InvalidPcm)?;
        if completion.is_some_and(|index| index >= lengths.len()) || self.stream.is_some() {
            return Err(Error::InvalidPcm);
        }
        let stream = self.output_stream;
        self.write8(stream, 0);
        wait(100, "stream idle", || self.read8(stream) & STREAM_RUN == 0)?;
        self.write8(stream, STREAM_RESET);
        wait(100, "stream reset assert", || {
            let value = self.read8(stream);
            value != u8::MAX && value & STREAM_RESET != 0
        })?;
        self.write8(stream, 0);
        wait(100, "stream reset release", || self.read8(stream) & STREAM_RESET == 0)?;
        let mut pcm = DmaRegion::new(length, self.address_limit)?;
        let control = self.control.as_ref().ok_or(Error::ControllerFault)?;
        // Publish backing before descriptor addresses or BDL base writes and
        // retain it in the owner even when any later readback fails.
        pcm.publish();
        self.stream = Some(stream);
        let mut offset = 0;
        for (index, &size) in lengths.iter().enumerate() {
            let address = pcm.bus_address(offset);
            let entry = BDL_OFFSET + index * 16;
            control.write(entry, address as u32);
            control.write(entry + 4, (address >> 32) as u32);
            control.write(entry + 8, size as u32);
            control.write(entry + 12, u32::from(completion == Some(index)));
            offset += size;
        }
        let bdl = control.bus_address(BDL_OFFSET);
        self.pcm = Some(pcm);
        self.write8(stream + STREAM_STATUS, STREAM_COMPLETED | STREAM_ERRORS);
        self.write8(stream + 2, STREAM_TAG << 4);
        self.write32(stream + STREAM_LENGTH, length as u32);
        self.write16(stream + STREAM_LAST_VALID, lengths.len() as u16 - 1);
        self.write16(stream + STREAM_FMT, STREAM_FORMAT);
        self.write_address(stream + STREAM_BDL_BASE, bdl);
        if self.read_address(stream + STREAM_BDL_BASE) != bdl
            || self.read32(stream + STREAM_LENGTH) != length as u32
            || self.read16(stream + STREAM_LAST_VALID) != lengths.len() as u16 - 1
            || self.read16(stream + STREAM_FMT) != STREAM_FORMAT {
            return Err(Error::ControllerFault);
        }
        Ok(())
    }

    pub(super) fn copy_pcm(&self, offset: usize, data: &[u8]) {
        let pcm = self.pcm.as_ref().expect("configured PCM buffer");
        unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), pcm.ptr(offset), data.len()) };
        fence(Ordering::SeqCst);
    }

    pub(super) fn clear_pcm(&self, offset: usize, count: usize) {
        let pcm = self.pcm.as_ref().expect("configured PCM buffer");
        unsafe { core::ptr::write_bytes(pcm.ptr(offset), 0, count) };
        fence(Ordering::SeqCst);
    }

    fn position_offset(&self) -> usize {
        let stream_index = (self.output_stream - STREAM_BASE) / STREAM_STRIDE;
        DMA_POSITION_OFFSET + stream_index * DMA_POSITION_STRIDE
    }

    pub(super) fn enable_position_buffer(&self) -> Result<(), Error> {
        let control = self.control.as_ref().expect("configured DMA control page");
        control.write(self.position_offset(), 0);
        let address = control.bus_address(DMA_POSITION_OFFSET);
        fence(Ordering::SeqCst);
        self.write32(POSITION_BASE + 4, (address >> 32) as u32);
        self.write32(POSITION_BASE, address as u32 | POSITION_ENABLE);
        if self.read_address(POSITION_BASE) != address | u64::from(POSITION_ENABLE) {
            return Err(Error::ControllerFault);
        }
        Ok(())
    }

    pub(super) fn positions(&self) -> (usize, usize) {
        let control = self.control.as_ref().expect("configured DMA control page");
        let dma = control.read(self.position_offset()) as usize;
        let link = self.read32(self.output_stream + STREAM_POSITION) as usize;
        (dma, link)
    }

    pub(super) fn status(&self) -> u8 {
        self.read8(self.output_stream + STREAM_STATUS)
    }

    pub(super) fn stream_faulted(&self) -> bool {
        self.status() & STREAM_ERRORS != 0 || self.read8(self.output_stream) & STREAM_RUN == 0
    }

    pub(super) fn start_stream(&self) -> Result<(), Error> {
        let stream = self.output_stream;
        fence(Ordering::SeqCst);
        self.write8(stream, STREAM_RUN);
        wait(100, "stream start", || {
            let value = self.read8(stream);
            value != u8::MAX && value & STREAM_RUN != 0
        })
    }

    pub(super) fn request_stop(&self) {
        self.write8(self.output_stream, 0);
    }

    pub(super) fn stop_stream(&mut self) -> Result<(), Error> {
        if let Some(stream) = self.stream {
            self.write8(stream, 0);
            wait(100, "stream stop", || self.read8(stream) & STREAM_RUN == 0)?;
            self.write_address(POSITION_BASE, 0);
            if self.read_address(POSITION_BASE) != 0 { return Err(Error::ControllerFault); }
            self.write8(stream + STREAM_STATUS, STREAM_COMPLETED | STREAM_ERRORS);
            // Preserve the configured stream identity until global retirement;
            // stop_stream itself never frees DMA or drops the BDL owner.
        }
        Ok(())
    }

    fn write_address(&self, offset: usize, address: u64) {
        self.write32(offset, address as u32);
        self.write32(offset + 4, (address >> 32) as u32);
    }

    fn read_address(&self, offset: usize) -> u64 {
        u64::from(self.read32(offset)) | (u64::from(self.read32(offset + 4)) << 32)
    }

    fn read8(&self, offset: usize) -> u8 {
        unsafe { ((self.base + offset) as *const u8).read_volatile() }
    }

    fn read16(&self, offset: usize) -> u16 {
        unsafe { ((self.base + offset) as *const u16).read_volatile() }
    }

    fn read32(&self, offset: usize) -> u32 {
        unsafe { crate::hal::mmio_read32((self.base + offset) as *const u32) }
    }

    fn write8(&self, offset: usize, value: u8) {
        unsafe { ((self.base + offset) as *mut u8).write_volatile(value) };
    }

    fn write16(&self, offset: usize, value: u16) {
        unsafe { ((self.base + offset) as *mut u16).write_volatile(value) };
    }

    fn write32(&self, offset: usize, value: u32) {
        unsafe { crate::hal::mmio_write32((self.base + offset) as *mut u32, value) };
    }
}

impl ownership::Registers for Controller {
    fn read8(&mut self, offset: usize) -> u8 { Controller::read8(self, offset) }
    fn read16(&mut self, offset: usize) -> u16 { Controller::read16(self, offset) }
    fn read32(&mut self, offset: usize) -> u32 { Controller::read32(self, offset) }
    fn write8(&mut self, offset: usize, value: u8) { Controller::write8(self, offset, value); }
    fn write16(&mut self, offset: usize, value: u16) { Controller::write16(self, offset, value); }
    fn write32(&mut self, offset: usize, value: u32) { Controller::write32(self, offset, value); }
    fn disable_master(&mut self) -> bool { pci::set_command_checked(self.device, self.claimed_command) }
    fn now_ns(&self) -> u64 { clock::monotonic_ns() }
}

impl Drop for Controller {
    fn drop(&mut self) {
        if !self.quarantined {
            let gcap = self.gcap;
            let stopped = !self.validated_bar || ownership::reset_and_clear(self, gcap);
            if !stopped || !pci::set_command_checked(self.device, self.command) {
                self.quarantine();
            } else if self.validated_bar {
                // Global reset, exact BME-off, every DMA base clear, and
                // sanitized PCI command restoration are all confirmed.
                if let Some(control) = self.control.as_mut() { unsafe { control.retire_after_reset(); } }
                if let Some(pcm) = self.pcm.as_mut() { unsafe { pcm.retire_after_reset(); } }
                crate::serial_write("[HDA] global reset, BME off, DMA bases clear; DMA retired\r\n");
            }
        }
        let _ = vmm::unmap_mmio_region(self.base, PAGE_SIZE);
    }
}

fn wait(ms: u64, operation: &'static str, mut ready: impl FnMut() -> bool) -> Result<(), Error> {
    let deadline = Deadline::after_ms(ms);
    for _ in 0..POLL_LIMIT {
        if ready() {
            return Ok(());
        }
        if deadline.expired() {
            break;
        }
        core::hint::spin_loop();
    }
    Err(Error::Timeout(operation))
}

fn delay(ms: u64) -> Result<(), Error> {
    let ms = if clock::is_high_resolution() {
        ms
    } else {
        ms + 10
    };
    let deadline = Deadline::after_ms(ms);
    wait(ms + 100, "codec settle", || deadline.expired())
}

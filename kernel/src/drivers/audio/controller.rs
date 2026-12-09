use core::sync::atomic::{fence, Ordering};

use crate::clock::{self, Deadline};
use crate::drivers::pci::{self, PciBar, PciDevice};
use crate::memory::pmm::{get_pmm, PhysicalAddress};
use crate::memory::vmm;

use super::{codec, Error, Playback, AMD_VENDOR_ID, CHANNELS, OFFLINE, RATE};

const PAGE_SIZE: usize = 4096;
const PCI_MEMORY_SPACE: u16 = 1 << 1;
const PCI_BUS_MASTER: u16 = 1 << 2;
const PCI_DISABLE_INTX: u16 = 1 << 10;
const GCTL: usize = 0x08;
const WAKEEN: usize = 0x0c;
const STATESTS: usize = 0x0e;
const INTCTL: usize = 0x20;
const CORB_BASE: usize = 0x40;
const CORB_WP: usize = 0x48;
const CORB_RP: usize = 0x4a;
const CORB_CTL: usize = 0x4c;
const CORB_STS: usize = 0x4d;
const CORB_SIZE: usize = 0x4e;
const RIRB_BASE: usize = 0x50;
const RIRB_WP: usize = 0x58;
const RIRB_INT_COUNT: usize = 0x5a;
const RIRB_CTL: usize = 0x5c;
const RIRB_STS: usize = 0x5d;
const RIRB_SIZE: usize = 0x5e;
const POSITION_BASE: usize = 0x70;

const STREAM_BASE: usize = 0x80;
const STREAM_STRIDE: usize = 0x20;
const STREAM_RESET: u8 = 1;
const STREAM_RUN: u8 = 1 << 1;
const STREAM_COMPLETED: u8 = 1 << 2;
const STREAM_ERRORS: u8 = (1 << 3) | (1 << 4);
const STREAM_TAG: u8 = 1;
const STREAM_FORMAT: u16 = 0x0011; // 48 kHz, 16-bit, two channels.
const STREAM_STATUS: usize = 3;
const STREAM_POSITION: usize = 4;
const STREAM_LENGTH: usize = 8;
const STREAM_LAST_VALID: usize = 0x0c;
const STREAM_FMT: usize = 0x12;
const STREAM_BDL_BASE: usize = 0x18;

// One page contains the CORB, RIRB, 32 descriptors and 64 position slots.
const RESPONSE_OFFSET: usize = 1024;
const BDL_OFFSET: usize = 3072;
const DMA_POSITION_OFFSET: usize = 3584;
const DMA_POSITION_STRIDE: usize = 8;
const POSITION_ENABLE: u32 = 1;
const SILENCE_BYTES: usize = 4 * PAGE_SIZE;
const POLL_LIMIT: usize = 30_000_000;

struct DmaRegion {
    physical: PhysicalAddress,
    pages: usize,
}

impl DmaRegion {
    fn new(bytes: usize, address_limit: usize) -> Result<Self, Error> {
        let pages = bytes.div_ceil(PAGE_SIZE);
        let physical = get_pmm()
            .ok_or(Error::OutOfMemory)?
            .alloc_contiguous_below(pages, address_limit)
            .ok_or(Error::OutOfMemory)?;
        let region = Self { physical, pages };
        // Use the kernel's direct mapping. x86 DMA is cache coherent.
        unsafe { core::ptr::write_bytes(region.ptr(0), 0, pages * PAGE_SIZE) };
        Ok(region)
    }

    fn bus_address(&self, offset: usize) -> u64 {
        (self.physical.0 + offset) as u64
    }

    fn ptr(&self, offset: usize) -> *mut u8 {
        vmm::phys_to_virt(self.physical.0 + offset) as *mut u8
    }

    fn write(&self, offset: usize, value: u32) {
        unsafe { self.ptr(offset).cast::<u32>().write_volatile(value.to_le()) };
    }

    fn read(&self, offset: usize) -> u32 {
        unsafe { u32::from_le(self.ptr(offset).cast::<u32>().read_volatile()) }
    }
}

impl Drop for DmaRegion {
    fn drop(&mut self) {
        if let Some(pmm) = get_pmm() {
            pmm.free_contiguous(self.physical, self.pages);
        }
    }
}

pub(super) struct Controller {
    device: PciDevice,
    command: u16,
    base: usize,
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
        let descriptors = [padded, SILENCE_BYTES, SILENCE_BYTES];
        controller.configure_stream(&descriptors, Some(1))?;
        // The final silent descriptor allows time to stop before the engine
        // wraps. The completion fence follows the first silent descriptor.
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
        if (gcap >> 12) == 0 || state == 0 {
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
        let info = pci::read_bar_info(device, 0);
        let physical = match info.bar {
            PciBar::Memory32(address) => address as usize,
            PciBar::Memory64(address) => address as usize,
            _ => return Err(Error::InvalidBar),
        };
        if physical == 0 || info.size < PAGE_SIZE as u64 {
            return Err(Error::InvalidBar);
        }
        let base = vmm::map_mmio_region(physical, PAGE_SIZE).ok_or(Error::InvalidBar)?;
        let command = pci::command(device);
        pci::set_command(
            device,
            (command | PCI_MEMORY_SPACE | PCI_DISABLE_INTX) & !PCI_BUS_MASTER,
        );
        Ok(Self {
            device,
            command,
            base,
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

    fn reset(&self) -> Result<u16, Error> {
        if self.read8(3) != 1 {
            return Err(Error::InvalidBar);
        }
        self.write32(INTCTL, 0);
        self.write32(GCTL, 0);
        wait(100, "reset assert", || self.read32(GCTL) & 1 == 0)?;
        // The reset pulse must last at least 100 us. Round up from a PIT tick
        // when HPET is absent so a clock tick cannot shorten the pulse.
        delay(1)?;
        self.write32(GCTL, 1);
        wait(100, "reset release", || self.read32(GCTL) & 1 != 0)?;
        delay(2)?;
        self.write16(WAKEEN, 0);
        self.write32(POSITION_BASE, 0);
        self.write32(POSITION_BASE + 4, 0);
        if wait(100, "codec presence", || {
            self.read16(STATESTS) & 0x7fff != 0
        })
        .is_err()
        {
            return Ok(0);
        }
        let state = self.read16(STATESTS) & 0x7fff;
        self.write16(STATESTS, state);
        Ok(state)
    }

    fn start_rings(&mut self) -> Result<(), Error> {
        let corb = self.choose_ring(CORB_SIZE)?;
        let rirb = self.choose_ring(RIRB_SIZE)?;
        let control = self.control.as_ref().ok_or(Error::ControllerFault)?;
        self.write_address(CORB_BASE, control.bus_address(0));
        self.write_address(RIRB_BASE, control.bus_address(RESPONSE_OFFSET));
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
        pci::enable_mmio_bus_master(self.device);
        // The response status latch is enabled for polling, with global IRQs
        // disabled at the controller.
        self.write8(RIRB_CTL, 3);
        self.write8(CORB_CTL, 2);
        Ok(())
    }

    fn choose_ring(&self, offset: usize) -> Result<u16, Error> {
        let sizes = self.read8(offset);
        let (code, count) = [(2, 256), (1, 16), (0, 2)]
            .into_iter()
            .find(|(code, _)| sizes & (1 << (4 + code)) != 0)
            .ok_or(Error::ControllerFault)?;
        self.write8(offset, code);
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
            let write = self.read16(RIRB_WP) & 0xff;
            if self.read8(CORB_STS) & 1 != 0 || self.read8(RIRB_STS) & 4 != 0 {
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
        let length = lengths.iter().sum::<usize>();
        let pcm = DmaRegion::new(length, self.address_limit)?;
        let control = self.control.as_ref().ok_or(Error::ControllerFault)?;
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

        let stream = self.output_stream;
        self.write8(stream, 0);
        wait(100, "stream idle", || self.read8(stream) & STREAM_RUN == 0)?;
        self.write8(stream, STREAM_RESET);
        wait(100, "stream reset assert", || {
            self.read8(stream) & STREAM_RESET != 0
        })?;
        self.write8(stream, 0);
        wait(100, "stream reset release", || {
            self.read8(stream) & STREAM_RESET == 0
        })?;
        self.write8(stream + STREAM_STATUS, STREAM_COMPLETED | STREAM_ERRORS);
        self.write8(stream + 2, STREAM_TAG << 4);
        self.write32(stream + STREAM_LENGTH, length as u32);
        self.write16(stream + STREAM_LAST_VALID, lengths.len() as u16 - 1);
        self.write16(stream + STREAM_FMT, STREAM_FORMAT);
        self.write_address(stream + STREAM_BDL_BASE, control.bus_address(BDL_OFFSET));
        self.stream = Some(stream);
        self.pcm = Some(pcm);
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

    pub(super) fn enable_position_buffer(&self) {
        let control = self.control.as_ref().expect("configured DMA control page");
        control.write(self.position_offset(), 0);
        let address = control.bus_address(DMA_POSITION_OFFSET);
        fence(Ordering::SeqCst);
        self.write32(POSITION_BASE + 4, (address >> 32) as u32);
        self.write32(POSITION_BASE, address as u32 | POSITION_ENABLE);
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
        wait(100, "stream start", || self.read8(stream) & STREAM_RUN != 0)
    }

    pub(super) fn request_stop(&self) {
        self.write8(self.output_stream, 0);
    }

    pub(super) fn stop_stream(&mut self) -> Result<(), Error> {
        if let Some(stream) = self.stream {
            self.write8(stream, 0);
            wait(100, "stream stop", || self.read8(stream) & STREAM_RUN == 0)?;
            self.write32(POSITION_BASE, 0);
            self.write8(stream + STREAM_STATUS, STREAM_COMPLETED | STREAM_ERRORS);
            self.stream = None;
        }
        Ok(())
    }

    fn write_address(&self, offset: usize, address: u64) {
        self.write32(offset, address as u32);
        self.write32(offset + 4, (address >> 32) as u32);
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

impl Drop for Controller {
    fn drop(&mut self) {
        if self.control.is_some() {
            let stopped = self.stop_stream().is_ok();
            self.write8(CORB_CTL, 0);
            self.write8(RIRB_CTL, 0);
            let rings_stopped = wait(100, "ring stop", || {
                (self.read8(CORB_CTL) | self.read8(RIRB_CTL)) & 2 == 0
            })
            .is_ok();
            if !stopped || !rings_stopped {
                self.write32(GCTL, 0);
                if wait(100, "force reset", || self.read32(GCTL) & 1 == 0).is_err() {
                    // An unconfirmed stop leaves the last device reader live.
                    // Disable bus mastering and quarantine these bounded regions.
                    pci::set_command(self.device, self.command & !PCI_BUS_MASTER);
                    if let Some(control) = self.control.take() {
                        core::mem::forget(control);
                    }
                    if let Some(pcm) = self.pcm.take() {
                        core::mem::forget(pcm);
                    }
                    OFFLINE.store(true, Ordering::Relaxed);
                    let _ = vmm::unmap_mmio_region(self.base, PAGE_SIZE);
                    return;
                }
            }
        }
        pci::set_command(self.device, self.command);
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

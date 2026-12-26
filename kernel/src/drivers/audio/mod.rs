//! Intel-compatible High Definition Audio playback.
//!
//! Controller ownership is exclusive for an entire transfer, including codec
//! setup and shutdown. The driver never exposes DMA or codec verbs to clients.

mod codec;
mod controller;
mod cursor;
mod ownership;
mod stream;

pub(crate) use stream::{service, Output};

use core::sync::atomic::{AtomicBool, Ordering};

use crate::drivers::pci::{self, PciDevice};

pub const RATE: usize = 48_000;
pub const CHANNELS: usize = 2;
pub(crate) const MAX_SAMPLES: usize = RATE * CHANNELS * 2;
const AMD_VENDOR_ID: u16 = 0x1022;

static BUSY: AtomicBool = AtomicBool::new(false);
static OFFLINE: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Busy,
    WouldBlock,
    Underrun,
    Offline,
    NoController,
    InvalidBar,
    NoOutput,
    InvalidPcm,
    OutOfMemory,
    Timeout(&'static str),
    ControllerFault,
}

pub struct Playback {
    pub device: PciDevice,
    pub codec_id: u32,
    pub pin: u8,
    pub converter: u8,
    pub frames: usize,
}

struct Claim;

impl Claim {
    fn acquire() -> Result<Self, Error> {
        BUSY.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .map_err(|_| Error::Busy)?;
        let claim = Self;
        if OFFLINE.load(Ordering::Relaxed) {
            return Err(Error::Offline);
        }
        Ok(claim)
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

fn is_hda(device: PciDevice) -> bool {
    device.class_code == 0x04
        && (device.subclass == 0x03
            // Tiger Lake-LP, Alder Lake-P and Raptor Lake-P expose the
            // legacy HDA register set even with the multimedia audio class.
            || (device.subclass == 0x01
                && device.prog_if == 0
                && device.vendor_id == 0x8086
                && matches!(device.device_id, 0xa0c8 | 0x51c8 | 0x51ca)))
}

fn is_platform_controller(device: PciDevice) -> bool {
    // AMD's integrated analog HDA controller can be behind a PCI bridge.
    device.bus == 0 || (device.vendor_id == AMD_VENDOR_ID && device.device_id == 0x15e3)
}

pub fn controller_count() -> usize {
    let mut count = 0;
    pci::for_each_device(|device| count += usize::from(is_hda(device)));
    count
}

/// Play bounded interleaved stereo S16_LE PCM at 48 kHz. Finishes after a DMA
/// completion fence and a confirmed stop. The caller can release samples as
/// soon as they are copied to driver-owned pages.
pub fn play(samples: &[i16]) -> Result<Playback, Error> {
    if samples.is_empty() || samples.len() > MAX_SAMPLES || samples.len() % CHANNELS != 0 {
        return Err(Error::InvalidPcm);
    }
    let _claim = Claim::acquire()?;
    select(|device| controller::Controller::play(device, samples))
}

fn select<T>(mut open: impl FnMut(PciDevice) -> Result<T, Error>) -> Result<T, Error> {
    let snapshot = pci::snapshot();
    let mut last = Error::NoController;
    // Prefer the platform controller over discrete GPU HDMI controllers.
    for platform in [true, false] {
        for device in snapshot
            .devices
            .into_iter()
            .flatten()
            .filter(|dev| is_hda(*dev) && is_platform_controller(*dev) == platform)
        {
            let result = open(device);
            if OFFLINE.load(Ordering::Relaxed) {
                return Err(Error::Offline);
            }
            match result {
                Ok(report) => return Ok(report),
                Err(err @ (Error::NoOutput | Error::InvalidBar | Error::Timeout(_))) => last = err,
                Err(err) => return Err(err),
            }
        }
    }
    Err(last)
}

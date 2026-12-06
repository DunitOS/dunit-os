//! Intel-compatible High Definition Audio playback.
//!
//! Controller ownership is exclusive for an entire transfer, including codec
//! setup and shutdown. The driver never exposes DMA or codec verbs to clients.

mod codec;
mod controller;

use core::sync::atomic::{AtomicBool, Ordering};

use crate::drivers::pci::{self, PciDevice};

pub const RATE: usize = 48_000;
pub const CHANNELS: usize = 2;
pub(crate) const MAX_SAMPLES: usize = RATE * CHANNELS * 2;

static BUSY: AtomicBool = AtomicBool::new(false);
static OFFLINE: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Busy,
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

impl Drop for Claim {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

fn is_hda(device: PciDevice) -> bool {
    device.class_code == 0x04 && device.subclass == 0x03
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
    BUSY.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .map_err(|_| Error::Busy)?;
    let _claim = Claim;
    if OFFLINE.load(Ordering::Relaxed) {
        return Err(Error::Offline);
    }

    let snapshot = pci::snapshot();
    let mut last = Error::NoController;
    // Prefer the platform controller over discrete GPU HDMI controllers.
    for platform in [true, false] {
        for device in snapshot
            .devices
            .into_iter()
            .flatten()
            .filter(|dev| is_hda(*dev) && ((dev.bus == 0) == platform))
        {
            let result = controller::Controller::play(device, samples);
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

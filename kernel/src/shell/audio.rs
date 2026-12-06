use alloc::vec::Vec;
use core::fmt::Write;

use super::{write_usize, ShellSink, SinkWriter};
use crate::drivers::audio::{self, CHANNELS, MAX_SAMPLES, RATE};
use crate::fs::vfs::{self, FileType};

const FRAME_BYTES: usize = CHANNELS * core::mem::size_of::<i16>();

pub(super) fn run(out: &mut dyn ShellSink, args: &str) {
    let (action, path) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
    let samples = match (action, path.trim()) {
        ("", _) => {
            out.write_str("HDA controllers: ");
            write_usize(out, audio::controller_count());
            out.write_str("\n");
            return;
        }
        ("test", "") => tone(),
        ("play", path) if path.starts_with('/') => read_pcm(path),
        _ => {
            out.write_str("usage: audio [test | play /absolute/file.pcm]\n");
            return;
        }
    };

    let result = samples.and_then(|samples| audio::play(&samples).map_err(PlaybackError::Driver));
    let mut writer = SinkWriter { sink: out };
    match result {
        Ok(report) => {
            let p = report.device;
            let _ = writeln!(
                writer,
                "[HDA] PCM completed frames={} pci={:04x}:{:04x} {:02x}:{:02x}.{} codec={:08x} pin={:02x} dac={:02x}",
                report.frames, p.vendor_id, p.device_id, p.bus, p.device, p.function,
                report.codec_id, report.pin, report.converter,
            );
        }
        Err(PlaybackError::Driver(error)) => {
            let _ = writeln!(writer, "[HDA] PCM failed: {error:?}");
        }
        Err(PlaybackError::File(error)) => {
            let _ = writeln!(writer, "[HDA] PCM failed: {error:?}");
        }
        Err(PlaybackError::Format) => {
            let _ = writeln!(
                writer,
                "[HDA] PCM failed: expected 1 frame to 2 seconds of raw 48 kHz stereo S16_LE",
            );
        }
    }
}

enum PlaybackError {
    Driver(audio::Error),
    File(vfs::VfsError),
    Format,
}

fn sample_buffer(samples: usize) -> Result<Vec<i16>, PlaybackError> {
    let mut buffer = Vec::new();
    buffer
        .try_reserve_exact(samples)
        .map_err(|_| PlaybackError::Driver(audio::Error::OutOfMemory))?;
    Ok(buffer)
}

fn tone() -> Result<Vec<i16>, PlaybackError> {
    let frames = RATE / 2;
    let ramp_frames = RATE / 100;
    let mut samples = sample_buffer(frames * CHANNELS)?;
    for frame in 0..frames {
        let phase = (frame * 440 % RATE) as i32;
        let triangle = (phase - RATE as i32 / 2).abs() * 4 * 4096 / RATE as i32 - 4096;
        let gain = frame.min(frames - 1 - frame).min(ramp_frames);
        let sample = (triangle * gain as i32 / ramp_frames as i32) as i16;
        samples.extend_from_slice(&[sample; CHANNELS]);
    }
    Ok(samples)
}

fn read_pcm(path: &str) -> Result<Vec<i16>, PlaybackError> {
    let file = vfs::open_kernel_file("/", path).map_err(PlaybackError::File)?;
    let stat = file.stat().map_err(PlaybackError::File)?;
    if stat.file_type != FileType::File
        || stat.size == 0
        || stat.size % FRAME_BYTES != 0
        || stat.size / 2 > MAX_SAMPLES
    {
        return Err(PlaybackError::Format);
    }
    let mut samples = sample_buffer(stat.size / 2)?;
    let mut bytes = [0; 1024];
    let mut remaining = stat.size;
    while remaining != 0 {
        let length = remaining.min(bytes.len());
        let mut filled = 0;
        while filled < length {
            let read = file
                .read(&mut bytes[filled..length])
                .map_err(PlaybackError::File)?;
            if read == 0 {
                return Err(PlaybackError::File(vfs::VfsError::IoError));
            }
            filled += read;
        }
        samples.extend(
            bytes[..length]
                .chunks_exact(2)
                .map(|s| i16::from_le_bytes([s[0], s[1]])),
        );
        remaining -= length;
    }
    Ok(samples)
}

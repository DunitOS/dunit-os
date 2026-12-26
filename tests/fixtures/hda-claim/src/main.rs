#![no_std]
#![no_main]

use dunit::{errno, fs::OpenOptions, io::Write, time::{self, Duration, Instant}, Error, Result};

const RATE: usize = 48_000;
const FRAMES: usize = 120_000; // 2.5 seconds, more than three DMA ring wraps.
const CHUNK_FRAMES: usize = 1024;

fn remaining(started: Instant) -> Result<()> {
    if started.elapsed()? >= Duration::from_secs(12) { dunit::println!("[HDA-STREAM-FIXTURE] timeout")?; return Err(Error(errno::EIO)); }
    Ok(())
}

fn play(frequency: usize) -> Result<()> {
    let mut file = OpenOptions::new().write(true).open("/dev/audio")?;
    if !matches!(OpenOptions::new().write(true).open("/dev/audio"), Err(Error(errno::EBUSY))) {
        return Err(Error(errno::EIO));
    }
    let started = Instant::now()?;
    let mut bytes = [0u8; CHUNK_FRAMES * 4];
    let mut frame = 0;
    while frame < FRAMES {
        let count = CHUNK_FRAMES.min(FRAMES - frame);
        for i in 0..count {
            let index = frame + i;
            let phase = (index * frequency % RATE) as i32;
            let triangle = (phase - RATE as i32 / 2).abs() * 4 * 4096 / RATE as i32 - 4096;
            let ramp = RATE / 100;
            let gain = index.min(FRAMES - 1 - index).min(ramp) as i32;
            let sample = (triangle * gain / ramp as i32) as i16;
            let sample = sample.to_le_bytes();
            bytes[i*4..i*4+2].copy_from_slice(&sample);
            bytes[i*4+2..i*4+4].copy_from_slice(&sample);
        }
        let mut sent = 0;
        while sent < count * 4 {
            remaining(started)?;
            match file.write(&bytes[sent..count*4]) {
                Ok(n) if n != 0 && n % 4 == 0 && n <= count*4-sent => sent += n,
                Err(Error(errno::EAGAIN)) => time::sleep(Duration::from_millis(2))?,
                Err(e) => return Err(e),
                _ => return Err(Error(errno::EIO)),
            }
        }
        frame += count;
    }
    loop {
        remaining(started)?;
        match file.sync_all() {
            Ok(()) => break,
            Err(Error(errno::EAGAIN)) => time::sleep(Duration::from_millis(2))?,
            Err(error) => return Err(error),
        }
    }
    file.close()?;
    dunit::println!("[HDA-STREAM-FIXTURE] completed {} frames at {} Hz", frame, frequency)
}

#[dunit::main]
fn main() -> Result<()> {
    play(330)?;
    time::sleep(Duration::from_millis(300))?;
    play(550)?;
    Ok(())
}

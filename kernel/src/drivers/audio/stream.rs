//! Exclusive userspace PCM session. DMA pages never leave the controller.

use crate::{clock, sync::SpinLock};

use super::{controller::Controller, controller_count, select, Claim, Error, CHANNELS, RATE};

const FRAME_BYTES: usize = CHANNELS * core::mem::size_of::<i16>();
const PERIOD: usize = 4096;
const PERIODS: usize = 16;
const RING: usize = PERIOD * PERIODS;
const SAFE_LEAD: usize = 2 * PERIOD;
const START_LEAD: usize = RING / 2;
const RING_TIME_NS: u64 = (RING as u64 * 1_000_000_000) / (RATE * FRAME_BYTES) as u64;

static SESSION: SpinLock<Option<Result<Stream, Error>>> = SpinLock::new(None);

pub(crate) struct Output {
    _claim: Claim,
}

impl Output {
    pub(crate) fn open() -> Result<Self, Error> {
        if controller_count() == 0 {
            return Err(Error::NoController);
        }
        Ok(Self {
            _claim: Claim::acquire()?,
        })
    }

    pub(crate) fn write(&self, bytes: &[u8]) -> Result<usize, Error> {
        if bytes.len() % FRAME_BYTES != 0 {
            return Err(Error::InvalidPcm);
        }
        if bytes.is_empty() {
            return Ok(0);
        }
        match SESSION.lock().get_or_insert_with(Stream::new) {
            Ok(stream) => stream.write(bytes),
            Err(error) => Err(*error),
        }
    }

    pub(crate) fn drain(&self) -> Result<(), Error> {
        match SESSION.lock().as_mut() {
            Some(Ok(stream)) => stream.drain(),
            Some(Err(error)) => Err(*error),
            None => Ok(()),
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        let session = SESSION.lock().take();
        // Stop and release DMA before releasing the exclusive claim.
        drop(session);
    }
}

pub(crate) fn service() {
    if let Some(mut session) = SESSION.try_lock() {
        if let Some(Ok(stream)) = session.as_mut() {
            let _ = stream.advance();
        }
    }
}

struct Stream {
    controller: Controller,
    written: u64,
    consumed: u64,
    last_position: usize,
    last_poll: u64,
    last_progress: u64,
    running: bool,
    drain_target: Option<u64>,
    error: Option<Error>,
}

impl Stream {
    fn new() -> Result<Self, Error> {
        let (mut controller, _) = select(Controller::prepare)?;
        controller.configure_stream(&[PERIOD; PERIODS], None)?;
        Ok(Self {
            controller,
            written: 0,
            consumed: 0,
            last_position: 0,
            last_poll: 0,
            last_progress: 0,
            running: false,
            drain_target: None,
            error: None,
        })
    }

    fn start(&mut self) -> Result<(), Error> {
        if let Err(error) = self.controller.start_stream() {
            return self.fail(error);
        }
        self.running = true;
        self.last_poll = clock::monotonic_ns();
        self.last_progress = self.last_poll;
        Ok(())
    }

    fn fail(&mut self, error: Error) -> Result<(), Error> {
        self.controller.request_stop();
        self.running = false;
        self.error = Some(error);
        Err(error)
    }

    fn advance(&mut self) -> Result<(), Error> {
        if let Some(error) = self.error {
            return Err(error);
        }
        if !self.running {
            return Ok(());
        }
        let now = clock::monotonic_ns();
        // After a full ring time a modulo cursor cannot distinguish wraps.
        if now.saturating_sub(self.last_poll) >= RING_TIME_NS {
            return self.fail(Error::Timeout("audio cursor observation"));
        }
        self.last_poll = now;
        let position = match self.controller.position() {
            Ok(value) if value < RING && value % FRAME_BYTES == 0 => value,
            Ok(_) => return self.fail(Error::ControllerFault),
            Err(error) => return self.fail(error),
        };
        let advance = (position + RING - self.last_position) % RING;
        if advance == 0 {
            if now.saturating_sub(self.last_progress) >= 750_000_000 {
                return self.fail(Error::Timeout("audio DMA progress"));
            }
            return Ok(());
        }
        self.last_progress = now;
        self.last_position = position;

        let first_retired = self.consumed / PERIOD as u64;
        self.consumed += advance as u64;
        if let Some(target) = self.drain_target {
            if self.consumed >= target {
                self.controller.request_stop();
                self.running = false;
                return Ok(());
            }
        } else if self.consumed + PERIOD as u64 >= self.written {
            return self.fail(Error::Timeout("audio underrun"));
        }
        // Clear old periods after the link retires them. The producer and DMA
        // keep a two-period gap, so recycled samples cannot leak into silence.
        for period in first_retired..self.consumed / PERIOD as u64 {
            self.controller
                .clear_pcm((period % PERIODS as u64) as usize * PERIOD, PERIOD);
        }
        Ok(())
    }

    fn write(&mut self, bytes: &[u8]) -> Result<usize, Error> {
        self.advance()?;
        if self.drain_target.is_some() {
            return Err(Error::InvalidPcm);
        }
        let occupied = (self.written - self.consumed) as usize;
        let available = (RING - SAFE_LEAD).saturating_sub(occupied);
        let position = (self.written % RING as u64) as usize;
        let length = bytes.len().min(available).min(RING - position);
        if length == 0 {
            return Err(Error::WouldBlock);
        }
        self.controller.copy_pcm(position, &bytes[..length]);
        self.written += length as u64;
        if !self.running && self.written >= START_LEAD as u64 {
            self.start()?;
        }
        Ok(length)
    }

    fn drain(&mut self) -> Result<(), Error> {
        if self.drain_target.is_none() {
            if self.written == 0 {
                return Ok(());
            }
            self.drain_target = Some(self.written + SAFE_LEAD as u64);
            if !self.running {
                self.start()?;
            }
        }
        self.advance()?;
        if self.running {
            return Err(Error::WouldBlock);
        }
        self.controller.stop_stream()
    }
}

//! Exclusive userspace PCM session. DMA pages never leave the controller.

use crate::{clock, sync::SpinLock};

use super::cursor::{Cursor, FRAME_BYTES, PERIOD, PERIODS, RING, SAFE_LEAD};
use super::{controller::Controller, controller_count, select, Claim, Error};

const START_LEAD: usize = RING / 2;
// Drain additional zero-filled ring periods before global controller reset.
// This is not producer lead: the writer has already stopped and retired
// periods are cleared, allowing the codec FIFO to consume the true tail.
const DRAIN_SILENCE: usize = 4 * SAFE_LEAD;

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
    cursor: Cursor,
    running: bool,
    drain_target: Option<u64>,
    error: Option<Error>,
}

impl Stream {
    fn new() -> Result<Self, Error> {
        let (mut controller, _) = select(Controller::prepare)?;
        controller.configure_stream(&[PERIOD; PERIODS], None)?;
        controller.enable_position_buffer()?;
        Ok(Self {
            controller,
            written: 0,
            consumed: 0,
            cursor: Cursor::new(0),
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
        self.cursor = Cursor::new(clock::monotonic_ns());
        Ok(())
    }

    fn fail(&mut self, error: Error) -> Result<(), Error> {
        let status = self.controller.status();
        self.controller.request_stop();
        self.running = false;
        self.error = Some(error);
        let (dma, link) = self.controller.positions();
        crate::serial::write_record(|out| {
            let _ = write!(out,
                "[HDA] stream stopped: {error:?} sts={status:#04x} dma={dma} link={link} written={} consumed={}\r\n",
                self.written, self.consumed);
        });
        Err(error)
    }

    fn advance(&mut self) -> Result<(), Error> {
        if let Some(error) = self.error {
            return Err(error);
        }
        if !self.running {
            return Ok(());
        }
        if self.controller.stream_faulted() {
            return self.fail(Error::ControllerFault);
        }
        let (dma, link) = self.controller.positions();
        let Some(advance) = self.cursor.observe(dma, link, clock::monotonic_ns()) else {
            return self.fail(Error::Timeout("audio DMA position"));
        };
        if advance == 0 {
            return Ok(());
        }

        let first_retired = self.consumed / PERIOD as u64;
        self.consumed += advance as u64;
        if let Some(target) = self.drain_target {
            if self.consumed >= target {
                self.controller.request_stop();
                self.running = false;
                return Ok(());
            }
        } else if self.consumed + PERIOD as u64 >= self.written {
            return self.fail(Error::Underrun);
        }
        // Clear retired periods. The producer and DMA keep a two-period gap,
        // so recycled samples cannot leak into silence.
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
            self.drain_target = Some(self.written + DRAIN_SILENCE as u64);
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

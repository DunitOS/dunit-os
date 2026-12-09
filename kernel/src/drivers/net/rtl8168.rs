//! Polled Ethernet queue for RTL8168H/8111H XID 0x541.
use super::{
    packet::{Hardware, StartError},
    rings::{Counters, Error},
    rtl8168_rings::{Rings, BUFFER_BYTES},
    PciDevice,
};
use crate::clock::monotonic_ns;
use core::sync::atomic::{fence, Ordering};

#[path = "rtl8168_regs.rs"]
mod registers;
use registers::Registers;

const SYSTEM_ERROR: u16 = 1 << 15;
const RX_OVERFLOW: u16 = (1 << 6) | (1 << 4);

pub(super) fn probe(device: PciDevice) -> Option<([u8; 6], bool)> {
    registers::probe(device)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DmaState {
    Active,
    Retired,
    Quarantined,
}

pub(super) struct Controller {
    registers: Registers,
    rings: Rings,
    mac: [u8; 6],
    link_up: bool,
    failed: bool,
    state: DmaState,
}

impl Controller {
    pub(super) fn start(device: PciDevice) -> Result<Self, StartError> {
        let registers = Registers::open(device)?;
        let mac = registers.mac().ok_or(StartError::Device)?;
        if !registers.reset() {
            return Err(StartError::Quarantined);
        }
        let mut rings = Rings::allocate().ok_or(StartError::NoMemory)?;
        if !registers.initialize(
            mac,
            rings.rx_physical(),
            rings.tx_physical(),
            BUFFER_BYTES as u16,
        ) {
            return Err(if registers.reset() {
                StartError::Device
            } else {
                StartError::Quarantined
            });
        }
        rings.publish();
        let mut controller = Self {
            registers,
            rings,
            mac,
            link_up: false,
            failed: false,
            state: DmaState::Active,
        };
        if !controller.registers.bus_master(true) || !controller.registers.enable() {
            return Err(if controller.stop() {
                StartError::Device
            } else {
                StartError::Quarantined
            });
        }
        controller.link_up = controller.registers.link_up();
        Ok(controller)
    }

    fn fail(&mut self) {
        self.failed = true;
        if self.rings.tx_pending() {
            self.rings.tx_errors += 1;
        }
        let _ = self.registers.bus_master(false);
    }
}

impl Hardware for Controller {
    fn mac(&self) -> [u8; 6] {
        self.mac
    }
    fn link_up(&mut self) -> bool {
        !self.failed && self.registers.link_up()
    }
    fn failed(&self) -> bool {
        self.failed
    }
    fn counters(&self) -> &Counters {
        &self.rings.counters
    }
    fn rx_drops(&self) -> u64 {
        self.rings.counters.rx_dropped
    }
    fn tx_errors(&self) -> u64 {
        self.rings.tx_errors
    }
    fn tx_ready(&self) -> bool {
        !self.failed && self.link_up && self.rings.tx_ready()
    }
    fn rx_frame(&self, index: usize) -> Option<&[u8]> {
        self.rings.rx_frame(index)
    }
    fn consume_rx(&mut self, count: usize) {
        self.rings.consume_rx(count);
    }

    fn submit_packet(&mut self, frame: &[u8]) -> Result<(), Error> {
        if self.failed {
            return Err(Error::Completion);
        }
        if !self.link_up {
            return Err(Error::Full);
        }
        self.rings.submit(frame)?;
        fence(Ordering::SeqCst);
        self.registers.notify_tx();
        Ok(())
    }

    fn poll(&mut self) {
        let Some(status) = self.registers.interrupt_status() else {
            self.fail();
            return;
        };
        if status & SYSTEM_ERROR != 0 {
            self.fail();
            return;
        }
        self.rings.counters.rx_dropped += u64::from(status & RX_OVERFLOW != 0);
        self.link_up = self.registers.link_up();
        if !self.rings.reap_tx(monotonic_ns(), self.link_up) {
            self.fail();
            return;
        }
        self.rings.drain_rx();
        if self.link_up && self.rings.tx_pending() {
            // The MAC can lose a doorbell issued too close to the previous one.
            self.registers.notify_tx();
        }
    }

    fn stop(&mut self) -> bool {
        match self.state {
            DmaState::Retired => return true,
            DmaState::Quarantined => return false,
            DmaState::Active => {}
        }
        if !self.registers.reset() {
            self.state = DmaState::Quarantined;
            return false;
        }
        unsafe { self.rings.retire_after_reset() };
        self.state = DmaState::Retired;
        true
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

//! One low-level COM1 byte writer for early boot and runtime serial records.
//! No allocator, Rust globals or floating point are touched by early output.
use crate::arch::port::{hal_inb,hal_outb};
const BASE:u16=0x3f8;

#[no_mangle]
pub unsafe extern "C" fn serial_init(){
    hal_outb(BASE+1,0x00);
    hal_outb(BASE+3,0x80);
    hal_outb(BASE,0x03);
    hal_outb(BASE+1,0x00);
    hal_outb(BASE+3,0x03);
    hal_outb(BASE+2,0xc7);
    hal_outb(BASE+4,0x0b);
}

// Before the clock and IRQs are available, use an I/O poll budget, not a
// wall-time promise. At 38400 baud a character occupies about 260 us.
const TX_POLL_BUDGET: usize = 100_000;

pub(crate) struct Transmitter {
    stalled: bool,
}

impl Transmitter {
    pub(crate) const fn new() -> Self {
        Self { stalled: false }
    }
}

impl core::fmt::Write for Transmitter {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        for byte in text.bytes() {
            let polls = if self.stalled { 1 } else { TX_POLL_BUDGET };
            let mut ready = false;
            for _ in 0..polls {
                // SAFETY: this kernel writer owns the configured COM1 port.
                let status = unsafe { hal_inb(BASE + 5) };
                // All ones commonly means no peripheral responds. Don't
                // transmit or infer that a physical port exists in that case.
                if status == 0xff {
                    break;
                }
                if status & 0x20 != 0 {
                    ready = true;
                    break;
                }
                core::hint::spin_loop();
            }
            self.stalled = !ready;
            if !ready {
                // Drop the remainder. Future records probe once and resume
                // waiting normally if the transmitter recovers.
                return Err(core::fmt::Error);
            }
            unsafe { hal_outb(BASE, byte); }
        }
        Ok(())
    }
}

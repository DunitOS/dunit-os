//! Only the COM1 I/O boundary is mocked. No instructions access a hardware port.
use core::fmt::Write;
use std::cell::RefCell;
use std::collections::VecDeque;

#[derive(Default)]
struct Device {
    script: VecDeque<u8>,
    idle: u8,
    reads: usize,
    output: Vec<u8>,
}
thread_local! { static DEVICE: RefCell<Device> = RefCell::default(); }

#[path = "../src/arch/x86_64/uart.rs"]
mod uart;
mod arch {
    pub mod port {
        use crate::DEVICE;
        pub unsafe fn hal_inb(port: u16) -> u8 {
            assert_eq!(port, 0x3fd);
            DEVICE.with_borrow_mut(|d| {
                d.reads += 1;
                // Make a regression to infinite polling fail instead of hanging.
                assert!(d.reads < 1_000_000);
                d.script.pop_front().unwrap_or(d.idle)
            })
        }
        pub unsafe fn hal_outb(port: u16, value: u8) {
            assert_eq!(port, 0x3f8);
            DEVICE.with_borrow_mut(|d| d.output.push(value));
        }
    }
}
fn reset(script: &[u8], idle: u8) {
    DEVICE.with_borrow_mut(|d| *d = Device { script: script.iter().copied().collect(),
        idle, ..Device::default() });
}

#[test]
fn normal_bytes_and_delayed_ready_preserve_output() {
    reset(&[0x01, 0x00, 0x20], 0x60);
    assert!(uart::Transmitter::new().write_str("A\r\n").is_ok());
    DEVICE.with_borrow(|d| { assert_eq!(d.output, b"A\r\n"); assert_eq!(d.reads, 5); });
}

#[test]
fn stalled_drops_unwritten_suffix_then_reprobes_and_recovers() {
    reset(&[0x20], 0);
    let mut tx = uart::Transmitter::new();
    assert!(tx.write_str("ab").is_err());
    let reads = DEVICE.with_borrow(|d| { assert_eq!(d.output, b"a"); d.reads });
    assert!(tx.write_str("c").is_err());
    DEVICE.with_borrow_mut(|d| {
        assert_eq!(d.reads, reads + 1);
        assert_eq!(d.output, b"a");
        d.script = [0x60, 0, 0x20].into();
    });
    assert!(tx.write_str("de").is_ok());
    DEVICE.with_borrow(|d| assert_eq!(d.output, b"ade"));
}

#[test]
fn floating_bus_is_not_a_ready_uart() {
    reset(&[], 0xff);
    let mut tx = uart::Transmitter::new();
    assert!(tx.write_str("a").is_err());
    assert!(tx.write_str("b").is_err());
    DEVICE.with_borrow(|d| { assert!(d.output.is_empty()); assert_eq!(d.reads, 2); });
}

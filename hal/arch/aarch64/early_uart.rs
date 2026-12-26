//! Map precisely one firmware-described PL011 page as privileged device memory.
//! Only a direct root bus is supported until address translation for buses is
//! available. We deliberately do not assume that MMIO is present in the HHDM.
use crate::boot_frames::PAGE_SIZE;
use core::fmt;

pub(super) fn discover(blob: &[u8]) -> Option<usize> {
    let fdt = fdt::Fdt::new(blob).ok()?;
    let root = fdt.find_node("/")?;
    for child in root.children() {
        if !child
            .compatible()
            .is_some_and(|c| c.all().any(|id| id == "arm,pl011"))
        {
            continue;
        }
        if child
            .property("status")
            .is_some_and(|s| s.value != b"okay\0" && s.value != b"ok\0")
        {
            continue;
        }
        let reg = child.reg()?.next()?;
        if reg.size.is_some_and(|s| s >= PAGE_SIZE)
            && (reg.starting_address as usize).is_multiple_of(PAGE_SIZE)
        {
            return Some(reg.starting_address as usize);
        }
    }
    None
}

pub(super) struct Uart(*mut u32);

pub(super) const VA: usize = 0x10000;

// SAFETY: EL1 owns a live, validated Device mapping of the PL011 page at VA.
pub(super) unsafe fn mapped() -> Uart {
    Uart(VA as *mut u32)
}

impl fmt::Write for Uart {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for b in text.bytes() {
            if b == b'\n' {
                self.byte(b'\r')?;
            }
            self.byte(b)?;
        }
        Ok(())
    }
}
impl Uart {
    fn byte(&mut self, byte: u8) -> fmt::Result {
        // Firmware has initialized the console. Do not deadlock if disabled.
        for _ in 0..100_000 {
            unsafe {
                if self.0.add(0x18 / 4).read_volatile() & (1 << 5) == 0 {
                    self.0.write_volatile(u32::from(byte));
                    return Ok(());
                }
            }
            crate::arch::local_irq::relax();
        }
        Err(fmt::Error)
    }
}

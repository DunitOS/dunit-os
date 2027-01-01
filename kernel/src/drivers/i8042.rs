//! One firmware-derived gate for the existing legacy keyboard/mouse route.
//! Init runs before probing, unmasking interrupts or starting AP dispatch.
use core::sync::atomic::{AtomicBool, Ordering};

// Do not permit a legacy interrupt to probe before the FADT check.
static ALLOWED: AtomicBool = AtomicBool::new(false);

pub(super) fn init() {
    let observed = crate::acpi::i8042_present();
    ALLOWED.store(observed.unwrap_or(true), Ordering::Release);
    crate::serial_write(match observed {
        Some(true) => "[I8042] firmware reports present\r\n",
        Some(false) => "[I8042] firmware reports absent; legacy I/O skipped\r\n",
        None => "[I8042] firmware presence unknown; legacy route retained\r\n",
    });
}

pub(crate) fn allowed() -> bool {
    ALLOWED.load(Ordering::Acquire)
}

/// Initial legacy PIC masks. Preserve the PIT diagnostic policy and cascade;
/// only IRQ1 and IRQ12 are omitted when firmware says there is no controller.
pub(crate) const fn pic_masks(mask_pit: bool, legacy: bool) -> (u8, u8) {
    let master = if mask_pit { 0xf9 } else { 0xf8 };
    if legacy { (master, 0xef) } else { (master | 0x02, 0xff) }
}

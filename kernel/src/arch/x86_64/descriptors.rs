//! Pure x86 descriptor byte layout. Native programming is in the runtime
//! module; host tests exercise exactly the bytes used by LGDT/LIDT/LTR.
use core::mem::{align_of, offset_of, size_of};

pub(super) const KERNEL_CODE: u16 = 0x08;
pub(super) const KERNEL_DATA: u16 = 0x10;
pub(super) const TSS_SELECTOR: u16 = 0x28;
pub(super) const STACK_SIZE: usize = 16384;
pub(super) const IDT_COUNT: usize = 256;

pub(super) const fn segment(base: u64, limit: u32, access: u8, granularity: u8) -> u64 {
    ((limit as u64) & 0xffff)
        | ((base & 0xffff) << 16)
        | (((base >> 16) & 0xff) << 32)
        | ((access as u64) << 40)
        | ((((limit >> 16) & 0xf) as u64) << 48)
        | (((granularity & 0xf0) as u64) << 48)
        | (((base >> 24) & 0xff) << 56)
}
pub(super) const fn tss_gate(base: u64, limit: u32) -> [u64; 2] {
    [segment(base, limit, 0x89, 0), base >> 32]
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
pub(super) struct TablePointer {
    pub(super) limit: u16,
    pub(super) base: u64,
}
impl TablePointer {
    pub(super) const ZERO: Self = Self { limit: 0, base: 0 };
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
pub(super) struct Tss {
    reserved0: u32,
    pub(super) rsp0: u64,
    rsp1: u64,
    rsp2: u64,
    reserved1: u64,
    pub(super) ist1: u64,
    pub(super) ist2: u64,
    ist3: u64,
    ist4: u64,
    ist5: u64,
    ist6: u64,
    ist7: u64,
    reserved2: u64,
    reserved3: u16,
    pub(super) iomap_base: u16,
}
impl Tss {
    pub(super) const ZERO: Self = Self {
        reserved0: 0,
        rsp0: 0,
        rsp1: 0,
        rsp2: 0,
        reserved1: 0,
        ist1: 0,
        ist2: 0,
        ist3: 0,
        ist4: 0,
        ist5: 0,
        ist6: 0,
        ist7: 0,
        reserved2: 0,
        reserved3: 0,
        iomap_base: 0,
    };
}

#[repr(C, align(16))]
pub(super) struct InterruptStack(pub(super) [u8; STACK_SIZE]);
impl InterruptStack {
    const ZERO: Self = Self([0; STACK_SIZE]);
}
#[repr(C)]
pub(super) struct CpuGdt {
    pub(super) gdt: [u64; 7],
    pub(super) pointer: TablePointer,
    pub(super) tss: Tss,
    pub(super) irq_stack: InterruptStack,
    pub(super) df_stack: InterruptStack,
    pub(super) nmi_stack: InterruptStack,
}
impl CpuGdt {
    pub(super) const ZERO: Self = Self {
        gdt: [0; 7],
        pointer: TablePointer::ZERO,
        tss: Tss::ZERO,
        irq_stack: InterruptStack::ZERO,
        df_stack: InterruptStack::ZERO,
        nmi_stack: InterruptStack::ZERO,
    };
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
pub(super) struct IdtEntry {
    offset_low: u16,
    selector: u16,
    ist: u8,
    type_attr: u8,
    offset_middle: u16,
    offset_high: u32,
    zero: u32,
}
impl IdtEntry {
    pub(super) const ZERO: Self = Self {
        offset_low: 0,
        selector: 0,
        ist: 0,
        type_attr: 0,
        offset_middle: 0,
        offset_high: 0,
        zero: 0,
    };
    pub(super) const fn gate(handler: u64, selector: u16, flags: u8, ist: u8) -> Self {
        Self {
            offset_low: handler as u16,
            selector,
            ist,
            type_attr: flags,
            offset_middle: (handler >> 16) as u16,
            offset_high: (handler >> 32) as u32,
            zero: 0,
        }
    }
}
/// Preserve existing ring-0 interrupt gates and dedicated IST #DF/NMI stacks.
pub(super) const fn ist_for_vector(vector: usize) -> u8 {
    match vector {
        8 => 1,
        2 => 2,
        _ => 0,
    }
}

const _: () = {
    assert!(size_of::<TablePointer>() == 10 && offset_of!(TablePointer, base) == 2);
    assert!(size_of::<Tss>() == 104 && align_of::<Tss>() == 1);
    assert!(
        offset_of!(Tss, rsp0) == 4
            && offset_of!(Tss, ist1) == 36
            && offset_of!(Tss, ist2) == 44
            && offset_of!(Tss, iomap_base) == 102
    );
    assert!(align_of::<CpuGdt>() == 16 && size_of::<CpuGdt>() == 49328);
    assert!(
        offset_of!(CpuGdt, gdt) == 0
            && offset_of!(CpuGdt, pointer) == 56
            && offset_of!(CpuGdt, tss) == 66
            && offset_of!(CpuGdt, irq_stack) == 176
            && offset_of!(CpuGdt, df_stack) == 16560
            && offset_of!(CpuGdt, nmi_stack) == 32944
    );
    assert!(
        size_of::<IdtEntry>() == 16
            && offset_of!(IdtEntry, ist) == 4
            && offset_of!(IdtEntry, offset_high) == 8
            && offset_of!(IdtEntry, zero) == 12
    );
};

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn existing_x86_selectors_and_segments() {
        assert_eq!((KERNEL_CODE, KERNEL_DATA, TSS_SELECTOR), (0x08, 0x10, 0x28));
        assert_eq!(segment(0, 0xffff_ffff, 0x9a, 0xa0), 0x00af_9a00_0000_ffff);
        assert_eq!(segment(0, 0xffff_ffff, 0x92, 0xa0), 0x00af_9200_0000_ffff);
        assert_eq!(segment(0, 0xffff_ffff, 0xfa, 0xa0), 0x00af_fa00_0000_ffff);
        assert_eq!(segment(0, 0xffff_ffff, 0xf2, 0xa0), 0x00af_f200_0000_ffff);
    }
    #[test]
    fn tss_64_bit_base_and_limit() {
        assert_eq!(
            tss_gate(0x1234_5678_9abc_def0, 103),
            [0x9a00_89bc_def0_0067, 0x0000_0000_1234_5678]
        );
    }
    #[test]
    fn idt_gate_byte_order_flags_and_ist() {
        let entry = IdtEntry::gate(0x1234_5678_9abc_def0, KERNEL_CODE, 0x8e, ist_for_vector(8));
        let bytes: [u8; 16] = unsafe { core::mem::transmute(entry) };
        assert_eq!(
            bytes,
            [0xf0, 0xde, 8, 0, 1, 0x8e, 0xbc, 0x9a, 0x78, 0x56, 0x34, 0x12, 0, 0, 0, 0]
        );
        for v in 0..IDT_COUNT {
            assert_eq!(
                ist_for_vector(v),
                match v {
                    2 => 2,
                    8 => 1,
                    _ => 0,
                }
            );
        }
    }
    #[test]
    fn native_table_pointer_and_c_abi_size() {
        let table = TablePointer {
            limit: 55,
            base: 0x1234_5678_9abc_def0,
        };
        let raw: [u8; 10] = unsafe { core::mem::transmute(table) };
        assert_eq!(raw, [55, 0, 0xf0, 0xde, 0xbc, 0x9a, 0x78, 0x56, 0x34, 0x12]);
        assert_eq!(size_of::<CpuGdt>(), 49328);
        assert_eq!(size_of::<Tss>(), 104);
        assert_eq!(offset_of!(CpuGdt, nmi_stack), 32944);
    }
}

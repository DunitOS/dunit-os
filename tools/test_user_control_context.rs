#![allow(dead_code)]
#[path = "../kernel/src/arch/aarch64/user_context.rs"]
mod arm;
#[path = "../kernel/src/task_context.rs"]
mod task_context;
#[path = "../kernel/src/arch/x86_64/user_context.rs"]
mod x86;
use task_context::{UserControlContext, UserLocation};
fn roundtrip(context: &mut impl UserControlContext) {
    let location = UserLocation::new(0x1234, 0x7654);
    context.set_location(location);
    assert_eq!(context.location(), location);
    assert!(context.location().has_entry_and_stack());
    context.set_result_bits((-38i64) as u64);
    assert_eq!(context.location(), location);
    context.set_location(UserLocation::new(location.pc, 0));
    assert!(!context.location().has_entry_and_stack());
}
#[test]
fn exact_distinct_context_layouts_and_raw_result() {
    let mut x = x86::CpuContext::new();
    let mut a = arm::ExceptionFrame::new_user(0x200000, 0x300000, [1, 2, 3, 4, 5, 6]);
    x.rbx = 0xdead_beef;
    x.rflags = 0x646;
    a.x[8] = u64::MAX;
    a.x[30] = 0xdead_beef;
    a.spsr = 0x80000340;
    roundtrip(&mut x);
    roundtrip(&mut a);
    assert_eq!(x.rax, (-38i64) as u64);
    assert_eq!(a.x[0], x.rax);
    assert_eq!((x.rbx, x.rflags), (0xdead_beef, 0x646));
    assert_eq!(
        (a.x[8], a.x[30], a.spsr),
        (u64::MAX, 0xdead_beef, 0x80000340)
    );
    assert_eq!(a.x[1..6], [2, 3, 4, 5, 6]);
    assert_eq!(core::mem::size_of::<x86::CpuContext>(), 144);
    assert_eq!(core::mem::size_of::<x86::InterruptFrame>(), 176);
    assert_eq!(core::mem::size_of::<arm::ExceptionFrame>(), 832);
}
#[test]
fn saved_irq_frame_copies_all_gprs_flags_and_pc_sp() {
    let frame = x86::InterruptFrame {
        r15: 15,
        r14: 14,
        r13: 13,
        r12: 12,
        r11: 11,
        r10: 10,
        r9: 9,
        r8: 8,
        rbp: 6,
        rdi: 5,
        rsi: 4,
        rdx: 3,
        rcx: 2,
        rbx: 1,
        rax: 0xab,
        int_no: 242,
        err_code: 0xdead,
        rip: 0x1234,
        cs: 0x1b,
        rflags: 0x646,
        rsp: 0x8120,
        ss: 0x23,
    };
    let c = x86::CpuContext::from_interrupt(&frame);
    let words: [u64; 18] = unsafe { core::mem::transmute(c) };
    assert_eq!(
        words,
        [0xab, 1, 2, 3, 4, 5, 6, 0x8120, 8, 9, 10, 11, 12, 13, 14, 15, 0x1234, 0x646]
    );
}
#[test]
fn x86_fpu_buffer_snapshot_reset_exact_and_object_distinct() {
    let first = x86::FpuState::new();
    let second = x86::FpuState::new();
    assert_ne!(first.as_mut_ptr(), second.as_mut_ptr());
    let mut expected = [0u8; 512];
    expected[0] = 0x7f;
    expected[1] = 3;
    expected[24] = 0x80;
    expected[25] = 0x1f;
    unsafe {
        assert_eq!(first.snapshot(), expected);
        first.replace(&[0x5a; 512]);
        assert_eq!(first.snapshot(), [0x5a; 512]);
        assert_eq!(second.snapshot(), expected);
        first.reset();
        assert_eq!(first.snapshot(), expected);
    }
    assert_eq!(core::mem::align_of::<x86::FpuState>(), 16);
}

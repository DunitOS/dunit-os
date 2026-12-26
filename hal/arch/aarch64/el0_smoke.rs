//! Private external ARM64 ELF execution fixtures. This is deliberately not
//! the native OS syscall dispatcher or a task-admission policy layer.
use super::{
    archive_handoff,
    early_irq::Watchdog,
    mmu::{self, Mmu, Probe, UserAccess},
    user_space::{
        UserAddressSpace, GUARD_START, MAX_IMAGE_BYTES, STACK_START, STACK_TOP, USER_END,
        USER_START,
    },
};
use crate::{
    arch::vectors::{self, ExceptionFrame, TrapKind},
    elf_decoder::{Architecture, ElfDecoder},
    initial_stack::{self, StackAbi, StackImage, StackRandom},
    pmm_pool::PhysicalMemoryManager,
};
use core::fmt::Write;
use limine::memory_map::Entry;

// Values come from the existing abi/syscalls.abi and abi/errno.abi. No new
// syscall, ABI number, or process service is published by this fixture.
const EXIT: u64 = 0;
const ENOSYS: u64 = (-38i64) as u64;
const EXPECTED_ARGS: [u64; 6] = [
    0x1122334455667788,
    0x2233445566778899,
    0x33445566778899aa,
    0x445566778899aabb,
    0x5566778899aabbcc,
    0x66778899aabbccdd,
];
#[derive(Clone, Copy)]
enum Expected {
    Svc,
    Fault,
    Timeout,
    Stack,
}

fn trial(
    data: &[u8],
    expected: Expected,
    pool: &PhysicalMemoryManager,
    kernel: &Mmu<'_>,
    hhdm: usize,
    uart: &mut impl Write,
) -> Option<()> {
    let before = pool.available_memory();
    let decoder = ElfDecoder::parse(data, Architecture::Aarch64).ok()?;
    let plan = decoder
        .bounded_static_plan(
            USER_START..USER_END,
            STACK_START..STACK_TOP,
            MAX_IMAGE_BYTES,
        )
        .ok()?;
    let mut space = unsafe { UserAddressSpace::load_static(pool, hhdm, &plan)? };
    if space.page(plan.entry())?.1 != UserAccess::ReadExecute
        || space.page(STACK_TOP - 1)?.1 != UserAccess::ReadWrite
        || space.page(GUARD_START).is_some()
        || space.page(super::early_uart::VA).is_some()
    {
        return None;
    }
    let mut frame = if matches!(expected, Expected::Stack) {
        let args = [b"el0-stack".as_slice(), b"alpha", b""];
        let env = [b"DUNIT_PROOF=stack".as_slice()];
        let stack = initial_stack::plan(
            plan.stack(),
            StackAbi::Aarch64,
            StackImage {
                entry: plan.entry(),
                phent: decoder.header().phentsize,
                phnum: decoder.header().phnum,
                mapped_phdr: plan.program_headers().mapped_address,
                header_bytes: plan.program_headers().bytes,
                interpreter_base: None,
            },
            &args,
            &env,
            StackRandom::EarlyStaticNoLibc,
        )
        .ok()?;
        let regs = stack
            .write_to(
                &mut space,
                |space, range| {
                    // All stack pages are verified before the first byte is copied.
                    // This entire user root is detached and will be destroyed on
                    // any write/preflight failure.
                    for page in ((range.start & !4095)..range.end).step_by(4096) {
                        if space.page(page).map(|p| p.1) != Some(UserAccess::ReadWrite) {
                            return Err(());
                        }
                    }
                    Ok(())
                },
                |space, address, bytes| space.copy_to_user(address, bytes).ok_or(()),
            )
            .ok()?;
        ExceptionFrame::new_user(
            plan.entry(),
            regs.rsp,
            [
                regs.argc as u64,
                regs.argv as u64,
                regs.envp as u64,
                0,
                0,
                0,
            ],
        )
    } else {
        ExceptionFrame::new_user(plan.entry(), STACK_TOP, [0; 6])
    };
    let watchdog = Watchdog::arm()?;
    let mut unknown = false;
    let mut done = false;
    for _ in 0..4 {
        if space.page(frame.elr as usize)?.1 != UserAccess::ReadExecute
            || space.page((frame.sp_el0 as usize).checked_sub(1)?)?.1 != UserAccess::ReadWrite
        {
            return None;
        }
        let trap = unsafe { vectors::run_el0(&mut frame, space.root(), kernel.root())? };
        match trap {
            TrapKind::Irq => {
                watchdog.consume_irq(&mut frame)?;
                if !matches!(expected, Expected::Timeout) {
                    return None;
                }
                writeln!(
                    uart,
                    "[Green Tea] ARM EL0 watchdog IRQ caught; kernel root restored"
                )
                .ok()?;
                done = true;
                break;
            }
            TrapKind::Sync => {
                let ec = (frame.esr >> 26) & 0x3f;
                if frame.spsr & 0xf != 0 {
                    return None;
                }
                if ec == 0x15
                    && frame.esr & 0xffff == 0
                    && matches!(expected, Expected::Stack)
                    && frame.x[8] == EXIT
                    && frame.x[0] == 43
                {
                    writeln!(uart, "[Green Tea] ARM EL0 initial stack: libdunit argc/argv/envp/auxv/PHDR readback Exit(43); AAPCS64 SP aligned").ok()?;
                    done = true;
                    break;
                }
                if ec == 0x15 && frame.esr & 0xffff == 0 && matches!(expected, Expected::Svc) {
                    let nr = frame.x[8];
                    if !unknown && nr == u64::MAX && frame.x[..6] == EXPECTED_ARGS {
                        // This is a private unsupported-call fixture; only x0
                        // changes. All other architectural state is returned
                        // to the user on the next ERET.
                        frame.x[0] = ENOSYS;
                        unknown = true;
                        writeln!(
                            uart,
                            "[Green Tea] ARM EL0 SVC #0: x8={:#x} six args exact; ENOSYS",
                            nr
                        )
                        .ok()?;
                        continue;
                    }
                    if unknown && nr == EXIT && frame.x[0] == 42 {
                        writeln!(
                            uart,
                            "[Green Tea] ARM EL0 Exit(42) captured; preserved SVC continuation"
                        )
                        .ok()?;
                        done = true;
                        break;
                    }
                    return None;
                }
                // The independent fault program tries the low, privileged
                // UART address. A lower-EL read translation fault must return
                // to the kernel, never access the mapping in its boot root.
                let fsc = frame.esr & 0x3f;
                if matches!(expected, Expected::Fault)
                    && ec == 0x24
                    && (4..=7).contains(&fsc)
                    && frame.esr & ((1 << 10) | (1 << 6)) == 0
                    && frame.far == super::early_uart::VA as u64
                {
                    writeln!(
                        uart,
                        "[Green Tea] ARM EL0 protected device fault contained: ESR={:#x} FAR={:#x}",
                        frame.esr, frame.far
                    )
                    .ok()?;
                    done = true;
                    break;
                }
                let _ = writeln!(
                    uart,
                    "[ARM-EL0-FAIL] sync ESR={:#x} FAR={:#x} x8={:#x} x0={:#x} ELR={:#x}",
                    frame.esr, frame.far, frame.x[8], frame.x[0], frame.elr
                );
                return None;
            }
            _ => return None,
        }
    }
    // Both watchdog MMIO and PMM teardown execute only after run_el0
    // returned through the exact boot-root continuation.
    drop(watchdog);
    drop(space);
    if !done || pool.available_memory() != before {
        return None;
    }
    Some(())
}
pub(super) fn run(
    entries: &[&Entry],
    pool: &PhysicalMemoryManager,
    kernel: &Mmu<'_>,
    hhdm: usize,
    uart: &mut impl Write,
) -> Option<()> {
    let get = |label: &[u8]| {
        archive_handoff::probe_module(label, entries, hhdm, |va, pa, len| {
            mmu::translated(va, pa, len, Probe::El1Read)
        })
        .ok()
        .flatten()
    };
    let svc = get(b"dunit-el0-probe")?;
    let fault = get(b"dunit-el0-fault")?;
    let timeout = get(b"dunit-el0-timeout")?;
    trial(svc, Expected::Svc, pool, kernel, hhdm, uart)?;
    trial(fault, Expected::Fault, pool, kernel, hhdm, uart)?;
    trial(timeout, Expected::Timeout, pool, kernel, hhdm, uart)?;
    // Optional fourth bootloader-tagged private fixture. An invalid module
    // is an error, not silently treated as an absent test.
    let stack = archive_handoff::probe_module(b"dunit-el0-stack", entries, hhdm, |va, pa, len| {
        mmu::translated(va, pa, len, Probe::El1Read)
    })
    .ok()?;
    if let Some(data) = stack {
        trial(data, Expected::Stack, pool, kernel, hhdm, uart)?;
    }
    trial(svc, Expected::Svc, pool, kernel, hhdm, uart)?;
    writeln!(
        uart,
        "[Green Tea] ARM EL0 fixture proof: SVC/resume/fault/timeout/reentry/reclaim; no scheduler"
    )
    .ok()
}

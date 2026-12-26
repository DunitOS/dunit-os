//! Explicit private two-app parent/child wait qualification. Both actual
//! native ELF resource sets are loaded by the normal scoped Minimal loader
//! and admitted into one bounded registry before entering EL0. No Spawn,
//! global Process table, scheduler policy, inheritance or reparenting.
use super::{
    load_app, print_capture, stream_read, stream_write, Mmu, PhysicalMemoryManager, RegisteredApp,
    Selection, PAGE_SIZE, USER_START,
};
use crate::{
    arch::vectors::{self, SwitchScope, TrapKind},
    bootstrap::{early_irq::Watchdog, mmu::UserAccess},
    fs::vfs,
    native_call::{
        numbers::{Syscall, EAGAIN, ECHILD, EFAULT},
        CallSite,
    },
    native_mmap::MmapRequest,
    native_wait_status::{ChildWaitError, WaitStatus},
    runnable_queue::{ReadyPreference, RunnableQueue},
    task_context::UserControlContext,
    task_identity::TaskIdentity,
    user_vm::UserBounds,
};
use core::fmt::Write;

const SLOTS: usize = 2;
const MAX_STEPS: usize = 256;
const SLICE_MS: u64 = 5;

#[derive(Default)]
struct Counts {
    returns: u32,
    reads: u32,
    writes: u32,
    pending: u32,
    missing: u32,
    invalid: u32,
    invalid_ready: u32,
    consumed: u32,
    consumed_id: Option<TaskIdentity>,
    consumed_code: Option<i32>,
}

fn status_writable(app: &RegisteredApp<'_>, address: u64) -> bool {
    usize::try_from(address)
        .ok()
        .and_then(|a| UserBounds::new(USER_START).span(a, WaitStatus::SIZE))
        .is_some_and(|span| {
            span.pages()
                .all(|p| app.space.page(p).map(|p| p.1) == Some(UserAccess::ReadWrite))
        })
}

/// Existing ABI16, nonblocking. Like x86, check the full status output
/// before result selection. The private CPU is exclusive, so copy the
/// complete status to the authenticated parent's inactive root and only
/// then consume the exact observed result. EFAULT cannot lose the child.
fn wait_current(
    scope: &mut SwitchScope<'_, RegisteredApp<'_>>,
    args: [u64; 6],
    counts: &mut Counts,
    uart: &mut impl Write,
) -> Option<i64> {
    let parent = scope.returned_identity()?;
    // Existing native WaitProcess argument is u32 (as on x86).
    let requested = args[0] as u32;
    let valid = status_writable(scope.returned_resources_mut(parent)?, args[1]);
    if !valid {
        counts.invalid = counts.invalid.checked_add(1)?;
        // Private evidence only: the syscall still returns the exact
        // preflight error, never reveals existence through its result.
        if let Ok(terminal) = scope.child_exit_for_current(requested) {
            counts.invalid_ready = counts.invalid_ready.checked_add(1)?;
            writeln!(
                uart,
                "[ARM-WAIT-EFAULT] parent={} child={} terminal result retained",
                parent.raw(),
                terminal.id.raw()
            )
            .ok()?;
        }
        return Some(EFAULT);
    }
    let report = match scope.child_exit_for_current(requested) {
        Ok(report) => report,
        Err(ChildWaitError::NotReady) => {
            counts.pending = counts.pending.checked_add(1)?;
            return Some(EAGAIN);
        }
        Err(ChildWaitError::NoChild) => {
            counts.missing = counts.missing.checked_add(1)?;
            return Some(ECHILD);
        }
    };
    let status = WaitStatus {
        kind: 0,
        code: report.code,
    };
    let address = usize::try_from(args[1]).ok()?;
    if scope
        .returned_resources_mut(parent)?
        .space
        .copy_to_user(address, &status.bytes())
        .is_none()
    {
        counts.invalid = counts.invalid.checked_add(1)?;
        counts.invalid_ready = counts.invalid_ready.checked_add(1)?;
        return Some(EFAULT);
    }
    // Same selected Returned parent, same actual terminal report, no
    // concurrent registry mutation; perform the one-shot consume.
    if scope.consume_child_exit_for_current(report) != Some(report) {
        return None;
    }
    counts.consumed = counts.consumed.checked_add(1)?;
    counts.consumed_id = Some(report.id);
    counts.consumed_code = Some(report.code);
    writeln!(uart,"[ARM-WAIT-RESULT] parent={} child={} kind={} code={}; copied checked status before exact consume",
        parent.raw(),report.id.raw(),status.kind,status.code).ok()?;
    Some(i64::from(u32::try_from(report.id.raw()).ok()?))
}

pub(crate) fn run(
    parent_selection: Selection<'_>,
    child_selection: Selection<'_>,
    pool: &PhysicalMemoryManager,
    kernel: &Mmu<'_>,
    hhdm: usize,
    uart: &mut impl Write,
) -> Option<()> {
    let mut session = vectors::SwitchSession::acquire()?;
    let mut queue = RunnableQueue::new();
    queue.try_reserve_limit(SLOTS)?;
    let free_before = pool.available_memory();
    let heap_before = crate::allocator::heap_stats().total_bytes;
    let opens_before = vfs::get_vfs()?.open_file_count();
    let handles_before = vfs::root_memfs_stats().open_handles;
    let parent_app = load_app(parent_selection, None, pool, hhdm)?;
    let child_app = load_app(child_selection, None, pool, hhdm)?;
    let roots = [parent_app.app.space.root(), child_app.app.space.root()];
    if roots[0] == roots[1]
        || parent_app.app.space.page(super::STACK_TOP - PAGE_SIZE)?.0
            == child_app.app.space.page(super::STACK_TOP - PAGE_SIZE)?.0
    {
        return None;
    }

    let mut scope = session.scope();
    let parent = scope.prepare(parent_app.app)?;
    let child = scope.prepare_child(parent, child_app.app)?;
    u32::try_from(parent.raw()).ok()?;
    u32::try_from(child.raw()).ok()?;
    if parent == child {
        return None;
    }
    let ids = [parent, child];
    writeln!(
        uart,
        "[ARM-WAIT-OWNER] prepared parent={} child={} roots={:#x}/{:#x}",
        parent.raw(),
        child.raw(),
        roots[0],
        roots[1]
    )
    .ok()?;
    for id in ids {
        scope.publish_prepared(id)?;
        queue.try_enqueue_bounded(id, ReadyPreference::default(), SLOTS)?;
    }
    let mut stats: [Counts; SLOTS] = core::array::from_fn(|_| Counts::default());
    let mut remaining = SLOTS;
    let mut child_report = None;
    let mut parent_report = None;
    for _ in 0..MAX_STEPS {
        if remaining == 0 {
            break;
        }
        let candidate = queue.next_candidate(0, None)?;
        let id = candidate.id;
        let slot = ids.iter().position(|key| *key == id)?;
        if !scope.ready(id)
            || !queue.remove_candidate(candidate)
            || queue.contains(candidate)
            || !scope.resources(id)?.valid_context(roots[slot])
        {
            return None;
        }
        let watchdog = Watchdog::arm_slice(SLICE_MS)?;
        let trap = unsafe { vectors::run_el0_switch(&mut scope, id, kernel.root())? };
        if scope.returned_identity() != Some(id) {
            return None;
        }
        stats[slot].returns = stats[slot].returns.checked_add(1)?;
        if trap == TrapKind::Irq {
            watchdog.consume_irq(&mut scope.returned_resources_mut(id)?.frame)?;
            drop(watchdog);
            scope.publish_ready(id)?;
            queue.try_enqueue_bounded(id, ReadyPreference::default(), SLOTS)?;
            continue;
        }
        if trap != TrapKind::Sync {
            return None;
        }
        let site = {
            let app = scope.returned_resources_mut(id)?;
            let frame = &app.frame;
            let site = CallSite::arm_svc(frame.esr, frame.spsr, frame.elr, frame.sp_el0, &frame.x)?;
            if app.space.page(site.instruction_pc as usize)?.1 != UserAccess::ReadExecute {
                return None;
            }
            site
        };
        let args = site.call.args();
        if site.call.decode() == Some(Syscall::Exit) {
            let code = args[0] as i32;
            scope.close_selected(id, code)?;
            if scope.exit_snapshot(id).is_some() || scope.consume_exit(id).is_some() {
                return None;
            }
            drop(watchdog);
            let app = scope.retiring_resources_mut(id)?;
            let (out, err) = app.capture_and_close()?;
            if stats[slot].reads == 0 || stats[slot].writes == 0 || app.arena.mappings == 0 {
                return None;
            }
            // Real registered descriptor set and root/context drop while
            // the selected Dead owner is still fenced.
            let report = scope.finish_retirement(id)?;
            if report.id != id
                || report.code != code
                || report.lifecycle.returns != stats[slot].returns
                || report.lifecycle.resumes.checked_add(1)? != report.lifecycle.returns
                || scope.exit_snapshot(id) != Some(report)
            {
                return None;
            }
            writeln!(uart,"[ARM-WAIT-OWNER] retired id={} role={} Exit({}); actual root/frame/streams/cwd released, status retained",
                id.raw(),if id==child {"child"}else{"parent"},code).ok()?;
            print_capture(uart, "stdout", &out)?;
            print_capture(uart, "stderr", &err)?;
            if id == child {
                if scope.consume_exit(id).is_some() || child_report.is_some() {
                    return None;
                }
                child_report = Some(report); // only selected actual parent can consume this
            } else {
                if scope.exit_snapshot(child).is_some()
                    || child_report.is_none()
                    || scope.consume_exit(id) != Some(report)
                    || parent_report.is_some()
                {
                    return None;
                }
                parent_report = Some(report);
            }
            remaining -= 1;
            continue;
        }

        // WaitProcess needs registry authority and the selected returned
        // resource separately. Other calls reuse actual existing SDK
        // service implementations, not a second fake stream or VM layer.
        let result = if site.call.decode() == Some(Syscall::WaitProcess) {
            wait_current(&mut scope, args, &mut stats[slot], uart)?
        } else {
            let app = scope.returned_resources_mut(id)?;
            match site.call.decode() {
                Some(Syscall::GetPid) => i64::from(u32::try_from(id.raw()).ok()?),
                Some(Syscall::Read) => {
                    stats[slot].reads = stats[slot].reads.checked_add(1)?;
                    stream_read(&mut app.space, &app.streams, args)
                }
                Some(Syscall::Write) => {
                    stats[slot].writes = stats[slot].writes.checked_add(1)?;
                    stream_write(&app.space, &mut app.streams, args)
                }
                Some(Syscall::GetCwd) => app.directory.current.report(args[1] as usize, |bytes| {
                    app.space
                        .copy_to_user(args[0] as usize, bytes)
                        .ok_or(EFAULT)
                }),
                Some(Syscall::Mmap) => MmapRequest::validate(
                    args[0] as usize,
                    args[1] as usize,
                    args[2] as u32,
                    args[3] as u32,
                )
                .and_then(|request| app.arena.map(&mut app.space, request))
                .unwrap_or_else(|e| e),
                Some(Syscall::Yield) => 0,
                _ => {
                    writeln!(
                        uart,
                        "[ARM-WAIT-FAIL] unsupported private fixture call {}",
                        site.call.number()
                    )
                    .ok()?;
                    return None;
                }
            }
        };
        scope
            .returned_resources_mut(id)?
            .frame
            .set_result_bits(result as u64);
        drop(watchdog);
        scope.publish_ready(id)?;
        queue.try_enqueue_bounded(id, ReadyPreference::default(), SLOTS)?;
    }

    let child_report = child_report?;
    let parent_report = parent_report?;
    if remaining != 0
        || !scope.retired()
        || queue.len() != 0
        || parent_report.code != 0
        || stats[0].pending == 0
        || stats[0].missing < 3
        || stats[0].invalid_ready == 0
        || stats[0].consumed != 1
        || stats[0].consumed_id != Some(child)
        || stats[0].consumed_code != Some(child_report.code)
        || stats[1].missing == 0
        || stats[1].consumed != 0
        || vfs::get_vfs()?.open_file_count() != opens_before
        || vfs::root_memfs_stats().open_handles != handles_before
    {
        return None;
    }
    let growth = crate::allocator::heap_stats()
        .total_bytes
        .checked_sub(heap_before)
        .and_then(|g| usize::try_from(g).ok())?;
    if growth % PAGE_SIZE != 0 || free_before.checked_sub(growth) != Some(pool.available_memory()) {
        return None;
    }
    writeln!(uart,"[Green Tea] ARM private child wait: ids={}/{} EAGAIN={} ECHILD={}/{} EFAULT={} retained={} exact consumed=1 status=0/{}; actual owner resources reclaimed, no Spawn or scheduler",
        parent.raw(),child.raw(),stats[0].pending,stats[0].missing,stats[1].missing,stats[0].invalid,stats[0].invalid_ready,child_report.code).ok()
}

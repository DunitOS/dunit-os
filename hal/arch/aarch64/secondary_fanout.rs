//! Bounded simultaneous AP readiness and directed IPI fanout. All roots,
//! physical contexts/stacks and matching BSP handshake aliases are distinct
//! and retained before submitting any CPU_ON. No normal SMP scheduler/heap
//! or cross-CPU task dispatch is admitted by this private qualification.
use super::*;
use crate::pmm_pool::PhysicalAddress;
use secondary_mmu::ApRoots;
#[cfg(feature = "arm-secondary-atomic-probe")]
#[path = "secondary_contention.rs"]
mod contention;
#[cfg(feature = "arm-secondary-mailbox-probe")]
#[path = "secondary_mailbox.rs"]
mod mailbox;
const MAX_APS: usize = MAX_CPUS - 1;
#[cfg(feature = "arm-secondary-mailbox-probe")]
const MAILBOX_ROUNDS: u64 = secondary_compute::ROUNDS;
#[cfg(not(feature = "arm-secondary-mailbox-probe"))]
const MAILBOX_ROUNDS: u64 = 0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Prepared,
    Submitted,
    Off,
    Uncertain,
}
struct Job<'p> {
    target: u64,
    arena: PhysicalAddress,
    va: usize,
    handshake_va: usize,
    cookie: u64,
    sender: u64,
    roots: Option<ApRoots<'p>>,
    root_pair: (usize, usize),
    #[cfg(feature = "arm-secondary-el0-probe")]
    user_identity: Option<(usize,usize,usize)>,
    result: i32,
    phase: Phase,
    transition: PowerTransition,
    mask: Option<u64>,
    sent: bool,
}
impl<'p> Job<'p> {
    #[allow(clippy::too_many_arguments)]
    fn prepare(
        pool: &'p PhysicalMemoryManager,
        hhdm: usize,
        kernel: &mut Mmu<'_>,
        method: Conduit,
        target: u64,
        entry: usize,
        gic: SecondaryGic,
        local: usize,
        index: usize,
        wait_ticks: u64,
        mailbox_rounds: u64,
        tlbi: bool,
        shared: Option<secondary_mmu::SharedSpec>,
    ) -> Option<Self> {
        if index >= MAX_APS || affinity_info(method, target) != OFF {
            return None;
        }
        let handshake_va = HANDSHAKE_BSP_VA.checked_add(index * PAGE_SIZE)?;
        if handshake_va >= 0x30000 || translate(handshake_va, Probe::El1Read).is_some() {
            return None;
        }
        let sender = bsp_sender(gic)?;
        if wait_ticks == 0
            || wait_ticks > frequency().checked_mul(5)?
            || mailbox_rounds > MAILBOX_ROUNDS
        {
            return None;
        }
        let arena = pool.alloc_contiguous_below(PAGES, 1usize << 48)?;
        let phys = arena.as_usize();
        let result = (|| {
            let va = hhdm
                .checked_add(phys)
                .filter(|v| translated(*v, phys, PAGES * PAGE_SIZE, Probe::El1Write))?;
            let mut context = make_context(
                method,
                target,
                gic,
                local,
                phys.checked_add(2 * PAGE_SIZE)?,
                0x44554e4954415000u64 ^ target,
            );
            context.ipi_wait_ticks = wait_ticks;
            context.mailbox_rounds = mailbox_rounds;
            context.async_irq_mode = cfg!(feature = "arm-secondary-async-irq-probe") as u64;
            let roots = ApRoots::prepare(
                pool,
                hhdm,
                entry,
                secondary_entry::extent().1 - secondary_entry::extent().0,
                phys,
                gic,
                local,
                tlbi.then_some(target),
                shared,
            )?;
            let root_pair = roots.roots();
            #[cfg(feature = "arm-secondary-el0-probe")]
            let user_identity=roots.user_identity();
            roots.populate(&mut context, entry, phys, sender);
            unsafe {
                ptr::write_bytes(va as *mut u8, 0, PAGES * PAGE_SIZE);
                ptr::write(va as *mut Context, context);
                cache_transfer(va, 2 * PAGE_SIZE, true)?;
                discard_initial_handshake_alias(va + 2 * PAGE_SIZE)?;
                let hand_phys = phys + 2 * PAGE_SIZE;
                kernel.map_secondary_handshake(handshake_va, hand_phys)?;
                if translate(handshake_va, Probe::El1Write) != Some(hand_phys)
                    || translate(handshake_va, Probe::El0Read).is_some()
                {
                    kernel
                        .unmap_secondary_handshake(handshake_va, hand_phys)
                        .expect("owned unpublished fanout handshake alias");
                    return None;
                }
                ptr::write(handshake_va as *mut Handshake, Handshake::new());
                asm!("dsb sy", options(nostack));
            }
            Some(Self {
                target,
                arena,
                va,
                handshake_va,
                cookie: 0x44554e4954415000u64 ^ target,
                sender,
                roots: Some(roots),
                root_pair,
                #[cfg(feature = "arm-secondary-el0-probe")]
                user_identity,
                result: -1,
                phase: Phase::Prepared,
                transition: PowerTransition::default(),
                mask: None,
                sent: false,
            })
        })();
        // If any allocation/validation fails before mapping the BSP alias,
        // root RAII retires its complete published prefix first. No remote
        // CPU_ON has been submitted; owned arena can safely be returned.
        if result.is_none() {
            pool.free_contiguous(arena, PAGES);
        }
        result
    }
    fn submit(&mut self, method: Conduit, entry: usize) -> Option<()> {
        if self.phase != Phase::Prepared || affinity_info(method, self.target) != OFF {
            return None;
        }
        self.roots.as_mut()?.submitted();
        self.phase = Phase::Submitted;
        self.result = psci(
            method,
            CPU_ON,
            self.target,
            entry as u64,
            self.arena.as_usize() as u64,
        );
        (self.result == 0).then_some(())
    }
    fn poll(&mut self, method: Conduit) -> Option<i32> {
        match self.phase {
            Phase::Off => Some(OFF),
            Phase::Prepared | Phase::Uncertain => None,
            Phase::Submitted => {
                let state = affinity_info(method, self.target);
                match self.transition.observe(state) {
                    Ok(true) => {
                        self.phase = Phase::Off;
                        Some(state)
                    }
                    Ok(false) => Some(state),
                    Err(()) => {
                        self.phase = Phase::Uncertain;
                        None
                    }
                }
            }
        }
    }
    fn ready(&mut self, method: Conduit) -> Option<bool> {
        if self.phase != Phase::Submitted || self.result != 0 {
            return None;
        }
        if self.poll(method)? != 0 {
            return (self.phase == Phase::Submitted).then_some(false);
        }
        let handshake = unsafe { &*(self.handshake_va as *const Handshake) };
        match handshake.ready.load(Ordering::Acquire) {
            0 => Some(false),
            ready if ready == self.cookie => {
                let mask = handshake.target_mask.load(Ordering::Acquire);
                self.mask = Some(mask);
                Some(true)
            }
            _ => None,
        }
    }
    #[cfg(not(feature = "arm-secondary-mailbox-probe"))]
    fn directed_send(&mut self, gic: SecondaryGic) -> Option<()> {
        if self.phase != Phase::Submitted || self.sent {
            return None;
        }
        send_ipi(gic, self.target, self.mask?, self.sender)?;
        self.sent = true;
        Some(())
    }
    /// Call only after no submission or the original strict power transition
    /// actually reached OFF. Drop matching BSP alias and private table roots
    /// before releasing the three physical pages. A live/uncertain job
    /// must never run this method.
    fn retire(
        mut self,
        pool: &PhysicalMemoryManager,
        kernel: &mut Mmu<'_>,
    ) -> Option<Option<Context>> {
        let ran = match self.phase {
            Phase::Off => true,
            Phase::Prepared => false,
            _ => return None,
        };
        if ran {
            self.roots.as_mut()?.powered_off()?;
        }
        let phys = self.arena.as_usize();
        unsafe {
            discard_initial_handshake_alias(self.handshake_va)?;
            kernel.unmap_secondary_handshake(self.handshake_va, phys + 2 * PAGE_SIZE)?;
        }
        if translate(self.handshake_va, Probe::El1Read).is_some() {
            return None;
        }
        #[cfg(feature = "arm-secondary-tlbi-probe")]
        let returned_leaf = self.roots.as_ref()?.probe_retired_state();
        #[cfg(feature = "arm-secondary-el0-probe")]
        let user_stack=self.roots.as_ref()?.user_retired_stack();
        #[cfg(feature = "arm-secondary-el0-timer-probe")]
        let timer_flag=self.roots.as_ref()?.user_retired_timer_flag();
        #[cfg(feature = "arm-secondary-el0-alt-probe")]
        let alt_retired=self.roots.as_ref()?.alt_retired();
        drop(self.roots.take());
        let snapshot = if ran {
            unsafe {
                cache_transfer(self.va, 2 * PAGE_SIZE, false)?;
                let snapshot = ptr::read_volatile(self.va as *const Context);
                #[cfg(feature = "arm-secondary-tlbi-probe")]
                let snapshot = Context {
                    probe_retire_state: returned_leaf,
                    ..snapshot
                };
                #[cfg(feature = "arm-secondary-el0-probe")]
                let snapshot=Context {el0_stack_value:user_stack.0,el0_stack_brk:user_stack.1,..snapshot};
                #[cfg(feature = "arm-secondary-el0-timer-probe")]
                let snapshot=Context {el0_timer:El0TimerContext {stack_flag:timer_flag,..snapshot.el0_timer},..snapshot};
                #[cfg(feature = "arm-secondary-el0-alt-probe")]
                let snapshot=Context {el0_alt:El0AltContext {
                    a:El0AltTask {stack_flag:alt_retired.0.0,stack_sentinel:alt_retired.0.1,stack_cookie:alt_retired.0.2,stack_brk:alt_retired.0.3,..snapshot.el0_alt.a},
                    b:El0AltTask {stack_flag:alt_retired.1.0,stack_sentinel:alt_retired.1.1,stack_cookie:alt_retired.1.2,stack_brk:alt_retired.1.3,..snapshot.el0_alt.b},
                    ..snapshot.el0_alt},..snapshot};
                Some(snapshot)
            }
        } else {
            None
        };
        pool.free_contiguous(self.arena, PAGES);
        Some(snapshot)
    }
}

/// The prepared owners are physically distinct (roots, stack/context and
/// handshake pages); no AP roots or user addresses are shared. Immutable
/// code and explicitly mapped hardware controllers are the only intentional
/// aliases among APs.
fn independent(jobs: &[Option<Job<'_>>]) -> bool {
    for (i, slot) in jobs.iter().enumerate() {
        let Some(a) = slot else {
            continue;
        };
        let start = a.arena.as_usize();
        let end = start + PAGES * PAGE_SIZE;
        #[cfg(feature = "arm-secondary-el0-probe")]
        if let Some((root,code,stack))=a.user_identity {
            let vals=[root,code,stack];
            if root==code || root==stack || code==stack || vals.iter().any(|&v| (start..end).contains(&v) || v==a.root_pair.0 || v==a.root_pair.1) {return false;}
        }
        #[cfg(feature = "arm-secondary-el0-alt-probe")]
        if let Some((r,c,s))=a.roots.as_ref().and_then(|r|r.alt_identity()) {
            let v=[r,c,s];
            if r==c||r==s||c==s||v.iter().any(|&p|(start..end).contains(&p)||p==a.root_pair.0||p==a.root_pair.1||a.user_identity.is_some_and(|(x,y,z)|p==x||p==y||p==z)){return false;}
        }
        if a.root_pair.0 == a.root_pair.1 {
            return false;
        }
        for (j, other) in jobs.iter().enumerate() {
            let Some(b) = other else {
                continue;
            };
            let bs = b.arena.as_usize();
            let be = bs + PAGES * PAGE_SIZE;
            if [a.root_pair.0, a.root_pair.1]
                .into_iter()
                .any(|r| (bs..be).contains(&r))
            {
                return false;
            }
            #[cfg(feature = "arm-secondary-el0-probe")]
            if i!=j {
                if let Some((r,c,s))=a.user_identity {
                    if [r,c,s].iter().any(|&v| (bs..be).contains(&v) || v==b.root_pair.0 || v==b.root_pair.1 || b.user_identity.is_some_and(|(x,y,z)|v==x||v==y||v==z)) {return false;}
                }
            }
            #[cfg(feature = "arm-secondary-el0-alt-probe")]
            if i!=j {
                let b_alt=b.roots.as_ref().and_then(|r|r.alt_identity());
                if let Some((r,c,s))=a.roots.as_ref().and_then(|r|r.alt_identity()) {
                    if [r,c,s].iter().any(|&p|(bs..be).contains(&p)||p==b.root_pair.0||p==b.root_pair.1||b.user_identity.is_some_and(|(x,y,z)|p==x||p==y||p==z)||b_alt.is_some_and(|(x,y,z)|p==x||p==y||p==z)){return false;}
                }
                if let Some((r,c,s))=a.user_identity {
                    if [r,c,s].iter().any(|&p|b_alt.is_some_and(|(x,y,z)|p==x||p==y||p==z)){return false;}
                }
            }
            if i != j
                && (a.target == b.target
                    || a.handshake_va == b.handshake_va
                    || start < be && bs < end
                    || [a.root_pair.0, a.root_pair.1]
                        .into_iter()
                        .any(|r| r == b.root_pair.0 || r == b.root_pair.1))
            {
                return false;
            }
        }
    }
    true
}
fn route_valid(jobs: &[Option<Job<'_>>], gic: SecondaryGic) -> bool {
    let mut masks = 0u64;
    for job in jobs.iter().flatten() {
        let Some(mask) = job.mask else {
            return false;
        };
        if gic.kind == 2 {
            if mask > 0xff
                || !mask.is_power_of_two()
                || job.sender >= 8
                || mask == 1 << job.sender
                || masks & mask != 0
            {
                return false;
            }
            masks |= mask;
        } else if gic.kind != 3 || mask != 0 || job.target & 0xff >= 16 {
            return false;
        }
    }
    true
}
fn all_ready(jobs: &mut [Option<Job<'_>>], method: Conduit, gic: SecondaryGic) -> bool {
    let start = counter();
    let Some(budget) = frequency().checked_mul(3) else {
        return false;
    };
    for _ in 0..3_000_000 {
        let mut ready = true;
        for job in jobs.iter_mut().flatten() {
            match job.ready(method) {
                Some(true) => {}
                Some(false) => ready = false,
                None => return false,
            }
        }
        if ready {
            // Every real AP published its hardware-ready cookie, and is
            // still firmware ON here. No directed SGI has been sent to
            // release any of these bounded AP waiting loops. A second ON
            // sample and all-AP route preflight gate the entire fanout.
            if jobs.iter().flatten().any(|j| j.sent) {
                return false;
            }
            for job in jobs.iter_mut().flatten() {
                if job.poll(method) != Some(0) {
                    return false;
                }
            }
            return route_valid(jobs, gic);
        }
        if counter().wrapping_sub(start) >= budget {
            return false;
        }
        local_irq::relax();
    }
    false
}
fn wait_all_off(jobs: &mut [Option<Job<'_>>], method: Conduit) -> bool {
    let start = counter();
    let Some(budget) = frequency().checked_mul(6) else {
        return false;
    };
    for _ in 0..6_000_000 {
        let mut pending = false;
        let mut uncertain = false;
        for job in jobs.iter_mut().flatten() {
            if job.phase == Phase::Submitted {
                job.poll(method);
            }
            pending |= job.phase == Phase::Submitted;
            uncertain |= job.phase == Phase::Uncertain;
        }
        if !pending {
            return !uncertain;
        }
        if counter().wrapping_sub(start) >= budget {
            return false;
        }
        local_irq::relax();
    }
    false
}
fn release_unsubmitted(
    jobs: &mut [Option<Job<'_>>],
    pool: &PhysicalMemoryManager,
    kernel: &mut Mmu<'_>,
) -> Option<()> {
    for job in jobs.iter_mut() {
        if let Some(job) = job.take() {
            if job.phase != Phase::Prepared {
                return None;
            }
            job.retire(pool, kernel)?;
        }
    }
    Some(())
}

/// Actual bounded multi-job preparation failure. One complete AP
/// owner/active BSP alias fits the 20-frame child PMM; a second cannot.
/// Neither is submitted, and retiring the successful prefix must leave
/// no page-table/data/handshake owner and restore the whole child arena.
#[allow(clippy::too_many_arguments)]
fn prove_prepare_oom(
    pool: &PhysicalMemoryManager,
    hhdm: usize,
    kernel: &mut Mmu<'_>,
    method: Conduit,
    entry: usize,
    gic: SecondaryGic,
    a: (u64, usize),
    b: (u64, usize),
) -> Option<()> {
    const CHILD: usize = 20;
    let before = pool.available_memory();
    let arena = pool.alloc_contiguous(CHILD + 1)?;
    let phys = arena.as_usize();
    let tested = (|| {
        let va = hhdm.checked_add(phys)?;
        if !translated(va, phys, (CHILD + 1) * PAGE_SIZE, Probe::El1Write) {
            return None;
        }
        let bitmap = unsafe { core::slice::from_raw_parts_mut(va as *mut u8, CHILD.div_ceil(8)) };
        let child =
            PhysicalMemoryManager::new(phys.checked_add(PAGE_SIZE)?, CHILD * PAGE_SIZE, bitmap);
        let budget = frequency().checked_mul(4)?;
        let first = Job::prepare(
            &child, hhdm, kernel, method, a.0, entry, gic, a.1, 0, budget, 0, false, None,
        )?;
        let second = Job::prepare(
            &child, hhdm, kernel, method, b.0, entry, gic, b.1, 1, budget, 0, false, None,
        );
        let exhausted = second.is_none();
        if let Some(second) = second {
            second.retire(&child, kernel)?;
        }
        first.retire(&child, kernel)?;
        (exhausted
            && child.available_memory() == CHILD * PAGE_SIZE
            && translate(HANDSHAKE_BSP_VA, Probe::El1Read).is_none()
            && translate(HANDSHAKE_BSP_VA + PAGE_SIZE, Probe::El1Read).is_none())
        .then_some(())
    })();
    // No CPU_ON was ever submitted; only release the tested child arena
    // if both BSP aliases are confirmed absent. Otherwise fail closed.
    if translate(HANDSHAKE_BSP_VA, Probe::El1Read).is_some()
        || translate(HANDSHAKE_BSP_VA + PAGE_SIZE, Probe::El1Read).is_some()
    {
        return None;
    }
    pool.free_contiguous(arena, CHILD + 1);
    tested?;
    (pool.available_memory() == before).then_some(())
}

/// Real abort after publication: both APs actually enter their independently
/// owned virtual context, advertise hardware readiness and wait for SGI1.
/// Send neither SGI. Each local counter deadline (not a synthetic return or
/// a host timer) must expire, then each PE disables its local IRQ delivery
/// and powers itself OFF. Only strict OFF authorizes retirement.
#[allow(clippy::too_many_arguments)]
fn prove_abort(
    pool: &PhysicalMemoryManager,
    hhdm: usize,
    kernel: &mut Mmu<'_>,
    method: Conduit,
    entry: usize,
    gic: SecondaryGic,
    a: (u64, usize),
    b: (u64, usize),
    uart: &mut impl Write,
) -> Option<()> {
    let before = pool.available_memory();
    let budget = frequency();
    let mut jobs: [Option<Job<'_>>; 2] = [None, None];
    for (index, (target, local)) in [a, b].into_iter().enumerate() {
        let Some(job) = Job::prepare(
            pool, hhdm, kernel, method, target, entry, gic, local, index, budget, 0, false, None,
        ) else {
            release_unsubmitted(&mut jobs, pool, kernel)?;
            return None;
        };
        jobs[index] = Some(job);
    }
    if !independent(&jobs) {
        release_unsubmitted(&mut jobs, pool, kernel)?;
        return None;
    }
    let submitted = jobs
        .iter_mut()
        .flatten()
        .all(|job| job.submit(method, entry).is_some());
    let mut qualified = submitted && all_ready(&mut jobs, method, gic);
    // Deliberately withhold every directed SGI, including on the error path.
    if !wait_all_off(&mut jobs, method) {
        core::mem::forget(jobs);
        writeln!(
            uart,
            "[ARM-SECONDARY-FAIL] AP abort OFF not confirmed; all group resources retained"
        )
        .ok()?;
        return None;
    }
    let timer_bit = 1u64 << gic.timer_intid;
    let mci = (1 << 0) | (1 << 2) | (1 << 12);
    for slot in &mut jobs {
        let job = slot.take()?;
        let target = job.target;
        let result = job.result;
        let phys = job.arena.as_usize();
        let roots = job.root_pair;
        qualified &= !job.sent;
        let Some(snapshot) = job.retire(pool, kernel)? else {
            qualified = false;
            continue;
        };
        let observed = (
            snapshot.observed_low as usize,
            snapshot.observed_high as usize,
        );
        let valid = result == 0
            && snapshot.state == 0x109
            && snapshot.magic == MAGIC
            && snapshot.target == target
            && snapshot.observed_affinity == target
            && snapshot.observed_sp as usize == phys + 2 * PAGE_SIZE
            && snapshot.observed_tpidr as usize == phys
            && snapshot.observed_el == 4
            && snapshot.observed_sctlr & (mci | (1 << 25)) == 0
            && snapshot.ap_checks == 0x3f
            && observed == roots
            && snapshot.observed_tcr == snapshot.ap_tcr
            && snapshot.observed_mair == snapshot.ap_mair
            && snapshot.observed_ap_sctlr & mci == mci
            && snapshot.after_ap_sctlr & mci == 0
            && snapshot.observed_high_sp == secondary_mmu::STACK_TOP_HIGH as u64
            && snapshot.observed_high_tpidr == secondary_mmu::CONTEXT_HIGH as u64
            && (secondary_mmu::CODE_HIGH..secondary_mmu::CODE_HIGH + 2 * PAGE_SIZE)
                .contains(&(snapshot.observed_high_pc as usize))
            && snapshot.ipi_token == u64::MAX
            && snapshot.ipi_wait_ticks == budget
            && snapshot.ipi_elapsed >= budget
            && snapshot.token == u64::MAX
            && snapshot.elapsed == 0
            && snapshot.returned_cookie == 0
            && snapshot.enabled_before & timer_bit != 0
            && snapshot.enabled_after & timer_bit == 0;
        #[cfg(feature = "arm-secondary-async-irq-probe")]
        let valid = valid && async_irq_witness(&snapshot, 0);
        #[cfg(feature = "arm-secondary-rust-service-probe")]
        let valid = valid && rust_service_witness(&snapshot, 0, 0);
        qualified &= valid;
        if !valid {
            writeln!(
                uart,
                "[ARM-SECONDARY-FAIL] AP abort affinity={:#x} state={:#x} SGI={:#x} ticks={}/{} timer={:#x} enable={:#x}/{:#x} roots={:#x}/{:#x}",
                target, snapshot.state, snapshot.ipi_token, snapshot.ipi_elapsed, budget,
                snapshot.token, snapshot.enabled_before, snapshot.enabled_after, observed.0, observed.1
            ).ok()?;
        }
    }
    if !qualified || pool.available_memory() != before {
        return None;
    }
    writeln!(
        uart,
        "[Green Tea] ARM AP fanout abort: 2 actual ON/ready, withheld SGIs, counter timeout without ACK, both CPU_OFF and exact group reclaim OK"
    ).ok()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn prove(
    topology: Topology,
    method: Conduit,
    version: i32,
    entry: usize,
    gic: SecondaryGic,
    entries: &[&Entry],
    dtb_lo: u64,
    dtb_hi: u64,
    uart_phys: usize,
    kernel: &mut Mmu<'_>,
    pool: &PhysicalMemoryManager,
    hhdm: usize,
    uart: &mut impl Write,
) -> Option<()> {
    let baseline = pool.available_memory();
    #[cfg(feature = "arm-secondary-el0-probe")]
    {
        super::secondary_el0::prove_prepare_oom(pool,hhdm)?;
        writeln!(uart,"[Green Tea] ARM AP EL0 unpublished user-root OOM: actual shared mapper prefix rollback, no remote admission, exact PMM balance").ok()?;
    }
    #[cfg(feature = "arm-secondary-el0-alt-probe")]
    {
        super::secondary_el0::prove_alt_pair_oom(pool,hhdm)?;
        writeln!(uart,"[Green Tea] ARM AP alternate roots unpublished OOM: first actual root retained, second prefix rollback, both owners reclaimed without CPU_ON").ok()?;
    }
    if topology.count() >= 3 {
        let mut ids = topology.secondaries();
        let a = ids.next()?;
        let b = ids.next()?;
        let la = gic_local(a, gic, entries, dtb_lo, dtb_hi, uart_phys, kernel)?;
        let lb = gic_local(b, gic, entries, dtb_lo, dtb_hi, uart_phys, kernel)?;
        prove_prepare_oom(pool, hhdm, kernel, method, entry, gic, (a, la), (b, lb))?;
        writeln!(uart,"[Green Tea] ARM AP fanout ownership: bounded multi-job preparation OOM rollback; no CPU_ON, exact prefix/alias reclaim OK").ok()?;
        prove_abort(
            pool,
            hhdm,
            kernel,
            method,
            entry,
            gic,
            (a, la),
            (b, lb),
            uart,
        )?;
        #[cfg(feature = "arm-secondary-mailbox-probe")]
        mailbox::prove_replay(
            pool,
            hhdm,
            kernel,
            method,
            entry,
            gic,
            (a, la),
            (b, lb),
            uart,
        )?;
        #[cfg(feature = "arm-secondary-tlbi-probe")]
        mailbox::prove_broken_abort(
            pool,
            hhdm,
            kernel,
            method,
            entry,
            gic,
            (a, la),
            (b, lb),
            uart,
        )?;
        #[cfg(feature = "arm-secondary-atomic-probe")]
        contention::prove_prepare_oom(pool, hhdm, kernel, method, entry, gic, (a, la), uart)?;
        #[cfg(feature = "arm-secondary-atomic-probe")]
        contention::prove_incomplete(
            pool,
            hhdm,
            kernel,
            method,
            entry,
            gic,
            (a, la),
            (b, lb),
            uart,
        )?;
        #[cfg(feature = "arm-secondary-child-pmm-probe")]
        contention::prove_child_incomplete(
            pool,
            hhdm,
            kernel,
            method,
            entry,
            gic,
            (a, la),
            (b, lb),
            uart,
        )?;
    }
    let budget = frequency().checked_mul(4)?;
    #[cfg(feature = "arm-secondary-atomic-probe")]
    let shared_owner = contention::Owner::new(
        pool,
        hhdm,
        kernel,
        topology.count() - 1,
        cfg!(feature = "arm-secondary-child-pmm-probe"),
    )?;
    let mut jobs: [Option<Job<'_>>; MAX_APS] = core::array::from_fn(|_| None);
    let mut count = 0;
    // Complete preparation of all owned AP resources before any CPU_ON.
    for target in topology.secondaries() {
        let local = match gic_local(target, gic, entries, dtb_lo, dtb_hi, uart_phys, kernel) {
            Some(local) => local,
            None => {
                release_unsubmitted(&mut jobs, pool, kernel)?;
                #[cfg(feature = "arm-secondary-atomic-probe")]
                shared_owner.release(pool, kernel)?;
                return None;
            }
        };
        if count == 0 {
            if secondary_mmu::prove_oom(
                pool,
                hhdm,
                entry,
                secondary_entry::extent().1 - secondary_entry::extent().0,
                gic,
                local,
            ).is_none()
                || writeln!(uart,"[Green Tea] ARM AP temporary roots: bounded child PMM OOM rollback, borrowed pages retained, no remote publication OK").is_err()
            {
                release_unsubmitted(&mut jobs,pool,kernel)?;
                #[cfg(feature = "arm-secondary-atomic-probe")]
                shared_owner.release(pool,kernel)?;
                return None;
            }
        }
        #[cfg(feature = "arm-secondary-atomic-probe")]
        let shared_spec = match shared_owner.spec(count) {
            Some(spec) => Some(spec),
            None => {
                release_unsubmitted(&mut jobs, pool, kernel)?;
                shared_owner.release(pool, kernel)?;
                return None;
            }
        };
        #[cfg(not(feature = "arm-secondary-atomic-probe"))]
        let shared_spec = None;
        match Job::prepare(
            pool,
            hhdm,
            kernel,
            method,
            target,
            entry,
            gic,
            local,
            count,
            budget,
            MAILBOX_ROUNDS,
            cfg!(feature = "arm-secondary-tlbi-probe"),
            shared_spec,
        ) {
            Some(job) => jobs[count] = Some(job),
            None => {
                release_unsubmitted(&mut jobs, pool, kernel)?;
                #[cfg(feature = "arm-secondary-atomic-probe")]
                shared_owner.release(pool, kernel)?;
                return None;
            }
        }
        count += 1;
    }
    if count != topology.count() - 1 || !independent(&jobs) {
        release_unsubmitted(&mut jobs, pool, kernel)?;
        #[cfg(feature = "arm-secondary-atomic-probe")]
        shared_owner.release(pool, kernel)?;
        return None;
    }
    let mut submitted = true;
    for job in jobs.iter_mut().flatten() {
        if job.submit(method, entry).is_none() {
            submitted = false;
            break;
        }
    }
    let mut barrier = submitted && all_ready(&mut jobs, method, gic);
    if barrier {
        // This is the actual simultaneous-online witness. All peers have
        // distinct owned table/arena/handshake frames and real ready/ON
        // observations, and no SGI has released any peer yet.
        if writeln!(uart,"[Green Tea] ARM AP fanout barrier: {} distinct high-half roots/stacks/handshakes, all firmware ON and GIC ready before any SGI",count).is_err(){barrier=false;}
        // Every reported root/arena is distinct while all actual APs are
        // waiting; their later hardware snapshots must match the owners.
        for job in jobs.iter().flatten() {
            if writeln!(uart,"[Green Tea] ARM AP fanout ready affinity={:#x} roots={:#x}/{:#x} arena={:#x} BSP handshake={:#x} target_mask={:#x}",job.target,job.root_pair.0,job.root_pair.1,job.arena.as_usize(),job.handshake_va,job.mask.unwrap_or(u64::MAX)).is_err(){barrier=false;}
        }
    }
    let mut fanout = barrier;
    if barrier {
        #[cfg(feature = "arm-secondary-mailbox-probe")]
        {
            // Each generation is published to every target, then sent to
            // every target before awaiting the full reply barrier.
            fanout = mailbox::prove_rounds(&mut jobs, method, gic, count, uart).is_some();
        }
        #[cfg(not(feature = "arm-secondary-mailbox-probe"))]
        {
            // Send every directed SGI without waiting for any completion.
            for job in jobs.iter_mut().flatten() {
                if job.directed_send(gic).is_none() {
                    fanout = false;
                }
            }
        }
    }
    let stopped = wait_all_off(&mut jobs, method);
    if !stopped {
        // At least one submitted PE lacks authoritative OFF. Retain the
        // entire group of roots/arenas/aliases, including siblings, and
        // stop rather than let the PMM recycle any of them beneath a PE.
        // Off jobs still have Root.remote set until explicit retirement;
        // prepared roots' automatic Drop is also suppressed on this path
        // to retain the entire group's resources consistently, even if
        // the subsequent diagnostic write fails.
        core::mem::forget(jobs);
        writeln!(
            uart,
            "[ARM-SECONDARY-FAIL] AP fanout OFF not confirmed; all group resources retained"
        )
        .ok()?;
        return None;
    }
    let mut qualified = fanout;
    #[cfg(feature = "arm-secondary-atomic-probe")]
    let mut evidence = contention::Evidence::default();
    for (_index, slot) in jobs.iter_mut().enumerate() {
        if let Some(job) = slot.take() {
            let target = job.target;
            let phys = job.arena.as_usize();
            let sender = job.sender;
            let cookie = job.cookie;
            let result = job.result;
            let sent = job.sent;
            let root_pair = job.root_pair;
            #[cfg(feature = "arm-secondary-el0-probe")]
            let user_identity=job.user_identity;
            #[cfg(feature = "arm-secondary-el0-alt-probe")]
            let alt_identity=job.roots.as_ref().and_then(|r|r.alt_identity());
            match job.retire(pool, kernel)? {
                Some(snapshot) => {
                    if (
                        snapshot.observed_low as usize,
                        snapshot.observed_high as usize,
                    ) != root_pair
                    {
                        qualified = false;
                    }
                    #[cfg(feature = "arm-secondary-mailbox-probe")]
                    if !mailbox::valid_snapshot(&snapshot, cookie) {
                        qualified = false;
                    }
                    #[cfg(feature = "arm-secondary-tlbi-probe")]
                    {
                        if snapshot.probe_checks == 7 && snapshot.probe_fault_stage == 2 {
                            if writeln!(uart,"[Green Tea] ARM AP TLBI affinity={:#x}: actual old->fault->new RO/NX data access, ESR={:#x} FAR={:#x} old/new PA={:#x}/{:#x}",target,snapshot.probe_fault_esr,snapshot.probe_fault_far,snapshot.probe_old_pa,snapshot.probe_new_pa).is_err(){qualified=false;}
                        } else {
                            qualified = false;
                            writeln!(uart,"[ARM-SECONDARY-FAIL] AP TLBI affinity={:#x} state={:#x} checks={:#x} fault-stage={} ESR={:#x} FAR={:#x}",target,snapshot.state,snapshot.probe_checks,snapshot.probe_fault_stage,snapshot.probe_fault_esr,snapshot.probe_fault_far).ok()?;
                        }
                    }
                    #[cfg(feature = "arm-secondary-atomic-probe")]
                    {
                        if !evidence.observe(&snapshot, _index, count, &shared_owner) {
                            qualified = false;
                            writeln!(uart,"[ARM-SECONDARY-FAIL] AP atomic affinity={:#x} state={:#x} ticket={} stale={} attempts={} done={}",target,snapshot.state,snapshot.atomic_ticket,snapshot.atomic_stale,snapshot.atomic_attempted,snapshot.atomic_done).ok()?;
                        } else {
                            writeln!(uart,"[Green Tea] ARM AP atomic affinity={:#x}: ticket={} stale-first-CAS={} retries={} actual Rust PC={:#x}",target,snapshot.atomic_ticket,snapshot.atomic_stale,snapshot.atomic_retries,snapshot.atomic_pc).ok()?;
                            #[cfg(feature="arm-secondary-child-pmm-probe")]
                            writeln!(uart,"[Green Tea] ARM AP child PMM affinity={:#x}: actual unique physical frame={:#x}, sentinel={:#x}, pool exhausted while held and exact release, Rust PC={:#x}",target,snapshot.child_frame,snapshot.child_value,snapshot.child_pc).ok()?;
                        }
                    }
                    #[cfg(feature = "arm-secondary-el0-probe")]
                    {
                        if user_identity.is_some_and(|id|super::secondary_el0::valid(&snapshot,cookie,id)) {
                            writeln!(uart,"[Green Tea] ARM AP EL0 affinity={:#x}: actual SVC ESR={:#x} ELR={:#x}, guard ESR={:#x} FAR={:#x}, RX write ESR={:#x} FAR={:#x}, NX fetch ESR={:#x} FAR={:#x}; user root={:#x} code/stack={:#x}/{:#x}, kernel root restored={:#x}, physical stack readback OK",target,snapshot.el0_svc_esr,snapshot.el0_svc_elr,snapshot.el0_guard_esr,snapshot.el0_guard_far,snapshot.el0_write_esr,snapshot.el0_write_far,snapshot.el0_nx_esr,snapshot.el0_nx_far,snapshot.el0_root,snapshot.el0_code_phys,snapshot.el0_stack_phys,snapshot.el0_restored_root).ok()?;
                            writeln!(uart,"[Green Tea] ARM AP EL0 rejected affinity={:#x}: actual unexpected SVC ESR={:#x} ELR={:#x}, no resume accepted, exact AP kernel root restored={:#x}, physical stack unchanged",target,snapshot.el0_reject_esr,snapshot.el0_reject_elr,snapshot.el0_reject_restored).ok()?;
                        }else{
                            qualified=false;
                            writeln!(uart,"[ARM-SECONDARY-FAIL] AP EL0 affinity={:#x}: state={:#x} phase={} result={} selected={:#x} returned={:#x} fault={:#x}/{:#x} stack={:#x}/{:#x} reject-phase={} reject-ESR={:#x} reject-root={:#x}",target,snapshot.state,snapshot.el0_phase,snapshot.el0_result,snapshot.el0_selected_root,snapshot.el0_restored_root,snapshot.el0_failure_esr,snapshot.el0_failure_far,snapshot.el0_stack_value,snapshot.el0_stack_brk,snapshot.el0_reject_phase,snapshot.el0_reject_esr,snapshot.el0_reject_restored).ok()?;
                        }
                    }
                    #[cfg(feature = "arm-secondary-el0-timer-probe")]
                    {
                        let timer=&snapshot.el0_timer;
                        if super::secondary_el0_timer::valid(&snapshot) {
                            writeln!(uart,"[Green Tea] ARM AP EL0 timer affinity={:#x}: actual lower IRQ token={:#x} SPSR={:#x} ELR={:#x} SP={:#x} deadline={} arrival={}; all 31 GPR/SP restored, actual terminal SVC ESR={:#x}, AP root restored={:#x}",target,timer.normal.token,timer.normal.spsr,timer.normal.elr,timer.normal.sp,timer.normal.deadline,timer.normal.arrival,timer.svc_esr,timer.normal.restored).ok()?;
                            writeln!(uart,"[Green Tea] ARM AP EL0 timeout affinity={:#x}: actual lower IRQ token={:#x} SPSR={:#x} ELR={:#x} SP={:#x} deadline={} arrival={}; all 31 GPR validated, no EL0 resume, AP root restored={:#x}, physical flag unchanged",target,timer.timeout.token,timer.timeout.spsr,timer.timeout.elr,timer.timeout.sp,timer.timeout.deadline,timer.timeout.arrival,timer.timeout.restored).ok()?;
                        }else{
                            qualified=false;
                            writeln!(uart,"[ARM-SECONDARY-FAIL] AP EL0 timer affinity={:#x}: state={:#x} mode={} normal selected/irq/regs/result/root={:#x}/{}/{}/{}/{:#x} timeout selected/irq/regs/result/root={:#x}/{}/{}/{}/{:#x} ESR={:#x} FAR={:#x} flag={}",target,snapshot.state,timer.mode,timer.normal.selected,timer.normal.irq_count,timer.normal.regs,timer.normal.result,timer.normal.restored,timer.timeout.selected,timer.timeout.irq_count,timer.timeout.regs,timer.timeout.result,timer.timeout.restored,timer.failure_esr,timer.failure_far,timer.stack_flag).ok()?;
                        }
                    }
                    #[cfg(feature = "arm-secondary-el0-alt-probe")]
                    {
                        let alt=&snapshot.el0_alt;
                        if user_identity.zip(alt_identity).is_some_and(|(a,b)|super::secondary_el0_alt::valid(&snapshot,a,b)) {
                            writeln!(uart,"[Green Tea] ARM AP alternate roots affinity={:#x}: actual A root/code/stack={:#x}/{:#x}/{:#x}, B={:#x}/{:#x}/{:#x}; 4 real root selections and kernel restores, both actual IRQ saved/ERET resumed 31 GPR/SP/ELR/SPSR; A/B IRQ ELR={:#x}/{:#x} token={:#x}/{:#x} deadline/arrival={}/{}, {}/{} terminal SVC={:#x}/{:#x}, physical sentinels={:#x}/{:#x}, exact AP kernel root={:#x}",target,alt.a.root,alt.a.code_phys,alt.a.stack_phys,alt.b.root,alt.b.code_phys,alt.b.stack_phys,alt.a.irq_elr,alt.b.irq_elr,alt.a.irq_token,alt.b.irq_token,alt.a.irq_deadline,alt.a.irq_arrival,alt.b.irq_deadline,alt.b.irq_arrival,alt.a.done_esr,alt.b.done_esr,alt.a.stack_sentinel,alt.b.stack_sentinel,alt.restored).ok()?;
                        }else{
                            qualified=false;
                            writeln!(uart,"[ARM-SECONDARY-FAIL] AP alternate roots affinity={:#x}: state={:#x} stage={} current={} switches={}/{} A ready/saved/resumed/done={}/{}/{}/{} B={}/{}/{}/{} ESR={:#x} FAR={:#x}, flags={}/{} sentinel={:#x}/{:#x}",target,snapshot.state,alt.stage,alt.current,alt.switches,alt.kernel_switches,alt.a.ready,alt.a.saved,alt.a.resumed,alt.a.done,alt.b.ready,alt.b.saved,alt.b.resumed,alt.b.done,alt.failure_esr,alt.failure_far,alt.a.stack_flag,alt.b.stack_flag,alt.a.stack_sentinel,alt.b.stack_sentinel).ok()?;
                        }
                    }
                    if validate_snapshot(
                        &snapshot,
                        result,
                        sent,
                        target,
                        phys,
                        phys + 2 * PAGE_SIZE,
                        cookie,
                        gic,
                        sender,
                        uart,
                    )
                    .is_none()
                    {
                        qualified = false;
                    }
                }
                None => qualified = false,
            }
        }
    }
    #[cfg(feature = "arm-secondary-atomic-probe")]
    {
        qualified &= shared_owner.verify(&evidence, uart);
        shared_owner.release(pool, kernel)?;
        if qualified && pool.available_memory() == baseline {
            writeln!(uart,"[Green Tea] ARM AP atomic contention: {} APs actual counter-zero rendezvous, one winning CAS and {} genuine stale CAS losers, unique tickets, all OFF and exact shared-page/PMM reclaim",count,count-1).ok()?;
            #[cfg(feature="arm-secondary-child-pmm-probe")]
            writeln!(uart,"[Green Tea] ARM AP child PMM: {} concurrent APs allocated distinct real child frames, actual exhausted common pool, data readback, each release and exact child/global PMM reclaim",count).ok()?;
            #[cfg(feature="arm-secondary-el0-probe")]
            writeln!(uart,"[Green Tea] ARM AP EL0: {} actual independent user roots, SVC/resume, guard translation/RX write/NX fetch faults, each AP kernel root restored and OFF; exact private user/global PMM reclaim; no scheduler",count).ok()?;
            #[cfg(feature="arm-secondary-el0-probe")]
            writeln!(uart,"[Green Tea] ARM AP EL0 rejected admission: {} actual unexpected SVCs, no resume, all AP kernel roots restored, all OFF and exact private user/global PMM reclaim",count).ok()?;
            #[cfg(feature="arm-secondary-el0-timer-probe")]
            writeln!(uart,"[Green Tea] ARM AP EL0 timer: {} actual lower IRQ/resume/terminal SVC and {} actual watchdog-timeout no-resume, all GPR/SP witnesses, AP roots restored, all OFF and exact private/global reclaim; no scheduler",count,count).ok()?;
            #[cfg(feature="arm-secondary-el0-alt-probe")]
            writeln!(uart,"[Green Tea] ARM AP alternate roots: {} APs actual two independent retained roots each, A->B->A->B real lower timers and saved full contexts, both actual terminal SVCs, exact physical sentinels/root restoration, all OFF and exact global PMM reclaim; no scheduler",count).ok()?;
        }
    }
    if !qualified || pool.available_memory() != baseline {
        return None;
    }
    writeln!(uart,"[Green Tea] ARM AP fanout complete: {} simultaneously ON before directed SGIs, all actual high-half/SGI/timer witnesses and CPU_OFF, exact group PMM reclaim",count).ok()?;
    writeln!(uart,"[Green Tea] ARM PSCI secondary proof: powered on/off={} firmware={:#x} conduit={:?}; local timer ACK/EOI and exact PMM reclaim; BSP-only runtime",count,version,method).ok()
}

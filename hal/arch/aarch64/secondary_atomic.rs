//! Isolated bounded shared-page atomic ownership witness. Not an allocator,
//! lock for arbitrary kernel data, or production scheduler.
use core::sync::atomic::{AtomicU64, Ordering};
const MAX_PEERS: u64 = 7;
const MAX_CAS: u64 = 4096;
const MAX_WAIT: u64 = 4_000_000;

#[repr(C, align(64))]
pub(super) struct SharedPage {
    pub(super) arrived: AtomicU64,
    pub(super) counter: AtomicU64,
    pub(super) winner: AtomicU64,
    pub(super) losers: AtomicU64,
    pub(super) tickets: AtomicU64,
    pub(super) done: AtomicU64,
}
impl SharedPage {
    pub(super) const fn new() -> Self {
        Self {
            arrived: AtomicU64::new(0),
            counter: AtomicU64::new(0),
            winner: AtomicU64::new(0),
            losers: AtomicU64::new(0),
            tickets: AtomicU64::new(0),
            done: AtomicU64::new(0),
        }
    }
}

/// Checked single-bit publication, finite weak-CAS retries. No unbounded
/// fetch_or/strong-CAS helper or arbitrary lock acquisition.
#[inline(always)]
pub(super) fn set_once(atom: &AtomicU64, bit: u64, allowed: u64) -> bool {
    let mut previous = atom.load(Ordering::Acquire);
    for _ in 0..MAX_CAS {
        if bit & !allowed != 0 || previous & (bit | !allowed) != 0 {
            return false;
        }
        match atom.compare_exchange_weak(
            previous,
            previous | bit,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return true,
            Err(value) => previous = value,
        }
        core::hint::spin_loop();
    }
    false
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Ticket {
    ticket: u64,
    stale: u64,
    retries: u64,
}
/// All peers must load counter=0 and publish arrival before any first
/// CAS. Exactly one can claim 0->1; every other peer has a genuine
/// stale expected value (Err(nonzero), not an LL/SC spurious failure).
/// Each stale peer then uses bounded CAS to claim one unique ticket.
#[inline(always)]
fn contend(
    page: &SharedPage,
    index: u64,
    count: u64,
    mut before_deadline: impl FnMut() -> bool,
) -> Option<Ticket> {
    if !(2..=MAX_PEERS).contains(&count)
        || index >= count
        || page.counter.load(Ordering::Acquire) != 0
    {
        return None;
    }
    let bit = 1u64.wrapping_shl(index as u32);
    let allowed = 1u64.wrapping_shl(count as u32).wrapping_sub(1);
    if !set_once(&page.arrived, bit, allowed) {
        return None;
    }
    let mut ready = false;
    for _ in 0..MAX_WAIT {
        let arrivals = page.arrived.load(Ordering::Acquire);
        if arrivals & !allowed != 0 {
            return None;
        }
        if arrivals == allowed {
            ready = true;
            break;
        }
        if !before_deadline() {
            return None;
        }
        core::hint::spin_loop();
    }
    if !ready {
        return None;
    }
    let mut retries = 0u64;
    let mut stale = false;
    let mut claimed = false;
    let mut ticket = 0u64;
    let mut observed = 0u64;
    for _ in 0..MAX_CAS {
        match page
            .counter
            .compare_exchange_weak(0, 1, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => {
                claimed = true;
                break;
            }
            Err(value) => {
                retries = retries.wrapping_add(1);
                if value != 0 {
                    stale = true;
                    observed = value;
                    break;
                }
            }
        }
        core::hint::spin_loop();
    }
    if stale {
        for _ in 0..MAX_CAS {
            if observed == 0 || observed >= count {
                return None;
            }
            match page.counter.compare_exchange_weak(
                observed,
                observed.wrapping_add(1),
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    ticket = observed;
                    claimed = true;
                    break;
                }
                Err(value) => {
                    observed = value;
                    retries = retries.wrapping_add(1);
                }
            }
            core::hint::spin_loop();
        }
        if !claimed || !set_once(&page.losers, bit, allowed) {
            return None;
        }
    } else {
        if !claimed {
            return None;
        }
        // Exactly the unique 0->1 CAS winner performs this store.
        page.winner.store(bit, Ordering::Release);
    }
    if !set_once(&page.tickets, 1u64.wrapping_shl(ticket as u32), allowed)
        || !set_once(&page.done, bit, allowed)
    {
        return None;
    }
    Some(Ticket {
        ticket,
        stale: stale as u64,
        retries,
    })
}

#[cfg(feature = "arm-secondary-atomic-probe")]
#[repr(C)]
pub(super) struct AtomicResult {
    ticket: u64,
    stale: u64,
    retries: u64,
    pc: u64,
}
#[cfg(feature = "arm-secondary-atomic-probe")]
#[inline(always)]
fn counter() -> u64 {
    let value;
    unsafe {
        core::arch::asm!("mrs {}, CNTVCT_EL0",out(reg)value,options(nomem,nostack,preserves_flags));
    }
    value
}

/// Caller owns one identically attributed shared page and the fixed
/// 32-byte result on the AP private stack. Internal, never a public ABI.
#[cfg(feature = "arm-secondary-atomic-probe")]
#[unsafe(no_mangle)]
#[unsafe(link_section = ".arm_secondary_compute")]
#[inline(never)]
pub(super) unsafe extern "C" fn green_tea_arm_secondary_atomic(
    page: *const SharedPage,
    index: u64,
    count: u64,
    ticks: u64,
    out: *mut AtomicResult,
) -> u64 {
    if ticks == 0 {
        return 0;
    }
    let start = counter();
    let Some(ticket) = contend(unsafe { &*page }, index, count, || {
        counter().wrapping_sub(start) < ticks
    }) else {
        return 0;
    };
    let pc: u64;
    unsafe {
        core::arch::asm!("adr {}, .",out(reg)pc,options(nomem,nostack,preserves_flags));
        core::ptr::write(
            out,
            AtomicResult {
                ticket: ticket.ticket,
                stale: ticket.stale,
                retries: ticket.retries,
                pc,
            },
        );
    }
    1
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_threaded_stale_cas_and_unique_tickets() {
        for n in [2u64, 3, 7] {
            let page = SharedPage::new();
            let results = std::thread::scope(|s| {
                let mut threads = Vec::new();
                for index in 0..n {
                    let p = &page;
                    threads.push(s.spawn(move || contend(p, index, n, || true).unwrap()));
                }
                threads
                    .into_iter()
                    .map(|t| t.join().unwrap())
                    .collect::<Vec<_>>()
            });
            let expected = (1 << n) - 1;
            let mut observed = 0;
            let mut losers = 0;
            for r in results {
                let b = 1 << r.ticket;
                assert_eq!(observed & b, 0);
                observed |= b;
                losers += r.stale;
                if r.stale != 0 {
                    assert!(r.retries > 0);
                }
            }
            assert_eq!(observed, expected);
            assert_eq!(losers, n - 1);
            assert_eq!(page.counter.load(Ordering::Acquire), n);
            assert_eq!(page.tickets.load(Ordering::Acquire), expected);
            assert_eq!(page.done.load(Ordering::Acquire), expected);
            assert_eq!(page.winner.load(Ordering::Acquire).count_ones(), 1);
            assert_eq!(
                page.losers.load(Ordering::Acquire).count_ones(),
                (n - 1) as u32
            );
        }
    }
    #[test]
    fn missing_peer_timeout_does_not_claim() {
        let page = SharedPage::new();
        let mut budget = 32;
        assert!(contend(&page, 0, 2, || {
            budget -= 1;
            budget > 0
        })
        .is_none());
        assert_eq!(page.arrived.load(Ordering::Acquire), 1);
        assert_eq!(page.counter.load(Ordering::Acquire), 0);
        assert_eq!(page.done.load(Ordering::Acquire), 0);
        assert_eq!(page.tickets.load(Ordering::Acquire), 0);
    }
    #[test]
    fn rejects_bad_indices_count_and_replay() {
        let page = SharedPage::new();
        for (index, count) in [(0, 0), (0, 1), (3, 3), (0, 8)] {
            assert!(contend(&page, index, count, || false).is_none());
        }
        assert!(contend(&page, 0, 2, || false).is_none());
        assert!(contend(&page, 0, 2, || false).is_none());
        assert_eq!(page.arrived.load(Ordering::Acquire), 1);
        assert_eq!(page.counter.load(Ordering::Acquire), 0);
    }
}

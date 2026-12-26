//! Shared real resource observations and the complete native SystemStats wire.
//! Presence of PMM/heap/VFS/clock does not imply a complete task, IPC or NIC
//! provider. No partial observation can become a successful 29-word report.
use crate::{
    allocator::KernelHeapStats, fs::memfs::MemFsStats,
    native_call::numbers::ENOSYS,
};

pub(crate) const SYSTEM_STATS_BYTES: usize = 29 * 8;

#[derive(Clone, Copy, Debug)]
pub(crate) struct ResourceFacts {
    pub(crate) pmm_total: u64,
    pub(crate) pmm_free: u64,
    pub(crate) heap: KernelHeapStats,
    pub(crate) root: MemFsStats,
    pub(crate) uptime_ticks: u64,
    pub(crate) uptime_hz: u64,
}

impl ResourceFacts {
    /// Source-specific PMM ownership is supplied by the actual caller; use
    /// the same shared allocator, published root and compatibility clock.
    /// Each producer owns its own lock; this is not an atomic global snapshot.
    #[cfg(not(test))]
    pub(crate) fn sample(pmm: (u64, u64)) -> Self {
        Self {
            pmm_total: pmm.0,
            pmm_free: pmm.1,
            heap: crate::allocator::heap_stats(),
            root: crate::fs::vfs::root_memfs_stats(),
            uptime_ticks: crate::clock::monotonic_ticks(),
            uptime_hz: crate::clock::TICKS_PER_SECOND,
        }
    }

    pub(crate) fn pmm_used(self) -> u64 { self.pmm_total.saturating_sub(self.pmm_free) }
}

/// Opaque complete observation. A private test task registry does not
/// represent global process counts and cannot construct this type. Only the
/// actual x86 process/IPC/network producers have a production constructor.
pub(crate) struct CompleteSystemStats {
    resources: ResourceFacts,
    process: [u64; 7],
    ipc: [u64; 4],
    net: [u64; 4],
}

impl CompleteSystemStats {
    #[cfg(all(target_arch = "x86_64", not(test)))]
    pub(crate) fn sample_x86() -> Self {
        let process = crate::process::process_stats();
        let resources = ResourceFacts::sample(crate::memory::pmm::stats_bytes());
        let ipc = crate::ipc::ipc_stats();
        let net = crate::drivers::net::snapshot();
        Self {
            resources,
            process: [process.total, process.prepared, process.ready,
                process.running, process.blocked, process.dead, process.reaped],
            ipc: [ipc.queue_count, ipc.queued_messages, ipc.shared_regions, ipc.max_queue_messages],
            // Discovery-only, exactly as the existing x86 syscall.
            net: [net.total_nics as u64, net.supported_nics as u64,
                net.mmio_ready_nics as u64, net.mac_ready_nics as u64],
        }
    }

    /// The public existing SDK is repr(C), 29 consecutive u64 words. Keep
    /// ordering, byte count and uptime availability exactly unchanged.
    fn wire(&self) -> [u8; SYSTEM_STATS_BYTES] {
        let r = self.resources;
        let [total, prepared, ready, running, blocked, dead, reaped] = self.process;
        let [queues, messages, shared, max_queue] = self.ipc;
        let [nics, supported, mmio, mac] = self.net;
        let words = [
            total, prepared, ready, running, blocked, dead, reaped,
            r.pmm_total, r.pmm_free, r.pmm_used(),
            r.heap.total_bytes, r.heap.free_bytes, r.heap.used_bytes, r.heap.free_blocks,
            queues, messages, shared, max_queue,
            r.root.files, r.root.directories, r.root.bytes, r.root.open_handles,
            r.uptime_ticks, 1, nics, supported, mmio, mac, r.uptime_hz,
        ];
        let mut bytes = [0; SYSTEM_STATS_BYTES];
        for (out, word) in bytes.chunks_exact_mut(8).zip(words) {
            out.copy_from_slice(&word.to_le_bytes());
        }
        bytes
    }
}

/// Exactly one complete checked output copy, or no copy at all when the
/// native contract cannot be satisfied. Existing x86 error order remains
/// sample first, checked user mapping/copy second. ARM must supply None until
/// complete real global providers exist (no fabricated zero counters).
pub(crate) fn report(
    snapshot: Option<CompleteSystemStats>,
    copy: impl FnOnce(&[u8]) -> Result<(), i64>,
) -> i64 {
    let Some(snapshot) = snapshot else { return ENOSYS; };
    match copy(&snapshot.wire()) {
        Ok(()) => 0,
        Err(error) => error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_call::numbers::EFAULT;

    fn known() -> CompleteSystemStats {
        CompleteSystemStats {
            resources: ResourceFacts {
                pmm_total: 80, pmm_free: 9,
                heap: KernelHeapStats { total_bytes: 11, free_bytes: 12, used_bytes: 13, free_blocks: 14 },
                root: MemFsStats { files: 19, directories: 20, bytes: 21, open_handles: 22 },
                uptime_ticks: 23, uptime_hz: 29,
            },
            process: [1,2,3,4,5,6,7], ipc: [15,16,17,18], net: [25,26,27,28],
        }
    }

    #[test]
    fn exact_existing_sdk_word_order_and_atomic_copy_result() {
        let mut output = [0xa5; SYSTEM_STATS_BYTES + 2];
        assert_eq!(report(Some(known()), |bytes| {
            assert_eq!(bytes.len(),232);
            output[1..233].copy_from_slice(bytes);
            Ok(())
        }),0);
        let words: alloc::vec::Vec<_> = output[1..233].chunks_exact(8)
            .map(|w|u64::from_le_bytes(w.try_into().unwrap())).collect();
        assert_eq!(words, [1,2,3,4,5,6,7,80,9,71,11,12,13,14,15,16,17,18,
            19,20,21,22,23,1,25,26,27,28,29]);
        assert_eq!((output[0],output[233]),(0xa5,0xa5));
        assert_eq!(report(Some(known()), |_|Err(EFAULT)),EFAULT);
    }

    #[test]
    fn incomplete_providers_never_copy_or_fabricate_complete_stats() {
        assert_eq!(report(None, |_| panic!("incomplete report copied")), ENOSYS);
        let mut snapshot = known();
        snapshot.resources.pmm_free=81;
        assert_eq!(snapshot.resources.pmm_used(),0); // existing saturation
    }
}

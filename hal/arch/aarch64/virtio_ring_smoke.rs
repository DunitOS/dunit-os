//! CPU-only native ARM witness for the shared x86/ARM split-ring helper.
//! Ordinary owned heap RAM, no BAR or device register accesses and no DMA.
use crate::virtio_split_ring::{before_notify, Error, Layout, Used, DESC_BYTES};
use alloc::vec::Vec;
use core::{
    fmt::Write,
    ptr::{read_volatile, write_volatile},
};

pub(super) fn run(uart: &mut impl Write) -> Option<()> {
    let layout = Layout::new(8)?;
    if layout.size() != 8
        || layout.avail() != 8 * DESC_BYTES
        || layout.used() != 4096
        || layout.bytes() != 4166
        || Layout::new(0).is_some()
        || Layout::new(6).is_some()
    {
        return None;
    }
    let count = layout.bytes().div_ceil(8) + 2;
    let mut ram = Vec::<u64>::new();
    ram.try_reserve_exact(count).ok()?;
    ram.resize(count, 0);
    ram[..layout.avail() / 8].fill(u64::MAX);
    ram[count - 2..].fill(0xface_feed_1234_5678);
    let base = ram.as_mut_ptr() as usize;
    if layout.memory(base, layout.bytes() - 1).is_some()
        || layout.memory(base + 4, layout.bytes()).is_some()
    {
        return None;
    }
    let ring = layout.memory(base, layout.bytes())?;
    let mut avail = u16::MAX;
    let mut used = u16::MAX;
    unsafe {
        // Model a pre-wrap ring with both local counters and RAM idx at
        // 65535. The producer executes the real volatile publication.
        write_volatile((base + layout.avail() + 2) as *mut u16, avail.to_le());
        write_volatile((base + layout.used() + 2) as *mut u16, used.to_le());
        ring.publish(&mut avail, used, 3).ok()?;
        before_notify();
        if avail != 0
            || u16::from_le(read_volatile((base + layout.avail() + 2) as *const u16)) != 0
            || u16::from_le(read_volatile(
                (base + layout.avail() + 4 + 7 * 2) as *const u16,
            )) != 3
            || ring.completion(used, 1) != Ok(None)
        {
            return None;
        }
        // CPU-written test completion; no device sees or owns this buffer.
        let record = base + layout.used() + 4 + 7 * 8;
        write_volatile(record as *mut u32, 3u32.to_le());
        write_volatile((record + 4) as *mut u32, 73u32.to_le());
        write_volatile((base + layout.used() + 2) as *mut u16, 0);
        if ring.used_index() != 0
            || ring.completion(used, 1) != Ok(Some(Used { id: 3, length: 73 }))
        {
            return None;
        }
        used = used.wrapping_add(1);
        if ring.completion(used, 0) != Ok(None) {
            return None;
        }
        // Impossible producer/consumer progress and invalid descriptor head.
        if ring.publish(&mut avail, used, 8) != Err(Error::InvalidHead) || avail != 0 {
            return None;
        }
        write_volatile((base + layout.used() + 2) as *mut u16, 2u16.to_le());
        if ring.completion(used, 1) != Err(Error::InvalidIndex) {
            return None;
        }
        write_volatile((base + layout.used() + 4) as *mut u32, 8u32.to_le());
        write_volatile((base + layout.used() + 2) as *mut u16, 1u16.to_le());
        if ring.completion(used, 1) != Err(Error::InvalidHead) {
            return None;
        }
    }
    if ram[..layout.avail() / 8].iter().any(|&v| v != u64::MAX)
        || ram[count - 2..] != [0xface_feed_1234_5678; 2]
    {
        return None;
    }
    writeln!(uart, "[ARM-VIRTQ] shared split-ring CPU RAM: wrap, volatile readback, invalid index/head and guards PASS; no DMA").ok()
}

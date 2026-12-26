//! Production split-ring code, with a CPU-generated used ring in ordinary RAM.
#[path = "../kernel/src/drivers/virtio_split_ring.rs"]
mod virtio_split_ring;
use std::ptr::{read_volatile, write_volatile};
use virtio_split_ring::{before_notify, Error, Layout, Used, DESC_BYTES};

fn memory(layout: Layout) -> Vec<u64> {
    vec![0; (layout.bytes() + 31).div_ceil(8)]
}

unsafe fn device_write(base: usize, l: Layout, slot: u16, observed: u16, id: u32, length: u32) {
    let pos = base + l.used() + 4 + 8 * (usize::from(slot) % l.size());
    write_volatile(pos as *mut u32, id.to_le());
    write_volatile((pos + 4) as *mut u32, length.to_le());
    write_volatile((base + l.used() + 2) as *mut u16, observed.to_le());
}

#[test]
fn legacy_and_modern_layout_matches_every_supported_size() {
    for shift in 0..=15 {
        let size = 1 << shift;
        let l = Layout::new(size).unwrap();
        assert_eq!(l.size(), size);
        assert_eq!(l.avail(), size * DESC_BYTES);
        assert_eq!(l.used(), (size * 16 + 4 + size * 2 + 2 + 4095) & !4095);
        assert_eq!(l.bytes(), l.used() + 4 + size * 8 + 2);
        assert_eq!(l.used() % 4096, 0);
    }
    for bad in [0, 3, 17, 32769, 65536, usize::MAX] {
        assert!(Layout::new(bad).is_none());
    }
}

#[test]
fn binding_requires_extent_alignment_and_no_wrap() {
    let l = Layout::new(8).unwrap();
    assert!(l.memory(0, l.bytes()).is_none());
    assert!(l.memory(0x1004, l.bytes()).is_none());
    assert!(l.memory(0x1000, l.bytes() - 1).is_none());
    assert!(l.memory(usize::MAX & !7, l.bytes()).is_none());
    assert!(l.memory(0x1000, usize::MAX).is_none());
    assert!(l.memory(0x1000, l.bytes()).is_some());
}

#[test]
fn producer_wrap_full_queue_and_invalid_head_do_not_modify_memory() {
    let l = Layout::new(4).unwrap();
    let mut words = memory(l);
    let base = words.as_mut_ptr() as usize;
    let ring = l.memory(base, words.len() * 8).unwrap();
    let mut producer = 65534u16;
    unsafe {
        ring.publish(&mut producer, 65534, 2).unwrap();
        ring.publish(&mut producer, 65534, 1).unwrap();
        ring.publish(&mut producer, 65534, 0).unwrap();
        ring.publish(&mut producer, 65534, 3).unwrap();
        before_notify();
        assert_eq!(producer, 2);
        assert_eq!(read_volatile((base + l.avail() + 2) as *const u16), 2);
        let slots: Vec<_> = (0..4)
            .map(|i| read_volatile((base + l.avail() + 4 + 2 * i) as *const u16))
            .collect();
        assert_eq!(slots, [0, 3, 2, 1]);
        let before = words.clone();
        assert_eq!(ring.publish(&mut producer, 65534, 0), Err(Error::QueueFull));
        assert_eq!(
            ring.publish(&mut producer, 65533, 0),
            Err(Error::InvalidIndex)
        );
        assert_eq!(ring.publish(&mut producer, 2, 4), Err(Error::InvalidHead));
        assert_eq!(producer, 2);
        assert_eq!(words, before);
    }
}

#[test]
fn consumer_wrap_multi_completion_and_invalid_progress() {
    let l = Layout::new(4).unwrap();
    let mut words = memory(l);
    let base = words.as_mut_ptr() as usize;
    let ring = l.memory(base, words.len() * 8).unwrap();
    unsafe {
        assert_eq!(ring.used_index(), 0);
        assert_eq!(ring.completion(0, 0), Ok(None));
        assert_eq!(ring.completion(65535, 0), Err(Error::InvalidIndex));
        device_write(base, l, 65535, 0, 3, 19);
        device_write(base, l, 0, 1, 1, 25);
        assert_eq!(l.pending(1, 65535, 2), Ok(2));
        assert_eq!(
            ring.completion(65535, 2),
            Ok(Some(Used { id: 3, length: 19 }))
        );
        assert_eq!(ring.completion(0, 1), Ok(Some(Used { id: 1, length: 25 })));
        assert_eq!(ring.completion(65535, 1), Err(Error::InvalidIndex));
        assert_eq!(ring.completion(1, 5), Err(Error::InvalidIndex));
        device_write(base, l, 1, 2, 4, 0);
        assert_eq!(ring.completion(1, 1), Err(Error::InvalidHead));
    }
}

#[test]
fn guard_bytes_and_descriptors_remain_untouched() {
    let l = Layout::new(8).unwrap();
    let mut words = memory(l);
    let base = words.as_mut_ptr() as usize;
    let mut prefix = vec![0xfeed_beef_cafe_babe; l.avail() / 8];
    words[..prefix.len()].copy_from_slice(&prefix);
    let guard = l.bytes().div_ceil(8);
    words[guard..].fill(u64::MAX);
    let ring = l.memory(base, l.bytes()).unwrap();
    let mut idx = 0;
    unsafe {
        ring.publish(&mut idx, 0, 0).unwrap();
        device_write(base, l, 0, 1, 0, 32);
        assert_eq!(ring.completion(0, 1), Ok(Some(Used { id: 0, length: 32 })));
    }
    assert_eq!(&words[..prefix.len()], &prefix);
    assert!(words[guard..].iter().all(|&x| x == u64::MAX));
    prefix.clear();
}

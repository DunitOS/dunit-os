//! Host model for the Gen2 RFH's coherent DMA writes.

#[path = "../kernel/src/drivers/wifi/gen2_alive.rs"]
mod gen2_alive;

use gen2_alive::{
    Alive, Error, Packet, ReceiveStep, RxAddresses, RxRing, BUFFER_BYTES, DMA_BYTES, PUBLISH_INDEX, RING_ENTRIES,
};
use std::{alloc, ptr};

const PHYS: u64 = 0x20_0000;
const USED: usize = 4096;
const STATUS: usize = 6144;
const BUFFERS: usize = 8192;
const MEM_LAYOUT: alloc::Layout = match alloc::Layout::from_size_align(DMA_BYTES, BUFFER_BYTES) {
    Ok(layout) => layout,
    Err(_) => panic!("bad DMA layout"),
};

struct MockDma {
    memory: *mut u8,
    ring: RxRing,
}

impl MockDma {
    fn new() -> Self {
        let memory = unsafe { alloc::alloc(MEM_LAYOUT) };
        if memory.is_null() {
            alloc::handle_alloc_error(MEM_LAYOUT);
        }
        // Firmware begins with exclusive access to the queue only after
        // allocation and initialization. The model writes through raw addresses.
        let ring = unsafe { RxRing::prepare(memory, PHYS, DMA_BYTES) }.unwrap();
        Self { memory, ring }
    }

    fn write_bytes(&self, offset: usize, bytes: &[u8]) {
        assert!(offset + bytes.len() <= DMA_BYTES);
        unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), self.memory.add(offset), bytes.len()) };
    }

    fn used(&self, slot: usize, vid: u32) {
        self.write_bytes(USED + (slot % RING_ENTRIES) * 4, &vid.to_le_bytes());
    }

    fn close(&self, count: u16) {
        self.write_bytes(STATUS, &count.to_le_bytes());
    }

    fn free_descriptor(&self, slot: usize) -> u64 {
        let offset = (slot % RING_ENTRIES) * 8;
        u64::from_le(unsafe { ptr::read(self.memory.add(offset).cast::<u64>()) })
    }

    fn packet(&self, vid: usize, offset: usize, length: u32, cmd: [u8; 4]) -> usize {
        let header = BUFFERS + (vid - 1) * BUFFER_BYTES + offset;
        self.write_bytes(header, &length.to_le_bytes());
        self.write_bytes(header + 4, &cmd);
        header + 8
    }

    fn alive(&self, vid: usize, offset: usize, status: u16, flags: u16) {
        let payload = self.packet(vid, offset, 148, [1, 0, 0, 0x80]);
        self.write_bytes(payload, &status.to_le_bytes());
        self.write_bytes(payload + 2, &flags.to_le_bytes());
        for (field, value) in [(4, 23u32), (8, 24), (100, 77), (104, 0xdda5_33c6)] {
            self.write_bytes(payload + field, &value.to_le_bytes());
        }
    }

    fn publish_commands(&mut self) {
        self.alive(1, 0, 0xcafe, 0);
        self.used(0, 1);
        self.close(1);
        assert!(matches!(self.ring.poll(), Ok(Some(_))));
        assert_eq!(self.ring.extend_for_commands(), Ok(504));
    }
}

impl Drop for MockDma {
    fn drop(&mut self) {
        unsafe { alloc::dealloc(self.memory, MEM_LAYOUT) };
    }
}

#[test]
fn places_aligned_queues_and_valid_buffer_ids() {
    let mut dma = MockDma::new();
    assert_eq!(DMA_BYTES, BUFFERS + 512 * BUFFER_BYTES);
    assert_eq!(
        dma.ring.addresses(),
        RxAddresses {
            free: PHYS,
            used: PHYS + 4096,
            status: PHYS + 6144
        }
    );
    for i in [0, 7, 8, 511] {
        let descriptor = unsafe { ptr::read(dma.memory.add(i * 8).cast::<u64>()) };
        let expected = (PHYS + (BUFFERS + i * BUFFER_BYTES) as u64) | (i + 1) as u64;
        assert_eq!(u64::from_le(descriptor), expected);
    }
    assert_eq!(dma.ring.poll(), Ok(None));
}

#[test]
fn restores_free_descriptors_once_and_preserves_receive_status() {
    let mut dma = MockDma::new();
    let tail = 511 * 8;
    let completion = [7, 0, 0, 0x80];
    let status = [1, 0, 2, 0, 3, 0, 4, 0, 5, 6, 7, 8];
    dma.write_bytes(tail, &[0; 8]);
    dma.write_bytes(USED, &completion);
    dma.write_bytes(STATUS, &status);
    unsafe { dma.ring.refresh_descriptors() }.unwrap();

    let expected = (PHYS + (BUFFERS + 511 * BUFFER_BYTES) as u64) | 512;
    let descriptor = unsafe { ptr::read(dma.memory.add(tail).cast::<u64>()) };
    assert_eq!(u64::from_le(descriptor), expected);
    unsafe {
        assert_eq!(
            std::slice::from_raw_parts(dma.memory.add(USED), 4),
            completion
        );
        assert_eq!(
            std::slice::from_raw_parts(dma.memory.add(STATUS), 12),
            status
        );
    }

    dma.write_bytes(tail, &[0; 8]);
    assert_eq!(
        unsafe { dma.ring.refresh_descriptors() },
        Err(Error::DescriptorsRefreshed)
    );
    assert_eq!(unsafe { ptr::read(dma.memory.add(tail).cast::<u64>()) }, 0);
}

#[test]
fn follows_completion_id_and_packet_alignment() {
    let mut dma = MockDma::new();
    assert_eq!(PUBLISH_INDEX, 8);
    dma.packet(7, 0, 7, [1, 3, 0, 0x80]);
    dma.alive(7, 64, 0xcafe, 1);
    dma.used(0, 0x8000_0007);
    dma.close(0x4001);
    assert_eq!(
        dma.ring.poll(),
        Ok(Some(Alive {
            flags: 1,
            lmac_major: 23,
            lmac_minor: 24,
            umac_major: 77,
            umac_minor: 0xdda5_33c6
        }))
    );
    assert_eq!(dma.ring.poll(), Ok(None));
}

#[test]
fn keeps_packets_in_the_same_buffer_after_alive() {
    let mut dma = MockDma::new();
    dma.alive(7, 0, 0xcafe, 1);
    let offset = dma.packet(7, 192, 7, [0xff, 0x4a, 0x23, 0x81]);
    dma.write_bytes(offset, &[0xde, 0xad, 0xbe]);
    dma.packet(7, 256, 4, [0x01, 0x03, 0xf2, 0x04]);
    dma.used(0, 7);
    dma.close(1);

    assert!(matches!(dma.ring.poll(), Ok(Some(_))));
    assert_eq!(dma.ring.poll(), Ok(None));
    assert_eq!(dma.ring.extend_for_commands(), Ok(504));
    let mut payload = [0xff; 4];
    assert_eq!(
        dma.ring.poll_packet(&mut payload),
        Ok(Some(Packet {
            opcode: 0xff,
            group: 0x4a,
            sequence: 0x8123,
            payload_len: 3,
        }))
    );
    assert_eq!(payload, [0xde, 0xad, 0xbe, 0xff]);
    assert_eq!(
        dma.ring.poll_packet(&mut []),
        Ok(Some(Packet {
            opcode: 0x01,
            group: 0x03,
            sequence: 0x04f2,
            payload_len: 0,
        }))
    );
    assert_eq!(dma.ring.poll_packet(&mut payload), Ok(None));
}

#[test]
fn retries_full_buffer_payload_without_consuming_it_or_the_next_completion() {
    let mut dma = MockDma::new();
    let data = [0xac; BUFFER_BYTES - 8];
    let offset = dma.packet(3, 0, (data.len() + 4) as u32, [0x02, 0x03, 0x09, 0x05]);
    dma.write_bytes(offset, &data);
    dma.packet(4, 0, 4, [0x01, 0x03, 0x0a, 0x05]);
    dma.used(0, 3);
    dma.used(1, 4);
    dma.close(2);

    let mut short = [0xff; 8];
    assert_eq!(
        dma.ring.poll_packet(&mut short),
        Err(Error::PayloadBuffer(data.len()))
    );
    assert_eq!(short, [0xff; 8]);
    let mut buffer = [0; BUFFER_BYTES - 8];
    assert_eq!(
        dma.ring.poll_packet(&mut buffer),
        Ok(Some(Packet {
            opcode: 0x02,
            group: 0x03,
            sequence: 0x0509,
            payload_len: data.len(),
        }))
    );
    assert_eq!(buffer, data);
    assert_eq!(
        dma.ring.poll_packet(&mut []),
        Ok(Some(Packet {
            opcode: 0x01,
            group: 0x03,
            sequence: 0x050a,
            payload_len: 0,
        }))
    );
    assert_eq!(dma.ring.poll_packet(&mut buffer), Ok(None));
}

#[test]
fn extends_the_diagnostic_pool_only_once_after_successful_alive() {
    let mut dma = MockDma::new();
    assert_eq!(dma.ring.extend_for_commands(), Err(Error::AlivePending));
    dma.alive(1, 0, 0xdead, 0);
    dma.used(0, 1);
    dma.close(1);
    assert_eq!(dma.ring.poll(), Err(Error::AliveStatus(0xdead)));
    assert_eq!(dma.ring.extend_for_commands(), Err(Error::AlivePending));
    dma.alive(2, 0, 0xcafe, 1);
    dma.used(1, 2);
    dma.close(2);
    assert!(matches!(dma.ring.poll(), Ok(Some(_))));

    assert_eq!(dma.ring.extend_for_commands(), Ok(504));
    assert_eq!(
        dma.ring.extend_for_commands(),
        Err(Error::CommandsPublished)
    );
    dma.close(505);
    assert_eq!(dma.ring.poll_packet(&mut []), Err(Error::Producer(505)));

    // The top published VID is valid. Exercise IDs on both sides of a
    // bitmap word boundary and verify ownership while waiting for restock.
    dma.used(2, 505);
    dma.close(3);
    assert_eq!(dma.ring.poll_packet(&mut []), Err(Error::Vid(505)));
    for (slot, vid) in [(2, 64), (3, 65), (4, 504), (5, 65)] {
        dma.used(slot, vid);
    }
    dma.close(6);
    assert_eq!(dma.ring.poll_packet(&mut []), Err(Error::DuplicateVid(65)));
    dma.used(5, 1);
    assert_eq!(dma.ring.poll_packet(&mut []), Err(Error::DuplicateVid(1)));
}

#[test]
fn drains_and_restocks_the_entire_backlog_of_posted_buffers() {
    let mut dma = MockDma::new();
    dma.publish_commands();

    for slot in 1..504 {
        dma.used(slot, (slot + 1) as u32);
    }
    dma.packet(504, 0, 4, [0x0f, 0, 0, 0x80]);
    dma.close(504);
    assert_eq!(
        dma.ring.poll_packet(&mut []),
        Ok(Some(Packet {
            opcode: 0x0f,
            group: 0,
            sequence: 0x8000,
            payload_len: 0
        }))
    );
    // The current RB stays CPU owned until its terminator has been read.
    assert_eq!(dma.ring.restock(), Some(488));
    assert_eq!(dma.ring.poll_packet(&mut []), Ok(None));
    assert_eq!(dma.ring.restock(), Some(496));
    assert_eq!(dma.ring.restock(), None);
    for slot in 0..504 {
        let descriptor = dma.free_descriptor(504 + slot);
        assert_eq!(descriptor & 0xfff, (513 + slot) as u64);
        assert_eq!(
            descriptor & !0xfff,
            PHYS + (BUFFERS + slot * BUFFER_BYTES) as u64
        );
    }
}

#[test]
fn waits_for_the_entire_rb_before_reposting_and_clears_old_packet_headers() {
    let mut dma = MockDma::new();
    dma.publish_commands();
    for slot in 1..8 {
        dma.used(slot, (slot + 1) as u32);
    }
    dma.packet(8, 0, 4, [0x0a, 0, 0, 0x80]);
    let data = dma.packet(8, 64, 7, [0x0b, 0, 0, 0x80]);
    dma.write_bytes(data, &[1, 2, 3]);
    dma.close(8);

    assert_eq!(dma.ring.poll_packet(&mut []).unwrap().unwrap().opcode, 0x0a);
    assert_eq!(dma.ring.restock(), None);
    assert_eq!(dma.free_descriptor(511) & 0xfff, 512);
    assert_eq!(dma.ring.poll_packet(&mut []), Err(Error::PayloadBuffer(3)));
    assert_eq!(dma.ring.restock(), None);

    let mut payload = [0; 3];
    assert_eq!(
        dma.ring.poll_packet(&mut payload).unwrap().unwrap().opcode,
        0x0b
    );
    assert_eq!(payload, [1, 2, 3]);
    assert_eq!(dma.ring.poll_packet(&mut []), Ok(None));
    assert_eq!(dma.ring.restock(), Some(0));
    assert_eq!(dma.free_descriptor(511) & 0xfff, 520);

    dma.packet(8, 0, 4, [0x0c, 0, 0, 0x80]);
    dma.used(8, 520);
    dma.close(9);
    assert_eq!(dma.ring.poll_packet(&mut []).unwrap().unwrap().opcode, 0x0c);
    assert_eq!(dma.ring.poll_packet(&mut []), Ok(None));
    assert_eq!(dma.ring.restock(), None);
}

#[test]
fn advances_free_and_used_indices_independently_across_wrap() {
    let mut dma = MockDma::new();
    dma.publish_commands();
    for slot in 1..8 {
        dma.used(slot, (slot + 1) as u32);
    }
    dma.close(8);
    assert_eq!(dma.ring.poll_packet(&mut []), Ok(None));
    assert_eq!(dma.ring.restock(), Some(0));

    let mut free_batch = 504;
    let mut closed = 8;
    for generation in 1..=66 {
        // Feed returned buffers in reverse order. The used index wraps later
        // than the free index, and the raw status keeps bit 9 set on wrap.
        for (i, buffer) in (0..8).rev().enumerate() {
            let descriptor = dma.free_descriptor(free_batch + buffer);
            let vid = descriptor as u32 & 0xfff;
            assert_eq!(vid, (generation % 8 * 512 + buffer + 1) as u32);
            assert_eq!(
                descriptor & !0xfff,
                PHYS + (BUFFERS + buffer * BUFFER_BYTES) as u64
            );
            dma.used(closed + i, vid);
        }
        closed += 8;
        dma.close(closed as u16);
        assert_eq!(dma.ring.poll_packet(&mut []), Ok(None));
        free_batch = (free_batch + 8) % RING_ENTRIES;
        let next_producer = ((free_batch + 8) % RING_ENTRIES) as u16;
        assert_eq!(dma.ring.restock(), Some(next_producer));
    }
}

#[test]
fn rejects_an_already_queued_vid_from_before_its_buffer_was_reposted() {
    let mut dma = MockDma::new();
    dma.publish_commands();
    for slot in 1..8 {
        dma.used(slot, (slot + 1) as u32);
    }
    dma.used(8, 1); // Stale duplicate in the closed backlog.
    dma.packet(8, 0, (BUFFER_BYTES - 4) as u32, [0x0a, 0, 0, 0x80]);
    dma.close(9);

    let mut payload = [0; BUFFER_BYTES - 8];
    let packet = dma.ring.poll_packet(&mut payload).unwrap().unwrap();
    assert_eq!(packet.payload_len, payload.len());
    assert_eq!(dma.ring.restock(), Some(0));
    assert_eq!(dma.free_descriptor(504) & 0xfff, 513);
    assert_eq!(dma.ring.poll_packet(&mut []), Err(Error::Vid(1)));
}

#[test]
fn rejects_producer_outside_the_published_batch_or_going_backwards() {
    let mut dma = MockDma::new();
    dma.close(9);
    assert_eq!(dma.ring.poll(), Err(Error::Producer(9)));
    dma.used(0, 1);
    dma.close(1);
    assert_eq!(dma.ring.poll(), Ok(None));
    dma.close(0);
    assert_eq!(dma.ring.poll(), Err(Error::Producer(0)));
}

#[test]
fn rejects_a_regressing_closed_index_even_if_it_is_ahead_of_used_read() {
    let mut dma = MockDma::new();
    dma.packet(1, 0, 4, [0x0a, 0, 0, 0x80]);
    dma.used(0, 1);
    dma.close(4);
    assert_eq!(dma.ring.poll_packet(&mut []).unwrap().unwrap().opcode, 0x0a);
    dma.close(3);
    assert_eq!(dma.ring.poll_packet(&mut []), Err(Error::Producer(3)));
}

#[test]
fn rejects_invalid_and_duplicate_completion_ids() {
    let mut dma = MockDma::new();
    dma.close(1);
    assert_eq!(dma.ring.poll(), Err(Error::Vid(0)));
    dma.used(0, 9);
    assert_eq!(dma.ring.poll(), Err(Error::Vid(9)));
    dma.used(0, 3);
    dma.used(1, 3);
    dma.close(2);
    assert_eq!(dma.ring.poll(), Err(Error::DuplicateVid(3)));
}

#[test]
fn rejects_bad_rx_lengths_and_wrong_queue() {
    let mut dma = MockDma::new();
    dma.packet(1, 0, 4093, [1, 0, 0, 0x80]);
    dma.used(0, 1);
    dma.close(1);
    assert_eq!(dma.ring.poll(), Err(Error::Packet));
    dma.packet(2, 0, 148 | (1 << 16), [1, 0, 0, 0x80]);
    dma.used(1, 2);
    dma.close(2);
    assert_eq!(dma.ring.poll(), Err(Error::Packet));
}

#[test]
fn accepts_only_successful_api77_alive_v6_payloads() {
    let mut dma = MockDma::new();
    dma.packet(1, 0, 120, [1, 0, 0, 0x80]); // v4 body + command header
    dma.used(0, 1);
    dma.close(1);
    assert_eq!(dma.ring.poll(), Err(Error::AliveLength(116)));

    dma.alive(2, 0, 0xdead, 0);
    dma.used(1, 2);
    dma.close(2);
    assert_eq!(dma.ring.poll(), Err(Error::AliveStatus(0xdead)));
}

#[test]
fn rejects_unaligned_short_and_overflowing_dma_allocations() {
    let dma = MockDma::new();
    for (virt, phys, len) in [
        (ptr::null_mut(), PHYS, DMA_BYTES),
        (dma.memory.wrapping_add(1), PHYS, DMA_BYTES),
        (dma.memory, PHYS + 1, DMA_BYTES),
        (dma.memory, PHYS, DMA_BYTES - 1),
        (dma.memory, u64::MAX & !0xfff, DMA_BYTES),
    ] {
        let result = unsafe { RxRing::prepare(virt, phys, len) };
        assert!(matches!(result, Err(Error::InvalidDma)));
    }
}

#[test]
fn bounded_receive_defers_empty_completed_pages() {
    let mut dma=MockDma::new();
    dma.publish_commands();
    for slot in 1..=5 {dma.used(slot,(slot+1) as u32);}
    let payload=dma.packet(6,0,5,[0xee,0,0,0x80]);
    dma.write_bytes(payload,&[42]);
    dma.close(6);
    let mut out=[0;8];
    assert_eq!(dma.ring.poll_packet_bounded(&mut out,2),Ok(ReceiveStep::Progress));
    assert_eq!(dma.ring.poll_packet_bounded(&mut out,2),Ok(ReceiveStep::Progress));
    assert!(matches!(dma.ring.poll_packet_bounded(&mut out,2),Ok(ReceiveStep::Packet(Packet{opcode:0xee,..}))));
    assert_eq!(out[0],42);
    assert_eq!(dma.ring.poll_packet_bounded(&mut out,2),Ok(ReceiveStep::Idle));
}

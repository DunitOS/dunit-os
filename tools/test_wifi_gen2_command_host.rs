//! Host model of command DMA for Intel AX200 and AX201.

use super::{
    context::COMMAND_BYTES,
    gen2_command::{tfh, CommandId, CommandQueue, Error, DOORBELL, PAYLOAD_BYTES},
};
use std::{alloc, ptr, slice};

const BASE: u64 = 0x10_0000;
const PAYLOAD_PHYS: u64 = BASE + 8192;
const DMA_LAYOUT: alloc::Layout = match alloc::Layout::from_size_align(12288, 4096) {
    Ok(layout) => layout,
    Err(_) => panic!("bad DMA layout"),
};
const INIT: CommandId = CommandId {
    opcode: 3,
    group: 2,
    version: 1,
};

struct Dma {
    memory: *mut u8,
    queue: CommandQueue,
}

impl Dma {
    fn new() -> Self {
        Self::with_payload_address(PAYLOAD_PHYS)
    }

    fn with_payload_address(payload_phys: u64) -> Self {
        let memory = unsafe { alloc::alloc(DMA_LAYOUT) };
        if memory.is_null() {
            alloc::handle_alloc_error(DMA_LAYOUT);
        }
        let queue = unsafe {
            ptr::write_bytes(memory, 0xa5, DMA_LAYOUT.size());
            CommandQueue::prepare(memory, BASE, memory.add(8192), payload_phys).unwrap()
        };
        Self { memory, queue }
    }

    fn bytes(&self, index: usize, length: usize) -> &[u8] {
        assert!(index + length <= DMA_LAYOUT.size());
        unsafe { slice::from_raw_parts(self.memory.add(index), length) }
    }

    fn descriptor(&self, slot: usize) -> &[u8] {
        self.bytes(slot * 256, 256)
    }

    fn payload(&self, length: usize) -> &[u8] {
        self.bytes(8192, length)
    }
}

impl Drop for Dma {
    fn drop(&mut self) {
        unsafe { alloc::dealloc(self.memory, DMA_LAYOUT) };
    }
}

#[test]
fn initializes_dma_and_encodes_the_command_and_first_descriptor() {
    let mut dma = Dma::new();
    assert_eq!(DOORBELL, 0x460);
    assert_eq!(COMMAND_BYTES, 8192);
    assert_eq!(PAYLOAD_BYTES, 4096);
    assert_eq!(dma.bytes(0, DMA_LAYOUT.size()), &vec![0; DMA_LAYOUT.size()]);

    assert_eq!(dma.queue.submit(INIT, &[1, 0, 0, 0]), Ok(1));
    assert_eq!(dma.payload(12), [3, 2, 0, 0, 4, 0, 0, 1, 1, 0, 0, 0]);
    let mut expected = [0; 256];
    expected[..12].copy_from_slice(&[1, 0, 12, 0, 0, 0x20, 0x10, 0, 0, 0, 0, 0]);
    assert_eq!(dma.descriptor(0), expected);
    assert_eq!(dma.descriptor(1), [0; 256]);
}

#[test]
fn splits_at_twenty_bytes_and_accepts_a_full_payload_page() {
    let mut dma = Dma::new();
    assert_eq!(dma.queue.submit(INIT, &[0x5a; 12]), Ok(1));
    assert_eq!(&dma.descriptor(0)[..4], [1, 0, 20, 0]);
    assert_eq!(dma.queue.complete(3, 2, 0), Ok(true));

    assert_eq!(dma.queue.submit(INIT, &[0x33; 13]), Ok(2));
    let tfd = dma.descriptor(1);
    assert_eq!(&tfd[..4], [2, 0, 20, 0]);
    assert_eq!(&tfd[4..12], PAYLOAD_PHYS.to_le_bytes());
    assert_eq!(&tfd[12..14], [1, 0]);
    assert_eq!(&tfd[14..22], (PAYLOAD_PHYS + 20).to_le_bytes());
    assert_eq!(dma.queue.complete(3, 2, 1), Ok(true));

    let maximum = [0x99; 4088];
    assert_eq!(dma.queue.submit(INIT, &maximum), Ok(3));
    assert_eq!(dma.payload(8), [3, 2, 2, 0, 0xf8, 0x0f, 0, 1]);
    assert_eq!(&dma.payload(4096)[8..], &maximum);
    assert_eq!(&dma.descriptor(2)[12..14], (4076u16).to_le_bytes());
}

#[test]
fn only_matching_responses_allow_the_payload_to_be_reused() {
    let mut dma = Dma::new();
    assert_eq!(dma.queue.complete(3, 2, 0), Ok(false));
    assert_eq!(dma.queue.submit(INIT, &[1]), Ok(1));
    let command = [3, 2, 0, 0, 1, 0, 0, 1, 1];

    for (opcode, group, sequence) in [
        (3, 2, 0x8000), // Firmware notification with the same opcode.
        (3, 2, 0x100),  // Other queue.
        (3, 2, 255),    // Earlier sequence.
        (4, 2, 0),      // Other opcode.
        (3, 3, 0),      // Other group.
        (3, 0x43, 0),   // Failure from a different group.
    ] {
        assert_eq!(dma.queue.complete(opcode, group, sequence), Ok(false));
        assert_eq!(dma.queue.submit(INIT, &[2]), Err(Error::Busy));
        assert_eq!(dma.payload(command.len()), command);
    }

    assert_eq!(dma.queue.complete(3, 0x42, 0), Err(Error::FirmwareRejected));
    assert_eq!(dma.queue.submit(INIT, &[]), Ok(2));
    assert_eq!(dma.queue.complete(3, 2, 0), Ok(false));
    assert_eq!(dma.queue.complete(3, 2, 1), Ok(true));
    assert_eq!(dma.queue.complete(3, 2, 1), Ok(false));
}

#[test]
fn keeps_the_full_hardware_index_when_descriptors_wrap() {
    let mut dma = Dma::new();
    assert_eq!(dma.queue.submit(INIT, &[0; 13]), Ok(1));
    assert_eq!(dma.queue.complete(3, 2, 0), Ok(true));
    for index in 1..=257u16 {
        let hw_index = index as u8;
        let slot = usize::from(hw_index & 31);
        let next = hw_index.wrapping_add(1);
        assert_eq!(dma.queue.submit(INIT, &[]), Ok(u32::from(next)));
        assert_eq!(dma.payload(8), [3, 2, hw_index, 0, 0, 0, 0, 1]);
        assert_eq!(&dma.descriptor(slot)[..4], [1, 0, 8, 0]);
        assert_eq!(&dma.descriptor(slot)[12..], [0; 244]);
        assert_eq!(dma.queue.complete(3, 2, u16::from(hw_index)), Ok(true));
    }
}

#[test]
fn accepts_legacy_reply_encodings_for_legacy_commands() {
    let mut dma = Dma::new();
    let command = CommandId { group: 0, ..INIT };
    assert_eq!(dma.queue.submit(command, &[]), Ok(1));
    assert_eq!(dma.payload(8), [3, 1, 0, 0, 0, 0, 0, 1]);
    assert_eq!(dma.queue.complete(3, 1, 0), Ok(true));
    assert_eq!(dma.queue.submit(command, &[]), Ok(2));
    assert_eq!(dma.queue.complete(3, 0, 1), Ok(true));

    let command = CommandId { group: 1, ..INIT };
    assert_eq!(dma.queue.submit(command, &[]), Ok(3));
    assert_eq!(dma.queue.complete(3, 0, 2), Ok(false));
    assert_eq!(dma.queue.complete(3, 1, 2), Ok(true));
}

#[test]
fn rejects_invalid_commands_before_touching_dma() {
    let mut dma = Dma::new();
    assert_eq!(
        dma.queue.submit(INIT, &[0x66; 4089]),
        Err(Error::PayloadTooLong)
    );
    assert_eq!(
        dma.queue.submit(
            CommandId {
                group: 0x42,
                ..INIT
            },
            &[]
        ),
        Err(Error::InvalidGroup)
    );
    assert_eq!(dma.bytes(0, DMA_LAYOUT.size()), &vec![0; DMA_LAYOUT.size()]);
    assert_eq!(dma.queue.submit(INIT, &[]), Ok(1));
}

#[test]
fn transfer_buffer_does_not_end_at_the_four_gib_boundary() {
    let mut dma = Dma::with_payload_address(0xffff_f000);
    assert_eq!(
        dma.queue.submit(INIT, &[0x66; 4088]),
        Err(Error::InvalidDma)
    );
    assert_eq!(dma.queue.submit(INIT, &[0x66; 4087]), Ok(1));
}

#[test]
fn tfh_encodes_disjoint_transfer_buffers_and_clears_unused_slots() {
    let descriptor = tfh::encode(&[
        tfh::Transfer {
            address: 0x0010_0000,
            length: 20,
        },
        tfh::Transfer {
            address: 0x1122_3344_5566_7789,
            length: 0x0234,
        },
        tfh::Transfer {
            address: 0x12_0030_0000,
            length: 7,
        },
    ])
    .unwrap();
    assert_eq!(descriptor[..12], [3, 0, 20, 0, 0, 0, 0x10, 0, 0, 0, 0, 0]);
    assert_eq!(
        descriptor[12..22],
        [0x34, 0x02, 0x89, 0x77, 0x66, 0x55, 0x44, 0x33, 0x22, 0x11]
    );
    assert_eq!(descriptor[22..32], [7, 0, 0, 0, 0x30, 0, 0x12, 0, 0, 0]);
    assert_eq!(descriptor[32..], [0; 224]);
}

#[test]
fn tfh_checks_transfer_count_and_buffer_length() {
    let transfer = tfh::Transfer {
        address: 0x0010_0000,
        length: 1,
    };
    let full = tfh::encode(&[transfer; 25]).unwrap();
    assert_eq!(full[..2], [25, 0]);
    assert_eq!(full[242..252], [1, 0, 0, 0, 0x10, 0, 0, 0, 0, 0]);
    assert_eq!(full[252..], [0; 4]);
    for transfers in [&[][..], &[transfer; 26][..]] {
        assert_eq!(tfh::encode(transfers), Err(tfh::Error::Count));
    }

    let maximum = tfh::Transfer {
        length: 4092,
        ..transfer
    };
    assert_eq!(tfh::encode(&[maximum]).unwrap()[2..4], [0xfc, 0x0f]);
    for length in [0, 4093, usize::MAX] {
        assert_eq!(
            tfh::encode(&[tfh::Transfer { length, ..transfer }]),
            Err(tfh::Error::Length)
        );
    }
}

#[test]
fn tfh_rejects_overflow_and_crossing_or_ending_at_any_four_gib_boundary() {
    let transfer = tfh::Transfer {
        address: 0x01_ffff_fff0,
        length: 15,
    };
    assert!(tfh::encode(&[transfer]).is_ok());
    for (address, length) in [
        (0xffff_fff0, 16),
        (0x01_ffff_fff0, 16),
        (0x01_ffff_fff0, 17),
        (u64::MAX - 2, 3),
    ] {
        assert_eq!(
            tfh::encode(&[transfer, tfh::Transfer { address, length }]),
            Err(tfh::Error::Address)
        );
    }
}

#[test]
fn rejects_unaligned_overlapping_or_unaddressable_dma() {
    let dma = Dma::new();
    let desc = dma.memory;
    let payload = desc.wrapping_add(8192);
    for (desc, desc_phys, payload, payload_phys) in [
        (ptr::null_mut(), BASE, payload, PAYLOAD_PHYS),
        (desc.wrapping_add(1), BASE, payload, PAYLOAD_PHYS),
        (desc, BASE + 1, payload, PAYLOAD_PHYS),
        (desc, 0, payload, PAYLOAD_PHYS),
        (desc, BASE, payload.wrapping_add(256), PAYLOAD_PHYS),
        (desc, BASE, payload, PAYLOAD_PHYS + 256),
        (desc, BASE, desc.wrapping_add(4096), PAYLOAD_PHYS),
        (desc, BASE, payload, BASE + 4096),
        (desc, 0xffff_f000, payload, PAYLOAD_PHYS),
        (desc, BASE, payload, 1 << 32),
        (desc, BASE, payload, u64::MAX & !0xfff),
    ] {
        assert_eq!(
            unsafe { CommandQueue::prepare(desc, desc_phys, payload, payload_phys) }.err(),
            Some(Error::InvalidDma)
        );
    }
}

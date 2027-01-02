//! Drive Gen2 initialization and passive scanning through the RFH and command rings.

use super::{
    alive::{self, RxAddresses, RxRing},
    command::{self, CommandId, CommandQueue},
    context::{COMMAND_BYTES, COMMAND_ENTRIES},
    firmware_init::{Error, Session, Step},
    nvm,
    registers::{self, Registers},
    scan_run::{self, Error as ScanError, Report},
};
use std::{alloc, ptr, slice};

const BASE: u64 = 0x20_0000;
const COMMAND_PAYLOAD: u64 = BASE + COMMAND_BYTES as u64;
const RECEIVE: u64 = COMMAND_PAYLOAD + command::PAYLOAD_BYTES as u64;
const LAYOUT: alloc::Layout = match alloc::Layout::from_size_align(
    COMMAND_BYTES + command::PAYLOAD_BYTES + alive::DMA_BYTES,
    4096,
) {
    Ok(layout) => layout,
    Err(_) => panic!("bad DMA layout"),
};

const CSR_INT: usize = 0x008;
const CSR_FH_INT_STATUS: usize = 0x010;
const CSR_GP_CNTRL: usize = 0x024;
const CSR_HW_REV: usize = 0x028;
const CSR_MAC_STRAP_HI: usize = 0x388;
const CSR_MAC_STRAP_LO: usize = 0x38c;
const RFH_RX_WRITE_INDEX: usize = 0x1c80;
const MAC_ACCESS: u32 = 1 << 3;
const INT_RX: u32 = 1 << 31;
const INT_SW_ERROR: u32 = 1 << 25;
const RX_MASK: usize = alive::RING_ENTRIES - 1;

const INIT_CONFIG: [u8; 12] = [0x03, 0x02, 0, 0, 4, 0, 0, 0, 2, 0, 0, 0];
const NVM_COMPLETE: [u8; 12] = [0x00, 0x0c, 1, 0, 4, 0, 0, 0, 0, 0, 0, 0];
const GET_INFO: [u8; 12] = [0x02, 0x0c, 2, 0, 4, 0, 0, 0, 0, 0, 0, 0];
const EXPECTED_MAC: [u8; 6] = [0x02, 0xa1, 0xb2, 0xc3, 0xd4, 0xe5];

struct Dma(*mut u8);

impl Dma {
    fn new() -> Self {
        let memory = unsafe { alloc::alloc(LAYOUT) };
        if memory.is_null() {
            alloc::handle_alloc_error(LAYOUT);
        }
        Self(memory)
    }

    fn at(&self, address: u64, len: usize) -> *mut u8 {
        let offset = usize::try_from(address.checked_sub(BASE).unwrap()).unwrap();
        assert!(offset.checked_add(len).unwrap() <= LAYOUT.size());
        unsafe { self.0.add(offset) }
    }

    fn read<const N: usize>(&self, address: u64) -> [u8; N] {
        unsafe { self.at(address, N).cast::<[u8; N]>().read() }
    }

    fn bytes(&self, address: u64, len: usize) -> &[u8] {
        unsafe { slice::from_raw_parts(self.at(address, len), len) }
    }

    fn write(&self, address: u64, bytes: &[u8]) {
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), self.at(address, bytes.len()), bytes.len())
        };
    }
}

impl Drop for Dma {
    fn drop(&mut self) {
        unsafe { alloc::dealloc(self.0, LAYOUT) };
    }
}

#[derive(Clone, Copy)]
struct Frame<'a> {
    header: [u8; 4],
    body: &'a [u8],
}

impl Frame<'static> {
    const fn empty(header: [u8; 4]) -> Self {
        Self { header, body: &[] }
    }
}

const INIT_ACK: Frame<'static> = Frame::empty([0x03, 0x02, 0, 0]);
const NVM_COMPLETE_ACK: Frame<'static> = Frame::empty([0x00, 0x0c, 1, 0]);

#[derive(Clone, Copy)]
struct Reply<'a> {
    frames: &'a [Frame<'a>],
    extra_cause: u32,
}

impl<'a> Reply<'a> {
    const fn receive(frames: &'a [Frame<'a>]) -> Self {
        Self {
            frames,
            extra_cause: 0,
        }
    }
}

struct Card<'a> {
    dma: &'a Dma,
    rx: RxAddresses,
    replies: &'a [Reply<'a>],
    commands: Vec<Vec<u8>>,
    receive_limit: usize,
    closed: usize,
    cause: u32,
    gp_control: u32,
    phase_us_left: u32,
    poll_cost_us: u32,
}

impl Card<'_> {
    fn post(&mut self, frames: &[Frame<'_>]) {
        assert!(self.closed < self.receive_limit);
        let slot = (self.closed & RX_MASK) as u64;
        let rbd = u64::from_le_bytes(self.dma.read(self.rx.free + slot * 8));
        let buffer = rbd & !0xfff;
        let vid = (rbd & 0xfff) as u32;
        assert_ne!(vid, 0);
        let mut offset = 0;
        for frame in frames {
            let length = frame.body.len() + 4;
            let next = (offset + 4 + length).next_multiple_of(64);
            assert!(next <= alive::BUFFER_BYTES);
            let packet = buffer + offset as u64;
            self.dma.write(packet, &(length as u32).to_le_bytes());
            self.dma.write(packet + 4, &frame.header);
            self.dma.write(packet + 8, frame.body);
            offset = next;
        }
        if offset < alive::BUFFER_BYTES {
            self.dma
                .write(buffer + offset as u64, &0x5555_0000u32.to_le_bytes());
        }
        self.dma.write(self.rx.used + slot * 4, &vid.to_le_bytes());
        self.closed += 1;
        let closed = (self.closed as u16) & 0xfff;
        self.dma.write(self.rx.status, &closed.to_le_bytes());
        self.cause |= INT_RX;
    }

    fn command(&mut self, next: u32) {
        let index = self.commands.len();
        assert_eq!(next, (index as u8).wrapping_add(1) as u32);
        assert!(self.receive_limit >= 504);
        let slot = index % COMMAND_ENTRIES;
        let tfd = self.dma.read::<22>(BASE + slot as u64 * 256);
        let blocks = usize::from(u16::from_le_bytes([tfd[0], tfd[1]]));
        assert!((1..=2).contains(&blocks));
        let mut wire = Vec::new();
        for entry in tfd[2..2 + blocks * 10].chunks_exact(10) {
            let len = usize::from(u16::from_le_bytes([entry[0], entry[1]]));
            let address = u64::from_le_bytes(entry[2..10].try_into().unwrap());
            assert!(len != 0 && len <= command::PAYLOAD_BYTES - wire.len());
            assert_eq!(address, COMMAND_PAYLOAD + wire.len() as u64);
            wire.extend_from_slice(self.dma.bytes(address, len));
        }
        assert!(wire.len() >= 8);
        assert_eq!(wire[2..4], [index as u8, 0]);
        // RLC_CONFIG v2 uses wide header version 2 (Linux phy-ctxt.c).
        // Existing init/scan commands continue to require version 0.
        let expected_version = if wire[..2] == [0x08, 0x05] { 2 } else { 0 };
        assert_eq!(wire[6..8], [0, expected_version]);
        assert_eq!(
            wire.len(),
            8 + usize::from(u16::from_le_bytes([wire[4], wire[5]]))
        );
        assert_eq!(
            usize::from(u16::from_le_bytes([tfd[2], tfd[3]])),
            wire.len().min(20)
        );
        assert_eq!(blocks, if wire.len() > 20 { 2 } else { 1 });
        self.commands.push(wire);
        if let Some(reply) = self.replies.get(index).copied() {
            self.post(reply.frames);
            self.cause |= reply.extra_cause;
        }
    }
}

impl Registers for Card<'_> {
    fn read32(&mut self, offset: usize) -> u32 {
        match offset {
            CSR_INT => {
                self.phase_us_left = self.phase_us_left.saturating_sub(self.poll_cost_us);
                self.cause
            }
            CSR_FH_INT_STATUS => 0,
            CSR_GP_CNTRL => self.gp_control,
            CSR_HW_REV => 0x340,
            CSR_MAC_STRAP_HI | CSR_MAC_STRAP_LO => {
                assert_ne!(self.gp_control & MAC_ACCESS, 0);
                if offset == CSR_MAC_STRAP_HI {
                    0x02a1_b2c3
                } else {
                    0xd4e5
                }
            }
            _ => panic!("unexpected MMIO read at {offset:#x}"),
        }
    }

    fn write32(&mut self, offset: usize, value: u32) {
        match offset {
            CSR_INT => self.cause &= !value,
            CSR_GP_CNTRL => self.gp_control = value,
            RFH_RX_WRITE_INDEX => {
                let index = value as usize;
                assert!(index <= RX_MASK && index % 8 == 0);
                let delta = index.wrapping_sub(self.receive_limit & RX_MASK) & RX_MASK;
                assert!(delta >= 8);
                self.receive_limit += delta;
                assert!(self.receive_limit - self.closed <= alive::RING_ENTRIES - 8);
            }
            command::DOORBELL => self.command(value),
            _ => panic!("unexpected MMIO write at {offset:#x}"),
        }
    }

    fn write8(&mut self, offset: usize, _value: u8) {
        panic!("unexpected byte MMIO write at {offset:#x}");
    }

    fn begin_phase(&mut self, microseconds: u32) {
        self.phase_us_left = microseconds;
    }

    fn phase_expired(&self) -> bool {
        self.phase_us_left == 0
    }

    fn delay_us(&mut self, microseconds: u32) -> bool {
        let Some(left) = self.phase_us_left.checked_sub(microseconds) else {
            return false;
        };
        self.phase_us_left = left;
        true
    }
}

fn with_session<T>(
    replies: &[Reply<'_>],
    poll_cost_us: u32,
    run: impl FnOnce(&mut Session<'_, Card<'_>>) -> T,
) -> (T, Vec<Vec<u8>>) {
    let dma = Dma::new();
    let mut queue = unsafe {
        CommandQueue::prepare(
            dma.at(BASE, COMMAND_BYTES),
            BASE,
            dma.at(COMMAND_PAYLOAD, command::PAYLOAD_BYTES),
            COMMAND_PAYLOAD,
        )
        .unwrap()
    };
    let mut rx = unsafe {
        RxRing::prepare(dma.at(RECEIVE, alive::DMA_BYTES), RECEIVE, alive::DMA_BYTES).unwrap()
    };
    let mut card = Card {
        dma: &dma,
        rx: rx.addresses(),
        replies,
        commands: Vec::new(),
        receive_limit: 0,
        closed: 0,
        cause: 0,
        gp_control: (1 << 27) | (1 << 2) | 1, // Radio enabled, init done and MAC clock ready.
        phase_us_left: 0,
        poll_cost_us,
    };
    unsafe { rx.refresh_descriptors() }.unwrap();
    registers::publish_rx(&mut card, alive::PUBLISH_INDEX).unwrap();
    let mut alive_payload = [0; 144];
    alive_payload[..2].copy_from_slice(&0xcafeu16.to_le_bytes());
    card.post(&[Frame {
        header: [1, 0, 0, 0x80],
        body: &alive_payload,
    }]);
    assert!(rx.poll().unwrap().is_some());

    let result = {
        let mut session = Session::after_alive(&mut card, &mut rx, &mut queue).unwrap();
        run(&mut session)
    };
    assert_eq!(card.gp_control & MAC_ACCESS, 0);
    assert_eq!(card.cause, 0);
    (result, card.commands)
}

fn initialize(replies: &[Reply<'_>]) -> (Result<(nvm::Info, [u8; 6]), Error>, Vec<Vec<u8>>) {
    with_session(replies, 0, |session| session.read_nvm(true, true))
}

#[test]
fn command_and_receive_rings_wrap_through_the_same_session() {
    let nvm_get_info = CommandId {
        opcode: 2,
        group: 0x0c,
        version: 0,
    };
    let count = 2 * alive::RING_ENTRIES + 17;
    let payloads: Vec<_> = (0..count)
        .map(|index| (index as u32).to_le_bytes())
        .collect();
    let frames: Vec<_> = payloads
        .iter()
        .enumerate()
        .map(|(index, body)| Frame {
            header: [2, 0x0c, index as u8, 0],
            body,
        })
        .collect();
    let replies: Vec<_> = frames
        .iter()
        .map(|frame| Reply::receive(slice::from_ref(frame)))
        .collect();

    let ((), commands) = with_session(&replies, 0, |session| {
        for body in &payloads {
            assert_eq!(session.command(nvm_get_info, &[0; 4]).unwrap(), body);
        }
    });
    assert_eq!(commands.len(), count);
}

#[test]
fn receive_traffic_cannot_extend_a_command_deadline() {
    let notification = Frame::empty([0xee, 0, 0, 0x80]);
    let frames = [notification, notification, notification, INIT_ACK];
    let init_config = CommandId {
        opcode: 3,
        group: 2,
        version: 0,
    };
    let ((result, observed), commands) =
        with_session(&[Reply::receive(&frames)], 500_000, |session| {
            let mut observed = 0;
            let result = session
                .exchange(init_config, &[2, 0, 0, 0], |_, _| {
                    observed += 1;
                })
                .map(<[u8]>::len);
            (result, observed)
        });
    assert!(matches!(result, Err(Error::CommandTimeout(id)) if id == init_config));
    assert_eq!(observed, 2);
    assert_eq!(commands, [INIT_CONFIG]);
}

#[test]
fn initializes_with_init_complete_before_ack_in_the_same_rbd() {
    let mut info_payload = [0; nvm::MAX_INFO_BYTES];
    info_payload[0] = 1; // Empty OTP flag.
    info_payload[4..8].copy_from_slice(&[0x34, 0x12, 7, 2]);
    for (offset, value) in [(8, 3u32), (12, 3), (16, 1), (20, 1), (24, 1), (28, 9)] {
        info_payload[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    for sequence in [0u16, 0x8000] {
        let [lo, hi] = sequence.to_le_bytes();
        let notification = Frame::empty([0x04, 0, lo, hi]);
        let info_reply = Frame {
            header: [0x02, 0x0c, 2, 0],
            body: &info_payload,
        };
        let (result, commands) = initialize(&[
            Reply::receive(&[INIT_ACK]),
            Reply::receive(&[notification, NVM_COMPLETE_ACK]),
            Reply::receive(&[info_reply]),
        ]);
        assert_eq!(commands, [INIT_CONFIG, NVM_COMPLETE, GET_INFO]);
        let (info, mac) = result.unwrap();
        assert_eq!(mac, EXPECTED_MAC);
        assert!(info.empty_otp && info.lar_enabled);
        assert_eq!(
            (info.nvm_version, info.board_type, info.n_hw_addrs),
            (0x1234, 7, 2)
        );
        assert_eq!((info.mac_flags, info.tx_chains, info.rx_chains), (3, 3, 1));
        assert_eq!(info.nvm_channels().collect::<Vec<_>>(), [(1, 9)]);
    }
}

#[test]
fn acknowledgement_alone_never_sends_get_info() {
    let (result, commands) = initialize(&[
        Reply::receive(&[INIT_ACK]),
        Reply::receive(&[NVM_COMPLETE_ACK]),
    ]);
    assert!(matches!(result, Err(Error::InitCompleteTimeout)));
    assert_eq!(commands, [INIT_CONFIG, NVM_COMPLETE]);
}

#[test]
fn wrong_response_never_sends_next_command() {
    let packets = [
        Frame::empty([0x03, 0x03, 0, 0]),    // Group mismatch.
        Frame::empty([0x03, 0x02, 0, 0x80]), // Notification with the command ID.
    ];
    let (result, commands) = initialize(&[Reply::receive(&packets)]);
    assert!(matches!(
        result,
        Err(Error::CommandTimeout(CommandId {
            group: 2,
            opcode: 3,
            ..
        }))
    ));
    assert_eq!(commands, [INIT_CONFIG]);
}

#[test]
fn fatal_interrupt_wins_over_a_matching_response() {
    let (result, commands) = initialize(&[Reply {
        frames: &[INIT_ACK],
        extra_cause: INT_SW_ERROR,
    }]);
    assert!(matches!(
        result,
        Err(Error::Registers(registers::Error::ControllerError(cause)))
            if cause == INT_RX | INT_SW_ERROR
    ));
    assert_eq!(commands, [INIT_CONFIG]);
}

const SCAN_ACK: Frame<'static> = Frame::empty([0x0d, 1, 11, 0]);
const SCAN_COMPLETE: [u8; 4] = [0x0f, 0, 0, 0x80];
const RX_MPDU: [u8; 4] = [0xc1, 0, 0, 0x80];

fn run_scan(mcc: &[u8], frames: &[Frame<'_>]) -> (Result<Report, ScanError>, Vec<Vec<u8>>) {
    run_scan_slots(mcc,frames,1,&[0,5,10])
}

fn run_scan_slots(mcc:&[u8],frames:&[Frame<'_>],sku:u32,slots:&[usize])->(Result<Report,ScanError>,Vec<Vec<u8>>){
    run_scan_slots_checked(mcc,frames,sku,slots,false)
}

fn run_scan_slots_checked(mcc:&[u8],frames:&[Frame<'_>],sku:u32,slots:&[usize],expect_fenced:bool)->(Result<Report,ScanError>,Vec<Vec<u8>>){

    const INIT_COMPLETE: Frame<'static> = Frame::empty([4, 0, 0, 0x80]);
    const SCAN_CFG_ACK: Frame<'static> = Frame::empty([0x0c, 1, 9, 0]);
    const BEACON_FILTER_ACK: Frame<'static> = Frame::empty([0xd2, 1, 10, 0]);
    const RADIO_REPLIES: [Reply<'static>; 5] = [
        Reply::receive(&[Frame::empty([0x98, 1, 3, 0])]),
        Reply::receive(&[Frame::empty([0x9b, 0, 4, 0])]),
        Reply::receive(&[Frame::empty([1, 2, 5, 0])]),
        Reply::receive(&[Frame::empty([4, 4, 6, 0])]),
        Reply::receive(&[Frame::empty([0x77, 1, 7, 0])]),
    ];

    let mut nvm = [0; nvm::MAX_INFO_BYTES];
    nvm[4..8].copy_from_slice(&[0x34, 0x12, 7, 2]);
    for (offset, value) in [(8, sku), (12, 3), (16, 1), (20, 1), (24, slots.len() as u32)] {
        nvm[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    // Original NVM slot numbering, independent of MCC order.
    for &slot in slots {
        let offset = 28 + 4 * slot;
        nvm[offset..offset + 4].copy_from_slice(&1u32.to_le_bytes());
    }
    let nvm_reply = [Frame {
        header: [0x02, 0x0c, 2, 0],
        body: &nvm,
    }];
    let mcc_reply = [Frame {
        header: [0xc8, 1, 8, 0],
        body: mcc,
    }];
    let mut replies = vec![
        Reply::receive(&[INIT_ACK]),
        Reply::receive(&[NVM_COMPLETE_ACK, INIT_COMPLETE]),
        Reply::receive(&nvm_reply),
    ];
    replies.extend(RADIO_REPLIES);
    replies.extend([
        Reply::receive(&mcc_reply),
        Reply::receive(&[SCAN_CFG_ACK]),
        Reply::receive(&[BEACON_FILTER_ACK]),
        Reply::receive(frames),
    ]);
    with_session(&replies, 0, |session| {
        let (info, mac) = session.read_nvm(true, true).unwrap();
        let result=scan_run::run(session, &info, 0x0033_0018, 0x2723, mac);
        if expect_fenced {
            assert!(result.is_err());
            assert!(matches!(session.submit_command(super::scan::SCAN_REQUEST,&[]),Err(Error::Poisoned)));
            assert!(matches!(session.begin_notification_wait(1),Err(Error::Poisoned)));
        }
        result
    })
}

fn mcc_profile(channels: &[u8]) -> [u8; 20 + 14 * 4] {
    let mut payload = [0; 20 + 14 * 4];
    payload[4..6].copy_from_slice(b"SU"); // LE16 representation of MCC 0x5553 (US).
    payload[12] = 0x10; // MCC_SOURCE_GET_CURRENT
    payload[16..20].copy_from_slice(&14u32.to_le_bytes());
    for &channel in channels {
        let offset = 20 + 4 * (usize::from(channel) - 1);
        payload[offset..offset + 4].copy_from_slice(&1u32.to_le_bytes());
    }
    payload
}

fn scan_complete(uid: u32, status: u8) -> [u8; 16] {
    let mut payload = [0; 16];
    payload[..4].copy_from_slice(&uid.to_le_bytes());
    payload[6] = status;
    payload
}

fn beacon(channel: u8, bssid: [u8; 6], energy: u8, status: u32) -> [u8; 48 + 38] {
    let mut payload = [0; 48 + 38];
    payload[..2].copy_from_slice(&38u16.to_le_bytes());
    payload[12..16].copy_from_slice(&status.to_le_bytes());
    payload[32] = energy;
    payload[34] = channel;
    let mpdu = &mut payload[48..];
    mpdu[0] = 0x80; // Beacon
    mpdu[4..10].fill(0xff);
    mpdu[10..16].copy_from_slice(&bssid);
    mpdu[16..22].copy_from_slice(&bssid);
    mpdu[32..34].copy_from_slice(&100u16.to_le_bytes());
    // ESS with an empty SSID IE.
    mpdu[34..36].copy_from_slice(&1u16.to_le_bytes());
    payload
}

#[test]
fn passive_scan_records_only_permitted_aps_on_either_side_of_ack() {
    let first = [2, 1, 2, 3, 4, 5];
    let second = [2, 6, 7, 8, 9, 10];
    let valid = beacon(1, first, 48, 3);
    let stronger = beacon(1, first, 42, 3);
    let other_valid = beacon(11, second, 62, 3);
    let corrupt = beacon(1, [2, 3, 3, 3, 3, 3], 49, 2);
    let off_channel = beacon(6, [2, 6, 6, 6, 6, 6], 38, 3);
    let foreign = scan_complete(1, 2);
    let complete = scan_complete(0, 1);
    let mcc = mcc_profile(&[1, 2, 11]);

    for complete_before_ack in [true, false] {
        let mut frames: Vec<_> = [&valid, &corrupt, &off_channel, &stronger, &other_valid]
            .into_iter()
            .map(|body| Frame {
                header: RX_MPDU,
                body,
            })
            .collect();
        for body in [&foreign, &complete] {
            frames.push(Frame {
                header: SCAN_COMPLETE,
                body,
            });
        }
        if complete_before_ack {
            frames.push(SCAN_ACK);
        } else {
            frames.insert(0, SCAN_ACK);
        }
        let (result, commands) = run_scan(&mcc, &frames);
        let report = result.unwrap();
        assert_eq!(report.country(), *b"US");
        assert_eq!(report.channels(), &[1, 11]);
        assert!(!report.truncated);
        assert_eq!(
            report
                .sightings()
                .map(|ap| (ap.bssid, ap.channel, ap.signal_dbm))
                .collect::<Vec<_>>(),
            [(first, 1, Some(-42)), (second, 11, Some(-62))]
        );

        // Validate what the adapter actually received from the command rings.
        let ids: Vec<_> = commands.iter().map(|wire| (wire[1], wire[0])).collect();
        assert_eq!(
            ids,
            [
                (2, 3),
                (0x0c, 0),
                (0x0c, 2),
                (1, 0x98),
                (1, 0x9b),
                (2, 1),
                (4, 4),
                (1, 0x77),
                (1, 0xc8),
                (1, 0x0c),
                (1, 0xd2),
                (1, 0x0d),
            ]
        );
        assert_eq!(&commands[8][8..12], &[b'Z', b'Z', 0x10, 0]);
        assert_eq!(&commands[9][8..], &[0, 0, 0, 0, 3, 0, 0, 0, 1, 0, 0, 0]);
        assert_eq!(&commands[10][8..], &[0; 60]);
        let request = &commands[11][8..];
        assert_eq!(request.len(), 1940);
        assert_eq!(request[..4], [0; 4]); // UID 0
        assert_ne!(u16::from_le_bytes([request[8], request[9]]) & 0x0800, 0);
        assert_eq!(request[45], 2);
        assert_eq!(
            &request[48..64],
            &[0, 0, 0, 0, 1, 1, 1, 0, 0, 0, 0, 0, 11, 1, 1, 0]
        );
        assert_eq!(request[586], 1); // One scan iteration.
    }
}

#[test]
fn a_completed_scan_can_have_no_sightings() {
    let complete = scan_complete(0, 1);
    let frames = [
        SCAN_ACK,
        Frame {
            header: SCAN_COMPLETE,
            body: &complete,
        },
    ];
    let (result, _) = run_scan(&mcc_profile(&[1]), &frames);
    let report = result.unwrap();
    assert_eq!(report.channels(), &[1]);
    assert_eq!(report.sightings().count(), 0);
    assert!(!report.truncated);
}

#[test]
fn a_scan_requires_both_its_ack_and_its_completion() {
    let mcc = mcc_profile(&[1]);
    let foreign = scan_complete(1, 1);
    let (result, _) = run_scan(
        &mcc,
        &[
            SCAN_ACK,
            Frame {
                header: SCAN_COMPLETE,
                body: &foreign,
            },
        ],
    );
    assert!(matches!(result, Err(ScanError::Timeout)));

    let complete = scan_complete(0, 1);
    let (result, _) = run_scan(
        &mcc,
        &[Frame {
            header: SCAN_COMPLETE,
            body: &complete,
        }],
    );
    assert!(matches!(
        result,
        Err(ScanError::Session(Error::CommandTimeout(CommandId {
            opcode: 0x0d,
            ..
        })))
    ));
}

#[test]
fn mcc_failure_or_no_shared_channel_prevents_a_scan_request() {
    let mut unavailable = mcc_profile(&[1]);
    unavailable[..4].copy_from_slice(&2u32.to_le_bytes());
    let no_shared_channel = mcc_profile(&[2]);
    for mcc in [&unavailable, &no_shared_channel] {
        let (result, commands) = run_scan(mcc, &[]);
        assert!(matches!(result, Err(ScanError::Protocol(_))));
        assert_eq!(commands.len(), 9);
        assert_eq!(commands[8][..2], [0xc8, 1]);
    }
}

#[test]
fn thermal_kill_wins_over_a_pending_scan_completion() {
    let complete = scan_complete(0, 1);
    let frames = [
        SCAN_ACK,
        Frame {
            header: [0xfe, 4, 0, 0x80],
            body: &[115, 0, 0, 0],
        },
        Frame {
            header: SCAN_COMPLETE,
            body: &complete,
        },
    ];
    let (result, _) = run_scan(&mcc_profile(&[1]), &frames);
    assert!(matches!(
        result,
        Err(ScanError::Session(Error::ThermalKill))
    ));
}

#[test]
fn busy_submit_does_not_extend_deadline_or_publish_again() {
    let id=CommandId{opcode:3,group:2,version:0};
    let ((),commands)=with_session(&[],1_100_000,|session|{
        session.submit_command(id,&[2,0,0,0]).unwrap();
        assert!(matches!(session.submit_command(id,&[]),Err(Error::Command(_,command::Error::Busy))));
        assert!(matches!(session.step(),Err(Error::CommandTimeout(c)) if c==id));
        assert!(matches!(session.step(),Err(Error::Poisoned)));
        assert!(matches!(session.submit_command(id,&[]),Err(Error::Poisoned)));
        assert!(matches!(session.await_notification(100, |_,_| true),Err(Error::Poisoned)));
    });
    assert_eq!(commands,[INIT_CONFIG]);
}

#[test]
fn worker_preserves_idle_notification_after_command_phase_expires() {
    let id=CommandId{opcode:3,group:2,version:0};
    let notification=Frame{header:[0xee,0,0,0x80],body:&[9,8]};
    let frames=[INIT_ACK,notification];
    let ((),commands)=with_session(&[Reply::receive(&frames)],700_000,|session|{
        session.submit_command(id,&[2,0,0,0]).unwrap();
        assert!(matches!(session.step().unwrap(),Step::Reply{command,..} if command==id));
        match session.step().unwrap(){
            Step::Notification(packet)=>assert_eq!(session.payload(packet),&[9,8]),
            other=>panic!("expected idle notification: {other:?}"),
        }
        assert_eq!(session.step().unwrap(),Step::Idle);
    });
    assert_eq!(commands,[INIT_CONFIG]);
}

#[test]
fn worker_observes_notification_before_matching_reply() {
    let id=CommandId{opcode:3,group:2,version:0};
    let frames=[Frame{header:[0xee,0,0,0x80],body:&[7]},INIT_ACK];
    let ((),commands)=with_session(&[Reply::receive(&frames)],0,|session|{
        session.submit_command(id,&[2,0,0,0]).unwrap();
        match session.step().unwrap(){
            Step::Notification(packet)=>assert_eq!(session.payload(packet),&[7]),
            other=>panic!("expected notification: {other:?}"),
        }
        assert!(matches!(session.step().unwrap(),Step::Reply{command,..} if command==id));
    });
    assert_eq!(commands,[INIT_CONFIG]);
}

#[test]
fn fatal_controller_interrupt_is_latched_before_matching_ack() {
    let id=CommandId{opcode:3,group:2,version:0};
    let ((),commands)=with_session(&[Reply{frames:&[INIT_ACK],extra_cause:INT_SW_ERROR}],0,|session|{
        session.submit_command(id,&[2,0,0,0]).unwrap();
        assert!(matches!(session.step(),Err(Error::Registers(registers::Error::ControllerError(_)))));
        assert!(matches!(session.step(),Err(Error::Poisoned)));
        assert!(matches!(session.submit_command(id,&[]),Err(Error::Poisoned)));
        assert!(matches!(session.await_notification(100, |_,_| true),Err(Error::Poisoned)));
    });
    assert_eq!(commands,[INIT_CONFIG]);
}

#[test]
fn idle_thermal_notification_poison_prevents_further_dma_commands() {
    let id=CommandId{opcode:3,group:2,version:0};
    let frames=[INIT_ACK,Frame{header:[0xfe,4,0,0x80],body:&[115,0,0,0]}];
    let ((),commands)=with_session(&[Reply::receive(&frames)],0,|session|{
        session.submit_command(id,&[2,0,0,0]).unwrap();
        assert!(matches!(session.step().unwrap(),Step::Reply{command,..} if command==id));
        assert!(matches!(session.step(),Err(Error::ThermalKill)));
        assert!(matches!(session.step(),Err(Error::Poisoned)));
        assert!(matches!(session.submit_command(id,&[]),Err(Error::Poisoned)));
    });
    assert_eq!(commands,[INIT_CONFIG]);
}

#[test]
fn passive_mixed_band_scan_uses_mcc_original_slots_and_filters_5ghz_rx() {
    let a=[2,1,2,3,4,5];let b=[2,6,7,8,9,10];
    let valid=beacon(36,a,47,3);let valid2=beacon(149,b,51,3);
    let absent=beacon(153,[2,9,9,9,9,9],42,3);
    let mcc_only=beacon(132,[2,8,8,8,8,8],42,3);
    let mut mcc=[0u8;20+51*4];mcc[4..6].copy_from_slice(b"SU");mcc[16]=51;
    for slot in [0,14,38,42]{mcc[20+slot*4]=1;}
    let complete=scan_complete(0,1);
    let frames=[
        Frame{header:RX_MPDU,body:&valid},SCAN_ACK,
        Frame{header:RX_MPDU,body:&absent},Frame{header:RX_MPDU,body:&mcc_only},
        Frame{header:RX_MPDU,body:&valid2},Frame{header:SCAN_COMPLETE,body:&complete},
    ];
    let (result,commands)=run_scan_slots(&mcc,&frames,3,&[0,14,42,43]);
    let report=result.unwrap();
    assert_eq!(report.channels(),[1,36,149]);
    assert_eq!(report.sightings().map(|ap|(ap.bssid,ap.channel)).collect::<Vec<_>>(),[(a,36),(b,149)]);
    let wire=&commands[11][8..];
    assert_eq!(&wire[48..72],&[0,0,0,0,1,1,1,0,0,0,0,0,36,0,1,0,0,0,0,0,149,0,1,0]);
    assert_ne!(u16::from_le_bytes([wire[8],wire[9]])&0x0800,0);
    assert!(wire[72..584].iter().all(|&b|b==0));
    assert_eq!(&wire[648..658],&[1,8,12,18,24,36,48,72,96,108]);
    assert!(wire[658..].iter().all(|&b|b==0));
}

#[test]
fn notification_wait_owns_one_deadline_without_sleep_or_republish() {
    let id=CommandId{opcode:3,group:2,version:0};
    let ((),commands)=with_session(&[],500_000,|session|{
        session.begin_notification_wait(1_000_000).unwrap();
        assert_eq!(session.step().unwrap(),Step::Idle);
        assert!(matches!(session.begin_notification_wait(9_000_000),Err(Error::NotificationWaitBusy)));
        assert!(matches!(session.submit_command(id,&[]),Err(Error::Command(_,command::Error::Busy))));
        assert_eq!(session.step().unwrap(),Step::WaitExpired);
        assert!(matches!(session.finish_notification_wait(),Err(Error::NoNotificationWait)));
        assert_eq!(session.step().unwrap(),Step::Idle);
    });
    assert!(commands.is_empty());
}

#[test]
fn notification_wait_after_ack_ends_only_on_explicit_completion() {
    let id=CommandId{opcode:3,group:2,version:0};
    let frames=[INIT_ACK,Frame{header:[0xee,0,0,0x80],body:&[9,8]}];
    let second=Frame::empty([0x03,0x02,1,0]);
    let ((),commands)=with_session(&[Reply::receive(&frames),Reply::receive(&[second])],0,|session|{
        session.submit_command(id,&[2,0,0,0]).unwrap();
        assert!(matches!(session.begin_notification_wait(100),Err(Error::Command(_,command::Error::Busy))));
        assert!(matches!(session.step().unwrap(),Step::Reply{command,..} if command==id));
        session.begin_notification_wait(100).unwrap();
        match session.step().unwrap(){
            Step::Notification(packet)=>assert_eq!(session.payload(packet),&[9,8]),
            other=>panic!("expected notification: {other:?}"),
        }
        assert!(matches!(session.submit_command(id,&[]),Err(Error::Command(_,command::Error::Busy))));
        session.finish_notification_wait().unwrap();
        session.submit_command(id,&[2,0,0,0]).unwrap();
        assert!(matches!(session.step().unwrap(),Step::Reply{command,..} if command==id));
    });
    assert_eq!(commands.len(),2);
    assert_eq!(commands[0],INIT_CONFIG);
    assert_eq!(&commands[1][2..4],&[1,0]);
}

#[test]
fn unresolved_scan_uid_cannot_be_reused_after_timeout_or_malformed_completion() {
    let foreign=scan_complete(1,1);
    let timeout=[SCAN_ACK,Frame{header:SCAN_COMPLETE,body:&foreign}];
    let malformed=[SCAN_ACK,Frame{header:SCAN_COMPLETE,body:&[0,0,0,0]}];
    for (frames,timeout_expected) in [(&timeout[..],true),(&malformed[..],false)] {
        let (result,commands)=run_scan_slots_checked(&mcc_profile(&[1]),frames,1,&[0],true);
        if timeout_expected { assert!(matches!(result,Err(ScanError::Timeout))); }
        else { assert!(matches!(result,Err(ScanError::Protocol(_)))); }
        assert_eq!(commands.len(),12);
    }
}

#[path = "test_wifi_gen2_mld_lifecycle_host.rs"]
mod mld_lifecycle_tests;

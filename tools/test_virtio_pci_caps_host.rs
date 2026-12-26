#[path = "../kernel/src/drivers/virtio_pci_caps.rs"]
mod caps;
use caps::{discover, placement, BarKind, Error, Placement, RegionKind, Window};

struct Fixture {
    words: [u32; 64],
    reads: Vec<u16>,
}
impl Fixture {
    fn new() -> Self {
        let mut f = Self {
            words: [0; 64],
            reads: vec![],
        };
        f.put(0, 0x10501af4);
        f.put(4, 1 << 20);
        f.put(0x0c, 0);
        f.put(0x34, 0x40);
        f.put(0x20, 0x10000004); // BAR4, 64-bit memory, assigned
        f.put(0x24, 0);
        f.region(0x40, 0x50, 16, 1, 4, 0, 0x1000);
        f.region(0x50, 0x64, 20, 2, 4, 0x3000, 0x1000);
        f.put(0x60, 4);
        f.region(0x64, 0x74, 16, 3, 4, 0x1000, 1);
        f.region(0x74, 0x84, 16, 4, 4, 0x2000, 0x1000);
        f.region(0x84, 0x98, 20, 5, 0, 0, 0); // indirect PCI_CFG, don't access data
        f.put(0x94, 0xdeadbeef);
        f.region(0x98, 0, 20, 0xff, 0, 0, 0); // reserved kind
        f
    }
    fn put(&mut self, offset: usize, value: u32) {
        self.words[offset / 4] = value;
    }
    fn region(
        &mut self,
        offset: usize,
        next: u8,
        len: u8,
        kind: u8,
        bar: u8,
        start: u32,
        length: u32,
    ) {
        self.put(
            offset,
            0x09 | (u32::from(next) << 8) | (u32::from(len) << 16) | (u32::from(kind) << 24),
        );
        self.put(offset + 4, u32::from(bar));
        self.put(offset + 8, start);
        self.put(offset + 12, length);
    }
    fn parse(&mut self) -> Result<caps::Discovery, Error> {
        discover(|at| {
            assert_eq!(at % 4, 0);
            assert!(at <= 252);
            self.reads.push(at);
            // Reading this field would trigger an indirect BAR access on real virtio.
            assert_ne!(at, 0x94, "PCI_CFG data must never be touched");
            self.words.get(at as usize / 4).copied()
        })
    }
}
#[test]
fn reads_only_standard_fields_and_preserves_all_four_structures() {
    let mut f = Fixture::new();
    let result = f.parse().unwrap();
    let regions: Vec<_> = result.regions().collect();
    assert_eq!(
        regions.iter().map(|r| r.kind).collect::<Vec<_>>(),
        [
            RegionKind::Common,
            RegionKind::Notify,
            RegionKind::Isr,
            RegionKind::Device
        ]
    );
    assert!(!result.message_interrupts_enabled);
    let cfg = result.pci_cfg.unwrap();
    let a = cfg.access(regions[0], 20, 1).unwrap();
    assert_eq!((a.selector, a.bar, a.offset, a.width), (0x84, 4, 20, 1));
    assert!(cfg.access(regions[0], 4095, 2).is_none());
    assert!(cfg.access(regions[0], 1, 4).is_none());
    assert!(cfg.access(regions[0], 0, 3).is_none());
    assert!(cfg.access(regions[0], u32::MAX, 1).is_none());
    assert_eq!(regions[1].notify_multiplier, Some(4));
    assert_eq!(regions[0].bar.kind, BarKind::Memory64);
    assert_eq!(regions[0].bar.base, 0x10000000);
    for forbidden in [0x88, 0x8c, 0x90, 0x94, 0x9c, 0xa0, 0xa4, 0xa8] {
        assert!(
            !f.reads.contains(&forbidden),
            "unexpected read {forbidden:#x}"
        );
    }
    let win = Window {
        io: false,
        pci_base: 0x10000000,
        cpu_base: 0x30000000,
        length: 0x10000,
    };
    assert_eq!(
        placement(regions[1], [win].into_iter()),
        Placement::Candidate {
            pci: 0x10003000,
            cpu: 0x30003000
        }
    );
    assert_eq!(
        placement(regions[1], core::iter::empty()),
        Placement::OutsideWindow
    );
    assert_eq!(
        placement(regions[1], [win, win].into_iter()),
        Placement::AmbiguousWindow
    );
}
#[test]
fn reject_bad_alignment_loops_overlaps_and_truncation() {
    let mut f = Fixture::new();
    f.put(0x34, 0x41);
    assert_eq!(f.parse().unwrap_err(), Error::InvalidPointer);
    let mut f = Fixture::new();
    f.put(0x34, 0x30);
    assert_eq!(f.parse().unwrap_err(), Error::InvalidPointer);
    let mut f = Fixture::new();
    f.put(0x40, 0x01104109);
    assert_eq!(f.parse().unwrap_err(), Error::InvalidPointer);
    let mut f = Fixture::new();
    f.put(0x98, 0xff144009);
    assert_eq!(f.parse().unwrap_err(), Error::CapabilityLoop);
    let mut f = Fixture::new();
    f.put(0x40, 0x01104409);
    assert_eq!(f.parse().unwrap_err(), Error::OverlappingCapability);
    let mut f = Fixture::new();
    f.put(0x34, 0xfc);
    f.put(0xfc, 0x01100009);
    assert_eq!(f.parse().unwrap_err(), Error::InvalidLength);
}
#[test]
fn required_types_lengths_alignment_and_notify_multiplier() {
    for (offset, raw, expected) in [
        (0x4c, 55, Error::InvalidRegion),
        (0x48, 1, Error::InvalidRegion),
        (0x58, 0x3001, Error::InvalidRegion),
        (0x5c, 1, Error::InvalidRegion),
        (0x7c, 3, Error::InvalidRegion),
        (0x60, 3, Error::InvalidNotifyMultiplier),
        (0x60, 2, Error::InvalidNotifyMultiplier),
        (0x50, 0x02106409, Error::InvalidLength),
        (0x40, 0x00105009, Error::MissingRequired),
    ] {
        let mut f = Fixture::new();
        f.put(offset, raw);
        assert_eq!(f.parse().unwrap_err(), expected, "offset {offset:#x}");
    }
    let mut f = Fixture::new();
    f.put(0x60, 0);
    assert_eq!(
        f.parse()
            .unwrap()
            .regions()
            .nth(1)
            .unwrap()
            .notify_multiplier,
        Some(0)
    );
}
#[test]
fn reject_impossible_bar_and_never_guess_unassigned() {
    let mut f = Fixture::new();
    f.put(0x44, 5);
    assert_eq!(f.parse().unwrap_err(), Error::InvalidBar);
    for index in [6, 255] {
        let mut f = Fixture::new();
        f.put(0x44, index);
        assert_eq!(f.parse().unwrap_err(), Error::MissingRequired);
    }
    let mut f = Fixture::new();
    f.put(0x20, 0x10000002);
    assert_eq!(f.parse().unwrap_err(), Error::InvalidBar);
    let mut f = Fixture::new();
    f.put(0x20, 0);
    let r = f.parse().unwrap().regions().next().unwrap();
    assert_eq!(placement(r, core::iter::empty()), Placement::Unassigned);
    let mut f = Fixture::new();
    f.put(0x20, 4);
    let r = f.parse().unwrap().regions().next().unwrap();
    assert_eq!(r.bar.kind, BarKind::Memory64);
    assert_eq!(placement(r, core::iter::empty()), Placement::Unassigned);
}
#[test]
fn placement_rejects_bounded_window_and_overflow() {
    let mut f = Fixture::new();
    let mut region = f.parse().unwrap().regions().nth(1).unwrap();
    let small = Window {
        io: false,
        pci_base: 0x10000000,
        cpu_base: 0x20000000,
        length: 0x3800,
    };
    assert_eq!(
        placement(region, [small].into_iter()),
        Placement::OutsideWindow
    );
    assert_eq!(
        placement(
            region,
            [Window {
                pci_base: 0x10001000,
                length: 0x10000,
                ..small
            }]
            .into_iter()
        ),
        Placement::OutsideWindow
    );
    assert_eq!(
        placement(
            region,
            [Window {
                io: true,
                length: 0x10000,
                ..small
            }]
            .into_iter()
        ),
        Placement::OutsideWindow
    );
    assert_eq!(
        placement(
            region,
            [Window {
                cpu_base: u64::MAX,
                length: 0x10000,
                ..small
            }]
            .into_iter()
        ),
        Placement::Overflow
    );
    region.bar.base = u64::MAX - 0x100;
    assert_eq!(placement(region, core::iter::empty()), Placement::Overflow);
    region.bar.kind = BarKind::Memory32;
    region.bar.base = 0xfffff000;
    assert_eq!(placement(region, core::iter::empty()), Placement::Overflow);
}
#[test]
fn legal_duplicate_structures_are_retained_in_order() {
    let mut f = Fixture::new();
    f.region(0x98, 0, 16, 1, 4, 0x5000, 0x1000);
    let result = f.parse().unwrap();
    let common: Vec<_> = result
        .regions()
        .filter(|r| r.kind == RegionKind::Common)
        .collect();
    assert_eq!(common.len(), 2);
    assert_eq!((common[0].offset, common[1].offset), (0, 0x5000));
}
#[test]
fn missing_legacy_capability_list_or_wrong_device_fails_closed() {
    let mut f = Fixture::new();
    f.put(4, 0);
    assert_eq!(f.parse().unwrap_err(), Error::NoCapabilities);
    let mut f = Fixture::new();
    f.put(0, 0xffff1234);
    assert_eq!(f.parse().unwrap_err(), Error::NotVirtio);
    let mut f = Fixture::new();
    f.put(0x0c, 0x10000);
    assert_eq!(f.parse().unwrap_err(), Error::UnsupportedHeader);
    let f = Fixture::new();
    assert_eq!(
        discover(|at| if at == 0x5c {
            None
        } else {
            Some(f.words[at as usize / 4])
        })
        .unwrap_err(),
        Error::Unreadable
    );
}

#[test]
fn reserved_bar_candidate_is_skipped_when_alternative_exists() {
    let mut f = Fixture::new();
    f.put(0x44, 8);
    f.region(0x98, 0, 16, 1, 4, 0x5000, 0x1000);
    let result = f.parse().unwrap();
    assert_eq!(result.ignored_reserved_bar, 1);
    let common: Vec<_> = result
        .regions()
        .filter(|r| r.kind == RegionKind::Common)
        .collect();
    assert_eq!(common.len(), 1);
    assert_eq!(common[0].offset, 0x5000);
    assert!(!f.reads.contains(&0x48) && !f.reads.contains(&0x4c));
}

#[test]
fn wide_bar_extents_use_u64_and_never_wrap() {
    let mut f = Fixture::new();
    f.put(0x6c, 0xffffffff);
    f.put(0x70, 2);
    let result = f.parse().unwrap();
    let isr = result
        .regions()
        .find(|r| r.kind == RegionKind::Isr)
        .unwrap();
    let win = Window {
        io: false,
        pci_base: 0x10000000,
        cpu_base: 0x10000000,
        length: 0x200000000,
    };
    assert_eq!(
        placement(isr, [win].into_iter()),
        Placement::Candidate {
            pci: 0x10fffffff,
            cpu: 0x10fffffff
        }
    );
}

//! Host model of PCI command ownership and transaction drain for Intel Gen2.

#[path = "../kernel/src/drivers/wifi/gen2_pci.rs"]
mod gen2_pci;

use drivers::pci::{BarInfo, PciBar};
use gen2_pci::{Error, PciTransport};
use registers::Registers;
use std::cell::RefCell;

const PCI_IO: u16 = 1;
const PCI_MEMORY: u16 = 1 << 1;
const PCI_MASTER: u16 = 1 << 2;
const PCI_INTX_DISABLE: u16 = 1 << 10;
const BAR_PHYSICAL: u64 = 0x1_f000_0000;
const PCIE_CAP: u8 = 0x50;
const PCIE_DEVCTL_STATUS: u8 = PCIE_CAP + 8;
const PCIE_PENDING: u32 = 1 << 21;

mod registers {
    pub(super) const BAR_BYTES: usize = 0x2000;

    pub(super) trait Registers {
        fn read32(&mut self, offset: usize) -> u32;
        fn write32(&mut self, offset: usize, value: u32);
        fn write8(&mut self, offset: usize, value: u8);
        fn begin_phase(&mut self, microseconds: u32);
        fn phase_expired(&self) -> bool;
        fn delay_us(&mut self, microseconds: u32) -> bool;
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Event {
    Power,
    Interrupts,
    Command(u16),
    Pending(bool),
    Size,
    Map,
    Unmap,
}

struct Fixture {
    d0: bool,
    message_irqs: bool,
    express_type: u32,
    command: u16,
    retain_master: bool,
    reject_memory: bool,
    bar_info: BarInfo,
    pending_reads: Option<usize>,
    observed_idle: bool,
    bar: usize,
    mapped: bool,
    now_ns: u64,
    events: Vec<Event>,
}

impl Fixture {
    fn new() -> Self {
        Self {
            d0: true,
            message_irqs: false,
            express_type: 9, // PCIe Root Complex Integrated Endpoint (AX201 CNVi).
            command: PCI_IO | PCI_MASTER,
            retain_master: false,
            reject_memory: false,
            bar_info: BarInfo {
                bar: PciBar::Memory64(BAR_PHYSICAL),
                size: 16_384,
            },
            pending_reads: Some(2),
            observed_idle: false,
            bar: 0,
            mapped: false,
            now_ns: 0,
            events: Vec::new(),
        }
    }
}

thread_local! {
    static STATE: RefCell<Fixture> = RefCell::new(Fixture::new());
}

fn state<T>(visit: impl FnOnce(&mut Fixture) -> T) -> T {
    STATE.with(|fixture| visit(&mut fixture.borrow_mut()))
}

mod clock {
    pub const TICKS_PER_SECOND: u64 = 100;

    pub fn is_high_resolution() -> bool {
        true
    }

    pub fn monotonic_ns() -> u64 {
        super::state(|fixture| {
            fixture.now_ns += 100_000;
            fixture.now_ns
        })
    }
}

mod drivers {
    pub mod pci {
        use crate::{
            state, Event, PCIE_CAP, PCIE_DEVCTL_STATUS, PCIE_PENDING, PCI_INTX_DISABLE, PCI_MASTER,
            PCI_MEMORY,
        };

        #[derive(Clone, Copy)]
        pub struct Capabilities {
            pub first_pointer: u8,
        }

        #[derive(Clone, Copy)]
        pub struct PciDevice {
            pub bus: u8,
            pub device: u8,
            pub function: u8,
            pub capabilities: Capabilities,
        }

        pub const CNVI: PciDevice = PciDevice {
            bus: 0,
            device: 0x14,
            function: 3,
            capabilities: Capabilities {
                first_pointer: 0x40,
            },
        };

        #[derive(Clone, Copy)]
        pub enum PciBar {
            Memory32(u32),
            Memory64(u64),
            None,
        }

        #[derive(Clone, Copy)]
        pub struct BarInfo {
            pub bar: PciBar,
            pub size: u64,
        }

        pub fn message_interrupts_disabled(_: PciDevice) -> bool {
            state(|fixture| {
                fixture.events.push(Event::Interrupts);
                !fixture.message_irqs
            })
        }

        pub fn read_config(bus: u8, device: u8, function: u8, offset: u8) -> u32 {
            assert_eq!((bus, device, function), (0, 0x14, 3));
            state(|fixture| match offset {
                0x40 => 1 | (u32::from(PCIE_CAP) << 8),
                PCIE_CAP => 0x10 | (2 << 16) | (fixture.express_type << 20),
                PCIE_DEVCTL_STATUS => {
                    assert_eq!(
                        fixture.command & (PCI_MASTER | PCI_INTX_DISABLE),
                        PCI_INTX_DISABLE
                    );
                    let pending = fixture.pending_reads.is_none_or(|n| n != 0);
                    if let Some(remaining) = &mut fixture.pending_reads {
                        *remaining = remaining.saturating_sub(1);
                    }
                    fixture.events.push(Event::Pending(pending));
                    fixture.observed_idle = !pending;
                    if pending {
                        PCIE_PENDING
                    } else {
                        0
                    }
                }
                _ => panic!("unexpected PCI config read at {offset:x}"),
            })
        }

        pub fn command(_: PciDevice) -> u16 {
            state(|fixture| fixture.command)
        }

        pub fn set_command(_: PciDevice, requested: u16) {
            state(|fixture| {
                fixture.events.push(Event::Command(requested));
                let retained = if fixture.retain_master {
                    fixture.command & PCI_MASTER
                } else {
                    0
                };
                let masked = if fixture.reject_memory {
                    requested & !PCI_MEMORY
                } else {
                    requested
                };
                fixture.command = masked | retained;
            });
        }

        pub fn read_bar_info(_: PciDevice, index: u8) -> BarInfo {
            assert_eq!(index, 0);
            state(|fixture| {
                assert_eq!(fixture.command & PCI_MASTER, 0);
                assert!(fixture.observed_idle);
                fixture.events.push(Event::Size);
                fixture.bar_info
            })
        }
    }

    pub mod wifi {
        use super::pci::PciDevice;

        pub fn gen2_in_d0(_: PciDevice) -> bool {
            crate::state(|fixture| {
                fixture.events.push(crate::Event::Power);
                fixture.d0
            })
        }
    }
}

mod memory {
    pub mod vmm {
        use crate::{state, Event, BAR_PHYSICAL, PCI_INTX_DISABLE, PCI_MASTER};

        pub fn map_mmio_region(physical: usize, length: usize) -> Option<usize> {
            assert_eq!(physical, BAR_PHYSICAL as usize);
            assert_eq!(length, 0x2000);
            state(|fixture| {
                assert_eq!(fixture.command & PCI_MASTER, 0);
                assert!(fixture.observed_idle);
                assert_ne!(fixture.bar, 0);
                assert!(!fixture.mapped);
                fixture.events.push(Event::Map);
                fixture.mapped = true;
                Some(fixture.bar)
            })
        }

        pub fn unmap_mmio_region(base: usize, length: usize) -> bool {
            assert_eq!(length, 0x2000);
            state(|fixture| {
                assert_eq!(base, fixture.bar);
                assert_eq!(
                    fixture.command & (PCI_MASTER | PCI_INTX_DISABLE),
                    PCI_INTX_DISABLE
                );
                assert!(fixture.mapped);
                fixture.events.push(Event::Unmap);
                fixture.mapped = false;
                true
            })
        }
    }
}

#[repr(align(4096))]
struct AlignedBar([u32; registers::BAR_BYTES / 4]);

fn with_bar(test: impl FnOnce()) {
    let mut bar = AlignedBar([0; registers::BAR_BYTES / 4]);
    state(|fixture| {
        *fixture = Fixture::new();
        fixture.bar = bar.0.as_mut_ptr() as usize;
    });
    test();
}

#[test]
fn rciep_drains_before_mapping_and_enables_master_only_on_request() {
    use drivers::pci::CNVI;
    use Event::*;

    with_bar(|| {
        let mut transport = PciTransport::claim(CNVI).unwrap();
        let masked = PCI_IO | PCI_INTX_DISABLE;
        let mapped = masked | PCI_MEMORY;
        state(|fixture| {
            assert_eq!(
                fixture.events,
                [
                    Power,
                    Interrupts,
                    Command(masked),
                    Pending(true),
                    Pending(true),
                    Pending(false),
                    Size,
                    Map,
                    Command(mapped)
                ]
            );
            assert_eq!(fixture.command, mapped);
        });
        transport.write32(0x24, 0xa1b2_c3d4);
        transport.write8(0x26, 0x11);
        assert_eq!(transport.read32(0x24), 0xa111_c3d4);
        transport.begin_phase(200);
        assert!(!transport.phase_expired());
        assert!(transport.phase_expired());
        assert!(transport.bus_master(true));
        state(|fixture| assert_eq!(fixture.command, mapped | PCI_MASTER));
        assert!(transport.bus_master(false));
        assert!(transport.wait_pcie_idle());
        assert!(transport.bus_master(true));
        drop(transport);
        state(|fixture| {
            assert_eq!(fixture.command, masked);
            assert!(!fixture.mapped);
            assert!(fixture.events.ends_with(&[
                Command(mapped | PCI_MASTER),
                Command(masked),
                Unmap
            ]));
        });
    });
}

#[test]
fn d0_message_interrupt_and_endpoint_gates_precede_command_writes() {
    use drivers::pci::CNVI;
    use Event::*;

    state(|fixture| {
        *fixture = Fixture::new();
        fixture.d0 = false;
    });
    assert!(matches!(PciTransport::claim(CNVI), Err(Error::PowerState)));
    state(|fixture| {
        assert_eq!(fixture.events, [Power]);
        *fixture = Fixture::new();
        fixture.message_irqs = true;
    });
    assert!(matches!(
        PciTransport::claim(CNVI),
        Err(Error::MessageInterrupts)
    ));
    state(|fixture| {
        assert_eq!(fixture.events, [Power, Interrupts]);
        *fixture = Fixture::new();
        fixture.express_type = 4;
    });
    assert!(matches!(PciTransport::claim(CNVI), Err(Error::Config)));
    state(|fixture| {
        assert_eq!(fixture.events, [Power, Interrupts]);
        assert_eq!(fixture.command, PCI_IO | PCI_MASTER);
    });
}

#[test]
fn failed_master_clear_or_stuck_transactions_prevent_bar_sizing() {
    use drivers::pci::CNVI;
    use Event::*;

    state(|fixture| {
        *fixture = Fixture::new();
        fixture.retain_master = true;
    });
    assert!(matches!(PciTransport::claim(CNVI), Err(Error::Config)));
    state(|fixture| {
        assert_eq!(
            fixture.events,
            [
                Power,
                Interrupts,
                Command(PCI_IO | PCI_INTX_DISABLE),
                Command(PCI_IO | PCI_INTX_DISABLE)
            ]
        );
        *fixture = Fixture::new();
        fixture.pending_reads = None;
    });
    assert!(matches!(PciTransport::claim(CNVI), Err(Error::Busy)));
    state(|fixture| {
        assert!(fixture.events.contains(&Pending(true)));
        assert!(!fixture
            .events
            .iter()
            .any(|e| matches!(e, Pending(false) | Size | Map | Unmap)));
        assert_eq!(fixture.command, PCI_IO | PCI_INTX_DISABLE);
        assert!(!fixture.mapped);
    });
}

#[test]
fn invalid_bar_or_failed_memory_decode_rolls_back_the_claim() {
    use drivers::pci::CNVI;
    use Event::*;

    for bar in [PciBar::None, PciBar::Memory32(0xf000_0000)] {
        state(|fixture| {
            *fixture = Fixture::new();
            fixture.bar_info = BarInfo { bar, size: 4096 };
        });
        assert!(matches!(PciTransport::claim(CNVI), Err(Error::Bar)));
        state(|fixture| {
            assert!(fixture
                .events
                .ends_with(&[Size, Command(PCI_IO | PCI_INTX_DISABLE)]));
            assert!(!fixture.mapped);
        });
    }
    with_bar(|| {
        state(|fixture| fixture.reject_memory = true);
        assert!(matches!(PciTransport::claim(CNVI), Err(Error::Config)));
        state(|fixture| {
            assert!(fixture.events.ends_with(&[
                Map,
                Command(PCI_IO | PCI_INTX_DISABLE | PCI_MEMORY),
                Command(PCI_IO | PCI_INTX_DISABLE),
                Unmap
            ]));
            assert_eq!(fixture.command, PCI_IO | PCI_INTX_DISABLE);
            assert!(!fixture.mapped);
        });
    });
}

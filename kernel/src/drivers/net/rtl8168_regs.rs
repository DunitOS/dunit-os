//! Polled MMIO control for the RTL8168H/8111H with XID 0x541.
//! Register and bring-up references:
//! https://github.com/freebsd/freebsd-src/blob/main/sys/dev/re/if_re.c
//! https://github.com/freebsd/freebsd-src/blob/main/sys/dev/rl/if_rlreg.h
//! https://github.com/torvalds/linux/blob/v6.15/drivers/net/ethernet/realtek/r8169_main.c

use super::StartError;
use crate::clock::{is_high_resolution, monotonic_ns, TICKS_PER_SECOND};
use crate::drivers::pci::{self, PciBar, PciDevice};
use crate::memory::vmm;
use core::ptr::{read_volatile, write_volatile};

const PCI_MEMORY: u16 = 1 << 1;
const PCI_BUS_MASTER: u16 = 1 << 2;
const PCI_INTX_DISABLE: u16 = 1 << 10;
const PCI_ACCESS: u16 = PCI_MEMORY | PCI_INTX_DISABLE;
const PCI_CAP_POWER: u8 = 1;
const PCI_CAP_EXPRESS: u8 = 0x10;
const PCI_POWER_STATE: u32 = 3;
const PCI_EXP_DEVICE_CONTROL: u8 = 8;
const PCI_EXP_PENDING: u32 = 1 << 21;
const PCI_EXP_LINK_CONTROL: u8 = 0x10;
const PCI_EXP_ASPM_CLKREQ: u32 = (1 << 8) | 3;

const BAR_INDEX: u8 = 2;
const MMIO_BYTES: usize = 4096;
const XID_MASK: u32 = 0xfcf;
const RTL8168H_XID: u32 = 0x541;

const MAC_LOW: usize = 0x00;
const MAC_HIGH: usize = 0x04;
const MULTICAST_LOW: usize = 0x08;
const MULTICAST_HIGH: usize = 0x0c;
const TX_RING_LOW: usize = 0x20;
const COMMAND: usize = 0x37;
const TX_POLL: usize = 0x38;
const IRQ_MASK: usize = 0x3c;
const IRQ_STATUS: usize = 0x3e;
const TX_CONFIG: usize = 0x40;
const RX_CONFIG: usize = 0x44;
const CONFIG_LOCK: usize = 0x50;
const CONFIG2: usize = 0x53;
const CONFIG3: usize = 0x54;
const CONFIG5: usize = 0x56;
const PHY_ACCESS: usize = 0x60;
const PHY_STATUS: usize = 0x6c;
const MCU: usize = 0xd3;
const RX_MAX_SIZE: usize = 0xda;
const CPLUS_COMMAND: usize = 0xe0;
const INTERRUPT_MODERATION: usize = 0xe2;
const RX_RING_LOW: usize = 0xe4;
const TX_PACKET_SIZE: usize = 0xec;
const MISC: usize = 0xf0;

const RESET: u8 = 1 << 4;
const RX_TX_ENABLE: u8 = (1 << 3) | (1 << 2);
const POLL_NORMAL_QUEUE: u8 = 1 << 6;
const TX_QUEUE_EMPTY: u32 = 1 << 11;
const FIFO_EMPTY: u8 = (1 << 5) | (1 << 4);
const RX_GATE: u32 = 1 << 19;
const RX_ACCEPT_MASK: u32 = 0x3f;
const RX_FILTER: u32 = (1 << 3) | (1 << 2) | (1 << 1); // Broadcast, multicast and station MAC.
const RX_CONFIG_NORMAL: u32 = (7 << 13) | (3 << 11) | (7 << 8) | RX_FILTER;
const TX_CONFIG_NORMAL: u32 = (3 << 24) | (7 << 8); // 96 bit gap and 2048-byte bursts.
const CPLUS_CONFIG: u16 = (1 << 7) | (1 << 3) | 1; // FreeBSD 8168 descriptor mode.
const CLOCK_REQUEST: u8 = 1 << 7;
const READY_FOR_L2_L3: u8 = 1 << 1;
const ASPM_ENABLE: u8 = 1;
const PHY_LINK: u8 = 1 << 1;
const PHY_BUSY: u32 = 1 << 31;

const MII_CONTROL: u8 = 0;
const MII_ADVERTISE: u8 = 4;
const MII_1000_CONTROL: u8 = 9;
const MII_PAGE: u8 = 0x1f;
const MII_PHY_WAKE: u8 = 0x0e;
const MII_RESET: u16 = 1 << 15;
const MII_LOOPBACK: u16 = 1 << 14;
const MII_AUTONEG: u16 = 1 << 12;
const MII_POWER_DOWN: u16 = 1 << 11;
const MII_ISOLATE: u16 = 1 << 10;
const MII_RESTART_AUTONEG: u16 = 1 << 9;
const MII_ADVERTISE_10_100: u16 = 0x01e1;
const MII_ADVERTISE_1000_FULL: u16 = 1 << 9;

const PHY_ACCESS_TIMEOUT_NS: u64 = 10_000_000;
const PHY_ACCESS_SETTLE_NS: u64 = 20_000;
const PHY_RESET_TIMEOUT_NS: u64 = 500_000_000;
const RESET_TIMEOUT_NS: u64 = 100_000_000;
const FIFO_SETTLE_NS: u64 = 2_000_000;
const RESET_SETTLE_NS: u64 = 1_000_000;
const POLL_LIMIT: usize = 10_000_000;

pub(super) struct Registers {
    base: usize,
    device: PciDevice,
    restore_command: u16,
    express: u8,
}

impl Registers {
    pub(super) fn open(device: PciDevice) -> Result<Self, StartError> {
        if !pci::message_interrupts_disabled(device) {
            return Err(StartError::Device);
        }
        let mut regs = Self::map(device)?;
        // Keep INTx masked after relinquishing the packet queue.
        regs.restore_command |= PCI_INTX_DISABLE;
        if !regs.disable_aspm() {
            return Err(StartError::Device);
        }
        Ok(regs)
    }

    fn map(device: PciDevice) -> Result<Self, StartError> {
        if (
            device.vendor_id,
            device.device_id,
            device.class_code,
            device.subclass,
            device.prog_if,
        ) != (0x10ec, 0x8168, 2, 0, 0)
        {
            return Err(StartError::Device);
        }

        let restore_command = pci::command(device);
        if restore_command == u16::MAX {
            return Err(StartError::Device);
        }
        // BAR sizing changes decoders, so firmware DMA must be disabled first.
        let restore_command = restore_command & !PCI_BUS_MASTER;
        if !set_command(device, restore_command, PCI_BUS_MASTER) {
            return Err(StartError::Quarantined);
        }
        let express = express_capability(device).ok_or(StartError::Device)?;
        let bar = pci::read_bar_info(device, BAR_INDEX);
        let physical = match bar.bar {
            PciBar::Memory32(address) => u64::from(address),
            PciBar::Memory64(address) => address,
            _ => return Err(StartError::Device),
        };
        if bar.size < MMIO_BYTES as u64
            || physical == 0
            || physical & (MMIO_BYTES as u64 - 1) != 0
            || physical
                .checked_add(MMIO_BYTES as u64)
                .is_none_or(|end| end > 1 << 52)
        {
            return Err(StartError::Device);
        }
        let base =
            vmm::map_mmio_region(physical as usize, MMIO_BYTES).ok_or(StartError::NoMemory)?;
        let regs = Self {
            base,
            device,
            restore_command,
            express,
        };
        if !set_command(
            device,
            restore_command | PCI_ACCESS,
            PCI_ACCESS | PCI_BUS_MASTER,
        ) {
            return Err(StartError::Device);
        }
        let tx_config = regs.read32(TX_CONFIG);
        if tx_config == u32::MAX || (tx_config >> 20) & XID_MASK != RTL8168H_XID {
            return Err(StartError::Device);
        }
        Ok(regs)
    }

    pub(super) fn mac(&self) -> Option<[u8; 6]> {
        let low = self.read32(MAC_LOW).to_le_bytes();
        let high = self.read32(MAC_HIGH).to_le_bytes();
        let mac = [low[0], low[1], low[2], low[3], high[0], high[1]];
        (mac != [0; 6] && mac[0] & 1 == 0).then_some(mac)
    }

    pub(super) fn link_up(&self) -> bool {
        let status = self.read8(PHY_STATUS);
        status != u8::MAX && status & PHY_LINK != 0
    }

    pub(super) fn reset(&self) -> bool {
        let masked = self.mask_irqs();
        let drained = self.quiesce();

        self.write8(COMMAND, RESET);
        let reset = wait_for(RESET_TIMEOUT_NS, || {
            let command = self.read8(COMMAND);
            (command != u8::MAX).then_some(command & (RESET | RX_TX_ENABLE) == 0)
        });
        // A reset timeout still requires a best-effort DMA stop.
        let dma_disabled = self.bus_master(false);
        let idle = wait_for(RESET_TIMEOUT_NS, || {
            let status = config(self.device, self.express + PCI_EXP_DEVICE_CONTROL);
            (status != u32::MAX).then_some(status & PCI_EXP_PENDING == 0)
        });
        let masked_after_reset = self.mask_irqs();
        masked && drained && reset && dma_disabled && idle && masked_after_reset
    }

    fn quiesce(&self) -> bool {
        let command = self.read8(COMMAND);
        let rx_config = self.read32(RX_CONFIG);
        let misc = self.read32(MISC);
        if command == u8::MAX || rx_config == u32::MAX || misc == u32::MAX {
            return false;
        }
        self.write32(RX_CONFIG, rx_config & !RX_ACCEPT_MASK);
        self.write32(MISC, misc | RX_GATE);
        let gated = self.read32(MISC);
        if gated == u32::MAX || gated & RX_GATE == 0 {
            return false;
        }
        if command & RX_TX_ENABLE == 0 {
            return true;
        }

        // RTL8168G and later drain through the RXDV gate. STOPREQ can wedge the MAC.
        let settled = settle(FIFO_SETTLE_NS);
        let tx_empty = wait_for(RESET_TIMEOUT_NS, || {
            let tx_config = self.read32(TX_CONFIG);
            (tx_config != u32::MAX).then_some(tx_config & TX_QUEUE_EMPTY != 0)
        });
        self.write8(COMMAND, 0);
        let fifo_empty = wait_for(RESET_TIMEOUT_NS, || {
            let mcu = self.read8(MCU);
            (mcu != u8::MAX).then_some(mcu & FIFO_EMPTY == FIFO_EMPTY)
        });
        settled && tx_empty && fifo_empty && settle(RESET_SETTLE_NS)
    }

    pub(super) fn initialize(
        &self,
        mac: [u8; 6],
        rx_ring: u64,
        tx_ring: u64,
        rx_buf_bytes: u16,
    ) -> bool {
        let pci_command = pci::command(self.device);
        let command = self.read8(COMMAND);
        if pci_command & (PCI_ACCESS | PCI_BUS_MASTER) != PCI_ACCESS
            || command & (RESET | RX_TX_ENABLE) != 0
            || mac == [0; 6]
            || mac[0] & 1 != 0
            || rx_ring == 0
            || tx_ring == 0
            || (rx_ring | tx_ring) >= 1 << 32
            || (rx_ring | tx_ring) & 0xff != 0
            || !(64..=0x1fff).contains(&rx_buf_bytes)
        {
            return false;
        }
        if !self.disable_aspm() || !self.configure_phy() || !self.mask_irqs() {
            return false;
        }

        self.write8(CONFIG_LOCK, 0xc0);
        self.write16(CPLUS_COMMAND, CPLUS_CONFIG);
        self.write32(
            MAC_LOW,
            u32::from_le_bytes([mac[0], mac[1], mac[2], mac[3]]),
        );
        self.write32(MAC_HIGH, u32::from(u16::from_le_bytes([mac[4], mac[5]])));
        self.write8(CONFIG_LOCK, 0);

        self.write16(INTERRUPT_MODERATION, 0);
        self.write32(MULTICAST_LOW, u32::MAX);
        self.write32(MULTICAST_HIGH, u32::MAX);
        self.write16(RX_MAX_SIZE, rx_buf_bytes);
        self.write8(TX_PACKET_SIZE, 16); // 128-byte units, enough for standard Ethernet.
        self.write32(TX_CONFIG, TX_CONFIG_NORMAL);
        self.write32(RX_CONFIG, RX_CONFIG_NORMAL);
        self.write_ring(RX_RING_LOW, rx_ring);
        self.write_ring(TX_RING_LOW, tx_ring);

        self.read16(IRQ_MASK) == 0
            && self.read32(RX_CONFIG) & RX_ACCEPT_MASK == RX_FILTER
            && self.mac() == Some(mac)
            && self.read_ring(RX_RING_LOW) == rx_ring
            && self.read_ring(TX_RING_LOW) == tx_ring
    }

    pub(super) fn enable(&self) -> bool {
        let pci_command = pci::command(self.device);
        let misc = self.read32(MISC);
        if pci_command == u16::MAX
            || pci_command & (PCI_ACCESS | PCI_BUS_MASTER) != PCI_ACCESS | PCI_BUS_MASTER
            || misc == u32::MAX
            || !self.mask_irqs()
        {
            return false;
        }
        self.write32(MISC, misc & !RX_GATE);
        if self.read32(MISC) & RX_GATE != 0 {
            return false;
        }
        self.write8(COMMAND, RX_TX_ENABLE);
        self.read8(COMMAND) & (RESET | RX_TX_ENABLE) == RX_TX_ENABLE
    }

    pub(super) fn notify_tx(&self) {
        self.write8(TX_POLL, POLL_NORMAL_QUEUE);
    }

    pub(super) fn interrupt_status(&self) -> Option<u16> {
        let status = self.read16(IRQ_STATUS);
        if status == u16::MAX {
            return None;
        }
        if status != 0 {
            self.write16(IRQ_STATUS, status);
        }
        Some(status)
    }

    pub(super) fn bus_master(&self, enabled: bool) -> bool {
        let current = pci::command(self.device);
        if current == u16::MAX {
            return false;
        }
        let requested = if enabled {
            current | PCI_ACCESS | PCI_BUS_MASTER
        } else {
            current & !PCI_BUS_MASTER
        };
        set_command(
            self.device,
            requested,
            PCI_BUS_MASTER | if enabled { PCI_ACCESS } else { 0 },
        )
    }

    fn mask_irqs(&self) -> bool {
        self.write16(IRQ_MASK, 0);
        self.interrupt_status().is_some() && self.read16(IRQ_MASK) == 0
    }

    fn disable_aspm(&self) -> bool {
        let offset = self.express + PCI_EXP_LINK_CONTROL;
        let state = config(self.device, offset);
        if state == u32::MAX {
            return false;
        }
        // The high half is Link Status, including write-one-to-clear bits.
        let link_control = state & u32::from(u16::MAX);
        if link_control & PCI_EXP_ASPM_CLKREQ != 0 {
            pci::write_config(
                self.device.bus,
                self.device.device,
                self.device.function,
                offset,
                link_control & !PCI_EXP_ASPM_CLKREQ,
            );
        }
        if config(self.device, offset) & PCI_EXP_ASPM_CLKREQ != 0 {
            return false;
        }
        self.write8(CONFIG_LOCK, 0xc0);
        self.write8(CONFIG2, self.read8(CONFIG2) & !CLOCK_REQUEST);
        self.write8(CONFIG3, self.read8(CONFIG3) & !READY_FOR_L2_L3);
        self.write8(CONFIG5, self.read8(CONFIG5) & !ASPM_ENABLE);
        self.write8(CONFIG_LOCK, 0);
        self.read8(CONFIG2) & CLOCK_REQUEST == 0
            && self.read8(CONFIG3) & READY_FOR_L2_L3 == 0
            && self.read8(CONFIG5) & ASPM_ENABLE == 0
    }

    fn configure_phy(&self) -> bool {
        if !self.phy_write(MII_PAGE, 0) || !self.phy_write(MII_PHY_WAKE, 0) {
            return false;
        }
        let Some(control) = self.phy_read(MII_CONTROL) else {
            return false;
        };
        let control = control & !(MII_LOOPBACK | MII_POWER_DOWN | MII_ISOLATE);
        if !self.phy_write(MII_CONTROL, control | MII_RESET)
            || !wait_for(PHY_RESET_TIMEOUT_NS, || {
                self.phy_read(MII_CONTROL)
                    .map(|value| value & MII_RESET == 0)
            })
        {
            return false;
        }
        // Let the PHY negotiate actual speed and duplex with the link partner.
        self.phy_write(MII_ADVERTISE, MII_ADVERTISE_10_100)
            && self.phy_write(MII_1000_CONTROL, MII_ADVERTISE_1000_FULL)
            && self.phy_write(MII_CONTROL, MII_AUTONEG | MII_RESTART_AUTONEG)
    }

    fn phy_read(&self, register: u8) -> Option<u16> {
        self.write32(PHY_ACCESS, u32::from(register) << 16);
        let mut data = 0;
        let ready = wait_for(PHY_ACCESS_TIMEOUT_NS, || {
            let response = self.read32(PHY_ACCESS);
            data = response as u16;
            (response != u32::MAX).then_some(response & PHY_BUSY != 0)
        });
        (ready && settle(PHY_ACCESS_SETTLE_NS) && data != u16::MAX).then_some(data)
    }

    fn phy_write(&self, register: u8, value: u16) -> bool {
        self.write32(
            PHY_ACCESS,
            PHY_BUSY | (u32::from(register) << 16) | u32::from(value),
        );
        wait_for(PHY_ACCESS_TIMEOUT_NS, || {
            let response = self.read32(PHY_ACCESS);
            (response != u32::MAX).then_some(response & PHY_BUSY == 0)
        }) && settle(PHY_ACCESS_SETTLE_NS)
    }

    fn write_ring(&self, low: usize, address: u64) {
        self.write32(low + 4, (address >> 32) as u32);
        self.write32(low, address as u32);
    }

    fn read_ring(&self, low: usize) -> u64 {
        u64::from(self.read32(low)) | (u64::from(self.read32(low + 4)) << 32)
    }

    fn read8(&self, offset: usize) -> u8 {
        unsafe { read_volatile((self.base + offset) as *const u8) }
    }

    fn read16(&self, offset: usize) -> u16 {
        unsafe { read_volatile((self.base + offset) as *const u16) }
    }

    fn read32(&self, offset: usize) -> u32 {
        unsafe { read_volatile((self.base + offset) as *const u32) }
    }

    fn write8(&self, offset: usize, value: u8) {
        unsafe { write_volatile((self.base + offset) as *mut u8, value) };
    }

    fn write16(&self, offset: usize, value: u16) {
        unsafe { write_volatile((self.base + offset) as *mut u16, value) };
    }

    fn write32(&self, offset: usize, value: u32) {
        unsafe { write_volatile((self.base + offset) as *mut u32, value) };
    }
}

impl Drop for Registers {
    fn drop(&mut self) {
        // Leave firmware bus mastering disabled even after a failed reset.
        pci::set_command(self.device, self.restore_command);
        let _ = vmm::unmap_mmio_region(self.base, MMIO_BYTES);
    }
}

pub(super) fn probe(device: PciDevice) -> Option<([u8; 6], bool)> {
    let regs = Registers::map(device).ok()?;
    Some((regs.mac()?, regs.link_up()))
}

fn config(device: PciDevice, offset: u8) -> u32 {
    pci::read_config(device.bus, device.device, device.function, offset)
}

fn set_command(device: PciDevice, requested: u16, verify: u16) -> bool {
    pci::set_command(device, requested);
    let observed = pci::command(device);
    observed != u16::MAX && observed & verify == requested & verify
}

fn express_capability(device: PciDevice) -> Option<u8> {
    let mut express = None;
    let mut offset = device.capabilities.first_pointer;
    for _ in 0..48 {
        if offset == 0 {
            return express;
        }
        if offset < 0x40 {
            return None;
        }
        let cap = config(device, offset);
        match cap as u8 {
            0xff => return None,
            PCI_CAP_POWER => {
                let power = config(device, offset.checked_add(4)?);
                if power == u32::MAX || power & PCI_POWER_STATE != 0 {
                    return None; // This driver requires a powered PCI function.
                }
            }
            PCI_CAP_EXPRESS if offset <= 0xec => express = Some(offset),
            _ => {}
        }
        offset = (cap >> 8) as u8 & 0xfc;
    }
    (offset == 0).then_some(express).flatten()
}

fn wait_for(timeout_ns: u64, mut condition: impl FnMut() -> Option<bool>) -> bool {
    let deadline = monotonic_ns().saturating_add(with_tick_slack(timeout_ns));
    for _ in 0..POLL_LIMIT {
        match condition() {
            Some(true) => return true,
            Some(false) if monotonic_ns() < deadline => core::hint::spin_loop(),
            _ => return false,
        }
    }
    false
}

fn settle(duration_ns: u64) -> bool {
    let deadline = monotonic_ns().saturating_add(with_tick_slack(duration_ns));
    wait_for(duration_ns, || Some(monotonic_ns() >= deadline))
}

fn with_tick_slack(duration_ns: u64) -> u64 {
    if is_high_resolution() {
        duration_ns
    } else {
        // Allow a full extra event tick for PIT's timestamp quantization.
        duration_ns + 1_000_000_000 / TICKS_PER_SECOND
    }
}

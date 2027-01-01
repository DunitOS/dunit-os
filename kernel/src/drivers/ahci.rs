use core::sync::atomic::{fence, AtomicBool, AtomicUsize, Ordering};

#[path = "ahci_link.rs"]
mod link;

use crate::drivers::block::{
    self, copy_from_dma_pages, copy_to_dma_pages, BlockDeviceInfo, BlockError, DmaPage,
    BLOCK_DMA_BUFFER_BYTES, BLOCK_DMA_PAGES,
};
use crate::drivers::pci::{self, PciBar, PciDevice};
use crate::memory::pmm::{get_pmm, PhysicalAddress};
use crate::memory::vmm;
use crate::serial::{write_dec, write_hex};
use crate::serial_write;
use crate::sync::SpinLock;

const AHCI_CLASS: u8 = 0x01;
const AHCI_SUBCLASS: u8 = 0x06;
const AHCI_PROG_IF: u8 = 0x01;
const AHCI_ABAR_INDEX: u8 = 5;
// AHCI requires its generic host-control header at the assigned ABAR. Only
// this fixed header may be accessed before reset and the quiesced BAR probe.
const HBA_HEADER_BYTES: usize = 0x100;
const PCI_IO: u16 = 1;
const PCI_MEMORY: u16 = 1 << 1;
const PCI_BUS_MASTER: u16 = 1 << 2;
const PCI_INTX_DISABLE: u16 = 1 << 10;
const MAX_CONTROLLERS: usize = 4;
const MAX_DISKS: usize = 4;
const PAGE_SIZE: usize = 4096;
const DATA_PAGES: usize = BLOCK_DMA_PAGES;
const DATA_BUFFER_SIZE: usize = BLOCK_DMA_BUFFER_BYTES;
const SECTOR_SIZE: usize = 512;
const LBA48_SECTOR_LIMIT: u64 = 1 << 48;
const TIMEOUT_SPINS: usize = if cfg!(test) { 64 } else { 10_000_000 };
// Before the clock starts, use the existing bounded polling contract. An
// entirely empty port gets only a short settle after POD/SUD, not a full
// readiness timeout; detected devices are given the longer budget.
const LINK_ABSENCE_POLLS: usize = if cfg!(test) { 4 } else { 10_000 };

const HBA_CAP: usize = 0x00;
const HBA_GHC: usize = 0x04;
const HBA_PI: usize = 0x0c;
const HBA_VS: usize = 0x10;
const HBA_CAP2: usize = 0x24;
const HBA_BOHC: usize = 0x28;
const HBA_PORTS: usize = 0x100;
const HBA_PORT_STRIDE: usize = 0x80;

const GHC_HR: u32 = 1 << 0;
const GHC_IE: u32 = 1 << 1;
const GHC_AE: u32 = 1 << 31;
const CAP_S64A: u32 = 1 << 31;
const CAP2_BOH: u32 = 1 << 0;
const BOHC_BOS: u32 = 1 << 0;
const BOHC_OOS: u32 = 1 << 1;
const BOHC_OOC: u32 = 1 << 3;
const BOHC_BB: u32 = 1 << 4;

const PX_CLB: usize = 0x00;
const PX_CLBU: usize = 0x04;
const PX_FB: usize = 0x08;
const PX_FBU: usize = 0x0c;
const PX_IS: usize = 0x10;
const PX_IE: usize = 0x14;
const PX_CMD: usize = 0x18;
const PX_TFD: usize = 0x20;
const PX_SIG: usize = 0x24;
const PX_SSTS: usize = 0x28;
const PX_SERR: usize = 0x30;
const PX_SACT: usize = 0x34;
const PX_CI: usize = 0x38;

const PXCMD_ST: u32 = 1 << 0;
const PXCMD_SUD: u32 = 1 << 1;
const PXCMD_POD: u32 = 1 << 2;
const PXCMD_FRE: u32 = 1 << 4;
const PXCMD_FR: u32 = 1 << 14;
const PXCMD_CR: u32 = 1 << 15;
// Unrecoverable host-bus/interface/overflow and task-file errors.
const PXIS_COMMAND_ERRORS: u32 = (1 << 24) | (1 << 27) | (1 << 28) | (1 << 29) | (1 << 30);
const TFD_ERR: u32 = 1 << 0;
const TFD_DRQ: u32 = 1 << 3;
const TFD_DF: u32 = 1 << 5;
const TFD_BSY: u32 = 1 << 7;
const SATA_SIG_ATA: u32 = 0x0000_0101;

const FIS_TYPE_REG_H2D: u8 = 0x27;
const ATA_CMD_IDENTIFY: u8 = 0xec;
const ATA_CMD_READ_DMA_EXT: u8 = 0x25;
const ATA_CMD_WRITE_DMA_EXT: u8 = 0x35;
const ATA_CMD_FLUSH_CACHE_EXT: u8 = 0xea;

const COMMAND_HEADER_SIZE: usize = 32;
const COMMAND_HEADER_PRDBC: usize = 4;
const COMMAND_TABLE_CFIS: usize = 0;
const COMMAND_TABLE_PRDT: usize = 128;

static AHCI_STARTED: AtomicBool = AtomicBool::new(false);
static AHCI_FOUND: AtomicUsize = AtomicUsize::new(0);
static AHCI_INITIALIZED: AtomicUsize = AtomicUsize::new(0);
static AHCI_DISK_COUNT: AtomicUsize = AtomicUsize::new(0);
static AHCI_LAST_ERROR: AtomicUsize = AtomicUsize::new(0);
// Polling keeps IRQs enabled. No interrupt handler takes this device lock.
static DISKS: SpinLock<[Option<AhciDisk>; MAX_DISKS]> =
    SpinLock::new([const { None }; MAX_DISKS]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AhciError {
    NoAbar,
    MmioMap,
    BiosHandoffTimeout,
    ResetTimeout,
    PortStopTimeout,
    DmaAlloc,
    DmaAddress,
    DeviceBusy,
    CommandTimeout,
    TaskFile,
    IdentifyFailed,
    UnsupportedSectorSize,
    NoCapacity,
    UnsupportedDevice,
    UnsupportedLba48,
    CapacityExceedsLba48,
    PortNotIdle,
    TransferLength,
    PciOwnership,
    InvalidController,
    DmaPointer,
    LinkTimeout,
    LinkOffline,
    LinkStatusInvalid,
}

impl AhciError {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NoAbar => "ABAR missing",
            Self::MmioMap => "MMIO map failed",
            Self::BiosHandoffTimeout => "BIOS handoff timeout",
            Self::ResetTimeout => "controller reset timeout",
            Self::PortStopTimeout => "port stop timeout",
            Self::DmaAlloc => "DMA allocation failed",
            Self::DmaAddress => "controller requires 32-bit DMA",
            Self::DeviceBusy => "device stayed busy",
            Self::CommandTimeout => "command timeout",
            Self::TaskFile => "ATA task-file error",
            Self::IdentifyFailed => "IDENTIFY failed",
            Self::UnsupportedSectorSize => "logical sector is not 512 bytes",
            Self::NoCapacity => "disk capacity is zero",
            Self::UnsupportedDevice => "non-ATA device",
            Self::UnsupportedLba48 => "LBA48 is not supported",
            Self::CapacityExceedsLba48 => "disk capacity exceeds the LBA48 address range",
            Self::PortNotIdle => "unexpected active slot or stopped command engine",
            Self::TransferLength => "DMA transfer byte count mismatch",
            Self::PciOwnership => "PCI command or interrupt ownership unconfirmed",
            Self::InvalidController => "invalid AHCI controller extent or register state",
            Self::DmaPointer => "DMA register pointer readback unconfirmed",
            Self::LinkTimeout => "SATA link readiness timeout",
            Self::LinkOffline => "SATA PHY offline",
            Self::LinkStatusInvalid => "invalid or inaccessible SATA link status",
        }
    }

    const fn code(self) -> usize {
        self as usize + 1
    }

    const fn from_code(code: usize) -> Option<Self> {
        match code {
            1 => Some(Self::NoAbar),
            2 => Some(Self::MmioMap),
            3 => Some(Self::BiosHandoffTimeout),
            4 => Some(Self::ResetTimeout),
            5 => Some(Self::PortStopTimeout),
            6 => Some(Self::DmaAlloc),
            7 => Some(Self::DmaAddress),
            8 => Some(Self::DeviceBusy),
            9 => Some(Self::CommandTimeout),
            10 => Some(Self::TaskFile),
            11 => Some(Self::IdentifyFailed),
            12 => Some(Self::UnsupportedSectorSize),
            13 => Some(Self::NoCapacity),
            14 => Some(Self::UnsupportedDevice),
            15 => Some(Self::UnsupportedLba48),
            16 => Some(Self::CapacityExceedsLba48),
            17 => Some(Self::PortNotIdle),
            18 => Some(Self::TransferLength),
            19 => Some(Self::PciOwnership),
            20 => Some(Self::InvalidController),
            21 => Some(Self::DmaPointer),
            22 => Some(Self::LinkTimeout),
            23 => Some(Self::LinkOffline),
            24 => Some(Self::LinkStatusInvalid),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
pub struct AhciStatus {
    pub controllers_found: usize,
    pub controllers_initialized: usize,
    pub disks: usize,
    pub last_error: Option<AhciError>,
}

struct AhciDisk {
    port: usize,
    failed: bool,
    capacity_sectors: u64,
    dma: Option<AhciDma>,
}

struct AhciDma {
    command_list: DmaPage,
    received_fis: DmaPage,
    command_table: DmaPage,
    data: [DmaPage; DATA_PAGES],
}

pub fn init() {
    if AHCI_STARTED.swap(true, Ordering::AcqRel) {
        return;
    }

    pci::for_each_device(|dev| {
        if dev.class_code != AHCI_CLASS
            || dev.subclass != AHCI_SUBCLASS
            || dev.prog_if != AHCI_PROG_IF
            || AHCI_FOUND.load(Ordering::Relaxed) >= MAX_CONTROLLERS
        {
            return;
        }

        AHCI_FOUND.fetch_add(1, Ordering::Relaxed);
        serial_write("[AHCI] controller ");
        write_pci_addr(dev);
        serial_write(" vendor=");
        write_hex(dev.vendor_id as u64, 4);
        serial_write(" device=");
        write_hex(dev.device_id as u64, 4);
        serial_write("\r\n");

        match bring_up_controller(dev) {
            Ok(()) => {
                AHCI_INITIALIZED.fetch_add(1, Ordering::Relaxed);
            }
            Err(error) => {
                AHCI_LAST_ERROR.store(error.code(), Ordering::Relaxed);
                serial_write("[AHCI] init failed: ");
                serial_write(error.as_str());
                serial_write("\r\n");
            }
        }
    });

    register_disks();
    serial_write("[AHCI] controllers found=");
    write_dec(AHCI_FOUND.load(Ordering::Relaxed) as u64);
    serial_write(" initialized=");
    write_dec(AHCI_INITIALIZED.load(Ordering::Relaxed) as u64);
    serial_write(" disks=");
    write_dec(AHCI_DISK_COUNT.load(Ordering::Relaxed) as u64);
    serial_write("\r\n");
}

pub fn status() -> AhciStatus {
    AhciStatus {
        controllers_found: AHCI_FOUND.load(Ordering::Relaxed),
        controllers_initialized: AHCI_INITIALIZED.load(Ordering::Relaxed),
        disks: AHCI_DISK_COUNT.load(Ordering::Relaxed),
        last_error: AhciError::from_code(AHCI_LAST_ERROR.load(Ordering::Relaxed)),
    }
}

struct RegisterMap {
    base: usize,
    length: usize,
}

impl RegisterMap {
    fn new(physical: usize, length: usize) -> Result<Self, AhciError> {
        let base = vmm::map_mmio_region(physical, length).ok_or(AhciError::MmioMap)?;
        Ok(Self { base, length })
    }
}
impl Drop for RegisterMap {
    fn drop(&mut self) {
        let _ = vmm::unmap_mmio_region(self.base, self.length);
    }
}

struct ControllerClaim {
    device: PciDevice,
    on_drop: u16,
    registers: RegisterMap,
}
impl Drop for ControllerClaim {
    fn drop(&mut self) {
        // Prior to BOHC ownership this restores the original command. After
        // ownership it never reinstates firmware DMA or a questionable decode.
        if !pci::set_command_checked(self.device, self.on_drop) {
            serial_write("[AHCI] PCI command cleanup unconfirmed\r\n");
        }
    }
}

fn register_extent(cap: u32, implemented: u32) -> Result<usize, AhciError> {
    let ports = (cap & 31) + 1;
    if cap == u32::MAX || implemented == u32::MAX && ports != 32
        || (ports < 32 && implemented >> ports != 0)
    {
        return Err(AhciError::InvalidController);
    }
    let last = 32 - implemented.leading_zeros();
    Ok(HBA_PORTS + last as usize * HBA_PORT_STRIDE)
}

fn claim_controller(dev: PciDevice) -> Result<(ControllerClaim, u64, u32, u32), AhciError> {
    if !pci::message_interrupts_disabled(dev) { return Err(AhciError::PciOwnership); }
    let assigned = pci::read_assigned_memory_bar(dev, AHCI_ABAR_INDEX).ok_or(AhciError::NoAbar)?;
    // AHCI ABAR is the final 32-bit, non-prefetchable memory BAR, naturally
    // aligned at least to 1 KiB. No sizing writes have been issued yet.
    let physical = match assigned {
        PciBar::Memory32(address) if address & 0x3ff == 0 => address as usize,
        _ => return Err(AhciError::NoAbar),
    };
    let original = pci::command(dev);
    if original == u16::MAX || original & (PCI_MEMORY | PCI_BUS_MASTER) == PCI_BUS_MASTER {
        return Err(AhciError::PciOwnership);
    }
    let mut claim = ControllerClaim { device: dev, on_drop: original,
        registers: RegisterMap::new(physical, HBA_HEADER_BYTES)? };
    if !pci::set_command_checked(dev, original | PCI_MEMORY) {
        return Err(AhciError::PciOwnership);
    }
    let header = claim.registers.base;
    if matches!(read32(header, HBA_VS), 0 | u32::MAX) || read32(header, HBA_CAP) == u32::MAX {
        return Err(AhciError::InvalidController);
    }
    // Leave inherited DMA and interrupt state alone during firmware handoff.
    bios_handoff(header)?;
    claim.on_drop = (original | PCI_INTX_DISABLE) & !(PCI_IO | PCI_MEMORY | PCI_BUS_MASTER);
    let quiesced = (original | PCI_MEMORY | PCI_INTX_DISABLE) & !PCI_BUS_MASTER;
    if !pci::set_command_checked(dev, original | PCI_MEMORY | PCI_INTX_DISABLE) {
        return Err(AhciError::PciOwnership);
    }
    // HBA reset completion is the mandatory ownership transition: abort the
    // firmware command engines BEFORE disabling mastering and sizing ABAR.
    reset_controller(header)?;
    if !pci::set_command_checked(dev, quiesced) {
        return Err(AhciError::PciOwnership);
    }
    let cap = read32(header, HBA_CAP);
    let implemented = read32(header, HBA_PI);
    let length = register_extent(cap, implemented)?;
    let info = pci::probe_quiesced_memory_bar(dev, AHCI_ABAR_INDEX, assigned).ok_or(AhciError::InvalidController)?;
    if info.size < length as u64 { return Err(AhciError::InvalidController); }
    // Never access a port register outside the actually verified aperture.
    let full = RegisterMap::new(physical, length)?;
    if read32(full.base, HBA_CAP) != cap || read32(full.base, HBA_PI) != implemented {
        return Err(AhciError::InvalidController);
    }
    claim.registers = full;
    // Mastering stays OFF until every implemented port is stopped and no
    // inherited command/FIS pointer remains, even on a port with no disk.
    for number in 0..32 {
        if implemented & (1 << number) == 0 { continue; }
        let port = claim.registers.base + HBA_PORTS + number * HBA_PORT_STRIDE;
        stop_port(port)?;
        if read32(port, PX_CI) != 0 || read32(port, PX_SACT) != 0 {
            return Err(AhciError::PortNotIdle);
        }
        write32(port, PX_IE, 0);
        if read32(port, PX_IE) != 0 || !clear_port_dma_addresses(port) {
            return Err(AhciError::DmaPointer);
        }
    }
    serial_write("[AHCI] verified ABAR bytes=");
    write_dec(info.size);
    serial_write(" inherited master=");
    serial_write(if original & PCI_BUS_MASTER != 0 { "on" } else { "off" });
    serial_write("; reset, master-off and port pointers clear\r\n");
    Ok((claim, physical as u64, cap, implemented))
}

fn reset_controller(abar: usize) -> Result<(), AhciError> {
    let ghc = read32(abar, HBA_GHC);
    if ghc == u32::MAX { return Err(AhciError::InvalidController); }
    write32(abar, HBA_GHC, (ghc & !GHC_IE) | GHC_AE | GHC_HR);
    wait_until(|| read32(abar, HBA_GHC) & GHC_HR == 0, AhciError::ResetTimeout)?;
    write32(abar, HBA_GHC, (read32(abar, HBA_GHC) & !GHC_IE) | GHC_AE);
    if read32(abar, HBA_GHC) & (GHC_HR | GHC_IE | GHC_AE) != GHC_AE {
        return Err(AhciError::ResetTimeout);
    }
    Ok(())
}

fn bring_up_controller(dev: PciDevice) -> Result<(), AhciError> {
    let (claim, abar_phys, cap, implemented) = claim_controller(dev)?;
    let abar = claim.registers.base;
    let initial_disks = AHCI_DISK_COUNT.load(Ordering::Relaxed);
    let supports_64bit = (cap & CAP_S64A) != 0;
    serial_write("[AHCI] ABAR=");
    write_hex(abar_phys, 16);
    serial_write(" version=");
    write_hex(read32(abar, HBA_VS) as u64, 8);
    serial_write(" ports=");
    write_hex(implemented as u64, 8);
    serial_write(" dma64=");
    serial_write(if supports_64bit { "yes" } else { "no" });
    serial_write("\r\n");

    for port_number in 0..32u8 {
        if (implemented & (1 << port_number)) == 0
            || AHCI_DISK_COUNT.load(Ordering::Relaxed) >= MAX_DISKS
        {
            continue;
        }
        let port = abar + HBA_PORTS + port_number as usize * HBA_PORT_STRIDE;
        let probe = sata_disk_probe(port);
        let failure = match probe {
            Ok(observed) => match observed.outcome {
                link::Outcome::Ready => None,
                link::Outcome::Absent => continue,
                link::Outcome::TimedOut => Some(AhciError::LinkTimeout),
                link::Outcome::Offline => Some(AhciError::LinkOffline),
                link::Outcome::Invalid => Some(AhciError::LinkStatusInvalid),
            },
            Err(error) => Some(error),
        };
        if let Some(error) = failure {
            AHCI_LAST_ERROR.store(error.code(), Ordering::Relaxed);
            serial_write("[AHCI] port ");
            write_dec(port_number as u64);
            serial_write(" failed before DMA: ");
            serial_write(error.as_str());
            if let Ok(observed) = probe {
                serial_write(" ssts=");
                write_hex(observed.status as u64, 8);
            }
            serial_write("\r\n");
            continue;
        }
        match setup_disk(dev, port, port_number, supports_64bit) {
            Ok(disk) => {
                // Keep the occupied slot count and DISKS in sync immediately.
                // Controller discovery is serialized, so publishing the disk
                // before advancing the count makes 0..count always contiguous.
                let index = AHCI_DISK_COUNT.load(Ordering::Relaxed);
                let capacity = disk.capacity_sectors;
                DISKS.lock()[index] = Some(disk);
                AHCI_DISK_COUNT.store(index + 1, Ordering::Release);
                serial_write("[AHCI] SATA disk port=");
                write_dec(port_number as u64);
                serial_write(" sectors=");
                write_dec(capacity);
                serial_write("\r\n");
            }
            Err(error) => {
                if error != AhciError::UnsupportedDevice {
                    AHCI_LAST_ERROR.store(error.code(), Ordering::Relaxed);
                }
                serial_write("[AHCI] port ");
                write_dec(port_number as u64);
                serial_write(if error == AhciError::UnsupportedDevice {
                    " skipped: "
                } else {
                    " failed: "
                });
                serial_write(error.as_str());
                serial_write("\r\n");
            }
        }
    }
    if AHCI_DISK_COUNT.load(Ordering::Relaxed) != initial_disks {
        // Published disks own the shared mapping for the controller lifetime.
        core::mem::forget(claim);
    } // With no disk, disable bus mastering/decodes before unmapping.
    Ok(())
}

fn bios_handoff(abar: usize) -> Result<(), AhciError> {
    let cap = read32(abar, HBA_CAP2);
    if cap == u32::MAX { return Err(AhciError::InvalidController); }
    if cap & CAP2_BOH == 0 {
        serial_write("[AHCI] BIOS handoff not required\r\n");
        return Ok(());
    }
    let ownership = read32(abar, HBA_BOHC);
    if ownership == u32::MAX { return Err(AhciError::BiosHandoffTimeout); }
    // OOC is W1C. Do not acknowledge firmware/SMI state while setting OOS.
    write32(abar, HBA_BOHC, (ownership & !BOHC_OOC) | BOHC_OOS);
    wait_until(|| {
        let state = read32(abar, HBA_BOHC);
        state != u32::MAX && state & (BOHC_BOS | BOHC_BB | BOHC_OOS) == BOHC_OOS
    }, AhciError::BiosHandoffTimeout)?;
    serial_write("[AHCI] BIOS ownership released\r\n");
    Ok(())
}

fn sata_disk_probe(port: usize) -> Result<link::Probe, AhciError> {
    let command = read32(port, PX_CMD);
    if command == u32::MAX {
        // A vanished/unresponsive port is not a disk. Do not write a register
        // using an all-ones value read from an inaccessible aperture.
        return Err(AhciError::InvalidController);
    }
    write32(port, PX_CMD, command | PXCMD_POD | PXCMD_SUD);
    // Reset, BAR extent, PCI ownership and quiescence were established before
    // this probe. Only a genuinely active link can advance to DMA setup.
    Ok(link::poll(|| read32(port, PX_SSTS), LINK_ABSENCE_POLLS, TIMEOUT_SPINS))
}

fn setup_disk(dev: PciDevice, port: usize, port_number: u8, supports_64bit: bool) -> Result<AhciDisk, AhciError> {
    stop_port(port)?;
    // PxCI/PxSACT are set-bit registers, not reset controls.
    if read32(port, PX_CI) != 0 || read32(port, PX_SACT) != 0 {
        return Err(AhciError::PortNotIdle);
    }
    let command_list = alloc_dma_page(supports_64bit)?;
    let received_fis = match alloc_dma_page(supports_64bit) {
        Ok(page) => page,
        Err(error) => {
            free_dma_page(command_list);
            return Err(error);
        }
    };
    let command_table = match alloc_dma_page(supports_64bit) {
        Ok(page) => page,
        Err(error) => {
            free_dma_page(command_list);
            free_dma_page(received_fis);
            return Err(error);
        }
    };
    let data = match alloc_dma_pages(supports_64bit) {
        Ok(pages) => pages,
        Err(error) => {
            free_dma_page(command_list);
            free_dma_page(received_fis);
            free_dma_page(command_table);
            return Err(error);
        }
    };

    let mut disk = AhciDisk {
        port, failed: false, capacity_sectors: 0,
        dma: Some(AhciDma { command_list, received_fis, command_table, data }),
    };
    let dma = disk.dma.as_ref().unwrap();
    write_address(port, PX_CLB, PX_CLBU, dma.command_list.phys);
    write_address(port, PX_FB, PX_FBU, dma.received_fis.phys);
    write32(port, PX_IE, 0);
    write32(port, PX_IS, u32::MAX);
    write32(port, PX_SERR, u32::MAX);
    fence(Ordering::SeqCst);
    if read_address(port, PX_CLB, PX_CLBU) != dma.command_list.phys
        || read_address(port, PX_FB, PX_FBU) != dma.received_fis.phys || read32(port, PX_IE) != 0
    {
        retire_disk(disk);
        return Err(AhciError::DmaPointer);
    }
    // The first bus-master enable follows private pointer publication. Any
    // existing started port belongs to us, never to firmware.
    let command = pci::command(dev);
    if command == u16::MAX || !pci::set_command_checked(dev, command | PCI_MEMORY | PCI_INTX_DISABLE | PCI_BUS_MASTER) {
        retire_disk(disk);
        return Err(AhciError::PciOwnership);
    }

    let command = read32(port, PX_CMD) | PXCMD_FRE | PXCMD_POD | PXCMD_SUD;
    write32(port, PX_CMD, command);
    write32(port, PX_CMD, command | PXCMD_ST);

    for _ in 0..100_000 {
        let signature = read32(port, PX_SIG);
        if signature != 0 && signature != u32::MAX {
            break;
        }
        core::hint::spin_loop();
    }
    let signature = read32(port, PX_SIG);
    serial_write("[AHCI] port=");
    write_dec(port_number as u64);
    serial_write(" ssts=");
    write_hex(read32(port, PX_SSTS) as u64, 8);
    serial_write(" sig=");
    write_hex(signature as u64, 8);
    serial_write("\r\n");
    if signature != SATA_SIG_ATA {
        retire_disk(disk);
        return Err(AhciError::UnsupportedDevice);
    }
    if let Err(error) = identify(&mut disk) {
        retire_disk(disk);
        return Err(error);
    }
    Ok(disk)
}

fn retire_disk(mut disk: AhciDisk) {
    retire_dma(&mut disk);
}

fn retire_dma(disk: &mut AhciDisk) {
    if disk.dma.is_none() {
        return;
    }
    if stop_port(disk.port).is_err() {
        serial_write("[AHCI] port stop failed; DMA pages quarantined\r\n");
        return;
    }
    // A vanished controller or stuck address keeps all backing.
    if !clear_port_dma_addresses(disk.port) {
        serial_write("[AHCI] port DMA pointer clear unconfirmed; DMA pages quarantined\r\n");
        return;
    }
    let dma = disk.dma.take().unwrap();
    free_dma_page(dma.command_list);
    free_dma_page(dma.received_fis);
    free_dma_page(dma.command_table);
    free_dma_pages(dma.data);
    serial_write("[AHCI] port stopped; DMA retired\r\n");
}

fn clear_port_dma_addresses(port: usize) -> bool {
    if !port_stopped(port) { return false; }
    write_address(port, PX_CLB, PX_CLBU, 0);
    write_address(port, PX_FB, PX_FBU, 0);
    fence(Ordering::SeqCst);
    port_stopped(port) && read_address(port, PX_CLB, PX_CLBU) == 0
        && read_address(port, PX_FB, PX_FBU) == 0
}

fn port_stopped(port: usize) -> bool {
    read32(port, PX_CMD) & (PXCMD_ST | PXCMD_CR | PXCMD_FRE | PXCMD_FR) == 0
}

fn stop_port(port: usize) -> Result<(), AhciError> {
    write32(port, PX_CMD, read32(port, PX_CMD) & !PXCMD_ST);
    wait_until(
        || (read32(port, PX_CMD) & (PXCMD_ST | PXCMD_CR)) == 0,
        AhciError::PortStopTimeout,
    )?;
    write32(port, PX_CMD, read32(port, PX_CMD) & !PXCMD_FRE);
    wait_until(
        || port_stopped(port),
        AhciError::PortStopTimeout,
    )
}

fn identify(disk: &mut AhciDisk) -> Result<(), AhciError> {
    issue_data(disk, ATA_CMD_IDENTIFY, 0, None, 0).map_err(|_| AhciError::IdentifyFailed)?;
    let dma = disk.dma.as_ref().expect("successful IDENTIFY retains DMA");
    let data = unsafe { core::slice::from_raw_parts(dma.data[0].virt as *const u8, SECTOR_SIZE) };
    let word106 = identify_word(data, 106);
    if (word106 & (1 << 14)) != 0 && (word106 & (1 << 15)) == 0 && (word106 & (1 << 12)) != 0 {
        let logical_words =
            identify_word(data, 117) as u32 | ((identify_word(data, 118) as u32) << 16);
        if logical_words != 256 {
            return Err(AhciError::UnsupportedSectorSize);
        }
    }

    if (identify_word(data, 83) & (1 << 10)) == 0 {
        return Err(AhciError::UnsupportedLba48);
    }
    let capacity = identify_word(data, 100) as u64
        | ((identify_word(data, 101) as u64) << 16)
        | ((identify_word(data, 102) as u64) << 32)
        | ((identify_word(data, 103) as u64) << 48);
    if capacity == 0 {
        return Err(AhciError::NoCapacity);
    }
    // Capacity counts sectors. At the limit, the last LBA is still representable.
    if capacity > LBA48_SECTOR_LIMIT {
        return Err(AhciError::CapacityExceedsLba48);
    }
    disk.capacity_sectors = capacity;
    Ok(())
}

fn transfer_read(index: usize, lba: u64, buffer: &mut [u8]) -> Result<usize, BlockError> {
    unsafe { transfer(index, lba, buffer.as_mut_ptr(), buffer.len(), false) }
}

fn transfer_write(index: usize, lba: u64, buffer: &[u8]) -> Result<usize, BlockError> {
    unsafe { transfer(index, lba, buffer.as_ptr() as *mut u8, buffer.len(), true) }
}

unsafe fn transfer(
    index: usize,
    lba: u64,
    buffer: *mut u8,
    length: usize,
    write: bool,
) -> Result<usize, BlockError> {
    if length < SECTOR_SIZE || length % SECTOR_SIZE != 0 {
        return Err(BlockError::BufferTooSmall);
    }
    let sectors = (length / SECTOR_SIZE) as u64;
    #[cfg(all(feature = "boot-smoke-tests", target_os = "none"))]
    let mut disks = crate::ipc::profile::lock(&DISKS, crate::ipc::profile::Kind::AhciTransfer);
    #[cfg(not(all(feature = "boot-smoke-tests", target_os = "none")))]
    let mut disks = DISKS.lock();
    let result = unsafe {
        let Some(disk) = disks.get_mut(index).and_then(Option::as_mut) else {
            return Err(BlockError::NotFound);
        };
        if disk.failed {
            Err(BlockError::Io)
        } else if lba
            .checked_add(sectors)
            .map(|end| end > disk.capacity_sectors)
            .unwrap_or(true)
        {
            Err(BlockError::OutOfRange)
        } else {
            let mut done = 0usize;
            let mut io_result = Ok(());
            while done < length {
                let bytes = (length - done).min(DATA_BUFFER_SIZE);
                let count = (bytes / SECTOR_SIZE) as u16;
                let write_data = if write {
                    Some(core::slice::from_raw_parts(buffer.add(done), bytes))
                } else {
                    None
                };
                if issue_data(
                    disk,
                    if write {
                        ATA_CMD_WRITE_DMA_EXT
                    } else {
                        ATA_CMD_READ_DMA_EXT
                    },
                    lba + (done / SECTOR_SIZE) as u64,
                    write_data,
                    count,
                )
                .is_err()
                {
                    io_result = Err(BlockError::Io);
                    break;
                }
                if !write {
                    copy_from_dma_pages(&disk.dma.as_ref().unwrap().data, buffer.add(done), bytes);
                }
                done += bytes;
            }
            if io_result.is_ok() && write && issue_nodata(disk, ATA_CMD_FLUSH_CACHE_EXT).is_err() {
                io_result = Err(BlockError::Io);
            }
            io_result.map(|_| length)
        }
    };
    result
}

fn issue_data(
    disk: &mut AhciDisk,
    command: u8,
    lba: u64,
    write_data: Option<&[u8]>,
    sector_count: u16,
) -> Result<(), AhciError> {
    let bytes = if sector_count == 0 { SECTOR_SIZE } else { sector_count as usize * SECTOR_SIZE };
    if bytes > DATA_BUFFER_SIZE || write_data.is_some_and(|data| data.len() != bytes) {
        return Err(AhciError::TransferLength);
    }
    submit_command(disk, command, lba, sector_count, bytes, write_data)
}

fn issue_nodata(disk: &mut AhciDisk, command: u8) -> Result<(), AhciError> {
    submit_command(disk, command, 0, 0, 0, None)
}

fn submit_command(
    disk: &mut AhciDisk,
    command: u8,
    lba: u64,
    sector_count: u16,
    expected_bytes: usize,
    write_data: Option<&[u8]>,
) -> Result<(), AhciError> {
    if disk.failed || disk.dma.is_none() {
        return Err(AhciError::CommandTimeout);
    }
    // Never overwrite a command table or bounce buffer while the previous
    // command could still reach it. This driver is serialized, non-NCQ, slot 0 only.
    let result = admit_slot(disk.port).and_then(|_| {
        let dma = disk.dma.as_ref().unwrap();
        if let Some(data) = write_data {
            unsafe { copy_to_dma_pages(&dma.data, data.as_ptr(), data.len()) };
        }
        prepare_command(disk, command, lba, write_data.is_some(), expected_bytes != 0, sector_count);
        poll_slot(disk.port, dma.command_list.virt, expected_bytes)
    });
    if let Err(error) = result {
        disk.failed = true;
        AHCI_LAST_ERROR.store(error.code(), Ordering::Release);
        serial_write("[AHCI] disk offline after ");
        serial_write(error.as_str());
        serial_write("\r\n");
        retire_dma(disk);
    }
    result
}

fn prepare_command(
    disk: &AhciDisk,
    command: u8,
    lba: u64,
    write: bool,
    has_data: bool,
    sector_count: u16,
) {
    let dma = disk.dma.as_ref().expect("online AHCI port owns DMA");
    unsafe {
        core::ptr::write_bytes(dma.command_list.virt as *mut u8, 0, COMMAND_HEADER_SIZE);
        core::ptr::write_bytes(dma.command_table.virt as *mut u8, 0, PAGE_SIZE);
    }

    let header_flags = 5u16 | if write { 1 << 6 } else { 0 };
    mem_write16(dma.command_list.virt, 0, header_flags);
    let data_bytes = if sector_count == 0 {
        SECTOR_SIZE
    } else {
        sector_count as usize * SECTOR_SIZE
    };
    let prdt_count = if has_data {
        data_bytes.div_ceil(PAGE_SIZE)
    } else {
        0
    };
    mem_write16(dma.command_list.virt, 2, prdt_count as u16);
    mem_write64(dma.command_list.virt, 8, dma.command_table.phys);

    let fis = dma.command_table.virt + COMMAND_TABLE_CFIS;
    mem_write8(fis, 0, FIS_TYPE_REG_H2D);
    mem_write8(fis, 1, 1 << 7);
    mem_write8(fis, 2, command);
    mem_write8(fis, 4, lba as u8);
    mem_write8(fis, 5, (lba >> 8) as u8);
    mem_write8(fis, 6, (lba >> 16) as u8);
    mem_write8(fis, 7, 1 << 6);
    mem_write8(fis, 8, (lba >> 24) as u8);
    mem_write8(fis, 9, (lba >> 32) as u8);
    mem_write8(fis, 10, (lba >> 40) as u8);
    if sector_count != 0 {
        mem_write8(fis, 12, sector_count as u8);
        mem_write8(fis, 13, (sector_count >> 8) as u8);
    }

    if has_data {
        for index in 0..prdt_count {
            let prdt = dma.command_table.virt + COMMAND_TABLE_PRDT + index * 16;
            let bytes = (data_bytes - index * PAGE_SIZE).min(PAGE_SIZE);
            mem_write64(prdt, 0, dma.data[index].phys);
            mem_write32(prdt, 8, 0);
            mem_write32(prdt, 12, (bytes - 1) as u32);
        }
    }
    fence(Ordering::SeqCst);
}

fn admit_slot(port: usize) -> Result<(), AhciError> {
    // Do not wait on a stale active slot. Its prior owner is unknown, and
    // touching any of its DMA storage could race the HBA.
    if read32(port, PX_CI) != 0 || read32(port, PX_SACT) != 0 {
        return Err(AhciError::PortNotIdle);
    }
    wait_until(
        || (read32(port, PX_TFD) & (TFD_BSY | TFD_DRQ)) == 0,
        AhciError::DeviceBusy,
    )?;
    let cmd = read32(port, PX_CMD);
    if cmd == u32::MAX || cmd & (PXCMD_ST | PXCMD_FRE) != PXCMD_ST | PXCMD_FRE
        || read32(port, PX_CI) != 0 || read32(port, PX_SACT) != 0
    {
        return Err(AhciError::PortNotIdle);
    }
    Ok(())
}

fn poll_slot(port: usize, command_list: usize, expected_bytes: usize) -> Result<(), AhciError> {
    write32(port, PX_IS, u32::MAX);
    fence(Ordering::SeqCst);
    write32(port, PX_CI, 1);

    for _ in 0..TIMEOUT_SPINS {
        let active = read32(port, PX_CI);
        if active & !1 != 0 || read32(port, PX_SACT) != 0 {
            return Err(AhciError::PortNotIdle);
        }
        if read32(port, PX_IS) & PXIS_COMMAND_ERRORS != 0 {
            return Err(AhciError::TaskFile);
        }
        if active == 0 {
            // PxCI clearing alone does NOT prove a full data transfer.
            // PRDBC is written by the HBA; consume it only after completion.
            fence(Ordering::SeqCst);
            if read32(port, PX_IS) & PXIS_COMMAND_ERRORS != 0
                || read32(port, PX_TFD) & (TFD_ERR | TFD_DF | TFD_BSY | TFD_DRQ) != 0
            {
                return Err(AhciError::TaskFile);
            }
            let transferred = unsafe {
                core::ptr::read_volatile((command_list + COMMAND_HEADER_PRDBC) as *const u32)
            };
            if transferred as usize != expected_bytes {
                return Err(AhciError::TransferLength);
            }
            return Ok(());
        }
        core::hint::spin_loop();
    }
    Err(AhciError::CommandTimeout)
}

fn register_disks() {
    let count = AHCI_DISK_COUNT.load(Ordering::Relaxed).min(MAX_DISKS);
    for index in 0..count {
        let Some(capacity) = DISKS.lock()[index].as_ref().map(|disk| disk.capacity_sectors) else {
            continue;
        };
        let (name, read_fn, write_fn): (
            &'static str,
            fn(u64, &mut [u8]) -> Result<usize, BlockError>,
            fn(u64, &[u8]) -> Result<usize, BlockError>,
        ) = match index {
            0 => ("sda", sda_read, sda_write),
            1 => ("sdb", sdb_read, sdb_write),
            2 => ("sdc", sdc_read, sdc_write),
            _ => ("sdd", sdd_read, sdd_write),
        };
        block::register_device_with_write_barrier(
            BlockDeviceInfo {
                name,
                driver: "ahci",
                block_size: SECTOR_SIZE,
                blocks: capacity,
                readonly: false,
            },
            read_fn,
            write_fn,
            // transfer_write returns success only after FLUSH CACHE EXT.
            block::WriteBarrier::OnWrite,
        );
    }
}

macro_rules! disk_io {
    ($read:ident, $write:ident, $index:expr) => {
        fn $read(lba: u64, buffer: &mut [u8]) -> Result<usize, BlockError> {
            transfer_read($index, lba, buffer)
        }
        fn $write(lba: u64, buffer: &[u8]) -> Result<usize, BlockError> {
            transfer_write($index, lba, buffer)
        }
    };
}

disk_io!(sda_read, sda_write, 0);
disk_io!(sdb_read, sdb_write, 1);
disk_io!(sdc_read, sdc_write, 2);
disk_io!(sdd_read, sdd_write, 3);

fn alloc_dma_page(supports_64bit: bool) -> Result<DmaPage, AhciError> {
    let pmm = get_pmm().ok_or(AhciError::DmaAlloc)?;
    let PhysicalAddress(phys) = if supports_64bit {
        pmm.alloc_frame()
    } else {
        pmm.alloc_frame_below(u32::MAX as usize + 1)
    }
    .ok_or(AhciError::DmaAlloc)?;
    if !supports_64bit && phys > u32::MAX as usize {
        pmm.free_frame(PhysicalAddress(phys));
        return Err(AhciError::DmaAddress);
    }
    let page = DmaPage {
        phys: phys as u64,
        virt: vmm::phys_to_virt(phys),
    };
    unsafe { core::ptr::write_bytes(page.virt as *mut u8, 0, PAGE_SIZE) };
    Ok(page)
}

fn alloc_dma_pages(supports_64bit: bool) -> Result<[DmaPage; DATA_PAGES], AhciError> {
    let mut pages = [DmaPage { phys: 0, virt: 0 }; DATA_PAGES];
    for index in 0..DATA_PAGES {
        match alloc_dma_page(supports_64bit) {
            Ok(page) => pages[index] = page,
            Err(error) => {
                for page in pages[..index].iter().copied() {
                    free_dma_page(page);
                }
                return Err(error);
            }
        }
    }
    Ok(pages)
}

fn free_dma_pages(pages: [DmaPage; DATA_PAGES]) {
    for page in pages {
        free_dma_page(page);
    }
}

fn free_dma_page(page: DmaPage) {
    if let Some(pmm) = get_pmm() {
        pmm.free_frame(PhysicalAddress(page.phys as usize));
    }
}

fn identify_word(data: &[u8], word: usize) -> u16 {
    u16::from_le_bytes([data[word * 2], data[word * 2 + 1]])
}

fn wait_until<F: Fn() -> bool>(condition: F, error: AhciError) -> Result<(), AhciError> {
    for _ in 0..TIMEOUT_SPINS {
        if condition() {
            return Ok(());
        }
        core::hint::spin_loop();
    }
    Err(error)
}

fn read32(base: usize, offset: usize) -> u32 {
    unsafe { crate::hal::mmio_read32((base + offset) as *const u32) }
}

fn write32(base: usize, offset: usize, value: u32) {
    unsafe { crate::hal::mmio_write32((base + offset) as *mut u32, value) }
}

fn read_address(base: usize, low: usize, high: usize) -> u64 {
    u64::from(read32(base, low)) | (u64::from(read32(base, high)) << 32)
}

fn write_address(base: usize, low: usize, high: usize, address: u64) {
    write32(base, low, address as u32);
    write32(base, high, (address >> 32) as u32);
}

fn mem_write8(base: usize, offset: usize, value: u8) {
    unsafe { core::ptr::write_volatile((base + offset) as *mut u8, value) }
}

fn mem_write16(base: usize, offset: usize, value: u16) {
    unsafe { core::ptr::write_volatile((base + offset) as *mut u16, value) }
}

fn mem_write32(base: usize, offset: usize, value: u32) {
    unsafe { core::ptr::write_volatile((base + offset) as *mut u32, value) }
}

fn mem_write64(base: usize, offset: usize, value: u64) {
    unsafe { core::ptr::write_volatile((base + offset) as *mut u64, value) }
}

fn write_pci_addr(dev: PciDevice) {
    write_hex(dev.bus as u64, 2);
    serial_write(":");
    write_hex(dev.device as u64, 2);
    serial_write(".");
    write_hex(dev.function as u64, 1);
}

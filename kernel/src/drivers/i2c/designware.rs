//! Synopsys DesignWare APB I2C host controller driver.

use crate::drivers::pci::{self, PciBar, PciDevice};
use crate::memory::vmm;
use alloc::vec::Vec;

use super::acpi_hid::{AmdController, ControllerBinding};
use super::hid_desc::MAX_INPUT_REPORT_BYTES;

const DW_IC_CON: usize = 0x00;
const DW_IC_TAR: usize = 0x04;
const DW_IC_DATA_CMD: usize = 0x10;
const DW_IC_SS_SCL_HCNT: usize = 0x14;
const DW_IC_SS_SCL_LCNT: usize = 0x18;
const DW_IC_FS_SCL_HCNT: usize = 0x1C;
const DW_IC_FS_SCL_LCNT: usize = 0x20;
const DW_IC_INTR_MASK: usize = 0x30;
const DW_IC_RAW_INTR_STAT: usize = 0x34;
const DW_IC_CLR_INTR: usize = 0x40;
const DW_IC_CLR_TX_ABRT: usize = 0x54;
const DW_IC_ENABLE: usize = 0x6C;
const DW_IC_STATUS: usize = 0x70;
const DW_IC_SDA_HOLD: usize = 0x7C;
const DW_IC_TX_ABRT_SOURCE: usize = 0x80;
const DW_IC_ENABLE_STATUS: usize = 0x9C;
const DW_IC_COMP_PARAM_1: usize = 0xF4;
const DW_IC_COMP_TYPE: usize = 0xFC;

const LPSS_RESETS: usize = 0x204;
const LPSS_CAPS: usize = 0x2FC;
const LPSS_RESET_FUNCTION: u32 = 0x03;
const LPSS_CAPS_TYPE_MASK: u32 = 0xF0;
const SDA_TX_HOLD_MASK: u32 = 0xFFFF;

const STANDARD_SPEED_HZ: u32 = 100_000;
const FAST_SPEED_HZ: u32 = 400_000;
const CON_MASTER_MODE: u32 = 1 << 0;
const CON_SPEED_STD: u32 = 1 << 1;
const CON_SPEED_FAST: u32 = 2 << 1;
const CON_RESTART_EN: u32 = 1 << 5;
const CON_SLAVE_DISABLE: u32 = 1 << 6;

const STATUS_ACTIVITY: u32 = 1;
const STATUS_TFNF: u32 = 1 << 1;
const STATUS_TFE: u32 = 1 << 2;
const STATUS_RFNE: u32 = 1 << 3;
const STATUS_MST_ACTIVITY: u32 = 1 << 5;

const RAW_TX_ABRT: u32 = 1 << 6;
const RAW_STOP_DET: u32 = 1 << 9;

const DATA_CMD_READ: u32 = 1 << 8;
const DATA_CMD_STOP: u32 = 1 << 9;
const DATA_CMD_RESTART: u32 = 1 << 10;
const ENABLE_ABORT: u32 = 1 << 1;
const PCI_COMMAND_MEMORY_SPACE: u16 = 1 << 1;
const PCI_CAP_POWER_MANAGEMENT: u8 = 0x01;
const PCI_PM_STATE_MASK: u32 = 0x03;
const PCI_PM_PME_STATUS: u32 = 1 << 15;
const DESIGNWARE_COMPONENT_TYPE: u32 = 0x4457_0140;

const MMIO_MAP_SIZE: usize = 0x1000;
const POLL_SPIN_LIMIT: usize = 200_000;
const POLL_SPINS_PER_BYTE: usize = 1024;
const MAX_TRANSFER_LEN: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum I2cError {
    Timeout,
    TxAbrt(u32),
    InvalidArgs,
    InvalidReport,
}

struct PollBudget(usize);

impl PollBudget {
    fn wait(&mut self) -> Result<(), I2cError> {
        self.0 = self.0.checked_sub(1).ok_or(I2cError::Timeout)?;
        core::hint::spin_loop();
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Timing {
    clock_mhz: u32,
    sda_hold_ns: u32,
}

fn lpss_config(device_id: u16) -> Option<Timing> {
    // Intel LPSS uses fixed clocks for I2C. Keep only the I2C IDs in each group.
    let (clock_mhz, sda_hold_ns) = match device_id {
        // Comet Lake-LP and Cannon Point-LP (cnl_i2c_info).
        0x02C5..=0x02C6 | 0x02E8..=0x02EB | 0x9DC5..=0x9DC6 | 0x9DE8..=0x9DEB => (216, 230),
        // Tiger Lake-LP (spt_i2c_info).
        0xA0C5..=0xA0C6 | 0xA0D8..=0xA0D9 | 0xA0E8..=0xA0EB => (120, 230),
        // Alder Lake-P and Raptor Lake mobile (bxt_i2c_info).
        0x51C5..=0x51C6 | 0x51D8..=0x51D9 | 0x51E8..=0x51EB => (133, 42),
        // Meteor Lake-P and Arrow Lake-H (bxt_i2c_info).
        0x7E50..=0x7E51 | 0x7E78..=0x7E7B | 0x7750..=0x7751 | 0x7778..=0x777B => (133, 42),
        _ => return None,
    };
    Some(Timing {
        clock_mhz,
        sda_hold_ns,
    })
}

pub struct DesignWareController {
    pub index: usize,
    pub phys_base: u64,
    pub virt_base: usize,
    pub binding: ControllerBinding,
    pub pci_id: Option<(u16, u16)>,
    pub tx_fifo_depth: usize,
    pub rx_fifo_depth: usize,
    timing: Timing,
    active_tar: Option<u16>,
    fast_mode: bool,
}

impl DesignWareController {
    #[inline]
    fn read32(&self, offset: usize) -> u32 {
        unsafe { core::ptr::read_volatile((self.virt_base + offset) as *const u32) }
    }

    #[inline]
    fn write32(&self, offset: usize, val: u32) {
        unsafe { core::ptr::write_volatile((self.virt_base + offset) as *mut u32, val) }
    }

    fn set_enabled(&mut self, enable: bool) -> Result<(), I2cError> {
        if !enable {
            self.active_tar = None;
        }
        let want = if enable { 1 } else { 0 };
        self.write32(DW_IC_ENABLE, want);
        for _ in 0..10_000 {
            if (self.read32(DW_IC_ENABLE_STATUS) & 1) == want {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err(I2cError::Timeout)
    }

    fn configure(&mut self, fast: bool) -> Result<(), I2cError> {
        self.set_enabled(false)?;
        self.write32(DW_IC_INTR_MASK, 0);

        // Use conservative minima for tHIGH and tLOW. These counts give
        // periods of at least 10.5 us and 2.6 us before the core's extra cycles.
        for (register, nanoseconds) in [
            (DW_IC_SS_SCL_HCNT, 5_000),
            (DW_IC_SS_SCL_LCNT, 5_500),
            (DW_IC_FS_SCL_HCNT, 1_000),
            (DW_IC_FS_SCL_LCNT, 1_600),
        ] {
            let minimum = (self.timing.clock_mhz * nanoseconds).div_ceil(1_000);
            if self.read32(register) < minimum {
                self.write32(register, minimum);
            }
        }
        if self.timing.sda_hold_ns != 0 {
            let hold = self.read32(DW_IC_SDA_HOLD);
            if hold & SDA_TX_HOLD_MASK == 0 {
                let minimum = (self.timing.clock_mhz * self.timing.sda_hold_ns).div_ceil(1_000);
                self.write32(DW_IC_SDA_HOLD, hold | minimum);
            }
        }

        let speed = if fast { CON_SPEED_FAST } else { CON_SPEED_STD };
        self.write32(
            DW_IC_CON,
            CON_MASTER_MODE | speed | CON_RESTART_EN | CON_SLAVE_DISABLE,
        );
        self.fast_mode = fast;
        let _ = self.read32(DW_IC_CLR_INTR);
        Ok(())
    }

    pub fn set_speed(&mut self, speed_hz: u32) -> Result<(), I2cError> {
        if speed_hz < STANDARD_SPEED_HZ {
            return Err(I2cError::InvalidArgs);
        }
        let want_fast = speed_hz >= FAST_SPEED_HZ;
        if want_fast != self.fast_mode {
            self.configure(want_fast)?;
        }
        Ok(())
    }

    fn set_target(&mut self, addr: u16) -> Result<(), I2cError> {
        if self.active_tar == Some(addr) && (self.read32(DW_IC_ENABLE_STATUS) & 1) != 0 {
            return Ok(());
        }
        self.set_enabled(false)?;
        self.write32(DW_IC_TAR, u32::from(addr));
        self.set_enabled(true)?;
        self.active_tar = Some(addr);
        Ok(())
    }

    fn check_abort(&self, raw: u32) -> Result<(), I2cError> {
        if raw & RAW_TX_ABRT != 0 {
            return Err(I2cError::TxAbrt(self.read32(DW_IC_TX_ABRT_SOURCE)));
        }
        Ok(())
    }

    fn recover_transaction(&mut self) {
        if (self.read32(DW_IC_ENABLE_STATUS) & 1) != 0
            && self.read32(DW_IC_STATUS) & STATUS_MST_ACTIVITY != 0
        {
            self.write32(DW_IC_ENABLE, 1 | ENABLE_ABORT);
            for _ in 0..10_000 {
                if self.read32(DW_IC_ENABLE) & ENABLE_ABORT == 0 {
                    break;
                }
                core::hint::spin_loop();
            }
        }
        let _ = self.set_enabled(false);
        let _ = self.read32(DW_IC_CLR_TX_ABRT);
        let _ = self.read32(DW_IC_CLR_INTR);
    }

    fn wait_status(
        &self,
        budget: &mut PollBudget,
        ready: impl Fn(u32, u32) -> bool,
    ) -> Result<(), I2cError> {
        loop {
            let raw = self.read32(DW_IC_RAW_INTR_STAT);
            self.check_abort(raw)?;
            if ready(self.read32(DW_IC_STATUS), raw) {
                return Ok(());
            }
            budget.wait()?;
        }
    }

    fn prepare_transaction(&mut self, addr: u16) -> Result<(), I2cError> {
        self.set_target(addr)?;
        let _ = self.read32(DW_IC_CLR_INTR);
        for _ in 0..self.rx_fifo_depth {
            if self.read32(DW_IC_STATUS) & STATUS_RFNE == 0 {
                break;
            }
            let _ = self.read32(DW_IC_DATA_CMD);
        }
        if self.read32(DW_IC_STATUS) & STATUS_RFNE != 0 {
            return Err(I2cError::Timeout);
        }
        Ok(())
    }

    fn read_bytes(
        &self,
        rx: &mut [u8],
        restart: bool,
        budget: &mut PollBudget,
    ) -> Result<(), I2cError> {
        let mut issued = 0;
        let length = rx.len();
        for (done, byte) in rx.iter_mut().enumerate() {
            if issued == done {
                // If the write commands fill TX, wait for a TX slot before
                // waiting for RX. There is no read command outstanding yet.
                self.wait_status(budget, |status, _| status & STATUS_TFNF != 0)?;
            }
            while issued < length
                && issued - done < self.rx_fifo_depth
                && self.read32(DW_IC_STATUS) & STATUS_TFNF != 0
            {
                self.check_abort(self.read32(DW_IC_RAW_INTR_STAT))?;
                let mut command = DATA_CMD_READ;
                if restart && issued == 0 {
                    command |= DATA_CMD_RESTART;
                }
                if issued + 1 == length {
                    command |= DATA_CMD_STOP;
                }
                self.write32(DW_IC_DATA_CMD, command);
                issued += 1;
            }
            self.wait_status(budget, |status, _| status & STATUS_RFNE != 0)?;
            *byte = self.read32(DW_IC_DATA_CMD) as u8;
        }
        Ok(())
    }

    pub fn write(&mut self, addr: u16, tx: &[u8]) -> Result<(), I2cError> {
        self.write_read(addr, tx, &mut [])
    }

    pub fn write_read(&mut self, addr: u16, tx: &[u8], rx: &mut [u8]) -> Result<(), I2cError> {
        if !(0x08..=0x77).contains(&addr)
            || (tx.is_empty() && rx.is_empty())
            || tx.len() > MAX_TRANSFER_LEN
            || rx.len() > MAX_TRANSFER_LEN
        {
            return Err(I2cError::InvalidArgs);
        }
        let mut budget = PollBudget(POLL_SPIN_LIMIT + (tx.len() + rx.len()) * POLL_SPINS_PER_BYTE);
        let result = self.prepare_transaction(addr).and_then(|()| {
            for (idx, &byte) in tx.iter().enumerate() {
                self.wait_status(&mut budget, |status, _| status & STATUS_TFNF != 0)?;
                let mut command = u32::from(byte);
                if rx.is_empty() && idx + 1 == tx.len() {
                    command |= DATA_CMD_STOP;
                }
                self.write32(DW_IC_DATA_CMD, command);
            }
            self.read_bytes(rx, !tx.is_empty(), &mut budget)?;
            self.wait_status(&mut budget, |status, raw| {
                raw & RAW_STOP_DET != 0 && status & (STATUS_TFE | STATUS_MST_ACTIVITY) == STATUS_TFE
            })
        });
        if result.is_err() {
            self.recover_transaction();
        }
        result
    }

    /// Read the descriptor's full input capacity. A zero length acknowledges reset.
    pub fn read_hid_report(
        &mut self,
        addr: u16,
        buf: &mut [u8],
    ) -> Result<Option<usize>, I2cError> {
        if !(4..=MAX_INPUT_REPORT_BYTES).contains(&buf.len()) {
            return Err(I2cError::InvalidArgs);
        }
        self.write_read(addr, &[], buf)?;
        let length = usize::from(u16::from_le_bytes([buf[0], buf[1]]));
        match length {
            0 => Ok(Some(0)),
            2 | 0xffff => Ok(None),
            3.. if length <= buf.len() => Ok(Some(length)),
            _ => Err(I2cError::InvalidReport),
        }
    }
}

fn pci_pm_capability(dev: PciDevice) -> Option<u8> {
    let mut ptr = dev.capabilities.first_pointer;
    for _ in 0..48 {
        if ptr < 0x40 {
            break;
        }
        let cap = pci::read_config(dev.bus, dev.device, dev.function, ptr);
        if cap as u8 == PCI_CAP_POWER_MANAGEMENT {
            return Some(ptr);
        }
        let next = ((cap >> 8) & 0xFC) as u8;
        if next == ptr {
            break;
        }
        ptr = next;
    }
    None
}

fn configure_controller(
    index: usize,
    phys_base: u64,
    virt_base: usize,
    binding: ControllerBinding,
    pci_id: Option<(u16, u16)>,
    timing: Timing,
) -> Option<DesignWareController> {
    let read32 = |off: usize| unsafe { core::ptr::read_volatile((virt_base + off) as *const u32) };
    if read32(DW_IC_COMP_TYPE) != DESIGNWARE_COMPONENT_TYPE
        || (matches!(binding, ControllerBinding::AmdMmio { .. })
            && read32(DW_IC_STATUS) & STATUS_ACTIVITY != 0)
    {
        return None;
    }
    let param1 = read32(DW_IC_COMP_PARAM_1);
    if param1 == u32::MAX {
        return None;
    }
    let mut ctrl = DesignWareController {
        index,
        phys_base,
        virt_base,
        binding,
        pci_id,
        tx_fifo_depth: ((param1 >> 16) & 0xFF) as usize + 1,
        rx_fifo_depth: ((param1 >> 8) & 0xFF) as usize + 1,
        timing,
        active_tar: None,
        fast_mode: false,
    };
    ctrl.configure(false).ok()?;
    Some(ctrl)
}

fn try_init_lpss_controller(
    index: usize,
    phys_base: u64,
    dev: PciDevice,
    timing: Timing,
) -> Option<DesignWareController> {
    let virt_base = vmm::map_mmio_region(phys_base as usize, MMIO_MAP_SIZE)?;

    let read32 = |off: usize| unsafe { core::ptr::read_volatile((virt_base + off) as *const u32) };
    let write32 =
        |off: usize, v: u32| unsafe { core::ptr::write_volatile((virt_base + off) as *mut u32, v) };

    let caps = read32(LPSS_CAPS);
    let resets = read32(LPSS_RESETS);
    if caps & LPSS_CAPS_TYPE_MASK != 0 || resets == u32::MAX {
        let _ = vmm::unmap_mmio_region(virt_base, MMIO_MAP_SIZE);
        return None;
    }
    // PIO needs the functional reset bits. The LPSS divider is for UART/SPI.
    let released = resets | LPSS_RESET_FUNCTION;
    if resets != released {
        write32(LPSS_RESETS, released);
        for _ in 0..2000 {
            core::hint::spin_loop();
        }
    }

    if read32(LPSS_RESETS) & LPSS_RESET_FUNCTION == LPSS_RESET_FUNCTION {
        if let Some(ctrl) = configure_controller(
            index,
            phys_base,
            virt_base,
            ControllerBinding::Pci((dev.bus, dev.device, dev.function)),
            Some((dev.vendor_id, dev.device_id)),
            timing,
        ) {
            return Some(ctrl);
        }
    }

    if resets != released {
        write32(LPSS_RESETS, resets);
    }
    let _ = vmm::unmap_mmio_region(virt_base, MMIO_MAP_SIZE);
    None
}

fn try_init_pci_controller(
    dev: PciDevice,
    index: usize,
    seen_phys: &[u64],
) -> Option<DesignWareController> {
    // PCI class 0c:80 also covers Intel SPI and other unrelated controllers.
    if dev.vendor_id != 0x8086 || dev.class_code != 0x0c || dev.subclass != 0x80 {
        return None;
    }
    let lpss = lpss_config(dev.device_id)?;

    let info = pci::read_bar_info(dev, 0);
    let phys = match info.bar {
        PciBar::Memory32(addr) => u64::from(addr),
        PciBar::Memory64(addr) => addr,
        PciBar::Io(_) | PciBar::None => return None,
    };
    if info.size < (LPSS_CAPS + size_of::<u32>()) as u64
        || phys == 0
        || phys & (MMIO_MAP_SIZE as u64 - 1) != 0
        || seen_phys.contains(&phys)
    {
        return None;
    }

    let command = pci::command(dev);
    let previous_power = if let Some(cap) = pci_pm_capability(dev) {
        let offset = cap.checked_add(4)?;
        let pmcsr = pci::read_config(dev.bus, dev.device, dev.function, offset);
        if pmcsr == u32::MAX {
            return None;
        }
        let state = pmcsr & PCI_PM_STATE_MASK;
        if state != 0 {
            // PME_Status is write-one-to-clear in the same register.
            let saved = pmcsr & !PCI_PM_PME_STATUS;
            pci::write_config(
                dev.bus,
                dev.device,
                dev.function,
                offset,
                saved & !PCI_PM_STATE_MASK,
            );
            // Initialization precedes the kernel clock. Allow the device to settle before MMIO.
            super::delay_us_approx(if state == 3 { 10_000 } else { 200 });
            Some((offset, saved))
        } else {
            None
        }
    } else {
        None
    };

    let controller = (|| {
        if let Some((offset, _)) = previous_power {
            // A power transition can reset the BAR, so verify it before issuing MMIO.
            let pmcsr = pci::read_config(dev.bus, dev.device, dev.function, offset);
            if pmcsr & PCI_PM_STATE_MASK != 0 || pci::read_bar_decoded(dev, 0) != info.bar {
                return None;
            }
        }
        pci::set_command(dev, command | PCI_COMMAND_MEMORY_SPACE);
        let controller = try_init_lpss_controller(index, phys, dev, lpss);
        if controller.is_none() {
            pci::set_command(dev, command);
        }
        controller
    })();
    if controller.is_none() {
        if let Some((offset, pmcsr)) = previous_power {
            pci::write_config(dev.bus, dev.device, dev.function, offset, pmcsr);
        }
    }
    controller
}

fn try_init_amd_controller(
    binding: ControllerBinding,
    index: usize,
) -> Option<DesignWareController> {
    let ControllerBinding::AmdMmio { kind, base, length } = binding else {
        return None;
    };
    if (length as usize) < MMIO_MAP_SIZE || base == 0 || base & (MMIO_MAP_SIZE as u64 - 1) != 0 {
        return None;
    }
    // AMD APD supplies a fixed clock, without Intel LPSS reset or divider registers.
    let clock_mhz = match kind {
        AmdController::Amd0010 => 133,
        AmdController::Amdi0010 => 150,
    };
    let timing = Timing {
        clock_mhz,
        sda_hold_ns: 0,
    };
    let mapped = vmm::map_mmio_region(usize::try_from(base).ok()?, MMIO_MAP_SIZE)?;
    let controller = configure_controller(index, base, mapped, binding, None, timing);
    if controller.is_none() {
        let _ = vmm::unmap_mmio_region(mapped, MMIO_MAP_SIZE);
    }
    controller
}

pub fn discover_controllers(allowed: &[ControllerBinding]) -> Vec<DesignWareController> {
    let mut controllers = Vec::new();
    let mut seen_phys = Vec::new();
    if allowed
        .iter()
        .any(|binding| matches!(binding, ControllerBinding::Pci(_)))
    {
        pci::scan(|dev| {
            if !allowed.contains(&ControllerBinding::Pci((dev.bus, dev.device, dev.function))) {
                return;
            }
            if let Some(ctrl) = try_init_pci_controller(dev, controllers.len(), &seen_phys) {
                seen_phys.push(ctrl.phys_base);
                controllers.push(ctrl);
            }
        });
    }
    for &binding in allowed {
        let ControllerBinding::AmdMmio { base, .. } = binding else {
            continue;
        };
        if seen_phys.contains(&base) {
            continue;
        }
        if let Some(ctrl) = try_init_amd_controller(binding, controllers.len()) {
            seen_phys.push(base);
            controllers.push(ctrl);
        }
    }

    controllers
}

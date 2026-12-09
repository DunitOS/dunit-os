//! Intel 22000-family firmware boot and stop through the PCI memory BAR.
//!
//! Register definitions and sequencing follow OpenBSD iwx and Linux iwlwifi
//! pcie/trans-gen2.c. The caller owns PCI command bits and all DMA memory.

use core::sync::atomic::{fence, Ordering};

const CSR_HW_IF_CONFIG: usize = 0x000;
const CSR_INT_COALESCING: usize = 0x004;
const CSR_INT_PERIODIC: usize = 0x005;
const CSR_INT: usize = 0x008;
const CSR_INT_MASK: usize = 0x00c;
const CSR_FH_INT_STATUS: usize = 0x010;
const CSR_RESET: usize = 0x020;
const CSR_GP_CNTRL: usize = 0x024;
const CSR_HW_REV: usize = 0x028;
const CSR_GIO: usize = 0x03c;
const CSR_CONTEXT: usize = 0x040;
const CSR_UCODE_DRV_GP1_CLR: usize = 0x05c;
const CSR_MBOX_SET: usize = 0x088;
const CSR_DRAM_INT_TBL: usize = 0x0a0;
const CSR_MAC_SHADOW: usize = 0x0a8;
const CSR_LTR_LONG: usize = 0x0d4;
const CSR_GIO_CHICKEN: usize = 0x100;
const CSR_DBG_HPET_MEM: usize = 0x240;
const CSR_DBG_LINK_POWER: usize = 0x250;
const HBUS_PRPH_WADDR: usize = 0x444;
const HBUS_PRPH_RADDR: usize = 0x448;
const HBUS_PRPH_WDATA: usize = 0x44c;
const HBUS_PRPH_RDATA: usize = 0x450;
const CSR_MSIX_FH_MASK: usize = 0x804;
const CSR_MSIX_HW_MASK: usize = 0x80c;
const RFH_Q0_WR_INDEX: usize = 0x1c80;

pub(super) const BAR_BYTES: usize = 0x2000;

const NIC_READY: u32 = 1 << 22;
const WAKE_ME: u32 = 1 << 27;
const HAP_WAKE: u32 = 1 << 19;
const OS_ALIVE: u32 = 1 << 5;
const DONT_WAIT_FOR_L0S: u32 = 1 << 23;
const MAX_FH_WAIT: u32 = 0xffff_0000;
const L0S_DISABLED: u32 = 1 << 1;
const LINK_POWER_DISABLED: u32 = 1 << 31;
const SW_RESET: u32 = 1 << 7;
const MASTER_DISABLED: u32 = 1 << 8;
const STOP_MASTER: u32 = 1 << 9;
const MAC_CLOCK_READY: u32 = 1;
const INIT_DONE: u32 = 1 << 2;
const MAC_ACCESS: u32 = 1 << 3;
const MAC_SLEEP: u32 = 1 << 4;
const RADIO_ENABLED: u32 = 1 << 27;
const DRIVER_RFKILL: u32 = 1 << 1;
const DRIVER_CMD_BLOCKED: u32 = 1 << 2;
const FIRMWARE_CONFIG_FIELDS: u32 = 0xfc0f | (1 << 8) | (1 << 9);
const SHADOW_ENABLE: u32 = 0x800f_ffff;
const ICT_ENABLE: u32 = 1 << 31;

const INT_ALIVE: u32 = 1;
const INT_CT_KILL: u32 = 1 << 6;
const INT_RF_KILL: u32 = 1 << 7;
const INT_SW_ERR: u32 = 1 << 25;
const INT_HW_ERR: u32 = 1 << 29;
const INT_FH_RX: u32 = 1 << 31;
const FH_ERR: u32 = 1 << 31;
const BOOT_INTERRUPT_MASK: u32 =
    INT_ALIVE | INT_CT_KILL | INT_RF_KILL | INT_SW_ERR | INT_HW_ERR | INT_FH_RX;

const HPM_DEBUG: u32 = 0xa03440;
const HPM_POWER_GATING: u32 = 0xa03458;
const HPM_UMAC_LTR: u32 = 0xa03480;
const HPM_MAC_LTR: u32 = 0xa0348c;
const PREG_WPROT_22000: u32 = 0xa04d00;
const UREG_CHICK: u32 = 0xa05c00;
const CPU_INIT_RUN: u32 = 0xa05c44;
const RFH_GEN_STATUS: u32 = 0xa09808;
const RFH_DMA_CONFIG: u32 = 0xa09820;
const HPM_PERSISTENCE: u32 = 1 << 12;
const WFPM_ACCESS_PROTECTED: u32 = 1 << 12;
const FORCE_ACTIVE: u32 = 1 << 10;
const POWER_SLEEP_GATING: u32 = (1 << 0) | (1 << 1);
const LEGACY_MSI_MODE: u32 = 1 << 24;
const LTR_ENABLE_ALL: u32 = 0xf;
const RX_DMA_IDLE: u32 = 1 << 31;
const LTR_250_US: u32 = (1 << 31) | (2 << 26) | (250 << 16) | (1 << 15) | (2 << 10) | 250;

pub(super) trait Registers {
    fn read32(&mut self, offset: usize) -> u32;
    fn write32(&mut self, offset: usize, value: u32);
    fn write8(&mut self, offset: usize, value: u8);
    fn begin_phase(&mut self, microseconds: u32);
    fn phase_expired(&self) -> bool;
    /// Return when the full interval has elapsed, or false if timing is unavailable.
    fn delay_us(&mut self, microseconds: u32) -> bool;
}

#[derive(Clone, Copy)]
pub(super) struct Config {
    pub(super) integrated: bool,
    pub(super) hw_revision: u32,
    pub(super) phy_config: u32,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Error {
    MmioUnavailable,
    DelayUnavailable,
    OwnershipTimeout,
    RevisionChanged,
    PersistenceProtected,
    PersistenceSet,
    ClockTimeout,
    ResetTimeout,
    MacAccessTimeout,
    NotPrepared,
    RfKill,
    ThermalKill,
    InterruptMask,
    ControllerError(u32),
    FlowHandlerError(u32),
    ContextAddress,
    ReceiveIndex,
    ReceiveIdleTimeout,
    MasterTimeout,
}

/// Claim and reset the card while PCI bus mastering is disabled.
pub(super) fn prepare(regs: &mut impl Registers, config: Config) -> Result<(), Error> {
    claim(regs)?;
    check_revision(regs, config)?;
    clear_persistence(regs)?;
    reset_and_claim(regs, config)?;
    if config.integrated {
        let gated = initialize_clock(regs).and_then(|()| force_power_gating(regs));
        finish_prepare(regs, config, gated)?;
        reset_and_claim(regs, config)?;
    }
    let configured = (|| {
        mask_irqs(regs)?;
        enable_apm(regs, config)?;
        require_radio(regs)?;
        configure_nic(regs, config)?;
        // Legacy CSR cause reporting is shared by MSI and INTx. PCI delivers
        // neither interrupt because the caller verifies both disabled.
        with_mac(regs, |regs| {
            write_prph(regs, UREG_CHICK, LEGACY_MSI_MODE);
            Ok(())
        })?;
        clear_causes(regs);
        Ok(())
    })();
    finish_prepare(regs, config, configured)
}

fn reset_and_claim(regs: &mut impl Registers, config: Config) -> Result<(), Error> {
    reset(regs)?;
    claim(regs)?;
    check_revision(regs, config)
}

fn finish_prepare(
    regs: &mut impl Registers,
    config: Config,
    result: Result<(), Error>,
) -> Result<(), Error> {
    // Only unwind successfully claimed hardware. A failed ownership or
    // identity check before setup must never reach the reset path here.
    if result.is_err()
        && read(regs, CSR_HW_IF_CONFIG).is_ok_and(|value| value & NIC_READY != 0)
        && check_revision(regs, config).is_ok()
    {
        // PCI mastering is still off and the caller still owns the context.
        // Cleanup can use the remainder of the existing phase budget.
        let _ = stop(regs);
    }
    result
}

/// Start ROM self-loading after the caller publishes the context and enables PCI DMA.
pub(super) fn start(
    regs: &mut impl Registers,
    config: Config,
    context_dma: u64,
) -> Result<(), Error> {
    if context_dma == 0 || context_dma & 0xfff != 0 {
        return Err(Error::ContextAddress);
    }
    check_revision(regs, config)?;
    if read(regs, CSR_HW_IF_CONFIG)? & NIC_READY == 0
        || read(regs, CSR_GP_CNTRL)? & (INIT_DONE | MAC_CLOCK_READY) != INIT_DONE | MAC_CLOCK_READY
    {
        return Err(Error::NotPrepared);
    }
    require_radio(regs)?;

    clear_causes(regs);
    regs.write32(CSR_INT_MASK, BOOT_INTERRUPT_MASK);
    if read(regs, CSR_INT_MASK)? != BOOT_INTERRUPT_MASK {
        return Err(Error::InterruptMask);
    }
    fence(Ordering::SeqCst);
    // AX201 requires two dword writes, low word first.
    regs.write32(CSR_CONTEXT, context_dma as u32);
    regs.write32(CSR_CONTEXT + 4, (context_dma >> 32) as u32);
    with_mac(regs, |regs| {
        if config.integrated {
            write_prph(regs, HPM_MAC_LTR, LTR_ENABLE_ALL);
            write_prph(regs, HPM_UMAC_LTR, LTR_250_US);
        } else {
            regs.write32(CSR_LTR_LONG, LTR_250_US);
        }
        write_prph(regs, CPU_INIT_RUN, 1);
        Ok(())
    })?;
    require_radio(regs)
}

/// Acknowledge pending causes and report the RFH-ready interrupt if present.
pub(super) fn poll_interrupts(regs: &mut impl Registers) -> Result<bool, Error> {
    require_radio(regs)?;
    let cause = read(regs, CSR_INT)?;
    let flow = read(regs, CSR_FH_INT_STATUS)?;
    if cause != 0 {
        regs.write32(CSR_INT, cause);
    }
    if flow != 0 {
        regs.write32(CSR_FH_INT_STATUS, flow);
    }
    if cause & INT_CT_KILL != 0 {
        return Err(Error::ThermalKill);
    }
    if cause & (INT_SW_ERR | INT_HW_ERR) != 0 {
        return Err(Error::ControllerError(cause));
    }
    if flow & FH_ERR != 0 {
        return Err(Error::FlowHandlerError(flow));
    }
    Ok(cause & INT_ALIVE != 0)
}

/// Make RX descriptors available after the firmware signals RFH setup.
pub(super) fn publish_rx(regs: &mut impl Registers, producer: u16) -> Result<(), Error> {
    if producer >= 512 || producer & 7 != 0 {
        return Err(Error::ReceiveIndex);
    }
    fence(Ordering::SeqCst);
    regs.write32(RFH_Q0_WR_INDEX, u32::from(producer));
    read(regs, CSR_HW_REV)?;
    Ok(())
}

/// Always attempt interrupt masking, DMA stop and reset, even after a failure.
///
/// Successful return is device-side proof only. The caller must also clear
/// PCI Bus Master Enable, read it back and wait for Transactions Pending
/// to clear before freeing any published DMA allocation.
pub(super) fn stop(regs: &mut impl Registers) -> Result<(), Error> {
    let masked = mask_irqs(regs);
    let rx = stop_rx(regs);
    let master = stop_master(regs);
    let reset_result = reset(regs);
    let power = modify(regs, CSR_GP_CNTRL, 0, INIT_DONE | MAC_ACCESS);
    let final_mask = mask_irqs(regs);
    masked
        .and(rx)
        .and(master)
        .and(reset_result)
        .and(power)
        .and(final_mask)
}

fn stop_rx(regs: &mut impl Registers) -> Result<(), Error> {
    if read(regs, CSR_GP_CNTRL)? & INIT_DONE == 0 {
        return Ok(());
    }
    with_mac(regs, |regs| {
        write_prph(regs, RFH_DMA_CONFIG, 0);
        wait_for(regs, 10, 1_000, Error::ReceiveIdleTimeout, |regs| {
            Ok(valid(read_prph(regs, RFH_GEN_STATUS))? & RX_DMA_IDLE != 0)
        })
    })
}

fn stop_master(regs: &mut impl Registers) -> Result<(), Error> {
    modify(regs, CSR_RESET, STOP_MASTER, 0)?;
    wait_for(regs, 10, 10, Error::MasterTimeout, |regs| {
        Ok(read(regs, CSR_RESET)? & MASTER_DISABLED != 0)
    })
}

fn configure_nic(regs: &mut impl Registers, config: Config) -> Result<(), Error> {
    let rev = (config.hw_revision & 3) << 2;
    let phy_type = (config.phy_config & 3) << 10;
    let phy_step = ((config.phy_config >> 2) & 3) << 14;
    let phy_dash = ((config.phy_config >> 4) & 3) << 12;
    modify(
        regs,
        CSR_HW_IF_CONFIG,
        rev | phy_type | phy_step | phy_dash,
        FIRMWARE_CONFIG_FIELDS,
    )?;
    regs.write8(CSR_INT_COALESCING, 0x40);
    regs.write8(CSR_INT_PERIODIC, 0);
    modify(regs, CSR_MAC_SHADOW, SHADOW_ENABLE, 0)?;
    regs.write32(CSR_UCODE_DRV_GP1_CLR, DRIVER_RFKILL | DRIVER_CMD_BLOCKED);
    Ok(())
}

fn enable_apm(regs: &mut impl Registers, config: Config) -> Result<(), Error> {
    modify(regs, CSR_GIO_CHICKEN, DONT_WAIT_FOR_L0S, 0)?;
    modify(regs, CSR_DBG_HPET_MEM, MAX_FH_WAIT, 0)?;
    modify(regs, CSR_HW_IF_CONFIG, HAP_WAKE, 0)?;
    modify(regs, CSR_GIO, L0S_DISABLED, 0)?;
    // AX200 needs the BISR timing from iwl_ax200_trans_cfg and
    // iwl_finish_nic_init: allow the TOP FSM to leave reset before INIT_DONE,
    // then let the BISR shift complete before accessing MAC registers.
    if !config.integrated {
        delay(regs, 2_000)?;
    }
    initialize_clock(regs)?;
    if !config.integrated {
        delay(regs, 200)?;
    }
    Ok(())
}

fn initialize_clock(regs: &mut impl Registers) -> Result<(), Error> {
    modify(regs, CSR_GP_CNTRL, INIT_DONE, 0)?;
    wait_for(regs, 10, 2_500, Error::ClockTimeout, |regs| {
        Ok(read(regs, CSR_GP_CNTRL)? & MAC_CLOCK_READY != 0)
    })
}

fn force_power_gating(regs: &mut impl Registers) -> Result<(), Error> {
    with_mac(regs, |regs| {
        let original = valid(read_prph(regs, HPM_POWER_GATING))?;
        write_prph(regs, HPM_POWER_GATING, original | FORCE_ACTIVE);
        let configured = (|| {
            delay(regs, 20)?;
            write_prph(
                regs,
                HPM_POWER_GATING,
                original | FORCE_ACTIVE | POWER_SLEEP_GATING,
            );
            delay(regs, 20)
        })();
        let current = valid(read_prph(regs, HPM_POWER_GATING));
        // Clear FORCE_ACTIVE on the timeout path as well.
        write_prph(
            regs,
            HPM_POWER_GATING,
            current.as_ref().copied().unwrap_or(original) & !FORCE_ACTIVE,
        );
        configured.and(current.map(|_| ()))
    })
}

fn claim(regs: &mut impl Registers) -> Result<(), Error> {
    if !claim_ready(regs)? {
        let link_power = read(regs, CSR_DBG_LINK_POWER)?;
        regs.write32(CSR_DBG_LINK_POWER, link_power | LINK_POWER_DISABLED);
        let ownership = (|| {
            delay(regs, 1000)?;
            modify(regs, CSR_HW_IF_CONFIG, WAKE_ME, 0)?;
            wait_for(regs, 200, 750, Error::OwnershipTimeout, claim_ready)
        })();
        let power = modify(
            regs,
            CSR_DBG_LINK_POWER,
            link_power & LINK_POWER_DISABLED,
            LINK_POWER_DISABLED,
        );
        ownership.and(power)?;
    }
    modify(regs, CSR_MBOX_SET, OS_ALIVE, 0)
}

fn claim_ready(regs: &mut impl Registers) -> Result<bool, Error> {
    modify(regs, CSR_HW_IF_CONFIG, NIC_READY, 0)?;
    for attempt in 0..=5 {
        if read(regs, CSR_HW_IF_CONFIG)? & NIC_READY != 0 {
            return Ok(true);
        }
        if attempt < 5 {
            delay(regs, 10)?;
        }
    }
    Ok(false)
}

fn clear_persistence(regs: &mut impl Registers) -> Result<(), Error> {
    // The HPM registers can be read before MAC access to check persistence.
    // An inaccessible HPM read at this stage means there is no usable HPM state.
    let state = match valid(read_prph(regs, HPM_DEBUG)) {
        Ok(value) => value,
        Err(_) => return Ok(()),
    };
    if state & HPM_PERSISTENCE == 0 {
        return Ok(());
    }
    if valid(read_prph(regs, PREG_WPROT_22000))? & WFPM_ACCESS_PROTECTED != 0 {
        return Err(Error::PersistenceProtected);
    }
    write_prph(regs, HPM_DEBUG, state & !HPM_PERSISTENCE);
    if valid(read_prph(regs, HPM_DEBUG))? & HPM_PERSISTENCE != 0 {
        return Err(Error::PersistenceSet);
    }
    Ok(())
}

fn reset(regs: &mut impl Registers) -> Result<(), Error> {
    modify(regs, CSR_RESET, SW_RESET, 0)?;
    delay(regs, 5000)?;
    wait_for(regs, 10, 100, Error::ResetTimeout, |regs| {
        Ok(read(regs, CSR_RESET)? & SW_RESET == 0)
    })
}

fn check_revision(regs: &mut impl Registers, config: Config) -> Result<(), Error> {
    if config.hw_revision & 0xfff0 == 0 || read(regs, CSR_HW_REV)? != config.hw_revision {
        return Err(Error::RevisionChanged);
    }
    Ok(())
}

fn require_radio(regs: &mut impl Registers) -> Result<(), Error> {
    if read(regs, CSR_GP_CNTRL)? & RADIO_ENABLED == 0 {
        return Err(Error::RfKill);
    }
    Ok(())
}

fn mask_irqs(regs: &mut impl Registers) -> Result<(), Error> {
    regs.write32(CSR_INT_MASK, 0);
    regs.write32(CSR_MSIX_FH_MASK, u32::MAX);
    regs.write32(CSR_MSIX_HW_MASK, u32::MAX);
    let table = modify(regs, CSR_DRAM_INT_TBL, 0, ICT_ENABLE);
    clear_causes(regs);
    table?;
    if read(regs, CSR_INT_MASK)? != 0 {
        return Err(Error::InterruptMask);
    }
    Ok(())
}

fn clear_causes(regs: &mut impl Registers) {
    regs.write32(CSR_INT, u32::MAX);
    regs.write32(CSR_FH_INT_STATUS, u32::MAX);
}

pub(super) fn with_mac<R: Registers, T>(
    regs: &mut R,
    operation: impl FnOnce(&mut R) -> Result<T, Error>,
) -> Result<T, Error> {
    modify(regs, CSR_GP_CNTRL, MAC_ACCESS, 0)?;
    let operation_result = (|| {
        delay(regs, 2)?;
        wait_for(regs, 10, 15_000, Error::MacAccessTimeout, |regs| {
            Ok(read(regs, CSR_GP_CNTRL)? & (MAC_CLOCK_READY | MAC_SLEEP) == MAC_CLOCK_READY)
        })?;
        let result = operation(regs)?;
        read(regs, CSR_HW_REV)?;
        Ok(result)
    })();
    let released = modify(regs, CSR_GP_CNTRL, 0, MAC_ACCESS);
    match operation_result {
        Ok(result) => released.map(|()| result),
        Err(error) => Err(error),
    }
}

fn read_prph(regs: &mut impl Registers, address: u32) -> u32 {
    regs.write32(HBUS_PRPH_RADDR, (address & 0x000f_ffff) | (3 << 24));
    fence(Ordering::SeqCst);
    regs.read32(HBUS_PRPH_RDATA)
}

fn write_prph(regs: &mut impl Registers, address: u32, value: u32) {
    regs.write32(HBUS_PRPH_WADDR, (address & 0x000f_ffff) | (3 << 24));
    fence(Ordering::SeqCst);
    regs.write32(HBUS_PRPH_WDATA, value);
}

fn wait_for<R: Registers>(
    regs: &mut R,
    interval_us: u32,
    intervals: usize,
    timeout: Error,
    mut condition: impl FnMut(&mut R) -> Result<bool, Error>,
) -> Result<(), Error> {
    for index in 0..=intervals {
        if condition(regs)? {
            return Ok(());
        }
        if index < intervals {
            delay(regs, interval_us)?;
        }
    }
    Err(timeout)
}

fn delay(regs: &mut impl Registers, microseconds: u32) -> Result<(), Error> {
    if regs.delay_us(microseconds) {
        Ok(())
    } else {
        Err(Error::DelayUnavailable)
    }
}

fn read(regs: &mut impl Registers, register: usize) -> Result<u32, Error> {
    valid(regs.read32(register))
}

fn valid(value: u32) -> Result<u32, Error> {
    if value == u32::MAX || value & 0xffff_fff0 == 0xa5a5_a5a0 {
        Err(Error::MmioUnavailable)
    } else {
        Ok(value)
    }
}

fn modify(regs: &mut impl Registers, register: usize, set: u32, clear: u32) -> Result<(), Error> {
    let old = read(regs, register)?;
    regs.write32(register, (old & !clear) | set);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[derive(Debug, PartialEq)]
    enum Write {
        Csr(usize, u32),
        Prph(u32, u32),
    }

    struct Card {
        csrs: BTreeMap<usize, u32>,
        prph: BTreeMap<u32, u32>,
        writes: Vec<Write>,
        delays: Vec<(usize, u32)>,
        read_addr: u32,
        write_addr: u32,
        reset_pending: bool,
        master_stuck: bool,
        clock_stuck: bool,
        ready_stuck: bool,
        irq_mask_stuck: bool,
        delay_available: bool,
    }

    const CONFIG: Config = Config {
        integrated: false,
        hw_revision: 0x340,
        phy_config: 0x330018,
    };

    impl Card {
        fn new() -> Self {
            Self {
                csrs: [
                    (CSR_HW_REV, CONFIG.hw_revision),
                    (CSR_GP_CNTRL, RADIO_ENABLED),
                ]
                .into(),
                prph: [(RFH_GEN_STATUS & 0xfffff, RX_DMA_IDLE)].into(),
                writes: Vec::new(),
                delays: Vec::new(),
                read_addr: 0,
                write_addr: 0,
                reset_pending: false,
                master_stuck: false,
                clock_stuck: false,
                ready_stuck: false,
                irq_mask_stuck: false,
                delay_available: true,
            }
        }

        fn csr(&self, offset: usize) -> u32 {
            *self.csrs.get(&offset).unwrap_or(&0)
        }

        fn write_position(&self, event: Write) -> usize {
            self.writes
                .iter()
                .position(|write| *write == event)
                .unwrap()
        }
    }

    impl Registers for Card {
        fn begin_phase(&mut self, _microseconds: u32) {}

        fn phase_expired(&self) -> bool {
            false
        }

        fn read32(&mut self, offset: usize) -> u32 {
            assert!(offset % 4 == 0 && offset <= BAR_BYTES - 4);
            if offset == HBUS_PRPH_RDATA {
                return *self.prph.get(&self.read_addr).unwrap_or(&0);
            }
            self.csr(offset)
        }

        fn write32(&mut self, offset: usize, mut value: u32) {
            assert!(offset % 4 == 0 && offset <= BAR_BYTES - 4);
            self.writes.push(Write::Csr(offset, value));
            match offset {
                CSR_HW_IF_CONFIG if self.ready_stuck => value &= !NIC_READY,
                CSR_GP_CNTRL => {
                    value &= !MAC_CLOCK_READY;
                    if value & INIT_DONE != 0 && !self.clock_stuck {
                        value |= MAC_CLOCK_READY;
                    }
                }
                CSR_RESET => {
                    if value & SW_RESET != 0 {
                        self.reset_pending = true;
                    } else if value & STOP_MASTER != 0 && !self.master_stuck {
                        value |= MASTER_DISABLED;
                    }
                }
                CSR_INT | CSR_FH_INT_STATUS => value = self.csr(offset) & !value,
                CSR_INT_MASK if self.irq_mask_stuck => return,
                HBUS_PRPH_RADDR => {
                    assert_eq!(value >> 24, 3);
                    self.read_addr = value & 0xfffff;
                }
                HBUS_PRPH_WADDR => {
                    assert_eq!(value >> 24, 3);
                    self.write_addr = value & 0xfffff;
                }
                HBUS_PRPH_WDATA => {
                    self.writes
                        .push(Write::Prph(0xa00000 | self.write_addr, value));
                    self.prph.insert(self.write_addr, value);
                }
                _ => {}
            }
            self.csrs.insert(offset, value);
        }

        fn write8(&mut self, offset: usize, value: u8) {
            assert!(offset < BAR_BYTES);
            self.csrs.insert(offset, u32::from(value));
        }

        fn delay_us(&mut self, microseconds: u32) -> bool {
            self.delays.push((self.writes.len(), microseconds));
            if !self.delay_available {
                return false;
            }
            if self.reset_pending && microseconds >= 5_000 {
                let radio = self.csr(CSR_GP_CNTRL) & RADIO_ENABLED;
                self.csrs.insert(CSR_GP_CNTRL, radio);
                self.csrs.insert(CSR_HW_IF_CONFIG, 0);
                self.csrs.insert(CSR_RESET, 0);
                self.reset_pending = false;
            }
            true
        }
    }

    #[test]
    fn discrete_boot_writes_context_before_cpu_and_publishes_rx_after_alive() {
        let mut card = Card::new();
        assert_eq!(prepare(&mut card, CONFIG), Ok(()));
        assert_eq!(card.csr(CSR_INT_MASK), 0);
        assert_eq!(card.csr(CSR_INT_COALESCING), 0x40);
        assert_eq!(card.csr(CSR_HW_IF_CONFIG) & FIRMWARE_CONFIG_FIELDS, 0x9000);
        let init = card.write_position(Write::Csr(CSR_GP_CNTRL, RADIO_ENABLED | INIT_DONE));
        let interrupt_mode = card.write_position(Write::Prph(UREG_CHICK, LEGACY_MSI_MODE));
        assert!(card
            .delays
            .iter()
            .any(|&(before_write, us)| us == 2_000 && before_write <= init));
        assert!(card.delays.iter().any(|&(before_write, us)| us == 200
            && before_write > init
            && before_write <= interrupt_mode));
        assert_eq!(start(&mut card, CONFIG, 0x1234_5678_9000), Ok(()));
        let lower = card.write_position(Write::Csr(CSR_CONTEXT, 0x5678_9000));
        let upper = card.write_position(Write::Csr(CSR_CONTEXT + 4, 0x1234));
        let ltr = card.write_position(Write::Csr(CSR_LTR_LONG, 0x88fa_88fa));
        let run = card.write_position(Write::Prph(CPU_INIT_RUN, 1));
        assert!(lower < upper && upper < ltr && ltr < run);
        assert_eq!(poll_interrupts(&mut card), Ok(false));
        card.csrs.insert(CSR_INT, INT_ALIVE | INT_FH_RX);
        assert_eq!(poll_interrupts(&mut card), Ok(true));
        assert_eq!(poll_interrupts(&mut card), Ok(false));
        assert_eq!(publish_rx(&mut card, 7), Err(Error::ReceiveIndex));
        assert_eq!(publish_rx(&mut card, 512), Err(Error::ReceiveIndex));
        assert_eq!(publish_rx(&mut card, 8), Ok(()));
        assert_eq!(card.csr(RFH_Q0_WR_INDEX), 8);
    }

    #[test]
    fn integrated_boot_applies_power_gating_and_peripheral_ltr() {
        let mut card = Card::new();
        let config = Config {
            integrated: true,
            ..CONFIG
        };
        prepare(&mut card, config).unwrap();
        assert!(!card.delays.iter().any(|&(_, us)| matches!(us, 200 | 2_000)));
        let first = card.write_position(Write::Prph(HPM_POWER_GATING, FORCE_ACTIVE));
        let gating = card.write_position(Write::Prph(
            HPM_POWER_GATING,
            FORCE_ACTIVE | POWER_SLEEP_GATING,
        ));
        let release = card.write_position(Write::Prph(HPM_POWER_GATING, POWER_SLEEP_GATING));
        assert!(first < gating && gating < release);
        assert_eq!(
            card.writes
                .iter()
                .filter(|write| **write == Write::Csr(CSR_RESET, SW_RESET))
                .count(),
            2
        );
        start(&mut card, config, 0x1000).unwrap();
        let mac = card.write_position(Write::Prph(HPM_MAC_LTR, LTR_ENABLE_ALL));
        let umac = card.write_position(Write::Prph(HPM_UMAC_LTR, LTR_250_US));
        assert!(mac < umac && umac < card.write_position(Write::Prph(CPU_INIT_RUN, 1)));
    }

    #[test]
    fn validates_ownership_clock_rfkill_and_context_without_starting_cpu() {
        let mut unprepared = Card::new();
        assert_eq!(
            start(&mut unprepared, CONFIG, 0x1100),
            Err(Error::ContextAddress)
        );
        assert_eq!(
            start(&mut unprepared, CONFIG, 0x1000),
            Err(Error::NotPrepared)
        );
        assert!(unprepared.writes.is_empty());

        let mut ownership = Card::new();
        ownership.ready_stuck = true;
        ownership.csrs.insert(CSR_DBG_LINK_POWER, 0x234);
        assert_eq!(
            prepare(&mut ownership, CONFIG),
            Err(Error::OwnershipTimeout)
        );
        assert!(!ownership.writes.contains(&Write::Csr(CSR_RESET, SW_RESET)));
        assert_eq!(ownership.csr(CSR_DBG_LINK_POWER), 0x234);

        let mut clock = Card::new();
        clock.clock_stuck = true;
        assert_eq!(prepare(&mut clock, CONFIG), Err(Error::ClockTimeout));

        let mut rfkill = Card::new();
        rfkill.csrs.insert(CSR_GP_CNTRL, 0);
        assert_eq!(prepare(&mut rfkill, CONFIG), Err(Error::RfKill));
        assert!(!rfkill.writes.contains(&Write::Prph(CPU_INIT_RUN, 1)));
        assert_eq!(rfkill.csr(CSR_GP_CNTRL) & (INIT_DONE | MAC_ACCESS), 0);
    }

    #[test]
    fn prepare_does_not_reset_unidentified_or_write_protected_hardware() {
        let mut changed = Card::new();
        changed.csrs.insert(CSR_HW_REV, CONFIG.hw_revision + 1);
        assert_eq!(prepare(&mut changed, CONFIG), Err(Error::RevisionChanged));
        assert!(!changed
            .writes
            .iter()
            .any(|write| matches!(write, Write::Csr(CSR_RESET, _))));

        let mut firmware_owned = Card::new();
        firmware_owned
            .prph
            .insert(HPM_DEBUG & 0xfffff, HPM_PERSISTENCE);
        firmware_owned
            .prph
            .insert(PREG_WPROT_22000 & 0xfffff, WFPM_ACCESS_PROTECTED);
        assert_eq!(
            prepare(&mut firmware_owned, CONFIG),
            Err(Error::PersistenceProtected)
        );
        assert!(!firmware_owned
            .writes
            .iter()
            .any(|write| matches!(write, Write::Csr(CSR_RESET, _))));
    }

    #[test]
    fn record_of_alive_with_a_fatal_cause_is_not_a_boot_success() {
        let mut card = Card::new();
        card.csrs.insert(CSR_INT, INT_ALIVE | INT_SW_ERR);
        assert_eq!(
            poll_interrupts(&mut card),
            Err(Error::ControllerError(INT_ALIVE | INT_SW_ERR))
        );
        card.csrs.insert(CSR_FH_INT_STATUS, FH_ERR);
        assert_eq!(
            poll_interrupts(&mut card),
            Err(Error::FlowHandlerError(FH_ERR))
        );
        card.csrs.insert(CSR_INT, INT_ALIVE | INT_CT_KILL);
        assert_eq!(poll_interrupts(&mut card), Err(Error::ThermalKill));
        card.csrs.insert(CSR_INT, 0xa5a5_a5ae);
        assert_eq!(poll_interrupts(&mut card), Err(Error::MmioUnavailable));
    }

    #[test]
    fn stop_masks_rx_then_waits_for_master_before_reset_and_clears_init() {
        let mut card = Card::new();
        prepare(&mut card, CONFIG).unwrap();
        start(&mut card, CONFIG, 0x1000).unwrap();
        card.writes.clear();
        assert_eq!(stop(&mut card), Ok(()));
        assert_eq!(card.csr(CSR_INT_MASK), 0);
        assert_eq!(card.csr(CSR_GP_CNTRL) & (INIT_DONE | MAC_ACCESS), 0);
        let mask = card.write_position(Write::Csr(CSR_INT_MASK, 0));
        let rx = card.write_position(Write::Prph(RFH_DMA_CONFIG, 0));
        let master = card.write_position(Write::Csr(CSR_RESET, STOP_MASTER));
        let reset = card.write_position(Write::Csr(
            CSR_RESET,
            STOP_MASTER | MASTER_DISABLED | SW_RESET,
        ));
        assert!(mask < rx && rx < master && master < reset);
    }

    #[test]
    fn stop_failures_still_attempt_reset_and_final_mask() {
        let mut card = Card::new();
        prepare(&mut card, CONFIG).unwrap();
        start(&mut card, CONFIG, 0x1000).unwrap();
        card.writes.clear();
        card.master_stuck = true;
        assert_eq!(stop(&mut card), Err(Error::MasterTimeout));
        assert!(card
            .writes
            .contains(&Write::Csr(CSR_RESET, STOP_MASTER | SW_RESET)));
        assert_eq!(card.csr(CSR_INT_MASK), 0);

        let mut card = Card::new();
        prepare(&mut card, CONFIG).unwrap();
        start(&mut card, CONFIG, 0x1000).unwrap();
        card.writes.clear();
        card.irq_mask_stuck = true;
        assert_eq!(stop(&mut card), Err(Error::InterruptMask));
        assert!(card.writes.contains(&Write::Prph(RFH_DMA_CONFIG, 0)));
        assert!(card.writes.contains(&Write::Csr(
            CSR_RESET,
            STOP_MASTER | MASTER_DISABLED | SW_RESET
        )));
    }
}

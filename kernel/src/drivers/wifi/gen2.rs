//! Intel 22000-family firmware, NVM and passive scan diagnostics for API 77.

use super::{
    dma::DmaRegion,
    pci::{self, PciDevice},
    wifi::{self, firmware, Gen2Target},
};
use crate::{initrd, serial};
use core::{fmt, ptr::copy_nonoverlapping, slice::from_raw_parts_mut};

#[path = "gen2_alive.rs"]
mod alive;
#[path = "gen2_command.rs"]
mod command;
#[path = "gen2_context.rs"]
mod context;
#[path = "gen2_init.rs"]
mod firmware_init;
#[path = "gen2_mpdu.rs"]
mod mpdu;
#[path = "gen2_nvm.rs"]
mod nvm;
#[path = "gen2_pci.rs"]
mod pci_io;
#[path = "gen2_phy.rs"]
mod phy;
#[path = "gen2_pin.rs"]
mod image_pin;
#[path = "gen2_radio.rs"]
mod radio;
#[path = "gen2_registers.rs"]
mod registers;
#[path = "gen2_scan.rs"]
mod scan;
#[path = "gen2_scan_run.rs"]
mod scan_run;

use pci_io::PciTransport;
use registers::Registers;

const API: u32 = 77;
const PAGE_BYTES: usize = 4096;
const DMA_LIMIT: usize = 1 << 32;
const COMMAND_OFFSET: usize = PAGE_BYTES;
const COMMAND_PAYLOAD_OFFSET: usize = COMMAND_OFFSET + context::COMMAND_BYTES;
const RX_OFFSET: usize = COMMAND_PAYLOAD_OFFSET + command::PAYLOAD_BYTES;
const FIRMWARE_OFFSET: usize = RX_OFFSET + alive::DMA_BYTES;
const PHASE_US: u32 = 2_000_000;

extern "C" {
    fn hal_wifi_gen2_probe_enabled() -> i32;
    fn hal_wifi_gen2_scan_enabled() -> i32;
}

pub(super) fn probe_if_requested() {
    let scan_requested = unsafe { hal_wifi_gen2_scan_enabled() } != 0;
    if !scan_requested && unsafe { hal_wifi_gen2_probe_enabled() } == 0 {
        return;
    }
    let operation = if scan_requested {
        "passive scan"
    } else {
        "probe"
    };
    let Some(archive) = initrd::get_initrd() else {
        serial::write_record(|log| {
            let _ = write!(log, "[WIFI] Gen2 {operation}: boot archive unavailable\r\n");
        });
        return;
    };
    let mut candidates = false;
    let mut selected = None;
    pci::for_each_device(|device| {
        if selected.is_some() {
            return;
        }
        if let Some(target) = wifi::gen2_target(device) {
            candidates = true;
            if target.has_archive_candidate(archive) {
                selected = Some((device, target));
            }
        }
    });
    let Some((device, target)) = selected else {
        let reason = if candidates {
            "firmware absent from boot archive"
        } else {
            "no matching PCI adapter"
        };
        serial::write_record(|log| {
            let _ = write!(log, "[WIFI] Gen2 {operation}: {reason}\r\n");
        });
        return;
    };
    serial::write_record(|log| {
        let _ = write!(
            log,
            "[WIFI] Gen2 {operation} {:02x}:{:02x}.{}\r\n",
            device.bus, device.device, device.function
        );
    });
    if let Err(error) = probe_device(device, target, archive, scan_requested) {
        serial::write_record(|log| {
            let _ = write!(log, "[WIFI] Gen2 {operation} failed {error}\r\n");
        });
    }
}

enum Error {
    Pci(pci_io::Error),
    Identity,
    Archive(wifi::ArchiveError),
    Image(firmware::Error),
    FirmwarePin,
    ScanFirmware,
    NoMemory,
    Context(context::Error),
    CommandDma(command::Error),
    Receive(alive::Error),
    Prepare(registers::Error),
    Start(registers::Error),
    Poll(registers::Error),
    Initialize(firmware_init::Error),
    Scan(scan_run::Error),
    Master,
    Timeout,
    Stop,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pci(error) => write!(f, "pci={error:?}"),
            Self::Identity => f.write_str("identity=unresolved"),
            Self::Archive(error) => write!(f, "archive={error:?}"),
            Self::Image(error) => write!(f, "firmware={error:?}"),
            Self::FirmwarePin => f.write_str("firmware=wrong-official-api77-image"),
            Self::ScanFirmware => f.write_str("firmware=unsupported-scan-profile"),
            Self::NoMemory => f.write_str("dma=allocation-failed"),
            Self::Context(error) => write!(f, "context={error:?}"),
            Self::CommandDma(error) => write!(f, "command-dma={error:?}"),
            Self::Receive(error) => write!(f, "receive={error:?}"),
            Self::Prepare(error) => write!(f, "prepare={error:?}"),
            Self::Start(error) => write!(f, "start={error:?}"),
            Self::Poll(error) => write!(f, "poll={error:?}"),
            Self::Initialize(error) => write!(f, "initialize: {error}"),
            Self::Scan(error) => write!(f, "{error}"),
            Self::Master => f.write_str("pci=bus-master-disabled"),
            Self::Timeout => f.write_str("alive=timeout"),
            Self::Stop => f.write_str("dma=quarantined"),
        }
    }
}

struct BootMemory {
    region: DmaRegion,
    receive: alive::RxRing,
    commands: command::CommandQueue,
}

impl BootMemory {
    fn stage(sections: firmware::Gen2Sections<'_>, revision: u32) -> Result<Self, Error> {
        // Image size and the number of slots are bounded before this calculation.
        let bytes = FIRMWARE_OFFSET
            + sections
                .clone()
                .map(|section| section.data.len().next_multiple_of(PAGE_BYTES))
                .sum::<usize>();
        let region = DmaRegion::allocate_below(bytes, DMA_LIMIT).ok_or(Error::NoMemory)?;
        let virt = region.virtual_address() as *mut u8;
        let phys = region.physical() as u64;

        let mut cursor = FIRMWARE_OFFSET;
        let mut map = context::DramMap::new();
        for section in sections {
            map.push(section.image, phys + cursor as u64, section.data.len())
                .map_err(Error::Context)?;
            // The region is still CPU owned and the slot fits within it.
            unsafe {
                copy_nonoverlapping(section.data.as_ptr(), virt.add(cursor), section.data.len());
            }
            cursor += section.data.len().next_multiple_of(PAGE_BYTES);
        }
        let commands = unsafe {
            command::CommandQueue::prepare(
                virt.add(COMMAND_OFFSET),
                phys + COMMAND_OFFSET as u64,
                virt.add(COMMAND_PAYLOAD_OFFSET),
                phys + COMMAND_PAYLOAD_OFFSET as u64,
            )
        }
        .map_err(Error::CommandDma)?;
        let receive = unsafe {
            alive::RxRing::prepare(
                virt.add(RX_OFFSET),
                phys + RX_OFFSET as u64,
                alive::DMA_BYTES,
            )
        }
        .map_err(Error::Receive)?;
        let rings = receive.addresses();
        let queues = context::Queues {
            free_rbd: rings.free,
            used_rbd: rings.used,
            rbd_status: rings.status,
            command: phys + COMMAND_OFFSET as u64,
        };
        let context = unsafe { from_raw_parts_mut(virt, PAGE_BYTES) };
        context::write(context, revision, queues, &map).map_err(Error::Context)?;
        Ok(Self {
            region,
            receive,
            commands,
        })
    }
}

fn probe_device(
    device: PciDevice,
    target: Gen2Target,
    archive: &initrd::Initrd,
    scan_requested: bool,
) -> Result<(), Error> {
    let mut io = PciTransport::claim(device).map_err(Error::Pci)?;
    let (revision, path) = target
        .resolve(|offset| io.read32(offset))
        .ok_or(Error::Identity)?;
    let image = wifi::firmware_bytes(archive, path).map_err(Error::Archive)?;
    // Strict official image identity before firmware reset, context DMA or
    // any RF operation. The same API may have incompatible command layouts.
    let family = image_pin::verify_selected(path, image, crate::entropy::sha256)
        .ok_or(Error::FirmwarePin)?;
    let sections = firmware::gen2_sections(image, API).map_err(Error::Image)?;
    // Metadata only: do not infer an association/TX body or issue a command.
    serial::write_record(|log| {
        let _ = write!(log, "[WIFI] Gen2 pinned firmware family={family:?} api={API}\r\n");
        let _ = write!(log, "[WIFI] Gen2 station version witnesses:");
        for (name, witness) in sections.station_versions() {
            let _ = write!(log, " {name}={witness:?}");
        }
        let _ = write!(log, " phy-layout-only={:?} tx-layout-only={:?} mld-api={}\r\n",
            sections.phy_layout_witness(), sections.tx_layout_witness(), sections.mld_api_advertised());
    });
    if scan_requested && !sections.supports_passive_scan() {
        return Err(Error::ScanFirmware);
    }
    let nvm_v4 = sections.nvm_v4();
    let lar_supported = sections.lar_supported();
    let config = registers::Config {
        integrated: target.integrated(),
        hw_revision: revision,
        phy_config: sections.phy_config(),
    };
    let scan_device = scan_requested.then(|| (device.device_id, sections.clone()));

    io.begin_phase(PHASE_US);
    registers::prepare(&mut io, config).map_err(Error::Prepare)?;
    // Start using fresh DMA pages after resetting the previous device state.
    let mut memory = match BootMemory::stage(sections, revision) {
        Ok(memory) => memory,
        Err(error) => {
            io.begin_phase(PHASE_US);
            let _ = registers::stop(&mut io);
            return Err(error);
        }
    };
    // Once the context can be visible to the device, Drop alone may not free
    // the buffers. Every result from start goes through the same stop proof.
    memory.region.publish();
    let result = if io.bus_master(true) {
        io.begin_phase(PHASE_US);
        registers::start(&mut io, config, memory.region.physical() as u64)
            .map_err(Error::Start)
            .and_then(|_| initialize(&mut io, &mut memory, nvm_v4, lar_supported, scan_device))
    } else {
        Err(Error::Master)
    };

    io.begin_phase(PHASE_US);
    let stopped = registers::stop(&mut io);
    let master_off = io.bus_master(false);
    let pci_idle = io.wait_pcie_idle();
    if stopped.is_err() || !master_off || !pci_idle {
        serial::write_record(|log| {
            let _ = write!(log, "[WIFI] Gen2 stop controller={stopped:?} bus-master-off={master_off} pci-idle={pci_idle}\r\n");
            if let Err(error) = &result {
                let _ = write!(log, "[WIFI] Gen2 result {error}\r\n");
            }
        });
        return Err(Error::Stop);
    }
    // Stop attested RFH idle and reset. PCI mastering is off and Transactions
    // Pending is clear.
    unsafe { memory.region.retire_after_reset() };
    serial::write_record(|log| {
        let _ = write!(log, "[WIFI] Gen2 stop: DMA retired\r\n");
    });

    if let Some(report) = result? {
        report_scan(&report);
    }
    Ok(())
}

fn initialize(
    io: &mut PciTransport,
    memory: &mut BootMemory,
    nvm_v4: bool,
    lar_supported: bool,
    scan_device: Option<(u16, firmware::Gen2Sections<'_>)>,
) -> Result<Option<scan_run::Report>, Error> {
    let alive = await_alive(io, &mut memory.receive)?;
    serial::write_record(|log| {
        let _ = write!(
            log,
            "[WIFI] Gen2 ALIVE api={API} lmac={}.{} umac={}.{} flags={:04x}\r\n",
            alive.lmac_major, alive.lmac_minor, alive.umac_major, alive.umac_minor, alive.flags
        );
    });
    let mut session =
        firmware_init::Session::after_alive(io, &mut memory.receive, &mut memory.commands)
            .map_err(Error::Initialize)?;
    let (info, mac) = session
        .read_nvm(nvm_v4, lar_supported)
        .map_err(Error::Initialize)?;
    let [a, b, c, d, e, f] = mac;
    let otp = if info.empty_otp { "empty" } else { "present" };
    serial::write_record(|log| {
        let _ = write!(
            log,
            "[WIFI] Gen2 NVM version={:04x} board={} otp={otp} addrs={} mac={a:02x}:{b:02x}:{c:02x}:{d:02x}:{e:02x}:{f:02x} sku={:08x} tx={:x} rx={:x} lar={} channels={}\r\n",
            info.nvm_version, info.board_type, info.n_hw_addrs, info.mac_flags, info.tx_chains,
            info.rx_chains, info.lar_enabled, info.nvm_channels().count(),
        );
    });
    scan_device
        .map(|(device_id, sections)| {
            let report = scan_run::run(&mut session, &info, sections.phy_config(), device_id, mac)
                .map_err(Error::Scan)?;
            report_phy_serialization(&sections, &info, &report);
            Ok(report)
        })
        .transpose()
}

// Layout-only witness after a completed passive survey; never submit these
// bodies or infer RF/association permission from passive channel admission.
fn report_phy_serialization(
    sections: &firmware::Gen2Sections<'_>,
    info: &nvm::Info,
    report: &scan_run::Report,
) {
    let Some(&channel) = report.channels().first() else { return; };
    let plan = phy::SurveyPlan::new(
        sections, info, report.domain(), phy::ContextKey { id: 0, color: 0 },
        channel, phy::RxChains { idle: 1, active: 1 },
    );
    serial::write_record(|log| {
        match plan {
            Ok(plan) => {
                let (add,rlc) = plan.setup();
                let remove = plan.removal();
                let _ = write!(log, "[WIFI] Gen2 PHY/RLC serialization-only channel={channel} add={}:{}:v{} bytes={} remove-bytes={} rlc={}:{}:v{} bytes={} submitted=false\r\n",
                    phy::PHY_CONTEXT.group, phy::PHY_CONTEXT.opcode, phy::PHY_CONTEXT.version, add.len(),
                    remove.len(), phy::RLC_CONFIG.group, phy::RLC_CONFIG.opcode, phy::RLC_CONFIG.version, rlc.len());
            }
            Err(error) => { let _ = write!(log, "[WIFI] Gen2 PHY/RLC serialization-only unavailable reason={error:?} submitted=false\r\n"); }
        }
    });
}

fn report_scan(report: &scan_run::Report) {
    let [first, second] = report.country().map(char::from);
    serial::write_record(|log| {
        let _ = write!(
            log,
            "[WIFI] Gen2 passive scan complete domain={first}{second} channels={:?} bss={} truncated={}\r\n",
            report.channels(), report.sightings().count(), report.truncated,
        );
    });
    for sighting in report.sightings() {
        let [a, b, c, d, e, f] = sighting.bssid;
        serial::write_record(|log| {
            let _ = write!(
                log,
                "[WIFI] Gen2 BSS {a:02x}:{b:02x}:{c:02x}:{d:02x}:{e:02x}:{f:02x} channel={} ",
                sighting.channel,
            );
            match sighting.signal_dbm {
                Some(signal) => {
                    let _ = write!(log, "signal={signal}dBm\r\n");
                }
                None => {
                    let _ = write!(log, "signal=unknown\r\n");
                }
            }
        });
    }
}

fn await_alive(io: &mut PciTransport, rx: &mut alive::RxRing) -> Result<alive::Alive, Error> {
    io.begin_phase(PHASE_US);
    let mut posted = false;
    loop {
        let interrupt = registers::poll_interrupts(io).map_err(Error::Poll)?;
        if interrupt && !posted {
            // The RFH has configured queue zero, and the host has yet to
            // advance the free-ring producer.
            unsafe { rx.refresh_descriptors() }.map_err(Error::Receive)?;
            registers::publish_rx(io, alive::PUBLISH_INDEX).map_err(Error::Poll)?;
            posted = true;
        }
        if posted {
            if let Some(alive) = rx.poll().map_err(Error::Receive)? {
                return Ok(alive);
            }
        }
        if !io.delay_us(50) {
            return Err(Error::Timeout);
        }
    }
}

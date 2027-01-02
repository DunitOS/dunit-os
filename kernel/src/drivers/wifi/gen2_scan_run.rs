//! One bounded passive survey using the diagnostic Gen2 firmware session.

use super::{
    alive::Packet,
    firmware_init::{self, Session},
    mpdu::{self, Sighting},
    nvm, radio,
    registers::Registers,
    scan,
};
use core::fmt;

const SCAN_TIMEOUT_2GHZ_US: u32 = 5_000_000;
const SCAN_TIMEOUT_5GHZ_US: u32 = 15_000_000;
const SCAN_UID: u32 = 0; // One scan on a freshly started device.
const MAX_SIGHTINGS: usize = 32;

#[derive(Debug)]
pub(super) enum Error {
    Device(u16),
    Radio(radio::Error),
    Protocol(scan::Error),
    Session(firmware_init::Error),
    Timeout,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Device(device) => write!(f, "scan-device=unsupported:{device:04x}"),
            Self::Radio(error) => write!(f, "radio={error:?}"),
            Self::Protocol(error) => write!(f, "scan={error:?}"),
            Self::Session(error) => write!(f, "{error}"),
            Self::Timeout => f.write_str("scan-complete=timeout"),
        }
    }
}

pub(super) struct Report {
    domain: scan::Domain,
    points: [Option<Sighting>; MAX_SIGHTINGS],
    pub(super) truncated: bool,
}

impl Report {
    pub(super) fn country(&self) -> [u8; 2] {
        self.domain.alpha2
    }

    pub(super) fn domain(&self) -> &scan::Domain {
        &self.domain
    }

    pub(super) fn channels(&self) -> &[u8] {
        self.domain.channels()
    }

    pub(super) fn sightings(&self) -> impl Iterator<Item = &Sighting> {
        self.points.iter().flatten()
    }

    fn record(&mut self, sighting: Sighting) {
        if !self.channels().contains(&sighting.channel) {
            return;
        }
        for slot in &mut self.points {
            match slot {
                None => {
                    *slot = Some(sighting);
                    return;
                }
                Some(point)
                    if point.bssid == sighting.bssid && point.channel == sighting.channel =>
                {
                    point.signal_dbm = point.signal_dbm.max(sighting.signal_dbm);
                    return;
                }
                Some(_) => {}
            }
        }
        self.truncated = true;
    }
}

pub(super) fn run(
    session: &mut Session<'_, impl Registers>,
    info: &nvm::Info,
    phy_config: u32,
    device_id: u16,
    mac: [u8; 6],
) -> Result<Report, Error> {
    if !info.lar_enabled {
        return Err(Error::Protocol(scan::Error::LarDisabled));
    }
    let masks =
        radio::antenna_masks(phy_config, info.tx_chains, info.rx_chains).map_err(Error::Radio)?;
    let soc = radio::soc_body(device_id).ok_or(Error::Device(device_id))?;
    let antennas = radio::tx_antenna_body(masks.tx);
    for (id, body) in [
        (radio::TX_ANTENNA, antennas.as_slice()),
        (radio::BT_COEX, &radio::BT_COEX_BODY),
        (radio::SOC, &soc),
        (radio::THERMAL, &radio::THERMAL_BODY),
        (radio::DEVICE_POWER, &radio::DEVICE_POWER_BODY),
    ] {
        session.command(id, body).map_err(Error::Session)?;
    }

    let mcc = session
        .command(scan::MCC_UPDATE, &scan::MCC_GET_CURRENT)
        .map_err(Error::Session)?;
    let domain = scan::parse_domain(info, mcc).map_err(Error::Protocol)?;
    session
        .command(scan::SCAN_CONFIG, &scan::config_body(masks.tx, masks.rx))
        .map_err(Error::Session)?;
    session
        .command(radio::BEACON_FILTER, &radio::BEACON_FILTER_OFF)
        .map_err(Error::Session)?;

    // A full 51-channel passive survey exceeds the old 5s 2.4GHz
    // budget even before switching and adaptive dwell overhead.
    let timeout=if domain.has_5ghz(){SCAN_TIMEOUT_5GHZ_US}else{SCAN_TIMEOUT_2GHZ_US};
    let request = scan::request_body(SCAN_UID, &domain, mac);
    let mut progress = Progress {
        report: Report {
            domain,
            points: [None; MAX_SIGHTINGS],
            truncated: false,
        },
        completion: None,
    };
    session
        .exchange(scan::SCAN_REQUEST, &request, |packet, payload| {
            progress.observe(packet, payload);
        })
        .map_err(Error::Session)?;

    if progress.completion.is_none() {
        match session.await_notification(timeout, |packet, payload| {
            progress.observe(packet, payload)
        }) {
            Ok(true) => {}
            Ok(false) => {
                session.fence_unresolved_operation();
                return Err(Error::Timeout);
            }
            Err(error) => {
                session.fence_unresolved_operation();
                return Err(Error::Session(error));
            }
        }
    }
    match progress.completion {
        Some(Ok(())) => Ok(progress.report),
        Some(Err(error)) => {
            session.fence_unresolved_operation();
            Err(Error::Protocol(error))
        }
        None => {
            session.fence_unresolved_operation();
            Err(Error::Timeout)
        }
    }
}

struct Progress {
    report: Report,
    completion: Option<Result<(), scan::Error>>,
}

impl Progress {
    fn observe(&mut self, packet: Packet, payload: &[u8]) -> bool {
        if self.completion.is_some() {
            return true;
        }
        match (packet.group, packet.opcode) {
            scan::SCAN_COMPLETE => match scan::parse_completion(SCAN_UID, payload) {
                Ok(false) => {}
                Ok(true) => self.completion = Some(Ok(())),
                Err(error) => self.completion = Some(Err(error)),
            },
            mpdu::MPDU_NOTIFICATION => {
                if let Ok(Some(sighting)) = mpdu::decode_sighting(payload) {
                    self.report.record(sighting);
                }
            }
            _ => {}
        }
        self.completion.is_some()
    }
}

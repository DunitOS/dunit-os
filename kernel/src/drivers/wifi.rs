//! PCI inventory and boot-archive firmware checks for wireless adapters.

use crate::{drivers::pci, initrd, serial};

#[path = "wifi/firmware.rs"]
pub(super) mod firmware;
#[path = "wifi/intel_csr.rs"]
mod intel_csr;
#[path = "wifi/profiles.rs"]
mod profiles;
#[path = "wifi/mt7921_firmware.rs"]
pub(super) mod mt7921_firmware;
#[path = "wifi/rtw89_firmware.rs"]
mod rtw89_firmware;

const INTEL: u16 = 0x8086;
const AX200: u16 = 0x2723;
const CC_MAC_TYPE: u32 = 0x0340;
const MAC_TYPE_MASK: u32 = 0xfff0;

fn wireless_function(device: pci::PciDevice) -> bool {
    (device.class_code, device.subclass) == (0x02, 0x80) && device.header_type & 0x7f == 0
}

fn subsystem(device: pci::PciDevice) -> (u16, u16) {
    let word = pci::read_config(device.bus, device.device, device.function, 0x2c);
    (word as u16, (word >> 16) as u16)
}

pub(super) struct Gen2Target {
    profile: profiles::Profile,
    csr: profiles::CsrProfile,
}

pub(super) fn gen2_target(device: pci::PciDevice) -> Option<Gen2Target> {
    if !wireless_function(device) || device.vendor_id != INTEL {
        return None;
    }
    let (subvendor, subdevice) = subsystem(device);
    let profile = profiles::lookup(device.vendor_id, device.device_id, subvendor, subdevice)?;
    let csr = profile.csr?;
    if device.device_id == AX200
        || matches!(csr, profiles::CsrProfile::Qu | profiles::CsrProfile::QuZ)
    {
        return Some(Gen2Target { profile, csr });
    }
    None
}

impl Gen2Target {
    pub(super) fn integrated(&self) -> bool {
        self.csr.reads_rf_id()
    }

    pub(super) fn resolve(&self, read: impl FnMut(usize) -> u32) -> Option<(u32, &'static str)> {
        let identity = intel_csr::read_identity(read, self.integrated()).ok()?;
        let path = self.firmware(identity.hw_revision, identity.rf_id)?;
        Some((identity.hw_revision, path))
    }

    pub(super) fn has_archive_candidate(&self, archive: &initrd::Initrd) -> bool {
        self.profile
            .firmware
            .iter()
            .any(|spec| archive.entries().iter().any(|file| file.name == spec.path))
    }

    pub(super) fn firmware(&self, hw_revision: u32, rf_id: Option<u32>) -> Option<&'static str> {
        if self.integrated() {
            return self
                .csr
                .match_firmware(hw_revision, rf_id)
                .ok()?
                .filter(|spec| spec.api == 77)
                .map(|spec| spec.path);
        }
        (hw_revision & MAC_TYPE_MASK == CC_MAC_TYPE)
            .then(|| self.profile.firmware.first())
            .flatten()
            .filter(|spec| spec.api == 77)
            .map(|spec| spec.path)
    }
}

pub(super) fn gen2_in_d0(device: pci::PciDevice) -> bool {
    intel_csr::require_d0(device).is_ok()
}

#[derive(Debug)]
pub(super) enum ArchiveError {
    Missing,
    Duplicate,
}

pub(super) fn firmware_bytes(
    archive: &initrd::Initrd,
    path: &str,
) -> Result<&'static [u8], ArchiveError> {
    let mut matching = archive.entries().iter().filter(|file| file.name == path);
    let first = matching.next().ok_or(ArchiveError::Missing)?;
    if matching.next().is_some() {
        return Err(ArchiveError::Duplicate);
    }
    Ok(first.data)
}

pub(super) fn init() {
    let archive = initrd::get_initrd();
    pci::for_each_device(|device| {
        if !wireless_function(device) {
            return;
        }

        let read_config =
            |offset| pci::read_config(device.bus, device.device, device.function, offset);
        let class_revision = read_config(0x08);
        if class_revision == u32::MAX {
            return;
        }
        let revision = class_revision as u8;
        let (subvendor, subdevice) = subsystem(device);
        let profile = profiles::lookup(device.vendor_id, device.device_id, subvendor, subdevice);

        serial::write_record(|log| {
            let _ = write!(
                log,
                "[WIFI] PCI {:02x}:{:02x}.{} {:04x}:{:04x} subsystem={:04x}:{:04x} revision={:02x} profile={} transport=unavailable\r\n",
                device.bus,
                device.device,
                device.function,
                device.vendor_id,
                device.device_id,
                subvendor,
                subdevice,
                revision,
                profile.as_ref().map_or("unknown", |profile| profile.name),
            );
        });

        if device.vendor_id == 0x10ec && matches!(device.device_id, 0xb852 | 0xb85b) {
            report_rtl8852be_firmware(archive);
            return;
        }

        if mt7921_firmware::matches_pci(device.vendor_id, device.device_id) {
            report_mt7921_firmware(archive);
            return;
        }

        if let Some(profile) = profile {
            if let Some(spec) = observe_intel(device, &profile) {
                report_firmware(archive, spec, "matched");
                return;
            }
            for spec in profile.firmware {
                report_firmware(archive, spec, "candidate");
            }
        }
    });
}

fn observe_intel(
    device: pci::PciDevice,
    profile: &profiles::Profile,
) -> Option<&'static profiles::FirmwareSpec> {
    let csr_profile = profile.csr?;
    let identity = match intel_csr::probe(device, csr_profile.reads_rf_id()) {
        Ok(identity) => identity,
        Err(error) => {
            serial::write_record(|log| {
                let _ = write!(log, "[WIFI] Intel CSR unavailable reason={error:?}\r\n");
            });
            return None;
        }
    };
    serial::write_record(|log| {
        let _ = write!(log, "[WIFI] Intel CSR hw-rev={:08x}", identity.hw_revision);
        if let Some(rf_id) = identity.rf_id {
            let _ = write!(log, " hw-rf-id={rf_id:08x}");
        } else if csr_profile.reads_rf_id() {
            let _ = write!(log, " hw-rf-id=unavailable");
        }
        let _ = write!(log, "\r\n");
    });
    match csr_profile.match_firmware(identity.hw_revision, identity.rf_id) {
        Ok(matched) => matched,
        Err(error) => {
            serial::write_record(|log| {
                let _ = write!(log, "[WIFI] firmware match unresolved reason={error:?}\r\n");
            });
            None
        }
    }
}

fn report_firmware(
    archive: Option<&initrd::Initrd>,
    spec: &profiles::FirmwareSpec,
    selection: &str,
) {
    serial::write_record(|log| {
        let _ = write!(log, "[WIFI] firmware {selection}={} ", spec.path);
        match archive
            .ok_or(ArchiveError::Missing)
            .and_then(|archive| firmware_bytes(archive, spec.path))
        {
            Ok(bytes) => match firmware::inspect(bytes, spec.api, spec.layout) {
                Ok(info) => {
                    let _ = write!(
                        log,
                        "layout=valid api={} build={:08x} runtime-sections={} init-sections={} paging-bytes={}\r\n",
                        info.api, info.build, info.runtime_sections, info.init_sections, info.paging_bytes
                    );
                }
                Err(error) => {
                    let _ = write!(log, "layout=invalid reason={error:?}\r\n");
                }
            },
            Err(ArchiveError::Missing) => {
                let _ = write!(log, "layout=missing\r\n");
            }
            Err(ArchiveError::Duplicate) => {
                let _ = write!(log, "layout=duplicate\r\n");
            }
        }
    });
}

fn report_mt7921_firmware(archive: Option<&initrd::Initrd>) {
    use mt7921_firmware::{inspect_patch, inspect_wm, transfer::Plan, PATCH_PATH, WM_PATH};
    let read = |path| archive.ok_or(ArchiveError::Missing)
        .and_then(|archive| firmware_bytes(archive, path));
    serial::write_record(|log| {
        let _ = write!(log, "[WIFI] MT7921 ROM patch {PATCH_PATH} ");
        match read(PATCH_PATH) {
            Ok(bytes) => match inspect_patch(bytes).and_then(|info|Plan::patch(bytes).map(|p|(info,p))) {
                Ok((info,plan)) => {
                    let (chunks,patch_init,encrypted)=plan.summary();
                    let _ = write!(log, "container=bounded regions={} download-bytes={} hw-sw-ver={:08x} scatter-plan-chunks={chunks} patch-init={patch_init} encrypted-regions={encrypted} submitted=false\r\n",
                    info.regions,info.download_bytes,info.hw_sw_version); }
                Err(error) => { let _ = write!(log, "container=invalid reason={error:?}\r\n"); }
            },
            Err(ArchiveError::Missing) => { let _ = write!(log, "container=missing\r\n"); }
            Err(ArchiveError::Duplicate) => { let _ = write!(log, "container=duplicate\r\n"); }
        }
        let _ = write!(log, "[WIFI] MT7921 WM {WM_PATH} ");
        match read(WM_PATH) {
            Ok(bytes) => match inspect_wm(bytes).and_then(|info|Plan::wm(bytes).map(|p|(info,p))) {
                Ok((info,plan)) => {
                    let (chunks,patch_init,encrypted)=plan.summary();
                    let _ = write!(log, "container=bounded regions={} downloadable={} download-bytes={} unparsed-tail-bytes={} chip={:02x} format={} scatter-plan-chunks={chunks} patch-init={patch_init} encrypted-regions={encrypted} wm-override={:?} submitted=false\r\n",
                        info.regions,info.downloadable,info.download_bytes,info.unparsed_tail_bytes,info.chip_id,info.format_version,plan.wm_override); }
                Err(error) => { let _ = write!(log, "container=invalid reason={error:?}\r\n"); }
            },
            Err(ArchiveError::Missing) => { let _ = write!(log, "container=missing\r\n"); }
            Err(ArchiveError::Duplicate) => { let _ = write!(log, "container=duplicate\r\n"); }
        }
    });
}


fn report_rtl8852be_firmware(archive: Option<&initrd::Initrd>) {
    use rtw89_firmware::{Catalogue, NORMAL, NORMAL_CE};
    const PATH: &str = "/system/firmware/realtek/rtw89/rtw8852b_fw-1.bin";
    serial::write_record(|log| {
        let _ = write!(log, "[WIFI] RTL8852BE MFW {PATH} ");
        match archive.ok_or(ArchiveError::Missing).and_then(|a| firmware_bytes(a, PATH)) {
            Ok(bytes) => match Catalogue::parse(bytes) {
                Ok(catalogue) => {
                    let [a,b,c,d] = catalogue.version();
                    let mut normal = 0;
                    let mut normal_ce = 0;
                    for i in 0..catalogue.count() {
                        if let Some(entry) = catalogue.entry(i) {
                            if entry.mp == 0 {
                                match entry.kind {
                                    NORMAL => normal += 1,
                                    NORMAL_CE => normal_ce += 1,
                                    _ => {}
                                }
                            }
                        }
                    }
                    // Consider all possible four-bit cut observations solely
                    // as a catalogue statistic. PCI revision is NOT silicon cut.
                    let choices = (0..=0x0f).filter(|&cut| catalogue.select_normal(Some(cut)).is_some()).count();
                    let _ = write!(log, "catalogue=bounded version={a}.{b}.{c}.{d} suits={} CE={normal_ce} normal={normal} possible-cuts={choices} selection=unresolved\r\n",
                        catalogue.count());
                }
                Err(error) => { let _ = write!(log, "catalogue=invalid reason={error:?}\r\n"); }
            },
            Err(ArchiveError::Missing) => { let _ = write!(log, "catalogue=missing\r\n"); }
            Err(ArchiveError::Duplicate) => { let _ = write!(log, "catalogue=duplicate\r\n"); }
        }
    });
}

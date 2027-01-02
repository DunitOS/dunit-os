//! PCI inventory and boot-archive firmware checks for wireless adapters.

use crate::{drivers::pci, initrd, serial};

#[path = "wifi/firmware.rs"]
pub(super) mod firmware;
#[path = "wifi/intel_csr.rs"]
mod intel_csr;
#[path = "wifi/profiles.rs"]
mod profiles;
#[path = "wifi/qualcomm_firmware.rs"]
mod qualcomm_firmware;
#[path = "wifi/mt7921_firmware.rs"]
pub(super) mod mt7921_firmware;
#[path = "wifi/rtw89_firmware.rs"]
mod rtw89_firmware;
#[path = "wifi/rtw89_resource.rs"]
mod rtw89_resource;

pub(super) fn report_family(vendor:u16,device:u16,subvendor:u16,subdevice:u16)->&'static str{
    profiles::lookup(vendor,device,subvendor,subdevice).map_or("unknown",|p|p.name)
}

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
            report_rtl8852be_resource(device);
            report_rtl8852be_firmware(archive);
            return;
        }

        if let Some(chip)=mt7921_firmware::Chip::from_pci(device.vendor_id,device.device_id) {
            report_mt7921_firmware(archive,chip);
            return;
        }

        if let Some(candidate) = qualcomm_firmware::lookup(device.vendor_id, device.device_id) {
            report_qualcomm_firmware(archive, candidate);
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
                    if info.api == 89 {
                        match info.iml_bytes {
                            Some(bytes) => { let _ = write!(log, "[WIFI] Intel Gen3 IML candidate bytes={bytes} transport=unavailable\r\n"); }
                            None => { let _ = write!(log, "[WIFI] Intel Gen3 IML missing transport=unavailable\r\n"); }
                        }
                        if let Some((path,ty)) = spec.pnvm_companion() {
                            let _ = write!(log, "[WIFI] Intel Gen3 PNVM {path} ");
                            match archive.ok_or(ArchiveError::Missing).and_then(|a| firmware_bytes(a,path)) {
                                Ok(bytes) => match firmware::inspect_gf_pnvm(bytes,ty) {
                                    Ok(info) => { let _ = write!(log, "catalogue=bounded blocks={} sections={} bytes={} selection=unresolved transport=unavailable\r\n", info.blocks,info.sections,info.payload_bytes); }
                                    Err(error) => { let _ = write!(log, "catalogue=invalid reason={error:?} transport=unavailable\r\n"); }
                                },
                                Err(error) => { let _ = write!(log, "catalogue={error:?} transport=unavailable\r\n"); }
                            }
                        }
                    }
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

#[cfg(not(test))]
fn mt_firmware_pin(pin:mt7921_firmware::ImagePin,bytes:&[u8])->&'static str{
    if bytes.len()!=pin.bytes{"length-mismatch"}else if crate::entropy::sha256(bytes)==pin.sha256{"exact"}else{"unrecognized"}
}
#[cfg(test)]
fn mt_firmware_pin(pin:mt7921_firmware::ImagePin,bytes:&[u8])->&'static str{
    // Host inventory fixtures do not claim firmware digest verification;
    // the official pinned-file runner independently checks SHA256.
    let _=pin.sha256;if bytes.len()!=pin.bytes{"length-mismatch"}else{"not-tested"}
}

fn report_mt7921_firmware(archive: Option<&initrd::Initrd>,chip:mt7921_firmware::Chip) {
    use mt7921_firmware::{inspect_patch, inspect_wm, transfer::Plan};
    let pair=chip.pair();let patch_path=pair.patch.path;let wm_path=pair.wm.path;let name=chip.name();
    let read = |path| archive.ok_or(ArchiveError::Missing)
        .and_then(|archive| firmware_bytes(archive, path));
    serial::write_record(|log| {
        let _ = write!(log, "[WIFI] {name} ROM patch {patch_path} ");
        match read(patch_path) {
            Ok(bytes) => match inspect_patch(bytes).and_then(|info|Plan::patch(bytes).map(|p|(info,p))) {
                Ok((info,plan)) => {
                    let (chunks,patch_init,encrypted)=plan.summary();
                    let _ = write!(log, "container=bounded regions={} download-bytes={} hw-sw-ver={:08x} scatter-plan-chunks={chunks} patch-init={patch_init} encrypted-regions={encrypted} submitted=false pin={}\r\n",
                    info.regions,info.download_bytes,info.hw_sw_version,mt_firmware_pin(pair.patch,bytes)); }
                Err(error) => { let _ = write!(log, "container=invalid reason={error:?}\r\n"); }
            },
            Err(ArchiveError::Missing) => { let _ = write!(log, "container=missing\r\n"); }
            Err(ArchiveError::Duplicate) => { let _ = write!(log, "container=duplicate\r\n"); }
        }
        let _ = write!(log, "[WIFI] {name} WM {wm_path} ");
        match read(wm_path) {
            Ok(bytes) => match inspect_wm(bytes).and_then(|info|Plan::wm(bytes).map(|p|(info,p))) {
                Ok((info,plan)) => {
                    let (chunks,patch_init,encrypted)=plan.summary();
                    let _ = write!(log, "container=bounded regions={} downloadable={} download-bytes={} unparsed-tail-bytes={} chip={:02x} format={} scatter-plan-chunks={chunks} patch-init={patch_init} encrypted-regions={encrypted} wm-override={:?} submitted=false pin={}\r\n",
                        info.regions,info.downloadable,info.download_bytes,info.unparsed_tail_bytes,info.chip_id,info.format_version,plan.wm_override,mt_firmware_pin(pair.wm,bytes)); }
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

fn report_qualcomm_firmware(archive: Option<&initrd::Initrd>, candidate: qualcomm_firmware::Candidate) {
    use qualcomm_firmware::{inspect, Detail};
    serial::write_record(|log| {
        let _ = write!(log, "[WIFI] {} family={} BAR=0 stream-dma-bits={} coherent-dma-bits=32 stepping=unresolved board=unresolved selection=unresolved transport=unavailable mmio=false dma=false\r\n",
            candidate.label, candidate.family.name(), candidate.family.streaming_dma_bits());
    });
    for file in candidate.files {
        serial::write_record(|log| {
            let _ = write!(log, "[WIFI] Qualcomm candidate {} ", file.path);
            match archive.ok_or(ArchiveError::Missing).and_then(|a| firmware_bytes(a, file.path)) {
                Ok(bytes) => match inspect(bytes, file.format) {
                    Ok(Detail::Boards { objects, names, extra_objects, extra_names }) => {
                        let _ = write!(log, "container=bounded bytes={} boards={objects} names={names} extra-objects={extra_objects} extra-names={extra_names}\r\n", bytes.len());
                    }
                    Ok(Detail::Firmware { primary, secondary, extra }) => {
                        let _ = write!(log, "container=bounded bytes={} primary={primary} secondary={secondary} extra={extra}\r\n", bytes.len());
                    }
                    Ok(Detail::Opaque) => { let _ = write!(log, "container=opaque-present bytes={}\r\n", bytes.len()); }
                    Err(error) => { let _ = write!(log, "container=invalid reason={error:?}\r\n"); }
                },
                Err(ArchiveError::Missing) => { let _ = write!(log, "container=missing\r\n"); }
                Err(ArchiveError::Duplicate) => { let _ = write!(log, "container=duplicate\r\n"); }
            }
        });
    }
}

fn report_rtl8852be_resource(device: pci::PciDevice) {
    use rtw89_resource::{inspect, AssignedBar};
    let read = |offset| pci::read_config(device.bus, device.device, device.function, offset);
    let assigned = || match pci::read_assigned_memory_bar(device, 2)? {
        pci::PciBar::Memory32(base) => Some(AssignedBar { base: u64::from(base), wide: false }),
        pci::PciBar::Memory64(base) => Some(AssignedBar { base, wide: true }),
        _ => None,
    };
    let result = inspect(device.vendor_id, device.device_id, read, assigned);
    serial::write_record(|log| match result {
        Ok(info) => {
            let _ = write!(log,
                "[WIFI] RTL8852BE PCI {:04x}:{:04x} class={:04x} header={:02x} D0 BAR2={:x} wide={} extent=unknown owner=unresolved mapped=false transport=unavailable\r\n",
                info.vendor, info.device, info.class, info.header_type, info.bar2.base, info.bar2.wide);
        }
        Err(error) => {
            let _ = write!(log, "[WIFI] RTL8852BE resource preflight refused reason={error:?} mapped=false transport=unavailable\r\n");
        }
    });
}

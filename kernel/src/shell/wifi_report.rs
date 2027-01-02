//! One bounded, inventory-only formatter for the kernel and DSH terminals.
use super::{ShellSink, SinkWriter};
use crate::drivers::{pci, registry, wifi_report_family};
use core::fmt::Write;

pub(super) fn run(out: &mut dyn ShellSink) {
    let cached = pci::cached_snapshot();
    let mut registrations = [None; 32];
    let count = registry::snapshot(&mut registrations);
    render(out, cached.as_ref(), pci::read_wifi_report_identity,
        pci::read_wifi_report_resources, wifi_report_family,
        crate::acpi::wifi_dma_advertisement, &registrations[..count]);
}

fn yn(value: bool) -> &'static str { if value { "yes" } else { "no" } }
fn tri(value:Option<bool>)->&'static str{value.map_or("?",yn)}
fn pm(value:Option<u8>)->&'static str{match value{Some(0)=>"D0",Some(1)=>"D1",Some(2)=>"D2",Some(3)=>"D3hot",_=>"?"}}
fn advertised(value:bool)->&'static str{if value{"present"}else{"absent"}}

/// Callback only receives cached wireless functions. Keep the formatter and
/// acquisition policy separate so host tests cannot accidentally access PCI.
fn render(
    out: &mut dyn ShellSink,
    cached: Option<&pci::PciSnapshot>,
    mut identity: impl FnMut(pci::PciDevice) -> Option<pci::WirelessIdentity>,
    mut resource: impl FnMut(pci::PciDevice,pci::WirelessIdentity)->Option<pci::WirelessResources>,
    mut family:impl FnMut(pci::WirelessIdentity)->&'static str,
    mut acpi:impl FnMut()->Option<(bool,bool)>,
    registrations: &[Option<registry::DeviceRegistration>],
) {
    let mut w = SinkWriter { sink: out };
    let _ = writeln!(w, "wifi-report: inventory only (no Wi-Fi scan or association)");
    if let Some(snapshot) = cached {
        let stored = snapshot.stored_devices.min(snapshot.devices.len());
        let truncated = stored < snapshot.total_devices;
        let _ = writeln!(w, "PCI cache: total={} stored={} truncated={}", snapshot.total_devices, stored, yn(truncated));
        let (mut candidates, mut verified) = (0usize, 0usize);
        for dev in snapshot.devices[..stored].iter().flatten().copied() {
            if !pci::wifi_report::is_wireless_function(dev) { continue; }
            candidates += 1;
            if let Some(id) = identity(dev) {
                verified += 1;
                let _ = writeln!(w, "pci={:02x}:{:02x}.{:x} id={:04x}:{:04x} subsystem={:04x}:{:04x} revision={:02x}",
                    dev.bus, dev.device, dev.function, id.vendor, id.device, id.subvendor, id.subdevice, id.revision);
                let name=family(id);
                if let Some(r)=resource(dev,id){
                    let _=write!(w,"  family={} pm={} bme={} mem={} flr-advertised={} pending={} BAR{}=",name,pm(r.power),yn(r.command&4!=0),yn(r.command&2!=0),tri(r.flr),tri(r.pending),r.bar_index);
                    match r.bar_address{Some(base)=>{let _=write!(w,"{base:x}");},None=>{let _=write!(w,"?");}}
                    let _=write!(w," EA=");
                    match r.ea_extent{Some(size)=>{let _=writeln!(w,"{size:x}");},None=>{let _=writeln!(w,"?");}}
                }else{let _=writeln!(w,"  family={name} resources=unknown (changed/unavailable)");}
            } else {
                // Cached values are explicitly not a newly verified identity.
                let _ = writeln!(w, "pci={:02x}:{:02x}.{:x} cached_id={:04x}:{:04x} identity=unavailable-or-changed",
                    dev.bus, dev.device, dev.function, dev.vendor_id, dev.device_id);
            }
        }
        let _ = writeln!(w, "Wireless class 02:80 type 0: cached={} verified={} unavailable={}", candidates, verified, candidates - verified);
        if verified!=0 {
            let _=writeln!(w,"Resource fields: ? = unknown; BAR/EA hexadecimal assignment/extent only.");
            match acpi(){
                Some((dmar,ivrs))=>{let _=writeln!(w,"ACPI DMAR={} IVRS={} (advertisements only); runtime DMA domain=unknown",advertised(dmar),advertised(ivrs));}
                None=>{let _=writeln!(w,"ACPI DMAR=unknown IVRS=unknown; runtime DMA domain=unknown");}
            }
            let _=writeln!(w,"No PCI resource ownership, reset, radio or DMA authority established.");
        }
        if candidates == 0 {
            if truncated {
                let _ = writeln!(w, "No wireless function in the stored cache; incomplete inventory, hardware absence not established.");
            } else {
                let _ = writeln!(w, "No wireless function in the complete cached PCI inventory.");
            }
        }
        if truncated {
            let _ = writeln!(w, "PCI cache truncated; additional functions may be missing. No rescan performed.");
        }
    } else {
        let _ = writeln!(w, "PCI cache: unavailable (not rescanned)");
        let _ = writeln!(w, "Wireless functions: unknown (cache unavailable)");
    }

    let network = registrations.iter().flatten().filter(|entry| entry.class == registry::DeviceClass::Network);
    let count = network.clone().count();
    let _ = writeln!(w, "Registered network drivers (separate inventory, not association): count={count}");
    for entry in network {
        let _ = writeln!(w, "registered={} driver={}", entry.name, entry.driver);
    }
    if count == 0 { let _ = writeln!(w, "No registered network drivers."); }
}

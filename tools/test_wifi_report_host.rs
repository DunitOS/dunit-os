//! Host tests exercise the production fixed PCI identity reader and the exact
//! kernel/DSH report formatter. All device effects are replaced by strict reads.
use std::cell::RefCell;
extern crate alloc;

#[derive(Clone, Copy)]
pub struct PciDevice {
    pub bus: u8, pub device: u8, pub function: u8,
    pub vendor_id: u16, pub device_id: u16,
    pub class_code: u8, pub subclass: u8, pub prog_if: u8, pub header_type: u8,
}
#[derive(Clone, Copy)]
pub struct PciSnapshot {
    pub devices: [Option<PciDevice>; 64],
    pub total_devices: usize,
    pub stored_devices: usize,
}

#[path = "../kernel/src/drivers/pci/wifi_report.rs"]
pub(crate) mod wifi_report;
use wifi_report as pci_identity;
#[path = "../kernel/src/drivers/pci/pci_ea.rs"] mod pci_ea;
#[path = "../kernel/src/drivers/pci/wifi_resource.rs"] mod pci_resource;
#[path = "../kernel/src/shell/wifi_report.rs"] mod shell_wifi_report;
#[derive(Clone,Copy)] struct MemRegion {base:u64,length:u64,region_type:u32}
#[path = "../kernel/src/memory/acpi_region.rs"] mod acpi_region;

pub trait ShellSink { fn write_str(&mut self, s: &str); }
pub struct SinkWriter<'a> { pub sink: &'a mut dyn ShellSink }
impl std::fmt::Write for SinkWriter<'_> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result { self.sink.write_str(s); Ok(()) }
}
#[derive(Default)]
struct Output(String);
impl ShellSink for Output { fn write_str(&mut self, s: &str) { self.0.push_str(s); } }

mod drivers {
    pub(crate) fn wifi_report_family(_id:pci::WirelessIdentity)->&'static str {"Qualcomm Atheros QCA9377 candidate"}
    pub mod pci {
        pub(crate) use crate::{PciDevice, PciSnapshot};
        pub(crate) use crate::pci_identity as wifi_report;
        pub(crate) use wifi_report::WirelessIdentity;
        pub(crate) use crate::pci_resource::WirelessResources;
        pub(crate) fn read_wifi_report_resources(dev:PciDevice,id:WirelessIdentity)->Option<WirelessResources>{
            crate::STATE.with(|s|s.borrow_mut().resource_calls.push((dev.bus,dev.device,dev.function)));
            let cfg=crate::resource_config(dev,id,true);
            crate::pci_resource::observe(dev,id,Some(crate::pci_ea::AssignedMemory{base:0xe0000000,wide:false}),|off|cfg[usize::from(off/4)])
        }
        pub(crate) fn cached_snapshot() -> Option<PciSnapshot> { crate::STATE.with(|s| s.borrow().snapshot) }
        pub(crate) fn read_wifi_report_identity(dev: PciDevice) -> Option<WirelessIdentity> {
            crate::STATE.with(|s| {
                let mut s=s.borrow_mut();
                assert!(wifi_report::is_wireless_function(dev), "read attempted for non-wireless or non-type0 function");
                s.calls.push((dev.bus,dev.device,dev.function));
                if dev.device == 3 { return None; }
                Some(WirelessIdentity {vendor:dev.vendor_id,device:dev.device_id,subvendor:0x8086,subdevice:0x0064,revision:0x1a})
            })
        }
    }
    pub mod registry {
        #[derive(Clone, Copy, PartialEq, Eq)] pub enum DeviceClass { Network, Other }
        #[derive(Clone, Copy)] pub struct DeviceRegistration { pub name: &'static str, pub class:DeviceClass, pub driver:&'static str }
        pub fn snapshot(out:&mut [Option<DeviceRegistration>]) -> usize {
            crate::STATE.with(|s| {let s=s.borrow();let n=s.reg.len().min(out.len());out[..n].copy_from_slice(&s.reg[..n]);n})
        }
    }
}
use drivers::registry::{DeviceClass,DeviceRegistration};
struct Fixture { snapshot:Option<PciSnapshot>,reg:Vec<Option<DeviceRegistration>>,calls:Vec<(u8,u8,u8)>,resource_calls:Vec<(u8,u8,u8)>,acpi_calls:usize }
thread_local! { static STATE:RefCell<Fixture> = RefCell::new(Fixture{snapshot:None,reg:Vec::new(),calls:Vec::new(),resource_calls:Vec::new(),acpi_calls:0}); }
fn report(snapshot:Option<PciSnapshot>,reg:Vec<Option<DeviceRegistration>>)->(String,Vec<(u8,u8,u8)>) {
    STATE.with(|s|*s.borrow_mut()=Fixture{snapshot,reg,calls:Vec::new(),resource_calls:Vec::new(),acpi_calls:0});
    let mut out=Output::default();shell_wifi_report::run(&mut out);
    let calls=STATE.with(|s|{let s=s.borrow();assert_eq!(s.resource_calls,s.calls.iter().copied().filter(|(_,slot,_)|*slot!=3).collect::<Vec<_>>());assert_eq!(s.acpi_calls,usize::from(!s.resource_calls.is_empty()));s.calls.clone()});(out.0,calls)
}
fn dev(device:u8)->PciDevice {PciDevice {bus:2,device,function:0,vendor_id:0x8086,device_id:0x2723,class_code:2,subclass:0x80,prog_if:0,header_type:0}}
fn ethernet()->PciDevice {PciDevice {vendor_id:0x8086,device_id:0x100e,subclass:0,..dev(1)}}
fn snapshot(list:&[PciDevice],total:usize)->PciSnapshot {
    let mut devices=[None;64];for (dst,d) in devices.iter_mut().zip(list){*dst=Some(*d)}
    PciSnapshot{devices,total_devices:total,stored_devices:list.len()}
}
fn e1000()->Option<DeviceRegistration> {Some(DeviceRegistration{name:"net0",class:DeviceClass::Network,driver:"e1000"})}
mod acpi {
    pub(crate) fn wifi_dma_advertisement()->Option<(bool,bool)>{crate::STATE.with(|s|s.borrow_mut().acpi_calls+=1);None}
}
fn resource_config(d:PciDevice,id:pci_identity::WirelessIdentity,ea:bool)->[u32;64]{
    let mut c=[0;64];let put=|c:&mut[u32;64],o:u8,v|c[usize::from(o/4)]=v;
    put(&mut c,0,u32::from(d.vendor_id)|(u32::from(d.device_id)<<16));put(&mut c,4,0x0010_0402);put(&mut c,8,0x0280_0000|u32::from(d.prog_if)<<8|u32::from(id.revision));put(&mut c,12,u32::from(d.header_type)<<16);put(&mut c,0x2c,u32::from(id.subvendor)|(u32::from(id.subdevice)<<16));
    put(&mut c,0x34,0x40);put(&mut c,0x40,0x4801);put(&mut c,0x44,0);put(&mut c,0x48,0x0002_7c10);put(&mut c,0x4c,1<<28);put(&mut c,0x50,0);put(&mut c,0x7c,if ea{0x8805}else{5});
    if ea {put(&mut c,0x88,0x0001_0014);put(&mut c,0x8c,0x8000_0002|(u32::from(pci_resource::diagnostic_bar(id))<<4));put(&mut c,0x90,0xe0000000);put(&mut c,0x94,0x1ffc);}
    c
}
const OFFSETS:[u8;8]=[0x00,0x08,0x0c,0x2c,0x00,0x08,0x0c,0x2c];
const WORDS:[u32;8]=[0x2723_8086,0x0280_001a,0x0080_0000,0x0064_8086,0x2723_8086,0x0280_001a,0x0080_0000,0x0064_8086];
fn counted(d:PciDevice,words:[u32;8])->(Option<pci_identity::WirelessIdentity>,usize) {
    let mut n=0;let result=pci_identity::read_identity(d,|off|{assert_eq!(off,OFFSETS[n]);let v=words[n];n+=1;v});(result,n)
}
#[test]
fn identity_reads_only_fixed_dwords_under_caller_lock_contract() {
    let d=PciDevice{header_type:0x80,..dev(2)};let (id,n)=counted(d,WORDS);
    assert_eq!(n,8);assert_eq!(id,Some(pci_identity::WirelessIdentity{vendor:0x8086,device:0x2723,subvendor:0x8086,subdevice:0x0064,revision:0x1a}));
}
#[test]
fn refused_identity_never_reports_stale_values() {
    let d=PciDevice{header_type:0x80,..dev(2)};
    for i in 0..8 {let mut words=WORDS;words[i]=u32::MAX;let (id,n)=counted(d,words);assert!(id.is_none(),"failed read {i}");assert_eq!(n,i+1);}
    for (i,word) in [(0,0x2724_8086),(1,0x0200_001a),(2,0x0000_0000),(4,0x2724_8086),(5,0x0280_001b),(6,0x0000_0000),(7,0x0065_8086)] {
        let mut words=WORDS;words[i]=word;assert!(counted(d,words).0.is_none(),"changed read {i}");
    }
    for bad in [ethernet(),PciDevice{header_type:1,..d},PciDevice{device:32,..d},PciDevice{function:8,..d},PciDevice{vendor_id:0xffff,..d},PciDevice{device_id:0xffff,..d}] {assert_eq!(counted(bad,WORDS),(None,0));}
}
#[test]
fn exact_complete_nonwireless_report_with_registered_ethernet() {
    let bridge=PciDevice{header_type:1,..dev(2)};
    let (text,calls)=report(Some(snapshot(&[ethernet(),bridge],2)),vec![e1000(),Some(DeviceRegistration{name:"input",class:DeviceClass::Other,driver:"keyboard"})]);
    assert!(calls.is_empty());assert_eq!(text,concat!(
        "wifi-report: inventory only (no Wi-Fi scan or association)\n",
        "PCI cache: total=2 stored=2 truncated=no\n",
        "Wireless class 02:80 type 0: cached=0 verified=0 unavailable=0\n",
        "No wireless function in the complete cached PCI inventory.\n",
        "Registered network drivers (separate inventory, not association): count=1\n",
        "registered=net0 driver=e1000\n"));
}
#[test]
fn unavailable_and_truncated_do_not_claim_absence() {
    let (text,calls)=report(None,vec![]);assert!(calls.is_empty());assert!(text.contains("PCI cache: unavailable (not rescanned)\nWireless functions: unknown (cache unavailable)"));assert!(text.contains("count=0\nNo registered network drivers."));
    let mut s=snapshot(&[ethernet()],70);s.stored_devices=64;let (text,calls)=report(Some(s),vec![]);assert!(calls.is_empty());assert!(text.contains("PCI cache: total=70 stored=64 truncated=yes"));assert!(text.contains("hardware absence not established"));assert!(text.contains("No rescan performed."));assert!(!text.contains("complete cached PCI inventory"));
}
#[test]
fn verified_and_unavailable_rows_are_distinct_and_exact() {
    let (text,calls)=report(Some(snapshot(&[ethernet(),dev(2),dev(3)],3)),vec![e1000()]);assert_eq!(calls,vec![(2,2,0),(2,3,0)]);
    assert!(text.contains("pci=02:02.0 id=8086:2723 subsystem=8086:0064 revision=1a\n"));
    assert!(text.contains("pci=02:03.0 cached_id=8086:2723 identity=unavailable-or-changed\n"));
    assert!(text.contains("cached=2 verified=1 unavailable=1\n"));
    assert!(text.contains("family=Qualcomm Atheros QCA9377 candidate pm=D0 bme=no mem=yes flr-advertised=yes pending=no BAR0=e0000000 EA=2000"));
    assert!(text.contains("ACPI DMAR=unknown IVRS=unknown; runtime DMA domain=unknown"));
    assert!(text.contains("No PCI resource ownership, reset, radio or DMA authority established."));
    assert!(!text.contains("pci=02:01.0"));assert!(!text.contains("MAC")&&!text.contains("SSID")&&!text.contains("password"));
}
#[test]
fn report_maximum_cache_fits_existing_dsh_buffer() {
    let list=(0..64).map(|i|PciDevice{bus:(i/8)as u8,function:(i%8)as u8,..dev(if i%32==3{4}else{(i%32)as u8})}).collect::<Vec<_>>();
    let (text,calls)=report(Some(snapshot(&list,64)),vec![e1000();32]);assert_eq!(calls.len(),64);assert!(text.contains("cached=64 verified=64 unavailable=0"));assert!(text.len()+640<16384,"{} bytes plus conservative wider BAR/EA margin",text.len());assert!(text.contains("count=32\n"));
}

#[test]
fn actual_resource_parser_checks_identity_command_capability_and_ea(){
    for vendor in [0x8086,0x10ec,0x14c3,0x17cb]{
        let d=PciDevice{vendor_id:vendor,..dev(2)};let id=pci_identity::WirelessIdentity{vendor,device:d.device_id,subvendor:0x1462,subdevice:1,revision:0x1a};
        let c=resource_config(d,id,true);let bar=Some(pci_ea::AssignedMemory{base:0xe0000000,wide:false});
        let read=|c:&[u32;64]|pci_resource::observe(d,id,bar,|o|c[usize::from(o/4)]);
        let r=read(&c).unwrap();assert_eq!(r.command,0x402);assert_eq!((r.power,r.flr,r.pending),(Some(0),Some(true),Some(false)));assert_eq!(r.bar_index,if vendor==0x10ec{2}else{0});assert_eq!(r.ea_extent,Some(8192));
        let mut active=c;active[1]|=4;active[0x44/4]=3;active[0x50/4]=1<<21;let r=read(&active).unwrap();assert_eq!(r.command,0x406);assert_eq!((r.power,r.pending),(Some(3),Some(true)));
        let no=read(&resource_config(d,id,false)).unwrap();assert_eq!(no.ea_extent,None);assert_eq!(no.power,Some(0));
        let mut corrupt=c;corrupt[0x7c/4]=0x7805;let r=read(&corrupt).unwrap();assert_eq!((r.power,r.flr,r.pending,r.ea_extent),(None,None,None,None));
        let mut changed=c;changed[0x2c/4]^=1;assert!(read(&changed).is_none());
        let mut calls=0;assert!(pci_resource::observe(d,id,bar,|o|{let v=c[usize::from(o/4)];if o==4{calls+=1;if calls>1{return v^4;}}v}).is_none());
        // Do not read vendor-specific data payload or broad config space.
        let mut vendor_cap=c;vendor_cap[0x7c/4]=0x000c_8809;let mut reads=Vec::new();let _=pci_resource::observe(d,id,bar,|o|{reads.push(o);vendor_cap[usize::from(o/4)]}).unwrap();assert!(!reads.contains(&0x80)&&!reads.contains(&0x84));assert!(reads.len()<256);
    }
}
#[test]
fn firmware_only_page_coverage_rejects_holes_partial_and_conflicts(){
    let acpi=MemRegion{base:0x100000,length:0x3000,region_type:2};let nvs=MemRegion{region_type:3,..acpi};
    assert!(acpi_region::covers(&[acpi],0x100100,5000));assert!(acpi_region::covers(&[nvs],0x100100,5000));
    for r in [MemRegion{region_type:0,..acpi},MemRegion{region_type:1,..acpi},MemRegion{length:0x1000,..acpi},MemRegion{base:0x100100,..acpi}]{assert!(!acpi_region::covers(&[r],0x100100,5000));}
    assert!(!acpi_region::covers(&[],0x100100,5000));assert!(!acpi_region::covers(&[acpi,MemRegion{base:0x101000,length:0x1000,region_type:0}],0x100100,5000));assert!(!acpi_region::covers(&[acpi],u64::MAX,5000));
}

#[test]
fn legal_backward_standard_capabilities_preserve_pm_pcie_without_guessed_ea(){
    let d=dev(2);let id=pci_identity::WirelessIdentity{vendor:d.vendor_id,device:d.device_id,subvendor:0x1462,subdevice:1,revision:0x1a};
    let mut c=resource_config(d,id,false);
    // PM @80 -> PCIe v2 @40 -> MSI @90. All disjoint, legal backward edge.
    c[0x34/4]=0x80;c[0x80/4]=0x4001;c[0x84/4]=0;c[0x40/4]=0x0002_9010;c[0x44/4]=1<<28;c[0x48/4]=1<<21;c[0x90/4]=5;
    let bar=Some(pci_ea::AssignedMemory{base:0xe0000000,wide:false});
    let r=pci_resource::observe(d,id,bar,|o|c[usize::from(o/4)]).unwrap();assert_eq!((r.power,r.flr,r.pending,r.ea_extent),(Some(0),Some(true),Some(true),None));
    // A next pointer into a previously claimed capability payload must never
    // be followed, even if the payload itself resembles a header.
    c[0x90/4]=0x4405;let mut read=Vec::new();let r=pci_resource::observe(d,id,bar,|o|{read.push(o);c[usize::from(o/4)]}).unwrap();assert_eq!((r.power,r.flr,r.pending),(None,None,None));
    // The device-capabilities dword itself was legitimately read only as
    // PCIe payload, never treated as another capability header.
    assert!(read.len()<256);
}

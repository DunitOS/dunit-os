#[path = "../hal/arch/aarch64/pci_dt.rs"]
mod pci_dt;
use pci_dt::{discover, enumerate, Bdf, Device, Error, Range, Space};

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|w| w.to_be_bytes()).collect()
}
struct Fdt {
    body: Vec<u8>,
    names: Vec<u8>,
}
impl Fdt {
    fn new() -> Self {
        Self { body: vec![], names: vec![] }
    }
    fn token(&mut self, n: u32) {
        self.body.extend(n.to_be_bytes());
    }
    fn pad(&mut self) {
        self.body.resize(self.body.len().next_multiple_of(4), 0);
    }
    fn node(&mut self, name: &str) {
        self.token(1);
        self.body.extend(name.as_bytes());
        self.body.push(0);
        self.pad();
    }
    fn prop(&mut self, name: &str, data: &[u8]) {
        self.token(3);
        self.token(data.len() as u32);
        self.token(self.names.len() as u32);
        self.names.extend(name.as_bytes());
        self.names.push(0);
        self.body.extend(data);
        self.pad();
    }
    fn end(&mut self) {
        self.token(2);
    }
    fn finish(mut self) -> Vec<u8> {
        self.token(9);
        let strings = 56 + self.body.len() as u32;
        let mut bytes = words(&[
            0xd00dfeed, strings + self.names.len() as u32, 56, strings, 40,
            17, 16, 0, self.names.len() as u32, self.body.len() as u32,
        ]);
        bytes.extend([0u8; 16]);
        bytes.extend(self.body);
        bytes.extend(self.names);
        bytes
    }
}
const REG: [u32; 4] = [0x40, 0x10000000, 0, 0x0200000];
const RANGES: [u32; 21] = [
    0x01000000, 0, 0, 0, 0x3eff0000, 0, 0x10000,
    0x02000000, 0, 0x10000000, 0, 0x10000000, 0, 0x2eff0000,
    0x43000000, 0x80, 0, 0x80, 0, 0x80, 0,
];
fn host_node(fdt: &mut Fdt, extra: &[(&str, Vec<u8>)], reg: &[u32], buses: &[u32], ranges: &[u32]) {
    fdt.node("pcie@10000000");
    fdt.prop("compatible", b"pci-host-ecam-generic\0");
    fdt.prop("device_type", b"pci\0");
    fdt.prop("#address-cells", &words(&[3]));
    fdt.prop("#size-cells", &words(&[2]));
    fdt.prop("reg", &words(reg));
    fdt.prop("bus-range", &words(buses));
    fdt.prop("ranges", &words(ranges));
    for (name, value) in extra {
        fdt.prop(name, value);
    }
    fdt.end();
}
fn root() -> Fdt {
    let mut fdt = Fdt::new();
    fdt.node("");
    fdt.prop("#address-cells", &words(&[2]));
    fdt.prop("#size-cells", &words(&[2]));
    fdt
}
fn fixture(reg: &[u32], buses: &[u32], ranges: &[u32]) -> Vec<u8> {
    let mut fdt = root();
    host_node(&mut fdt, &[], reg, buses, ranges);
    fdt.end();
    fdt.finish()
}
#[test]
fn direct_host_and_bounded_function_geometry() {
    let data = fixture(&REG, &[3, 4], &RANGES);
    let host = discover(&data).unwrap().unwrap();
    assert_eq!(host.ecam, Range { base: 0x4010000000, length: 1<<21 });
    let bdf = |bus, device, function| Bdf {bus,device,function};
    assert_eq!(host.function_page(bdf(3,0,0)), Some(host.ecam.base));
    assert_eq!(host.function_page(bdf(4,31,7)), Some(host.ecam.end().unwrap()-4096));
    for bad in [bdf(2,0,0),bdf(5,0,0),bdf(3,32,0),bdf(3,0,8)] {
        assert_eq!(host.function_page(bad), None);
    }
    let windows: Vec<_> = host.windows().collect();
    assert_eq!(windows.len(), 3);
    assert_eq!(windows[0].space, Space::Io);
    assert_eq!(windows[1].space, Space::Memory32);
    assert_eq!(windows[2].space, Space::Memory64);
    assert!(windows[2].prefetch);
}
#[test]
fn reject_invalid_bus_and_ecam_apertures() {
    for buses in [&[0, 256][..], &[5, 4], &[0], &[0,2]] {
        assert!(discover(&fixture(&REG, buses, &RANGES)).is_err());
    }
    for reg in [&[0, 0, 0, 0x200000][..], &[0x40, 1, 0, 0x200000],
                &[0xffff, 0xfff00000, 0, 0x200000], &[0x40,0x10000000,0,0], &[1,2,3]] {
        assert!(discover(&fixture(reg, &[3,4], &RANGES)).is_err());
    }
}
#[test]
fn reject_malformed_or_overlapping_windows() {
    let mut ranges=RANGES;
    ranges[0] |= 1; // nonzero BDF/register bits
    assert_eq!(discover(&fixture(&REG,&[3,4],&ranges)),Err(Error::InvalidWindow));
    ranges=RANGES; ranges[7+4]=0x3eff0000; // overlap CPU IO interval
    assert_eq!(discover(&fixture(&REG,&[3,4],&ranges)),Err(Error::OverlappingWindow));
    ranges=RANGES; ranges[7+3]=0x40; ranges[7+4]=0x10000000; // ECAM overlap
    assert_eq!(discover(&fixture(&REG,&[3,4],&ranges)),Err(Error::OverlappingWindow));
    ranges=RANGES; ranges[7+2]=0xffff0000; // mem32 child overflow
    assert_eq!(discover(&fixture(&REG,&[3,4],&ranges)),Err(Error::InvalidWindow));
    assert!(discover(&fixture(&REG,&[3,4],&RANGES[..20])).is_err());
    assert!(discover(&fixture(&REG,&[3,4],&RANGES[..7])).is_err());
}
#[test]
fn reject_duplicate_host_and_ignore_disabled_or_nested() {
    let mut fdt=root();
    host_node(&mut fdt,&[],&REG,&[3,4],&RANGES);
    host_node(&mut fdt,&[],&REG,&[3,4],&RANGES);
    fdt.end(); assert_eq!(discover(&fdt.finish()),Err(Error::AmbiguousHost));
    let mut fdt=root();
    host_node(&mut fdt,&[("status",b"disabled\0".to_vec())],&REG,&[3,4],&RANGES);
    fdt.node("simple-bus");
    host_node(&mut fdt,&[],&REG,&[3,4],&RANGES);
    fdt.end();fdt.end();assert_eq!(discover(&fdt.finish()),Ok(None));
    let mut fdt=root();
    host_node(&mut fdt,&[("reg",words(&REG))],&REG,&[3,4],&RANGES);
    fdt.end();assert_eq!(discover(&fdt.finish()),Err(Error::DuplicateProperty));
}
#[test]
fn truncation_and_mutations_never_panic() {
    let data=fixture(&REG,&[3,4],&RANGES);
    for end in 0..data.len() {
        assert!(discover(&data[..end]).is_err());
    }
    for index in 0..data.len() {
        let mut bad=data.clone();
        bad[index] ^= 0xff;
        let _=discover(&bad);
    }
}
#[test]
fn native_scan_respects_buses_and_multifunction() {
    let host=discover(&fixture(&REG,&[3,4],&RANGES)).unwrap().unwrap();
    let mut reads=vec![];
    let mut devices=vec![];
    let count=enumerate(&host, |bdf| {
        reads.push(bdf);
        let entry = if bdf.bus==3 && bdf.device==1 && bdf.function<2 {
            Device::decode(bdf,0x10501af4,0x03800000,if bdf.function==0 {0x00800000} else {0})
        } else if bdf.bus==4 && bdf.device==4 && bdf.function==0 {
            Device::decode(bdf,0x10481af4,0x01000000,0)
        } else { Device::decode(bdf,0xffffffff,0,0) };
        Ok::<_,()>(entry)
    }, |d| {devices.push(d);Ok(())}).unwrap();
    assert_eq!(count,3); assert_eq!(reads.len(),64+7);
    assert!(reads.iter().all(|b| host.function_page(*b).is_some()));
    assert_eq!(devices[0].vendor,0x1af4);
    assert_eq!(devices[0].class,3);
    assert_eq!(devices[2].class,1);
}
#[test]
#[ignore = "provide QEMU-generated DTB path in DUNIT_PCI_DTB"]
fn actual_qemu_device_tree() {
    let path=std::env::var("DUNIT_PCI_DTB").unwrap();
    let bytes=std::fs::read(path).unwrap();
    let host=discover(&bytes).unwrap().unwrap();
    println!("{host:?}");
    assert!(host.windows().any(|w| w.space==Space::Memory64));
}

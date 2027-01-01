extern crate alloc;
mod sync { pub use std::sync::OnceLock as OnceCell; }
mod entropy { pub fn mix_irq_jitter(_: u64) {} }
mod memory {
    pub fn serial_write(_: &str) {}
    pub mod vmm {
        pub fn map_firmware_region(_:usize,_:usize)->Option<usize> {None}
        pub fn map_mmio_region(_:usize,_:usize)->Option<usize> {None}
        pub fn unmap_mmio_region(_:usize,_:usize)->bool {true}
        pub fn get_hhdm_offset()->u64 {0}
    }
}
struct FmtBuf(String);
impl FmtBuf {
    fn new()->Self {Self(String::new())}
    fn push_str(&mut self,s:&str) {self.0.push_str(s);}
    fn push_u64(&mut self,n:u64) {self.0.push_str(&n.to_string());}
    fn as_str(&self)->&str {&self.0}
}
#[no_mangle] extern "C" fn hal_rsdp_address()->u64 {0}
use std::sync::atomic::{AtomicI64,Ordering};
static EPOCH: AtomicI64=AtomicI64::new(-1);
mod hal {
    pub unsafe fn hal_boot_epoch_seconds()->i64 {super::EPOCH.load(super::Ordering::Relaxed)}
    pub unsafe fn hal_outb(_:u16,_:u8) {}
}
#[path="../kernel/src/clock.rs"] mod clock;
#[test]
fn utc_validity_and_monotonic_progress_are_distinct() {
    clock::init_pit();assert!(clock::realtime().is_none());
    EPOCH.store(1720000000,Ordering::Relaxed);clock::init_pit();
    assert_eq!(clock::realtime(),Some((1720000000,0)));
    let deadline=clock::Deadline::after_ms(10);assert!(!deadline.expired());
    for _ in 0..101 {clock::on_tick();}
    assert!(deadline.expired());assert_eq!(deadline.at_ns(),10_000_000);
    assert_eq!(clock::monotonic_ns(),1010000000);
    assert_eq!(clock::realtime(),Some((1720000001,10000000)));
}

#[path="../kernel/src/acpi.rs"] mod acpi;
#[path="../kernel/src/clock/acpi.rs"] mod acpi_tables;
#[path="../kernel/src/clock/hpet.rs"] mod hpet;
#[test]
fn hpet_conversion_is_wide_and_saturating() {
    assert_eq!(hpet::counter_to_ns(1,10_000_000),10);
    assert_eq!(hpet::counter_to_ns(123_456_789,10_000_000),1_234_567_890);
    assert_eq!(hpet::counter_to_ns(u64::MAX,100_000_000),u64::MAX);
}
fn sum_fix(bytes:&mut [u8],offset:usize) {
    bytes[offset]=0;let sum=bytes.iter().fold(0u8,|a,b|a.wrapping_add(*b));bytes[offset]=0u8.wrapping_sub(sum);
}
fn sdt(signature:&[u8;4],size:usize)->Vec<u8> {
    let mut bytes=vec![0;size];bytes[..4].copy_from_slice(signature);bytes[4..8].copy_from_slice(&(size as u32).to_le_bytes());bytes
}

fn acpi_fixture(xsdt: bool, mut leaf: Vec<u8>) -> std::collections::BTreeMap<u64, Vec<u8>> {
    let mut rsdp = vec![0; 36];
    rsdp[..8].copy_from_slice(b"RSD PTR ");
    rsdp[16..20].copy_from_slice(&0x2000u32.to_le_bytes());
    if xsdt {
        rsdp[15] = 2;
        rsdp[20..24].copy_from_slice(&36u32.to_le_bytes());
        rsdp[24..32].copy_from_slice(&0x2000u64.to_le_bytes());
    }
    sum_fix(&mut rsdp[..20], 8);
    if xsdt {
        sum_fix(&mut rsdp, 32);
    }
    let mut root = if xsdt { sdt(b"XSDT", 44) } else { sdt(b"RSDT", 40) };
    if xsdt {
        root[36..44].copy_from_slice(&0x3000u64.to_le_bytes());
    } else {
        root[36..40].copy_from_slice(&0x3000u32.to_le_bytes());
    }
    sum_fix(&mut root, 9);
    sum_fix(&mut leaf, 9);
    [(0x1000, rsdp), (0x2000, root), (0x3000, leaf)].into()
}

#[test]
fn acpi_discovery_checks_root_and_device_without_guessing_addresses() {
    for xsdt in [false,true] {
        let mut hpet=sdt(b"HPET",56);hpet[41]=64;hpet[44..52].copy_from_slice(&0xfed01230u64.to_le_bytes());
        let mut tables = acpi_fixture(xsdt, hpet);
        let find=|tables:&std::collections::BTreeMap<u64,Vec<u8>>| acpi_tables::hpet_address(0x1000,|addr,size|Some(tables.get(&addr)?.get(..size)?.to_vec()));
        assert_eq!(find(&tables),Some(0xfed01230));
        tables.get_mut(&0x3000).unwrap()[40]=1;sum_fix(tables.get_mut(&0x3000).unwrap(),9);assert_eq!(find(&tables),None);
        tables.get_mut(&0x3000).unwrap()[40]=0;sum_fix(tables.get_mut(&0x3000).unwrap(),9);
        tables.get_mut(&0x2000).unwrap()[9]^=1;assert_eq!(find(&tables),None);
        tables.get_mut(&0x2000).unwrap()[9]^=1;
        tables.get_mut(&0x1000).unwrap()[8]^=1;assert_eq!(find(&tables),None);
    }
}

#[test]
fn vfct_requires_a_matching_table_and_valid_firmware_checksum() {
    for xsdt in [false, true] {
        let find = |memory: &std::collections::BTreeMap<u64, Vec<u8>>| {
            acpi_tables::find_table(0x1000, b"VFCT", |addr, size| {
                Some(memory.get(&addr)?.get(..size)?.to_vec())
            })
        };
        let mut tables = acpi_fixture(xsdt, sdt(b"VFCT", 0x4c));
        assert_eq!(find(&tables).as_ref(), tables.get(&0x3000));
        tables.get_mut(&0x3000).unwrap()[0x34] ^= 1;
        assert!(find(&tables).is_none());
        assert!(find(&acpi_fixture(xsdt, sdt(b"HPET", 0x4c))).is_none());
    }
}

fn find_i8042(tables: &std::collections::BTreeMap<u64, Vec<u8>>) -> Option<bool> {
    acpi_tables::i8042_present(0x1000, |addr, size| {
        Some(tables.get(&addr)?.get(..size)?.to_vec())
    })
}

#[test]
fn fadt_i8042_requires_valid_later_firmware_and_the_actual_flag() {
    for xsdt in [false, true] {
        for (flags, expected) in [(0u16, false), (1, false), (2, true), (3, true), (0x20, false)] {
            let mut fadt = sdt(b"FACP", 116);
            fadt[8] = 3;
            fadt[109..111].copy_from_slice(&flags.to_le_bytes());
            let mut tables = acpi_fixture(xsdt, fadt);
            assert_eq!(find_i8042(&tables), Some(expected), "flags={flags:#x}");
            tables.get_mut(&0x3000).unwrap()[109] ^= 2;
            assert_eq!(find_i8042(&tables), None);
        }
        for (len, revision) in [(116, 1), (116, 2), (110, 3), (36, 3)] {
            let mut fadt = sdt(b"FACP", len);
            fadt[8] = revision;
            assert_eq!(find_i8042(&acpi_fixture(xsdt, fadt)), None);
        }
        assert_eq!(find_i8042(&acpi_fixture(xsdt, sdt(b"HPET", 116))), None);
    }
    assert_eq!(acpi::i8042_present(), None);
}

fn reset_fadt() -> Vec<u8> {
    let mut fadt = sdt(b"FACP", 129);
    fadt[8] = 3;
    fadt[112..116].copy_from_slice(&(1u32 << 10).to_le_bytes());
    fadt[116..120].copy_from_slice(&[1, 8, 0, 1]);
    fadt[120..128].copy_from_slice(&0xcf9u64.to_le_bytes());
    fadt[128] = 6;
    fadt
}

fn find_reset(tables: &std::collections::BTreeMap<u64, Vec<u8>>) -> Option<acpi_tables::ResetRegister> {
    acpi_tables::reset_register(0x1000, |addr, size| {
        Some(tables.get(&addr)?.get(..size)?.to_vec())
    })
}

#[test]
fn fadt_finds_byte_io_reset_under_both_acpi_root_types() {
    for xsdt in [false, true] {
        for access_size in [0, 1] {
            let mut fadt = reset_fadt();
            fadt[119] = access_size;
            assert_eq!(
                find_reset(&acpi_fixture(xsdt, fadt)),
                Some(acpi_tables::ResetRegister { port: 0xcf9, value: 6 })
            );
        }
    }
}

#[test]
fn fadt_rejects_unsupported_gas_flags_and_invalid_tables() {
    for (offset, invalid) in [(8, 1), (113, 0), (116, 0), (117, 16), (118, 1), (119, 2)] {
        let mut fadt = reset_fadt();
        fadt[offset] = invalid;
        assert_eq!(find_reset(&acpi_fixture(true, fadt)), None, "FADT byte {offset}");
    }
    for port in [0u64, 0x1_0000] {
        let mut fadt = reset_fadt();
        fadt[120..128].copy_from_slice(&port.to_le_bytes());
        assert_eq!(find_reset(&acpi_fixture(true, fadt)), None);
    }
    assert_eq!(find_reset(&acpi_fixture(true, sdt(b"FACP", 128))), None);
    let mut tables = acpi_fixture(true, reset_fadt());
    tables.get_mut(&0x3000).unwrap()[128] ^= 1;
    assert_eq!(find_reset(&tables), None);
    tables.remove(&0x3000);
    assert_eq!(find_reset(&tables), None);
    assert_eq!(acpi::reset_register(), None);
}

#[test]
fn aml_collection_puts_dsdt_first_and_rejects_an_incomplete_namespace() {
    let mut fadt = sdt(b"FACP", 148);
    fadt[8] = 3;
    fadt[140..148].copy_from_slice(&0x4000u64.to_le_bytes());
    let mut tables = acpi_fixture(true, fadt);
    let mut dsdt = sdt(b"DSDT", 36);
    sum_fix(&mut dsdt, 9);
    tables.insert(0x4000, dsdt);

    let mut pointers = vec![];
    for i in 0..63u8 {
        let address = 0x5000 + u64::from(i) * 0x1000;
        let mut ssdt = sdt(b"SSDT", 37);
        ssdt[36] = i;
        sum_fix(&mut ssdt, 9);
        tables.insert(address, ssdt);
        pointers.push(address);
    }
    pointers.extend([0x3000, 0x3000, 0x5000]);
    let root_for = |pointers: &[u64]| {
        let mut root = sdt(b"XSDT", 36 + pointers.len() * 8);
        for (entry, address) in root[36..].chunks_exact_mut(8).zip(pointers) {
            entry.copy_from_slice(&address.to_le_bytes());
        }
        sum_fix(&mut root, 9);
        root
    };
    tables.insert(0x2000, root_for(&pointers));

    let collect = |tables: &std::collections::BTreeMap<u64, Vec<u8>>| {
        acpi_tables::aml_tables(0x1000, |addr, size| {
            Some(tables.get(&addr)?.get(..size)?.to_vec())
        })
    };
    let aml = collect(&tables).unwrap();
    assert_eq!(aml.len(), 64);
    assert_eq!(&aml[0][..4], b"DSDT");
    for (index, ssdt) in aml[1..].iter().enumerate() {
        assert_eq!(&ssdt[..4], b"SSDT");
        assert_eq!(ssdt[36], index as u8);
    }

    tables.get_mut(&0x5000).unwrap()[9] ^= 1;
    assert!(collect(&tables).is_none());
    tables.get_mut(&0x5000).unwrap()[9] ^= 1;

    let extra_ssdt = 0x5000 + 63 * 0x1000;
    let mut ssdt = sdt(b"SSDT", 36);
    sum_fix(&mut ssdt, 9);
    tables.insert(extra_ssdt, ssdt);
    pointers.push(extra_ssdt);
    tables.insert(0x2000, root_for(&pointers));
    assert!(collect(&tables).is_none());
}

#[test]
fn shared_deadline_zero_tick_saturation_and_rate_rounding() {
    use clock::timebase::{self,DeadlinePoint,Hertz};
    assert!(Hertz::new(0).is_none());
    let rate=Hertz::new(62_500_000).unwrap();
    assert_eq!(rate.get(),62_500_000);
    assert_eq!(rate.resolution_ns(),16);
    assert_eq!(rate.ticks_to_ns(62_500_000),1_000_000_000);
    assert_eq!(rate.ns_to_ticks_ceil(1),Some(1));
    assert_eq!(rate.ns_to_ticks_ceil(16),Some(1));
    assert_eq!(rate.ns_to_ticks_ceil(17),Some(2));
    assert_eq!(Hertz::new(u64::MAX).unwrap().ns_to_ticks_ceil(u64::MAX),None);
    assert_eq!(Hertz::new(1).unwrap().ticks_to_ns(u64::MAX),u64::MAX);
    assert_eq!(timebase::scale_floor(u64::MAX,u64::MAX,0),None);
    let zero=DeadlinePoint::after_ms(13,0);
    assert_eq!(zero.at_ns(),10_000_013);
    assert!(!zero.expired_at(13));
    assert_eq!(zero.remaining(14),9_999_999);
    assert!(zero.expired_at(zero.at_ns()));
    assert_eq!(zero.remaining(u64::MAX),0);
    assert_eq!(DeadlinePoint::after_ms(u64::MAX-5,u64::MAX).at_ns(),u64::MAX);
}

#[test]
fn arm_counter_extends_rollover_and_rejects_stale_samples(){
    use clock::timebase::{extend_counter56,checked_compare};
    let mask=(1u64<<56)-1;
    let origin=mask-2;
    assert_eq!(extend_counter56(origin,0,mask),2);
    assert_eq!(extend_counter56(origin,2,1),4);
    assert_eq!(extend_counter56(origin,4,mask-1),4); // stale
    assert_eq!(extend_counter56(origin,4,2),5);
    assert_eq!(extend_counter56(origin,4,(1<<63)|2),5); // wider counters
    assert_eq!(extend_counter56(0,0,1<<55),0); // ambiguous half-wrap
    assert_eq!(extend_counter56(origin,u64::MAX,mask),u64::MAX);
    assert_eq!(checked_compare(mask-2,2),Some(mask));
    assert_eq!(checked_compare(mask-2,3),None);
    assert_eq!(checked_compare(10,0),None);
    assert_eq!(checked_compare(10,5),Some(15));
}

#[test]
fn periodic_phase_is_absolute_and_coalesces_late_interrupts(){
    use clock::timebase::{Hertz,PeriodicSchedule};
    let source=Hertz::new(1000).unwrap();
    let event=Hertz::new(100).unwrap();
    let mut schedule=PeriodicSchedule::new(100,source,event).unwrap();
    assert_eq!(schedule.next_deadline(),Some(110));
    assert!(schedule.observe(109).is_none());
    assert_eq!(schedule.next_deadline(),Some(110)); // no premature mutation
    let late=schedule.observe(135).unwrap();
    assert_eq!(late.periods,3);
    assert_eq!(late.next_deadline,140);
    let normal=schedule.observe(141).unwrap();
    assert_eq!((normal.periods,normal.next_deadline),(1,150));
    assert!(PeriodicSchedule::new(0,event,source).is_none());
    assert!(PeriodicSchedule::new(u64::MAX-2,source,event).is_none());
    let mut fractional=PeriodicSchedule::new(0,Hertz::new(3).unwrap(),Hertz::new(2).unwrap()).unwrap();
    for index in 1u64..=10_000{
        let expected=(index*3).div_ceil(2);
        assert_eq!(fractional.next_deadline(),Some(expected));
        let advanced=fractional.observe(expected).unwrap();
        assert_eq!(advanced.periods,1);
        assert!(advanced.next_deadline>expected);
    }
}

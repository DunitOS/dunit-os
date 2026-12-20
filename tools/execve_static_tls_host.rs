//! Exercise the real variant-II TLS writer across disjoint virtual page backing.
extern crate alloc;

const USER_PAGE_SIZE: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ProcessError { InvalidMemoryRange }
struct VirtualAddress(usize);
struct PhysicalAddress(usize);
impl PhysicalAddress {
    fn as_usize(&self) -> usize { self.0 }
}
struct AddressSpace([*mut u8; 2]);
impl AddressSpace {
    fn translate_user_page(&self, address: VirtualAddress) -> Result<Option<PhysicalAddress>, ()> {
        let index = address.0 / USER_PAGE_SIZE;
        let offset = address.0 % USER_PAGE_SIZE;
        Ok(self.0.get(index).map(|p| PhysicalAddress((*p as usize) + offset)))
    }
}
mod memory {
    pub mod vmm {
        pub fn phys_to_virt(addr: usize) -> usize { addr }
    }
}

#[path = "../kernel/src/process/static_tls.rs"]
mod static_tls;

#[test]
fn variant_ii_layout_includes_the_self_pointer() {
    assert_eq!(static_tls::static_tls_layout(24, 16), Ok((32, 4096)));
    assert_eq!(static_tls::static_tls_layout(4093, 1), Ok((4093, 8192)));
    assert_eq!(static_tls::static_tls_layout(usize::MAX, 1), Err(ProcessError::InvalidMemoryRange));
}

#[test]
fn pointer_and_template_are_copied_at_virtual_page_boundaries() {
    let mut backing = vec![0u8; 3 * USER_PAGE_SIZE];
    let (a, gap_and_b) = backing.split_at_mut(USER_PAGE_SIZE);
    let (unmapped_gap, b) = gap_and_b.split_at_mut(USER_PAGE_SIZE);
    let pages = AddressSpace([a.as_mut_ptr(), b.as_mut_ptr()]);
    let pointer = static_tls::write_static_tls(&pages, 0, 4093, &[0x79; 32]).unwrap();
    assert_eq!(pointer, 4093);
    assert_eq!(&a[..32], &[0x79; 32]);
    let pointer_bytes = (pointer as u64).to_le_bytes();
    assert_eq!(&a[4093..], &pointer_bytes[..3]);
    assert_eq!(&b[..5], &pointer_bytes[3..]);
    assert!(unmapped_gap.iter().all(|&x| x == 0));

    let template = [0x33; 4097];
    static_tls::write_static_tls(&pages, 0, 5000, &template).unwrap();
    assert_eq!(&a[..], &template[..4096]);
    assert_eq!(b[0], template[4096]);
    assert_eq!(&b[904..912], &5000u64.to_le_bytes());
}

//! Host-only exact MLD MAC_CONFIG v1 fallback serialization tests.
//! No device access, entropy sourcing, command submissions or association.

#![allow(dead_code)]

// Host glue mirrors tools/test_entropy_readiness_host.rs; the actual kernel
// entropy::sha256 implementation is compiled unmodified, not mocked.
use std::cell::Cell;
mod sync {
    use std::sync::{Mutex, MutexGuard};
    pub struct SpinLock<T>(Mutex<T>);
    impl<T> SpinLock<T> {
        pub const fn new(value: T) -> Self { Self(Mutex::new(value)) }
        pub fn lock(&self) -> MutexGuard<'_, T> { self.0.lock().unwrap() }
        pub fn try_lock(&self) -> Option<MutexGuard<'_, T>> { self.0.try_lock().ok() }
    }
}
mod clock {
    pub fn monotonic_ns() -> u64 { 100 }
    pub fn realtime() -> Option<(u64,u64)> { Some((1798300000, 0)) }
}
mod memory { pub fn serial_write(_: &str) {} }
struct FmtBuf(String);
impl FmtBuf {
    fn new() -> Self { Self(String::new()) }
    fn push_str(&mut self, s: &str) { self.0.push_str(s); }
    fn push_u64(&mut self, x: u64) { self.0.push_str(&x.to_string()); }
    fn as_str(&self) -> &str { &self.0 }
}
thread_local! { static AVAILABLE: Cell<usize> = const { Cell::new(0) }; }
mod drivers {
    pub mod virtio_rng {
        pub fn try_fill_bytes(out: &mut [u8]) -> usize {
            let n = crate::AVAILABLE.with(|a| a.get()).min(out.len());
            out[..n].fill(0x5a);
            n
        }
    }
}
#[path = "../kernel/src/entropy.rs"]
mod entropy;


#[path = "../kernel/src/drivers/wifi/gen2_command.rs"]
mod command;
#[path = "../kernel/src/drivers/wifi/gen2_context.rs"]
mod context;
#[path = "../kernel/src/drivers/wifi/firmware.rs"]
mod firmware;
#[path = "../kernel/src/drivers/wifi/gen2_mld_mac.rs"]
mod mld_mac;
#[path = "../kernel/src/drivers/wifi/gen2_pin.rs"]
mod image_pin;

use mld_mac::{Api77Family, AssociationId, Error, ManagedMacPlan, NicAckCapability, PinnedApi77};
use std::path::PathBuf;

const LOCAL: [u8;6]=[0x02,0x10,0x20,0x30,0x40,0x50];
const IMAGES:[(&str,Api77Family,usize);4]=[
    ("iwlwifi-cc-a0-77.ucode",Api77Family::Cc,1_367_700),
    ("iwlwifi-Qu-b0-hr-b0-77.ucode",Api77Family::QuB,1_406_184),
    ("iwlwifi-Qu-c0-hr-b0-77.ucode",Api77Family::QuC,1_406_200),
    ("iwlwifi-QuZ-a0-hr-b0-77.ucode",Api77Family::QuZ,1_406_320),
];

#[test]
fn existing_kernel_sha256_matches_standard_vector() {
    assert_eq!(entropy::sha256(b"abc"), [
        0xba,0x78,0x16,0xbf,0x8f,0x01,0xcf,0xea,
        0x41,0x41,0x40,0xde,0x5d,0xae,0x22,0x23,
        0xb0,0x03,0x61,0xa3,0x96,0x17,0x7a,0x9c,
        0xb4,0x10,0xff,0x61,0xf2,0x00,0x15,0xad,
    ]);
}

#[test]
fn rejects_fake_images_even_at_an_allowed_length() {
    assert_eq!(PinnedApi77::select(&[]).err(),Some(Error::UnsupportedFirmware));
    assert_eq!(PinnedApi77::select(&[0;88]).err(),Some(Error::UnsupportedFirmware));
    for (_,_,length) in IMAGES {
        // A header that claims API 77 and an allowed length still cannot
        // select a pinned fallback. The full-image SHA is mandatory.
        let mut fake=vec![0;length];
        fake[4..8].copy_from_slice(&0x0a4c_5749u32.to_le_bytes());
        fake[72..76].copy_from_slice(&77u32.to_le_bytes());
        assert_eq!(PinnedApi77::select(&fake).err(),Some(Error::UnsupportedFirmware));
    }
}

#[test]
fn aid_accepts_only_the_existing_station_parser_bounds() {
    for invalid in [0,2008,0xc001,u16::MAX] {
        assert_eq!(AssociationId::new(invalid),Err(Error::InvalidAssociationId));
    }
    assert!(AssociationId::new(1).is_ok());
    assert!(AssociationId::new(2007).is_ok());
    assert_eq!(mld_mac::MAC_CONFIG,command::CommandId{opcode:8,group:3,version:0});
}

fn directory()->PathBuf {
    PathBuf::from(std::env::var_os("DUNIT_TEST_MLD_FIRMWARE_DIR").unwrap())
}

/// Independently inspect only documented TLVs, never firmware instructions.
/// All exact approved containers have both capability bits and no specific
/// MAC_CONFIG version row. The Intel maintainer fix describes this fallback.
fn metadata_evidence(bytes:&[u8])->(bool,bool,usize) {
    let mut pos=88usize;
    let mut mld=false;
    let mut coex=false;
    let mut mac_config_versions=0;
    while pos<bytes.len() {
        let kind=u32::from_le_bytes(bytes[pos..pos+4].try_into().unwrap());
        let n=u32::from_le_bytes(bytes[pos+4..pos+8].try_into().unwrap()) as usize;
        let payload=&bytes[pos+8..pos+8+n];
        if kind==30 {
            assert_eq!(n,8);
            let word=u32::from_le_bytes(payload[..4].try_into().unwrap());
            let bits=u32::from_le_bytes(payload[4..].try_into().unwrap());
            if word==3 {mld|=bits&(1<<(110-96))!=0;}
            if word==1 {coex|=bits&(1<<(61-32))!=0;}
        } else if kind==48 {
            for entry in payload.chunks_exact(4) {
                if entry[..2]==[8,3] {mac_config_versions+=1;}
            }
        }
        pos+=8+n.next_multiple_of(4);
    }
    assert_eq!(pos,bytes.len());
    (mld,coex,mac_config_versions)
}

#[test]
#[ignore = "requires the four official hash-pinned Intel images"]
fn all_exact_images_select_the_documented_mld_v1_fallback() {
    let dir=directory();
    for (name,family,size) in IMAGES {
        let bytes=std::fs::read(dir.join(name)).unwrap();
        assert_eq!(bytes.len(),size);
        let pin=PinnedApi77::select(&bytes).unwrap();
        assert_eq!(pin.family(),family);
        assert_eq!(metadata_evidence(&bytes),(true,true,0),"{name}");
        let plan=ManagedMacPlan::new(pin,2,LOCAL,NicAckCapability::Unsupported).unwrap();

        // Independent Linux v6.15 and corrected v6.16 layout goldens.
        // 52-byte body: ID (no color), ADD, BSS_STA=5, MAC/padding,
        // group+beacon filter, 8 zero HE/EHT bytes, nic_not_ack=1,
        // 16 zero client-data bytes (unassociated).
        let add=[
            2,0,0,0,   1,0,0,0,   5,0,0,0,
            2,0x10,0x20,0x30, 0x40,0x50,0,0, 12,0,0,0,
            0,0,0,0,   0,0,0,0,   1,0,0,0,
            0,0,0,0,   0,0,0,0,   0,0,0,0,   0,0,0,0,
        ];
        assert_eq!(plan.add_unassociated(),add,"{name}");

        // MODIFY: associated flag at 36, AID 2007 (0x07d7) at 40,
        // pre-port COEX high priority (0x20) at 44, group filter only.
        let associated=[
            2,0,0,0,   2,0,0,0,   5,0,0,0,
            2,0x10,0x20,0x30, 0x40,0x50,0,0, 4,0,0,0,
            0,0,0,0,   0,0,0,0,   1,0,0,0,
            1,0,0,0,   0xd7,0x07,0,0, 0x20,0,0,0, 0,0,0,0,
        ];
        assert_eq!(plan.modify_associated_pending_port(AssociationId::new(2007).unwrap()),
            associated,"{name}");

        let disassoc=[
            2,0,0,0,   2,0,0,0,   5,0,0,0,
            2,0x10,0x20,0x30, 0x40,0x50,0,0, 12,0,0,0,
            0,0,0,0,   0,0,0,0,   1,0,0,0,
            0,0,0,0,   0,0,0,0,   0,0,0,0,   0,0,0,0,
        ];
        assert_eq!(plan.modify_unassociated(),disassoc,"{name}");

        // Both references zero everything except ID and action on REMOVE.
        assert_eq!(plan.removal(),[
            2,0,0,0,   3,0,0,0,   0,0,0,0,
            0,0,0,0,   0,0,0,0,   0,0,0,0,
            0,0,0,0,   0,0,0,0,   0,0,0,0,
            0,0,0,0,   0,0,0,0,   0,0,0,0,   0,0,0,0,
        ],"{name}");

        let plan=ManagedMacPlan::new(pin,2,LOCAL,NicAckCapability::Supported).unwrap();
        let mut with_ack=add;
        // The inverse NIC capability must be explicit, not guessed.
        with_ack[32]=0;
        assert_eq!(plan.add_unassociated(),with_ack,"{name}");
        let mut with_ack_associated=associated;
        with_ack_associated[32]=0;
        assert_eq!(plan.modify_associated_pending_port(AssociationId::new(2007).unwrap()),
            with_ack_associated,"{name}");

        println!("{name}: exact full digest; MLD+coex capabilities; no MAC_CONFIG version TLV; 52-byte ADD/MODIFY/REMOVE goldens");
    }
}

#[test]
#[ignore = "requires the four official hash-pinned Intel images"]
fn pinned_builder_rejects_bad_ids_and_mac_addresses() {
    let dir=directory();
    for (name,_,_) in IMAGES {
        let bytes=std::fs::read(dir.join(name)).unwrap();
        let pin=PinnedApi77::select(&bytes).unwrap();
        for mac_id in [4,5,0xfe,0xff] {
            assert_eq!(ManagedMacPlan::new(pin,mac_id,LOCAL,NicAckCapability::Supported).err(),
                Some(Error::InvalidMacContext));
        }
        for mac in [[0;6],[0xff;6],[1,2,3,4,5,6],
                    [0x02,0xcc,0xaa,0xff,0xee,0x00]] {
            assert_eq!(ManagedMacPlan::new(pin,0,mac,NicAckCapability::Supported).err(),
                Some(Error::InvalidLocalMac));
        }
        for mac_id in 0..4 {
            let plan=ManagedMacPlan::new(pin,mac_id,[0x10,1,2,3,4,5],
                NicAckCapability::Supported).unwrap();
            let body=plan.modify_associated_pending_port(AssociationId::new(1).unwrap());
            assert_eq!(body[..4],[mac_id,0,0,0]);
            assert_eq!(body[40..42],[1,0]);
            assert_eq!(body[42..44],[0,0]);
        }
    }
}

#[test]
#[ignore = "requires the four official hash-pinned Intel images"]
fn any_changed_image_loses_its_fallback_identity() {
    let dir=directory();
    for (name,_,size) in IMAGES {
        let mut bytes=std::fs::read(dir.join(name)).unwrap();
        assert_eq!(bytes.len(),size);
        assert!(PinnedApi77::select(&bytes).is_ok());
        // Both a TLV/header byte and a byte deep in the official container
        // must change the full-byte identity. Same size does not help.
        bytes[8]^=1;
        assert_eq!(PinnedApi77::select(&bytes).err(),Some(Error::UnsupportedFirmware));
        bytes[8]^=1;
        bytes[size-1]^=1;
        assert_eq!(PinnedApi77::select(&bytes).err(),Some(Error::UnsupportedFirmware));
        bytes[size-1]^=1;
        assert_eq!(PinnedApi77::select(&bytes[..size-1]).err(),Some(Error::UnsupportedFirmware));
        bytes.push(0);
        assert_eq!(PinnedApi77::select(&bytes).err(),Some(Error::UnsupportedFirmware));
    }
}

#[test]
fn native_probe_rejects_unbounded_length_before_hashing() {
    assert!(image_pin::verify_selected("/wrong", &[0;88], |_| panic!("must not hash wrong length")).is_none());
}

#[test]
#[ignore = "requires the four official hash-pinned Intel images"]
fn native_probe_accepts_only_the_csr_selected_official_family() {
    let dir = directory();
    for (name, _, _) in IMAGES {
        let mut bytes = std::fs::read(dir.join(name)).unwrap();
        let path = format!("/system/firmware/intel/iwlwifi/{name}");
        let matched = image_pin::verify_selected(&path, &bytes, entropy::sha256).unwrap();
        assert_eq!(matched.firmware_path(), path);
        for (other, _, _) in IMAGES {
            if other != name {
                let other_path = format!("/system/firmware/intel/iwlwifi/{other}");
                assert!(image_pin::verify_selected(&other_path, &bytes, entropy::sha256).is_none());
            }
        }
        bytes[88] ^= 1;
        assert!(image_pin::verify_selected(&path, &bytes, entropy::sha256).is_none());
    }
}

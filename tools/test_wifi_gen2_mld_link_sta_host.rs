//! Host-only exact MLD LINK_CONFIG/STA_CONFIG v1 tests. The four original
//! Intel images are real; NVM, regulatory domain and BSS inputs are fixtures.
//! No commands are submitted to a device or firmware.

#![allow(dead_code)]

// Reuse the same host environment glue as the pinned MAC fixture: exact
// kernel SHA256, no device access or hardware entropy sourcing.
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
#[path = "../kernel/src/drivers/wifi/gen2_nvm.rs"]
mod nvm;
#[path = "../kernel/src/drivers/wifi/gen2_phy.rs"]
mod phy;
#[path = "../kernel/src/drivers/wifi/gen2_radio.rs"]
mod radio;
#[path = "../kernel/src/drivers/wifi/gen2_scan.rs"]
mod scan;
#[path = "../kernel/src/drivers/wifi/gen2_mld_mac.rs"]
mod mld_mac;
#[path = "../kernel/src/drivers/wifi/gen2_mld_link.rs"]
mod mld_link;
#[path = "../kernel/src/drivers/wifi/gen2_mld_sta.rs"]
mod mld_sta;

use mld_link::{BeaconTiming, LegacyOptions, LinkPlan};
use mld_mac::{AssociationId,ManagedMacPlan,NicAckCapability,PinnedApi77};
use mld_sta::PeerPlan;

const LOCAL:[u8;6]=[2,0x10,0x20,0x30,0x40,0x50];
const AP:[u8;6]=[0x10,0x20,0x30,0x40,0x50,0x60];
const RATES_24:&[u8]=&[0x8b,0x96,0xb0,0x48];
const RATES_5:&[u8]=&[0x8c,0x92,0x98,0xb0,0x6c];
const OPT_24:LegacyOptions=LegacyOptions {
    short_preamble:true,short_slot:true,erp_cts_protection:true,
};
const OPT_5:LegacyOptions=LegacyOptions {
    short_preamble:false,short_slot:true,erp_cts_protection:false,
};
const IMAGES:[&str;4]=[
    "iwlwifi-cc-a0-77.ucode",
    "iwlwifi-Qu-b0-hr-b0-77.ucode",
    "iwlwifi-Qu-c0-hr-b0-77.ucode",
    "iwlwifi-QuZ-a0-hr-b0-77.ucode",
];

fn words(bytes:&mut [u8], offset:usize, value:u32) {
    bytes[offset..offset+4].copy_from_slice(&value.to_le_bytes());
}

/// Actual firmware metadata but synthetic regulatory inputs. These fixtures
/// establish body identity and band mapping only, not active RF permission.
fn phy_plan(image:&[u8], channel:u8)->phy::SurveyPlan {
    let sections=firmware::gen2_sections(image,77).unwrap();
    let mut factory=[0;nvm::MAX_INFO_BYTES];
    words(&mut factory,8,3);
    words(&mut factory,12,3);
    words(&mut factory,16,3);
    words(&mut factory,20,1);
    words(&mut factory,24,2);
    for slot in [0,14] { words(&mut factory,28+slot*4,1); }
    let factory=nvm::parse_info(&factory,true,true).unwrap();
    let mut mcc=[0;20+15*4];
    mcc[4..6].copy_from_slice(b"SU");
    words(&mut mcc,16,15);
    for slot in [0,14] { words(&mut mcc,20+slot*4,1); }
    let domain=scan::parse_domain(&factory,&mcc).unwrap();
    phy::SurveyPlan::new(&sections,&factory,&domain,
        phy::ContextKey{id:1,color:0x9a},channel,
        phy::RxChains{idle:1,active:1}).unwrap()
}

fn directory()->std::path::PathBuf {
    std::path::PathBuf::from(std::env::var_os("DUNIT_TEST_MLD_LINK_STA_FIRMWARE_DIR").unwrap())
}

/// Independently inspect only documented TLVs on already hash-verified input.
/// Counts must be unique and exact, not inferred from a firmware file name.
fn metadata_evidence(bytes:&[u8])->(u32,u32,bool,bool,usize) {
    let mut pos=88usize;
    let mut stations=None;
    let mut links=None;
    let mut mld=false;
    let mut mfp=false;
    let mut group3_versions=0;
    while pos<bytes.len() {
        let kind=u32::from_le_bytes(bytes[pos..pos+4].try_into().unwrap());
        let n=u32::from_le_bytes(bytes[pos+4..pos+8].try_into().unwrap()) as usize;
        let payload=&bytes[pos+8..pos+8+n];
        match kind {
            0x100 => assert!(stations.replace(u32::from_le_bytes(payload.try_into().unwrap())).is_none()),
            0x101 => assert!(links.replace(u32::from_le_bytes(payload.try_into().unwrap())).is_none()),
            30 => {
                let word=u32::from_le_bytes(payload[..4].try_into().unwrap());
                let bits=u32::from_le_bytes(payload[4..].try_into().unwrap());
                if word==3 {
                    mld |= bits&(1<<(110-96))!=0;
                    mfp |= bits&(1<<(114-96))!=0;
                }
            }
            48 => {
                for entry in payload.chunks_exact(4) {
                    if entry[1]==3 && matches!(entry[0],8|9|10|12) {
                        group3_versions+=1;
                    }
                }
            }
            _ => {}
        }
        pos+=8+n.next_multiple_of(4);
    }
    assert_eq!(pos,bytes.len());
    (stations.unwrap(),links.unwrap(),mld,mfp,group3_versions)
}

#[test]
fn command_ids_and_timing_bounds() {
    assert_eq!(mld_link::LINK_CONFIG,command::CommandId{opcode:9,group:3,version:0});
    assert_eq!(mld_sta::STA_CONFIG,command::CommandId{opcode:10,group:3,version:0});
    assert_eq!(mld_sta::STA_REMOVE,command::CommandId{opcode:12,group:3,version:0});
    for (bi,dtim) in [(0,1),(100,0),(0,0)] {
        assert_eq!(BeaconTiming::new(bi,dtim),Err(mld_link::Error::InvalidBeaconTiming));
    }
    assert!(BeaconTiming::new(u16::MAX,u8::MAX).is_ok());
}

#[test]
#[ignore = "requires four original official hash-pinned Intel images"]
fn all_exact_images_select_and_serialize_link_sta_v1() {
    let dir=directory();
    for name in IMAGES {
        let bytes=std::fs::read(dir.join(name)).unwrap();
        let pin=PinnedApi77::select(&bytes).unwrap();
        assert_eq!(metadata_evidence(&bytes),(15,4,true,false,0),"{name}");
        let mac=ManagedMacPlan::new(pin,2,LOCAL,NicAckCapability::Unsupported).unwrap();
        let link=LinkPlan::new(&mac,phy_plan(&bytes,1),3,RATES_24,OPT_24).unwrap();
        // Exact full 208-byte Linux/OpenBSD ADD layout, PHY_INVALID,
        // zero active, zero modify mask, single non-MLD link.
        let add=link.add_inactive();
        assert_eq!(add[..24],[
            1,0,0,0, 3,0,0,0, 2,0,0,0, 0xff,0xff,0xff,0xff,
            2,0x10,0x20,0x30, 0x40,0x50,0,0,
        ],"{name}");
        assert_eq!(add[24..],[0;184],"{name}");

        // ACTIVE+RATES mask=3, active=1. PHY ID is 1, no legacy color.
        // CCK 5.5/11 basic + lower mandatory = 0x0f;
        // OFDM 24M basic + lower mandatory 6/12M = 0x15.
        let activate=link.activate();
        let expected=[
            2,0,0,0, 3,0,0,0, 2,0,0,0, 1,0,0,0,
            2,0x10,0x20,0x30, 0x40,0x50,0,0,
            3,0,0,0, 1,0,0,0, 0,0,0,0,
            0x0f,0,0,0, 0x15,0,0,0, 1,0,0,0, 1,0,0,0,
            1,0,0,0, 0,0,0,0,
        ];
        assert_eq!(activate[..60],expected,"{name}");
        assert_eq!(activate[60..],[0;148],"{name}");

        let associated=link.associated_timing(BeaconTiming::new(100,3).unwrap());
        let mut associated_expected=expected;
        associated_expected[24]=0x16; // rates|protection|beacon timing
        assert_eq!(associated[..60],associated_expected,"{name}");
        assert_eq!(associated[60..136],[0;76],"{name}");
        assert_eq!(associated[136..144],[100,0,0,0,0x2c,1,0,0],"{name}");
        assert_eq!(associated[144..],[0;64],"{name}");

        let deactivate=link.deactivate();
        let mut deactivate_expected=expected;
        deactivate_expected[24]=1;
        deactivate_expected[28]=0;
        assert_eq!(deactivate[..60],deactivate_expected,"{name}");
        assert_eq!(deactivate[60..],[0;148],"{name}");

        let remove=link.removal();
        assert_eq!(remove[..16],[
            3,0,0,0, 3,0,0,0, 0,0,0,0, 0xff,0xff,0xff,0xff,
        ],"{name}");
        assert_eq!(remove[16..],[0;192],"{name}");

        let peer=PeerPlan::new(&link,14,AP).unwrap();
        // Exact 96-byte STA_CONFIG v1; single AP, duplicate address in
        // both peer fields, PEER type=0, no MFP/HE/aggregation extensions.
        let before=peer.configure_unassociated();
        let station_expected=[
            14,0,0,0, 3,0,0,0,
            0x10,0x20,0x30,0x40, 0x50,0x60,0,0,
            0x10,0x20,0x30,0x40, 0x50,0x60,0,0,
            0,0,0,0, 0,0,0,0,
        ];
        assert_eq!(before[..32],station_expected,"{name}");
        assert_eq!(before[32..],[0;64],"{name}");
        let after=peer.configure_associated(AssociationId::new(2007).unwrap());
        let mut associated_station=station_expected;
        associated_station[28]=0xd7;
        associated_station[29]=0x07;
        assert_eq!(after[..32],associated_station,"{name}");
        assert_eq!(after[32..],[0;64],"{name}");
        assert_eq!(peer.removal(),[14,0,0,0],"{name}");

        println!("{name}: TLV station/link counts 15/4, MLD, no explicit MFP or group3 context versions; LINK v1 208 B + STA v1 96 B/REMOVE 4 B exact host goldens");
    }
}

#[test]
#[ignore = "requires four original official hash-pinned Intel images"]
fn five_ghz_rates_and_invalid_inputs_fail_closed() {
    let dir=directory();
    for name in IMAGES {
        let bytes=std::fs::read(dir.join(name)).unwrap();
        let pin=PinnedApi77::select(&bytes).unwrap();
        let mac=ManagedMacPlan::new(pin,0,LOCAL,NicAckCapability::Supported).unwrap();
        let phy_5=phy_plan(&bytes,36);
        let phy_24=phy_plan(&bytes,1);
        let link=LinkPlan::new(&mac,phy_5,0,RATES_5,OPT_5).unwrap();
        let body=link.activate();
        assert_eq!(body[..16],[2,0,0,0,0,0,0,0,0,0,0,0,1,0,0,0]);
        // OFDM basic bit 0,1,2,4 => 0x17. Linux populates unused
        // CCK field with mandatory mask; no CCK rates selected on 5 GHz.
        assert_eq!(body[32..56],[
            0,0,0,0, 0x0f,0,0,0, 0x17,0,0,0,
            0,0,0,0, 1,0,0,0, 0,0,0,0,
        ]);
        assert_eq!(body[56..],[0;152]);

        for id in [4,0xfe,0xff] {
            assert_eq!(LinkPlan::new(&mac,phy_24,id,RATES_24,OPT_24).err(),
                Some(mld_link::Error::InvalidLinkId));
        }
        for (rates,expected) in [
            (&[][..],mld_link::Error::InvalidRateSet),
            (&[0x82;13][..],mld_link::Error::InvalidRateSet),
            (&[2,4,12][..],mld_link::Error::MissingBasicRate),
            (&[0x81][..],mld_link::Error::UnsupportedRate(1)),
            (&[0x82,2][..],mld_link::Error::DuplicateRate(2)),
            (&[0x8c,120][..],mld_link::Error::UnsupportedRate(120)),
        ] {
            assert_eq!(LinkPlan::new(&mac,phy_24,1,rates,OPT_24).err(),Some(expected));
        }
        assert_eq!(LinkPlan::new(&mac,phy_5,1,&[0x82,0x8c],OPT_5).err(),
            Some(mld_link::Error::UnsupportedRate(2)));
        for options in [
            LegacyOptions{short_preamble:true,..OPT_5},
            LegacyOptions{short_slot:false,..OPT_5},
            LegacyOptions{erp_cts_protection:true,..OPT_5},
        ] {
            assert_eq!(LinkPlan::new(&mac,phy_5,1,RATES_5,options).err(),
                Some(mld_link::Error::InvalidLegacyOptions));
        }
        for id in [15,16,0xff] {
            assert_eq!(PeerPlan::new(&link,id,AP).err(),Some(mld_sta::Error::InvalidStationId));
        }
        for addr in [[0;6],[0xff;6],LOCAL,[1,2,3,4,5,6]] {
            assert_eq!(PeerPlan::new(&link,0,addr).err(),Some(mld_sta::Error::InvalidPeer));
        }
        // Every firmware-advertised peer index is encodable, without
        // choosing, owning or reserving any actual firmware station slot.
        for id in 0..15 {
            let peer=PeerPlan::new(&link,id,AP).unwrap();
            let body=peer.configure_associated(AssociationId::new(1).unwrap());
            assert_eq!(body[..8],[id,0,0,0,0,0,0,0]);
            assert_eq!(body[28..32],[1,0,0,0]);
        }
        let max=link.associated_timing(BeaconTiming::new(65535,255).unwrap());
        assert_eq!(max[136..140],[0xff,0xff,0,0]);
        assert_eq!(max[140..144],[0x01,0xff,0xfe,0]);
    }
}

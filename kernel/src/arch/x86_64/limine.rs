//! Exact x86_64 Limine v8/base-revision-3 wire boundary. The null-aware raw
//! responses preserve the former C adapter's checks, including the native
//! MP pointer records and release publication semantics.
//! Protocol numbers/layouts follow the former pinned BSD-0-Clause Limine header
//! (copyright 2022–2025 mintsuki and contributors).
use core::{
    cell::UnsafeCell,
    mem::{offset_of, size_of},
    ptr,
};

#[repr(C)]
pub(super) struct Request<R> {
    id: [u64; 4],
    revision: u64,
    response: UnsafeCell<*const R>,
}
// Limine fills response before handing off to the BSP. The kernel does not
// mutate requests afterwards; a volatile pointer read observes the handoff.
unsafe impl<R> Sync for Request<R> {}
impl<R> Request<R> {
    const fn new(a: u64, b: u64) -> Self {
        Self {
            id: [0xc7b1dd30df4c8b88, 0x0a82e883a194f07b, a, b],
            revision: 0,
            response: UnsafeCell::new(ptr::null()),
        }
    }
    pub(super) unsafe fn response(&self) -> Option<&R> {
        self.response.get().read_volatile().as_ref()
    }
}
#[repr(C)]
pub(super) struct ListResponse<T> {
    revision: u64,
    pub count: u64,
    pub entries: *const *const T,
}
impl<T> ListResponse<T> {
    /// Reject absent or null entries before granting the BSP a framebuffer.
    /// SAFETY: Limine owns a readable array of `count` pointers.
    pub(super) unsafe fn first(&self) -> *const T {
        if self.count == 0 || self.entries.is_null() {
            ptr::null()
        } else {
            self.entries.read()
        }
    }
}
#[repr(C)]
pub(super) struct FileResponse {
    revision: u64,
    pub file: *const File,
}
#[repr(C)]
pub(super) struct ScalarResponse<T> {
    revision: u64,
    pub value: T,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Uuid {
    a: u32,
    b: u16,
    c: u16,
    d: [u8; 8],
}
impl Uuid {
    pub(super) fn gpt_bytes(self) -> [u8; 16] {
        let mut raw = [0; 16];
        raw[..4].copy_from_slice(&self.a.to_le_bytes());
        raw[4..6].copy_from_slice(&self.b.to_le_bytes());
        raw[6..8].copy_from_slice(&self.c.to_le_bytes());
        raw[8..].copy_from_slice(&self.d);
        raw
    }
}
#[repr(C)]
pub(super) struct File {
    revision: u64,
    pub address: *const u8,
    pub size: u64,
    pub path: *const u8,
    pub cmdline: *const u8,
    pub media_type: u32,
    unused: u32,
    tftp_ip: u32,
    tftp_port: u32,
    partition_index: u32,
    mbr_disk_id: u32,
    pub gpt_disk_uuid: Uuid,
    pub gpt_part_uuid: Uuid,
    part_uuid: Uuid,
}
#[repr(C)]
pub(super) struct MemoryMapEntry {
    pub base: u64,
    pub length: u64,
    pub entry_type: u64,
}
#[repr(C)]
pub(super) struct MpResponse {
    revision: u64,
    flags: u32,
    pub bsp_lapic_id: u32,
    pub cpu_count: u64,
    pub cpus: *mut *mut MpInfo,
}
#[repr(C)]
pub(super) struct MpInfo {
    processor_id: u32,
    pub lapic_id: u32,
    reserved: core::mem::MaybeUninit<u64>,
    pub goto_address: core::sync::atomic::AtomicPtr<()>,
    pub extra: core::sync::atomic::AtomicU64,
}
#[repr(C)]
struct ModuleRequest {
    request: Request<ListResponse<File>>,
    internal_module_count: u64,
    internal_modules: *const core::ffi::c_void,
}
unsafe impl Sync for ModuleRequest {}
#[repr(C)]
struct MpRequest {
    request: Request<MpResponse>,
    flags: u64,
}

#[used]
#[link_section = ".limine_requests_start_marker"]
static START: [u64; 4] = [
    0xf6b8f4b39de7d1ae,
    0xfab91a6940fcb9cf,
    0x785c6ed015d3e316,
    0x181e920a7852b9d9,
];
#[repr(transparent)]
struct BaseRevision(UnsafeCell<[u64; 3]>);
unsafe impl Sync for BaseRevision {}
#[used]
#[link_section = ".limine_requests"]
static REVISION: BaseRevision =
    BaseRevision(UnsafeCell::new([0xf9562b2d5c95a6c8, 0x6a7b384944536bdc, 3]));

macro_rules! request {
    ($name:ident,$ty:ty,$a:expr,$b:expr) => {
        #[used]
        #[link_section = ".limine_requests"]
        pub(super) static $name: Request<$ty> = Request::new($a, $b);
    };
}
request!(
    FRAMEBUFFER,
    ListResponse<crate::LimineFramebuffer>,
    0x9d5827dcd881dd75,
    0xa3148604f6fab11b
);
request!(
    KERNEL_FILE,
    FileResponse,
    0xad97e90e83f1ed67,
    0x31eb5d1c5ff23b69
);
request!(
    HHDM,
    ScalarResponse<u64>,
    0x48dcf1cb8ad2b852,
    0x63984e959a98244b
);
request!(
    MEMMAP,
    ListResponse<MemoryMapEntry>,
    0x67cf3d9d378a806f,
    0xe304acdfc50c3c62
);
request!(
    FIRMWARE,
    ScalarResponse<u64>,
    0x8c2f75d90bef28a8,
    0x7045a4688eac00c3
);
request!(
    RSDP,
    ScalarResponse<u64>,
    0xc5e77b6b397e7b43,
    0x27637845accdcf3c
);
request!(
    BOOT_TIME,
    ScalarResponse<i64>,
    0x502746e184c088aa,
    0xfbc5ec83e6327893
);
#[used]
#[link_section = ".limine_requests"]
static MODULE: ModuleRequest = ModuleRequest {
    request: Request::new(0x3e7e279702be32af, 0xca1c4f3bd1280cee),
    internal_module_count: 0,
    internal_modules: ptr::null(),
};
#[used]
#[link_section = ".limine_requests"]
static MP: MpRequest = MpRequest {
    request: Request::new(0x95a67b819a1b857e, 0xa0b61b723b6a73e0),
    flags: 1,
};
#[used]
#[link_section = ".limine_requests_end_marker"]
static END: [u64; 2] = [0xadc0e0531bb10d03, 0x9572709f31764c62];

pub(super) unsafe fn modules() -> Option<&'static ListResponse<File>> {
    MODULE.request.response()
}

pub(super) unsafe fn mp_response() -> Option<&'static MpResponse> {
    MP.request.response()
}
#[no_mangle]
pub unsafe extern "C" fn hal_rsdp_address() -> u64 {
    RSDP.response().map_or(0, |p| p.value)
}
#[no_mangle]
pub unsafe extern "C" fn hal_boot_epoch_seconds() -> i64 {
    BOOT_TIME.response().map_or(-1, |p| p.value)
}

const _: () = {
    assert!(
        size_of::<Request<FileResponse>>() == 48
            && offset_of!(Request<FileResponse>, response) == 40
    );
    assert!(
        size_of::<ModuleRequest>() == 64 && offset_of!(ModuleRequest, internal_module_count) == 48
    );
    assert!(size_of::<MpRequest>() == 56 && offset_of!(MpRequest, flags) == 48);
    assert!(size_of::<ListResponse<File>>() == 24 && offset_of!(ListResponse<File>, entries) == 16);
    assert!(size_of::<MemoryMapEntry>() == 24 && size_of::<FileResponse>() == 16);
    assert!(
        size_of::<Uuid>() == 16
            && size_of::<File>() == 112
            && offset_of!(File, gpt_disk_uuid) == 64
            && offset_of!(File, gpt_part_uuid) == 80
    );
    assert!(size_of::<MpResponse>() == 32 && offset_of!(MpResponse, cpus) == 24);
    assert!(
        size_of::<MpInfo>() == 32
            && offset_of!(MpInfo, goto_address) == 16
            && offset_of!(MpInfo, extra) == 24
    );
    assert!(size_of::<ScalarResponse<u64>>() == 16 && offset_of!(ScalarResponse<u64>, value) == 8);
};

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_request_revisions_and_ids() {
        let expected = [
            (
                [0x9d5827dcd881dd75, 0xa3148604f6fab11b],
                FRAMEBUFFER.id,
                FRAMEBUFFER.revision,
            ),
            (
                [0xad97e90e83f1ed67, 0x31eb5d1c5ff23b69],
                KERNEL_FILE.id,
                KERNEL_FILE.revision,
            ),
            (
                [0x48dcf1cb8ad2b852, 0x63984e959a98244b],
                HHDM.id,
                HHDM.revision,
            ),
            (
                [0x67cf3d9d378a806f, 0xe304acdfc50c3c62],
                MEMMAP.id,
                MEMMAP.revision,
            ),
            (
                [0x8c2f75d90bef28a8, 0x7045a4688eac00c3],
                FIRMWARE.id,
                FIRMWARE.revision,
            ),
            (
                [0xc5e77b6b397e7b43, 0x27637845accdcf3c],
                RSDP.id,
                RSDP.revision,
            ),
            (
                [0x502746e184c088aa, 0xfbc5ec83e6327893],
                BOOT_TIME.id,
                BOOT_TIME.revision,
            ),
            (
                [0x3e7e279702be32af, 0xca1c4f3bd1280cee],
                MODULE.request.id,
                MODULE.request.revision,
            ),
            (
                [0x95a67b819a1b857e, 0xa0b61b723b6a73e0],
                MP.request.id,
                MP.request.revision,
            ),
        ];
        for (pair, id, revision) in expected {
            assert_eq!(id[..2], [0xc7b1dd30df4c8b88, 0x0a82e883a194f07b]);
            assert_eq!(id[2..], pair);
            assert_eq!(revision, 0);
        }
        assert_eq!(MP.flags, 1);
        assert_eq!(MODULE.internal_module_count, 0);
        unsafe {
            assert_eq!(REVISION.0.get().read()[2], 3);
            assert!(mp_response().is_none());
            assert_eq!(hal_rsdp_address(), 0);
            assert_eq!(hal_boot_epoch_seconds(), -1);
        }
    }
    #[test]
    fn framebuffer_null_list_or_null_first_is_not_a_capability() {
        let empty = ListResponse::<u32> {
            revision: 0,
            count: 0,
            entries: ptr::null(),
        };
        let invalid = ListResponse::<u32> {
            revision: 0,
            count: 1,
            entries: ptr::null(),
        };
        let absent = [ptr::null::<u32>()];
        let null_first = ListResponse {
            revision: 0,
            count: 1,
            entries: absent.as_ptr(),
        };
        let value = 42u32;
        let present = [&value as *const u32];
        let ok = ListResponse {
            revision: 0,
            count: 1,
            entries: present.as_ptr(),
        };
        unsafe {
            assert!(
                empty.first().is_null()
                    && invalid.first().is_null()
                    && null_first.first().is_null()
            );
            assert_eq!(ok.first(), &value as *const u32);
        }
    }
    #[test]
    fn gpt_identity_preserves_little_endian_fields() {
        let uuid = Uuid {
            a: 0x12345678,
            b: 0x9abc,
            c: 0xdef0,
            d: [1, 2, 3, 4, 5, 6, 7, 8],
        };
        assert_eq!(
            uuid.gpt_bytes(),
            [0x78, 0x56, 0x34, 0x12, 0xbc, 0x9a, 0xf0, 0xde, 1, 2, 3, 4, 5, 6, 7, 8]
        );
    }
}

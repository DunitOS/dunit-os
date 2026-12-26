use crate::sync::{OnceCell, SpinLock};
use alloc::string::String;
use alloc::vec::Vec;

use crate::initrd_archive as archive;
pub use archive::LoadError;

/// The HAL uses the same signature to identify the module at handoff.
#[no_mangle]
pub static DUNIT_INITRD_MAGIC: [u8; 8] = archive::MAGIC;

/// One file unpacked from the initrd archive. `data` is a zero-copy slice into
/// the Limine module memory (see `parse_module`); it is never heap-copied here.
#[derive(Debug)]
pub struct InitrdFile {
    pub name: String,
    pub data: &'static [u8],
}

pub struct Initrd {
    files: Vec<InitrdFile>,
}

impl Initrd {
    pub const fn new() -> Self {
        Self { files: Vec::new() }
    }

    /// Every file in the archive, in packed (path-sorted) order. The VFS walks
    /// this to populate the root MemFS without the kernel knowing any app or
    /// asset name — the paths come entirely from the archive.
    pub fn entries(&self) -> &[InitrdFile] {
        &self.files
    }

    pub fn file_count(&self) -> usize {
        self.files.len()
    }
}

/// Limine module pointer+length, handed over by the architecture boot shim.
/// The address is an HHDM virtual address; ARM validates the complete reserved
/// module extent and translation before publishing it here.
///
/// Limine places boot modules in memmap type 6 ("kernel and modules") memory,
/// which the PMM never reclaims (it only frees type-0 usable regions, see
/// memory/pmm.rs and the ARM boot memory handoff). The module therefore lives
/// for the kernel's whole lifetime,
/// so slices into it are sound to hand out as `&'static [u8]` — exactly the
/// pattern `storage::installer::payload()` already relies on.
static MODULE: OnceCell<(usize, usize)> = OnceCell::new();

pub fn set_module(ptr: *const u8, len: usize) {
    assert!(
        MODULE.set((ptr as usize, len)).is_ok(),
        "initrd module already published"
    );
}

static INITRD_INSTANCE: OnceCell<Result<Initrd, LoadError>> = OnceCell::new();
static INITRD_INIT: SpinLock<()> = SpinLock::new(());

fn parse_module() -> Result<Initrd, LoadError> {
    let &(ptr, len) = MODULE.get().ok_or(LoadError::MissingModule)?;
    if ptr == 0 {
        return Err(LoadError::MissingModule);
    }
    // SAFETY: see MODULE docs — module memory is never freed, so a slice of
    // the reported length is valid for 'static.
    let module: &'static [u8] = unsafe { core::slice::from_raw_parts(ptr as *const u8, len) };
    parse_archive(module)
}

fn parse_archive(module: &'static [u8]) -> Result<Initrd, LoadError> {
    let mut initrd = Initrd::new();
    for entry in archive::Entries::new(module)? {
        let entry = entry?;
        initrd.files.push(InitrdFile {
            name: String::from(entry.name),
            data: entry.data,
        });
    }
    Ok(initrd)
}

/// Parse the Limine-loaded initrd archive and return the number of files it
/// yields. Cache the result before VFS populates the root MemFS.
pub fn init() -> Result<usize, LoadError> {
    let _init = INITRD_INIT.lock();
    if INITRD_INSTANCE.get().is_none() {
        assert!(INITRD_INSTANCE.set(parse_module()).is_ok());
    }
    INITRD_INSTANCE
        .get()
        .unwrap()
        .as_ref()
        .map(Initrd::file_count)
        .map_err(|&error| error)
}

/// Number of files currently held by the initrd store, or 0 before init.
pub fn file_count() -> usize {
    get_initrd().map(Initrd::file_count).unwrap_or(0)
}

pub fn get_initrd() -> Option<&'static Initrd> {
    INITRD_INSTANCE.get()?.as_ref().ok()
}

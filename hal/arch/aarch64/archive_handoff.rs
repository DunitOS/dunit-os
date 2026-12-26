//! Select and validate the architecture's immutable Limine module extent.
//! Format parsing and store publication belong to the common `initrd` module.
use limine::{
    memory_map::{Entry, EntryType},
    request::ModuleRequest,
};

#[used]
#[link_section = ".limine_requests"]
static MODULES: ModuleRequest = ModuleRequest::new();

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Error {
    Extent,
    MultipleModules,
}

/// The early bootstrap may have no archive. Only the architecture-selected
/// marker can supply the common store; the complete mapped allocation must
/// be reserved as EXECUTABLE_AND_MODULES and never returned to the PMM.
pub(super) fn root_module(
    memory: &[&Entry],
    hhdm: usize,
    translated: impl Fn(usize, usize, usize) -> bool,
) -> Result<Option<&'static [u8]>, Error> {
    validated_module(b"dunit-root-archive", memory, hhdm, translated)
}

fn validated_module(
    label: &[u8],
    memory: &[&Entry],
    hhdm: usize,
    translated: impl Fn(usize, usize, usize) -> bool,
) -> Result<Option<&'static [u8]>, Error> {
    let Some(response) = MODULES.get_response() else {
        return Ok(None);
    };
    let mut roots = response
        .modules()
        .iter()
        .filter(|module| module.string().to_bytes() == label);
    let Some(module) = roots.next() else {
        return Ok(None);
    };
    if roots.next().is_some() {
        return Err(Error::MultipleModules);
    }

    let va = module.addr() as usize;
    let size = usize::try_from(module.size()).map_err(|_| Error::Extent)?;
    let pa = va.checked_sub(hhdm).ok_or(Error::Extent)?;
    let end = pa.checked_add(size).ok_or(Error::Extent)? as u64;
    if size == 0
        || size > isize::MAX as usize
        || va.checked_add(size).is_none()
        || !memory.iter().any(|entry| {
            entry.entry_type == EntryType::EXECUTABLE_AND_MODULES
                && entry.base <= pa as u64
                && entry
                    .base
                    .checked_add(entry.length)
                    .is_some_and(|limit| limit >= end)
        })
        || !translated(va, pa, size)
    {
        return Err(Error::Extent);
    }
    // The full memory extent and page translations have been checked above;
    // this allocation is reserved throughout the bootstrap lifetime.
    let bytes = unsafe { core::slice::from_raw_parts(va as *const u8, size) };
    Ok(Some(bytes))
}

#[cfg(feature = "arm-el0-probe")]
pub(super) fn probe_module(
    label: &[u8],
    memory: &[&Entry],
    hhdm: usize,
    translated: impl Fn(usize, usize, usize) -> bool,
) -> Result<Option<&'static [u8]>, Error> {
    let found = validated_module(label, memory, hhdm, translated)?;
    if found.is_some_and(|s| s.len() > 4 * 1024 * 1024) {
        return Err(Error::Extent);
    }
    Ok(found)
}

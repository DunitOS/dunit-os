//! Native initial userspace stack serialization, shared by x86_64 and AArch64.
//! No allocator, entropy generation, memory mapping or CPU state. Plan against
//! an unpublished, owned address space; preflight every destination page before
//! the first write. The caller must discard that image on a sink failure.
use crate::exec_limits::{MAX_ITEMS, MAX_ITEM_BYTES};
use core::ops::Range;

const WORD: usize = 8;
const ALIGN: usize = 16;
const PAGE: usize = 4096;
const USER_END: usize = 0x0000_8000_0000_0000;
const AT_PHDR: u64 = 3;
const AT_PHENT: u64 = 4;
const AT_PHNUM: u64 = 5;
const AT_PAGESZ: u64 = 6;
const AT_BASE: u64 = 7;
const AT_ENTRY: u64 = 9;
const AT_SECURE: u64 = 23;
const AT_RANDOM: u64 = 25;
// Dunit-specific additive auxv ABI, x86 verified main mappings only.
pub(crate) const AT_DUNIT_STACK_VERSION: u64 = 0x4455_0000;
pub(crate) const AT_DUNIT_STACK_BASE: u64 = 0x4455_0001;
pub(crate) const AT_DUNIT_STACK_SIZE: u64 = 0x4455_0002;
pub(crate) const AT_DUNIT_STACK_GUARD: u64 = 0x4455_0003;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StackAbi {
    /// x86_64 Rust extern "C" entry has the normal function-entry alignment.
    X86_64,
    /// AAPCS64: SP must be aligned to 16, including at a function entry.
    Aarch64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StackError {
    InvalidBounds,
    InvalidArgument,
    InvalidHeaders,
    #[cfg(any(test, target_arch = "aarch64"))]
    MissingEntropy,
    Exhausted,
}

/// ELF facts provided by the validated image plan; the serializer checks these
/// ranges and table shape but does not parse the executable a second time.
pub(crate) struct StackImage<'a> {
    pub entry: usize,
    pub phent: u16,
    pub phnum: u16,
    pub mapped_phdr: Option<u64>,
    pub header_bytes: &'a [u8],
    pub interpreter_base: Option<usize>,
}

/// Trusted random bytes are distinguished from existing x86 launch ABI
/// compatibility without crypto readiness. Early static ARM no-libc probes
/// can explicitly omit AT_RANDOM; ordinary ARM loading is not enabled.
pub(crate) enum StackRandom<'a> {
    // The early ARM runner lacks a qualified entropy backend; retain the
    // real entropy input for the shared serializer once that backend exists.
    #[cfg_attr(target_arch = "aarch64", allow(dead_code))]
    Trusted(&'a [u8; 16]),
    #[cfg(any(test, target_arch = "x86_64"))]
    BootstrapUntrusted(&'a [u8; 16]),
    #[cfg(any(test, target_arch = "aarch64"))]
    EarlyStaticNoLibc,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct InitialStack {
    pub rsp: usize,
    pub argc: usize,
    pub argv: usize,
    pub envp: usize,
}

#[derive(Clone, Copy)]
struct StringSlot<'a> {
    address: usize,
    bytes: &'a [u8],
}

pub(crate) struct StackPlan<'a> {
    registers: InitialStack,
    stack_top: usize,
    argv: [Option<StringSlot<'a>>; MAX_ITEMS],
    envp: [Option<StringSlot<'a>>; MAX_ITEMS],
    entropy: Option<(usize, &'a [u8; 16])>,
    copied_headers: Option<(usize, &'a [u8])>,
    aux: [(u64, u64); 12],
    aux_count: usize,
    padding: Option<usize>,
}

fn reserve(sp: &mut usize, lower: usize, len: usize, align: usize) -> Result<usize, StackError> {
    let next = sp.checked_sub(len).ok_or(StackError::Exhausted)? & !(align - 1);
    if next < lower {
        return Err(StackError::Exhausted);
    }
    *sp = next;
    Ok(next)
}

/// Planning is write-free, even when a late argument/header is malformed.
/// Freeze borrowed string slices and their destination addresses, avoiding
/// re-parsing or allocation inside the eventual page-writing callbacks.
/// The x86 loader requires the verified-main entry point below.
#[cfg(any(test, target_arch = "aarch64"))]
pub(crate) fn plan<'a, A: AsRef<[u8]>, E: AsRef<[u8]>>(
    stack: Range<usize>,
    abi: StackAbi,
    image: StackImage<'a>,
    argv: &'a [A],
    envp: &'a [E],
    random: StackRandom<'a>,
) -> Result<StackPlan<'a>, StackError> {
    plan_impl(stack, abi, image, argv, envp, random, false)
}

/// Only the native x86 loader calls this after verifying every usable page
/// and the absent lower guard in its unpublished address-space mapping.
pub(crate) fn plan_verified_x86_main<'a, A: AsRef<[u8]>, E: AsRef<[u8]>>(
    stack: Range<usize>,
    image: StackImage<'a>,
    argv: &'a [A],
    envp: &'a [E],
    random: StackRandom<'a>,
) -> Result<StackPlan<'a>, StackError> {
    if stack.start < PAGE * 2 { return Err(StackError::InvalidBounds); }
    plan_impl(stack, StackAbi::X86_64, image, argv, envp, random, true)
}

fn plan_impl<'a, A: AsRef<[u8]>, E: AsRef<[u8]>>(
    stack: Range<usize>,
    abi: StackAbi,
    image: StackImage<'a>,
    argv: &'a [A],
    envp: &'a [E],
    random: StackRandom<'a>,
    publish_verified_main: bool,
) -> Result<StackPlan<'a>, StackError> {
    if stack.start < PAGE
        || stack.end > USER_END
        || stack.start >= stack.end
        || stack.start % PAGE != 0
        || stack.end % PAGE != 0
    {
        return Err(StackError::InvalidBounds);
    }
    if argv.is_empty() || argv.len() > MAX_ITEMS || envp.len() > MAX_ITEMS {
        return Err(StackError::InvalidArgument);
    }
    // ELF64 program headers are 56 bytes each. The source loader already
    // enforces its header count limit; verify the exact supplied table length.
    if image.entry < PAGE
        || image.entry >= USER_END
        || stack.contains(&image.entry)
        || (abi == StackAbi::Aarch64 && image.entry & 3 != 0)
        || image.phent != 56
        || image.phnum == 0
        || (image.phent as usize).checked_mul(image.phnum as usize)
            != Some(image.header_bytes.len())
    {
        return Err(StackError::InvalidHeaders);
    }
    if let Some(base) = image.interpreter_base {
        if base < PAGE || base >= USER_END || stack.contains(&base) || abi == StackAbi::Aarch64 {
            return Err(StackError::InvalidHeaders);
        }
    }
    let entropy_bytes = match random {
        StackRandom::Trusted(bytes) => Some(bytes),
        #[cfg(any(test, target_arch = "x86_64"))]
        StackRandom::BootstrapUntrusted(bytes) if abi == StackAbi::X86_64 => Some(bytes),
        #[cfg(any(test, target_arch = "x86_64"))]
        StackRandom::BootstrapUntrusted(_) => return Err(StackError::InvalidArgument),
        #[cfg(any(test, target_arch = "aarch64"))]
        StackRandom::EarlyStaticNoLibc
            if abi == StackAbi::Aarch64 && image.interpreter_base.is_none() =>
        {
            None
        }
        #[cfg(any(test, target_arch = "aarch64"))]
        StackRandom::EarlyStaticNoLibc => return Err(StackError::MissingEntropy),
    };

    let mut sp = stack.end;
    let mut argv_slots = [None; MAX_ITEMS];
    let mut env_slots = [None; MAX_ITEMS];
    fn strings<'a, T: AsRef<[u8]>>(
        sp: &mut usize,
        lower: usize,
        items: &'a [T],
        slots: &mut [Option<StringSlot<'a>>],
    ) -> Result<(), StackError> {
        for (index, item) in items.iter().enumerate().rev() {
            let bytes = item.as_ref();
            if bytes.len() > MAX_ITEM_BYTES || bytes.contains(&0) {
                return Err(StackError::InvalidArgument);
            }
            let address = reserve(sp, lower, bytes.len() + 1, 1)?;
            slots[index] = Some(StringSlot { address, bytes });
        }
        Ok(())
    }
    strings(&mut sp, stack.start, argv, &mut argv_slots)?;
    strings(&mut sp, stack.start, envp, &mut env_slots)?;

    let entropy = if let Some(bytes) = entropy_bytes {
        Some((reserve(&mut sp, stack.start, bytes.len(), ALIGN)?, bytes))
    } else {
        None
    };
    let (phdr, copied_headers) = match image.mapped_phdr {
        Some(raw) => {
            let address = usize::try_from(raw).map_err(|_| StackError::InvalidHeaders)?;
            let end = address
                .checked_add(image.header_bytes.len())
                .ok_or(StackError::InvalidHeaders)?;
            if address < PAGE || end > USER_END || (address < stack.end && end > stack.start) {
                return Err(StackError::InvalidHeaders);
            }
            (address, None)
        }
        None if abi == StackAbi::X86_64 => {
            let address = reserve(&mut sp, stack.start, image.header_bytes.len(), ALIGN)?;
            (address, Some((address, image.header_bytes)))
        }
        // The validated strict ARM image plan requires a mapped PHDR.
        None => return Err(StackError::InvalidHeaders),
    };
    let mut aux = [(0, 0); 12];
    aux[..6].copy_from_slice(&[
        (AT_PHDR, phdr as u64),
        (AT_PHENT, image.phent as u64),
        (AT_PHNUM, image.phnum as u64),
        (AT_ENTRY, image.entry as u64),
        (AT_PAGESZ, PAGE as u64),
        (AT_SECURE, 0),
    ]);
    let mut aux_count = 6;
    if let Some((address, _)) = entropy {
        aux[aux_count] = (AT_RANDOM, address as u64);
        aux_count += 1;
    }
    if let Some(base) = image.interpreter_base {
        aux[aux_count] = (AT_BASE, base as u64);
        aux_count += 1;
    }
    if publish_verified_main {
        aux[aux_count..aux_count+4].copy_from_slice(&[
            (AT_DUNIT_STACK_VERSION, 1),
            (AT_DUNIT_STACK_BASE, stack.start as u64),
            (AT_DUNIT_STACK_SIZE, (stack.end-stack.start) as u64),
            (AT_DUNIT_STACK_GUARD, PAGE as u64),
        ]);
        aux_count += 4;
    }
    // argc + argv + NULL + envp + NULL + auxv pairs + AT_NULL pair.
    let words = argv.len() + envp.len() + 3 + (aux_count + 1) * 2;
    sp &= !(ALIGN - 1);
    if sp < stack.start {
        return Err(StackError::Exhausted);
    }
    let required = match abi {
        StackAbi::X86_64 => WORD,
        StackAbi::Aarch64 => 0,
    };
    let padding = if (words * WORD) % ALIGN != required {
        Some(reserve(&mut sp, stack.start, WORD, WORD)?)
    } else {
        None
    };
    let rsp = reserve(&mut sp, stack.start, words * WORD, WORD)?;
    if rsp % ALIGN != required {
        return Err(StackError::Exhausted);
    }
    let argv_address = rsp + WORD;
    let env_address = argv_address + (argv.len() + 1) * WORD;

    Ok(StackPlan {
        registers: InitialStack {
            rsp,
            argc: argv.len(),
            argv: argv_address,
            envp: env_address,
        },
        stack_top: stack.end,
        argv: argv_slots,
        envp: env_slots,
        entropy,
        copied_headers,
        aux,
        aux_count,
        padding,
    })
}

impl StackPlan<'_> {
    pub(crate) fn written_range(&self) -> Range<usize> {
        self.registers.rsp..self.stack_top
    }

    /// The preflight callback validates resident writable RAM for the entire
    /// range while the caller owns the detached address space. A failed
    /// preflight produces zero writes. A failed write produces no published
    /// initial context: the caller must destroy this unpublished image.
    pub(crate) fn write_to<S, E>(
        &self,
        sink: &mut S,
        preflight: impl FnOnce(&mut S, Range<usize>) -> Result<(), E>,
        mut write: impl FnMut(&mut S, usize, &[u8]) -> Result<(), E>,
    ) -> Result<InitialStack, E> {
        preflight(sink, self.written_range())?;
        let mut write = |address, bytes: &[u8]| write(sink, address, bytes);
        for slot in self.argv.iter().chain(self.envp.iter()).flatten() {
            if !slot.bytes.is_empty() {
                write(slot.address, slot.bytes)?;
            }
            write(slot.address + slot.bytes.len(), &[0])?;
        }
        if let Some((address, bytes)) = self.entropy {
            write(address, bytes)?;
        }
        if let Some((address, bytes)) = self.copied_headers {
            write(address, bytes)?;
        }
        if let Some(address) = self.padding {
            write(address, &[0; WORD])?;
        }

        let mut at = self.registers.rsp;
        let mut word = |value: u64| -> Result<(), E> {
            write(at, &value.to_le_bytes())?;
            at += WORD;
            Ok(())
        };
        word(self.registers.argc as u64)?;
        for slot in self.argv.iter().flatten() {
            word(slot.address as u64)?;
        }
        word(0)?;
        for slot in self.envp.iter().flatten() {
            word(slot.address as u64)?;
        }
        word(0)?;
        for &(key, value) in &self.aux[..self.aux_count] {
            word(key)?;
            word(value)?;
        }
        word(0)?;
        word(0)?;
        Ok(self.registers)
    }
}

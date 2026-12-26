//! Architecture-neutral control fields of a saved user context. Native frame
//! layout, argument registers, privilege state, SIMD and return instructions
//! stay architecture-owned. This is not a task admission or address validator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct UserLocation {
    pub(crate) pc: u64,
    pub(crate) sp: u64,
}
impl UserLocation {
    pub(crate) const fn new(pc: u64, sp: u64) -> Self {
        Self { pc, sp }
    }
    /// Existing runnable-context presence test, not permission to execute!
    /// User VM ownership, page permissions, architectural range/alignment and
    /// execution lease checks are separate and unchanged.
    pub(crate) const fn has_entry_and_stack(self) -> bool {
        self.pc != 0 && self.sp != 0
    }
}

/// The two architectures can share entry/stack bookkeeping and copying an
/// already-decided native result, without sharing a concrete register image.
/// `set_result_bits` writes an opaque raw word, not a Linux/Dunit syscall
/// decoder and not the kernel-private "return to HAL" control sentinel.
pub(crate) trait UserControlContext {
    fn location(&self) -> UserLocation;
    fn set_location(&mut self, location: UserLocation);
    fn set_result_bits(&mut self, bits: u64);
}

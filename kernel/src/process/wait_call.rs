//! Single-owner storage for one call-scoped wait and its kernel-issued resume.
//! No allocator or user/CPU state is needed to validate these transitions.
use core::num::NonZeroU64;
use crate::native_call::{CallSite, NativeCall};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WaitInvocationId(NonZeroU64);

impl WaitInvocationId {
    pub(super) fn from_raw(value: u64) -> Option<Self> {
        NonZeroU64::new(value).map(Self)
    }

    pub(super) fn raw(self) -> u64 { self.0.get() }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct RestartSite {
    pc: u64,
    rsp: u64,
    args: [u64; 6],
}

impl RestartSite {
    pub(super) fn new(pc: u64, rsp: u64, args: [u64; 6]) -> Self {
        Self { pc, rsp, args }
    }
}

/// Relevant x86-64 registers from the kernel's saved task frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct WaitSyscallFrame {
    pub(super) rax: u64,
    pub(super) rip: u64,
    pub(super) rcx: u64,
    pub(super) rsp: u64,
    pub(super) args: [u64; 6],
}

impl WaitSyscallFrame {
    pub(super) fn restart_site(&self, native_wait_number: u64) -> Option<RestartSite> {
        let call = NativeCall::new(self.rax, self.args);
        if call.number() != native_wait_number {
            return None;
        }
        let site = CallSite::x86_restart(call, self.rip, self.rcx, self.rsp)?;
        Some(RestartSite::new(site.instruction_pc, site.stack, site.call.args()))
    }

    /// Only convert the exact pending asynchronous interruption to a completed
    /// syscall return. A successful detachment hands ownership to the caller.
    pub(super) fn interrupt<T>(
        &mut self, slot: &mut WaitCallSlot<T>, resume: WaitResume,
        native_wait_number: u64, eintr: u64,
    ) -> Option<WaitInvocation<T>> {
        let site = self.restart_site(native_wait_number)?;
        if !resume.matches(site) {
            return None;
        }
        let call = slot.take_matching(resume.id(), site)?;
        self.rip = self.rcx;
        self.rax = eintr;
        Some(call)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct WaitResume {
    id: WaitInvocationId,
    site: RestartSite,
}

impl WaitResume {
    pub(super) fn id(self) -> WaitInvocationId { self.id }

    pub(super) fn matches(self, site: RestartSite) -> bool { self.site == site }
}

pub(crate) struct WaitInvocation<T> {
    id: Option<WaitInvocationId>,
    payload: T,
}

impl<T> WaitInvocation<T> {
    pub(crate) fn new(payload: T) -> Self { Self { id: None, payload } }

    pub(crate) fn payload(&self) -> &T { &self.payload }
}

pub(super) struct WaitCallSlot<T> {
    last_id: u64,
    saved: Option<(WaitResume, WaitInvocation<T>)>,
}

impl<T> WaitCallSlot<T> {
    pub(super) const fn new() -> Self {
        Self { last_id: 0, saved: None }
    }

    pub(super) fn is_some(&self) -> bool { self.saved.is_some() }

    /// Caller supplies the freshly captured, private scheduler context.
    /// Ownership stays in `call` on failure, so an outer scope can drop it.
    pub(super) fn park(
        &mut self,
        site: RestartSite,
        call: &mut Option<WaitInvocation<T>>,
    ) -> bool {
        if self.saved.is_some() {
            return false;
        }
        let Some(candidate) = call.as_ref() else { return false; };
        let id = match candidate.id {
            Some(id) if id.raw() == self.last_id => id,
            Some(_) => return false,
            None => {
                let Some(id) = self.last_id.checked_add(1).and_then(WaitInvocationId::from_raw) else {
                    return false;
                };
                self.last_id = id.raw();
                id
            }
        };
        let mut candidate = call.take().expect("checked callers own their pending wait");
        candidate.id = Some(id);
        self.saved = Some((WaitResume { id, site }, candidate));
        true
    }

    pub(super) fn for_context(&self, site: RestartSite) -> Option<WaitResume> {
        self.saved.as_ref().map(|(resume, _)| *resume).filter(|resume| resume.matches(site))
    }

    /// An actual dispatch admission or signal handback must name the
    /// kernel-issued ID, as well as still being at that call's restart site.
    pub(super) fn take_matching(
        &mut self, id: WaitInvocationId, site: RestartSite,
    ) -> Option<WaitInvocation<T>> {
        (self.for_context(site)?.id() == id).then(|| self.take()).flatten()
    }

    /// A dispatch may abandon its exact continuation. It cannot consume a
    /// replacement, even when that replacement uses the same restart site.
    pub(super) fn abandon(&mut self, id: WaitInvocationId) -> Option<WaitInvocation<T>> {
        (self.saved.as_ref()?.0.id() == id).then(|| self.take()).flatten()
    }

    pub(super) fn take(&mut self) -> Option<WaitInvocation<T>> {
        self.saved.take().map(|(_, call)| call)
    }
}

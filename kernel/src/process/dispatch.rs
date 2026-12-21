//! Dispatch owns hardware backing allocations; no Process borrow crosses IRET.
use super::*;

pub(super) struct KernelStack {
    bytes: Box<[UnsafeCell<u8>]>,
}
// Safe access exposes only an address. Actual stack use is the unsafe HAL's
// responsibility; the bytes may change while immutable ownership is shared.
unsafe impl Sync for KernelStack {}
impl KernelStack {
    pub(super) fn new() -> Self {
        let bytes = (0..DEFAULT_KERNEL_STACK_SIZE)
            .map(|_| UnsafeCell::new(0))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        Self { bytes }
    }
    pub(super) fn top(&self) -> usize {
        (self.bytes.as_ptr() as usize + self.bytes.len()) & !0xf
    }
}

/// Own the active root through HAL and restore the caller before releasing the
/// dispatch lease. Drop also restores the caller on error paths.
pub(super) struct DispatchScope {
    previous_root: usize,
    previous_pid: u64,
    previous_stack: Option<Arc<KernelStack>>,
    _previous_space: Option<Arc<SpinLock<AddressSpace>>>,
    active: Option<Arc<SpinLock<AddressSpace>>>,
    _cpu_bound: core::marker::PhantomData<*mut ()>,
}
impl DispatchScope {
    pub(super) fn new() -> Result<Self, ProcessError> {
        // A live outer HAL escape frame owns the CPU-local syscall scratch,
        // kernel return stack, and user FPU pointer until it hands back.
        if unsafe { crate::hal::syscall_get_escape_active() } != 0 {
            return Err(ProcessError::NotRunnable);
        }
        Ok(Self {
            previous_root: unsafe { crate::memory::vmm::active_root_frame() },
            previous_pid: crate::cpu::runtime().current_pid.load(Ordering::SeqCst),
            previous_stack: with_current_thread(|p| p.kernel_stack.clone()).flatten(),
            _previous_space: active_address_space_pin().or_else(||with_current_process(|p| p.address_space.clone()).flatten()),
            active: None,
            _cpu_bound: core::marker::PhantomData,
        })
    }
    unsafe fn enter(&mut self, space: &Arc<SpinLock<AddressSpace>>) {
        let retired = {
            let mapped = space.lock();
            // Refresh the canonical kernel half even when CR3 stays the same.
            crate::memory::vmm::switch_to_root_frame(mapped.root_frame().as_usize());
            let retired = if self.active.as_ref().is_some_and(|old| Arc::ptr_eq(old, space)) {
                None
            } else {
                self.active.replace(space.clone())
            };
            crate::cpu::runtime().active_space.store(Arc::as_ptr(space) as usize, Ordering::Release);
            retired
        };
        // AddressSpace::drop may walk and free every old user page table.
        drop(retired);
    }

    pub(super) fn restore_root(&mut self) {
        drop(self.restore_mapping());
    }

    /// CPL0 hardware interrupts cannot observe or replace the dispatch scope.
    fn restore_mapping(&mut self) -> Option<Arc<SpinLock<AddressSpace>>> {
        let _previous_guard = self._previous_space.as_ref().map(|space| space.lock());
        unsafe {
            crate::memory::vmm::switch_to_root_frame(self.previous_root);
        }
        let previous = self._previous_space.as_ref().map_or(0, |space| Arc::as_ptr(space) as usize);
        crate::cpu::runtime().active_space.store(previous, Ordering::Release);
        self.active.take()
    }
}
impl Drop for DispatchScope {
    fn drop(&mut self) {
        let retired = {
            let retired = self.restore_mapping();
            crate::cpu::runtime().current_pid.store(self.previous_pid, Ordering::SeqCst);
            unsafe {
                if let Some(stack) = &self.previous_stack {
                    crate::hal::syscall_set_kernel_stack_top(stack.top() as u64);
                } else {
                    Process::reset_syscall_stack_policy();
                }
            }
            retired
        };
        drop(retired);
    }
}

pub(super) struct DispatchFrame {
    context: CpuContext,
    wait_resume: Option<wait_context::WaitResume>,
    lease: Option<execution::Lease>,
    fs_base: u64,
    stack: Arc<KernelStack>,
    fpu: Arc<FpuState>,
    address_space: Arc<SpinLock<AddressSpace>>,
}
impl DispatchFrame {
    fn new(
        process: &mut Process,
        address_space: &Arc<SpinLock<AddressSpace>>,
    ) -> Result<Self, ProcessError> {
        if process.is_kernel || process.context.rip == 0 || process.context.rsp == 0 {
            return Err(ProcessError::InvalidUserContext);
        }
        let stack = process
            .kernel_stack
            .clone()
            .ok_or(ProcessError::NoKernelStack)?;
        Ok(Self {
            context: process.context,
            wait_resume: wait_context::restart_site(&process.context)
                .and_then(|site| process.wait_set.for_context(site)),
            lease: None,
            fs_base: process.fs_base,
            stack,
            fpu: process.fpu_state.clone(),
            address_space: address_space.clone(),
        })
    }

    pub(super) fn take_returned_lease(&mut self) -> Option<execution::Lease> {
        self.lease.take()
    }

    /// Exclusive admission is revalidated immediately before touching hardware.
    pub(super) unsafe fn run(&mut self, scope: &mut DispatchScope) -> Result<(), ProcessError> {
        assert!(
            crate::sync::interrupts_enabled(),
            "IRQ masking held across userspace dispatch"
        );
        self.lease.as_mut().ok_or(ProcessError::NotRunnable)?.start()?;
        scope.enter(&self.address_space);
        let running_pid = self.lease.as_ref().expect("dispatch lease").pid();
        let wait_resume = match signal::deliver_before_run(
            running_pid, &mut self.context, &self.fpu, self.wait_resume,
        ) {
            signal::PreRunSignal::Continue => self.wait_resume.filter(|resume| {
                wait_context::restart_site(&self.context).is_some_and(|site| resume.matches(site))
            }),
            signal::PreRunSignal::Delivered => None,
            signal::PreRunSignal::Terminate(sig) => {
                signal::arm_signal_termination(running_pid, sig);
                self.lease.as_mut().expect("dispatch lease").returned();
                crate::cpu::reschedule::returned();
                return Ok(());
            }
        };
        crate::hal::syscall_set_kernel_stack_top(self.stack.top() as u64);
        crate::hal::set_user_fpu_state(self.fpu.0.get().cast::<u8>());
        crate::hal::set_fs_base(self.fs_base);
        #[cfg(feature = "boot-smoke-tests")]
        let sample = scheduler_profile::RunSample::start(self.lease.as_ref().unwrap().sample);
        if let Some(resume) = wait_resume {
            wait_context::arm(resume);
        }
        crate::hal::run_user_context(&self.context as *const CpuContext);
        #[cfg(feature = "boot-smoke-tests")]
        if let Some(sample) = sample {
            sample.finish();
        }
        crate::hal::set_fs_base(0);
        crate::hal::set_user_fpu_state(core::ptr::null_mut());
        Process::reset_syscall_stack_policy();
        if wait_resume.is_some() {
            wait_context::finish_dispatch(running_pid);
        }
        self.lease.as_mut().expect("dispatch lease").returned();
        crate::cpu::reschedule::returned();
        // Scope retains the active root after this frame is released. It
        // switches away before dropping the last root owner, including errors.
        Ok(())
    }
}

pub(super) fn prepare(pid: ProcessId) -> Result<DispatchFrame, ProcessError> {
    let owner = owner_of(pid).ok_or(ProcessError::NoSuchProcess)?;
    if owner == pid {
        // Exec changes the main task's address space and saved context together.
        // Clone the space in the same locked admission transaction; a scheduler
        // racing the old lease must never pair its sampled old root with the
        // newly Ready registers after the lease is released.
        return with_task_record(pid, |process, record| {
            if record.state != ProcessState::Ready { return Err(ProcessError::NotRunnable); }
            let space = process.address_space.as_ref().ok_or(ProcessError::NoAddressSpace)?.clone();
            let mut frame = DispatchFrame::new(process, &space)?;
            frame.lease = Some(execution::Lease::reserve(pid, record)?);
            Ok(frame)
        });
    }
    // A group with a sibling cannot exec. Keep owner and sibling task locks
    // disjoint and allow retirement to invalidate the old owner sample.
    let address_space = current_access::with_process(owner, |process| {
        process.address_space.clone().ok_or_else(|| {
            // Remote retirement may have detached the backing since the
            // scheduler observed Ready. A live owner must still have a root.
            if matches!(process.state, ProcessState::Dead | ProcessState::Reaped) {
                ProcessError::NotRunnable
            } else {
                ProcessError::NoAddressSpace
            }
        })
    })??;
    with_task_record(pid, |process, record| {
        if record.state != ProcessState::Ready { return Err(ProcessError::NotRunnable); }
        let mut frame = DispatchFrame::new(process, &address_space)?;
        frame.lease = Some(execution::Lease::reserve(pid, record)?);
        Ok(frame)
    })
}

#[cfg(feature = "boot-smoke-tests")]
pub fn run_dispatch_pin_smoke() -> bool {
    fn check() -> Result<(), ProcessError> {
        let mut process = Process::new_user(allocate_pid())?;
        let page = process.map_anonymous(0, USER_PAGE_SIZE, true, false, false, true)?;
        process.context.rip = 0x200000;
        process.context.rsp = 0x7fffffffe000;
        let space = process
            .address_space
            .clone()
            .ok_or(ProcessError::NoAddressSpace)?;
        let root = space.lock().root_frame();
        let weak_space = Arc::downgrade(&space);
        let weak_stack = Arc::downgrade(
            process
                .kernel_stack
                .as_ref()
                .ok_or(ProcessError::NoKernelStack)?,
        );
        let weak_fpu = Arc::downgrade(&process.fpu_state);
        let frame = DispatchFrame::new(&mut process, &space)?;
        drop(space);
        drop(process);
        if weak_stack.upgrade().is_none()
            || weak_fpu.upgrade().is_none()
            || weak_space.upgrade().is_none()
        {
            return Err(ProcessError::NoSuchProcess);
        }
        {
            let space = frame.address_space.lock();
            if space.root_frame() != root
                || space
                    .translate_user_page(VirtualAddress(page))
                    .ok()
                    .flatten()
                    .is_none()
            {
                return Err(ProcessError::NoAddressSpace);
            }
        }
        // Exercise the real root-switch/drop path on an error return, without
        // entering synthetic user code.
        let previous_root = unsafe { crate::memory::vmm::active_root_frame() };
        let previous_pid = crate::cpu::runtime().current_pid.load(Ordering::SeqCst);
        let previous_space_pointer=crate::cpu::runtime().active_space.load(Ordering::Acquire);
        fn abort_with_active_root(
            frame: DispatchFrame,
            page:usize,
            weak_stack: &alloc::sync::Weak<KernelStack>,
            weak_fpu: &alloc::sync::Weak<FpuState>,
            weak_space: &alloc::sync::Weak<SpinLock<AddressSpace>>,
        ) -> Result<(), ProcessError> {
            let mut scope = DispatchScope::new()?;
            unsafe {
                scope.enter(&frame.address_space);
            }
            let caller=ProcessId(crate::cpu::runtime().current_pid.load(Ordering::SeqCst));
            crate::cpu::runtime().current_pid.store(0, Ordering::SeqCst);
            drop(frame);
            if weak_stack.upgrade().is_some()
                || weak_fpu.upgrade().is_some()
                || weak_space.upgrade().is_none()
            {
                return Err(ProcessError::NoSuchProcess);
            }
            // Task lookup under this callback would deadlock on the held task
            // mutex. The CPU-owned AS lease must suffice even after Frame drop.
            with_process_mut(caller,|_| {
                crate::syscall::copy_buffer_to_user(page as *mut u8,b"mapping-pin").map_err(|_|ProcessError::InvalidMemoryRange)?;
                let data=crate::syscall::copy_buffer_from_user(page as *const u8,11).map_err(|_|ProcessError::InvalidMemoryRange)?;
                if data.as_slice()!=b"mapping-pin" {return Err(ProcessError::InvalidMemoryRange);}
                Ok(())
            })?;
            Err(ProcessError::NotRunnable) // Scope must restore before retiring the root.
        }
        if abort_with_active_root(frame, page, &weak_stack, &weak_fpu, &weak_space)
            != Err(ProcessError::NotRunnable)
            || unsafe { crate::memory::vmm::active_root_frame() } != previous_root
            || crate::cpu::runtime().current_pid.load(Ordering::SeqCst) != previous_pid
            || weak_space.upgrade().is_some()
            || crate::cpu::runtime().active_space.load(Ordering::Acquire)!=previous_space_pointer
        {
            return Err(ProcessError::NoSuchProcess);
        }
        Ok(())
    }
    if check().is_ok() {
        crate::memory::serial_write("[DISPATCH-PIN] stack/FPU/address-space survive Process drop and reclaim after frame OK\r\n");
        crate::memory::serial_write("[USER-MAPPING] source pin and task-scope copy survive object drop OK\r\n");
        true
    } else {
        false
    }
}

/// The CPU-bound dispatch scope owns this Arc until root/pointer restoration.
/// Only the running CPU accesses this pointer and CPL0 IRQs never dispatch.
/// User copy can therefore pin it without reentering an owner task lock.
pub(crate) fn active_address_space_pin()->Option<Arc<SpinLock<AddressSpace>>> {
    let ptr=crate::cpu::runtime().active_space.load(Ordering::Acquire) as *const SpinLock<AddressSpace>;
    if ptr.is_null() {return None;}
    unsafe {Arc::increment_strong_count(ptr);Some(Arc::from_raw(ptr))}
}

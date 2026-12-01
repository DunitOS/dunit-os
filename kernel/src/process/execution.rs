//! Exclusive execution admission; IRQ/task guards never cross HAL.
use super::*;
use core::marker::PhantomData;

#[path = "execution_state.rs"]
mod state;
pub(super) use state::{State, Ticket};

pub(super) fn group_entered(table: &[ProcessRecord], owner: ProcessId) -> bool {
    table.iter().any(|record| {
        (record.pid == owner || record.owner == Some(owner)) && record.execution.retirement_blocked()
    })
}

pub(super) fn group_cancel_code(table: &[ProcessRecord], pid: ProcessId) -> Option<i32> {
    let index = process_record_index(table, pid)?;
    if let Some(code) = table[index].execution.pending_cancel() {
        return Some(code);
    }
    let owner = table[index].owner?;
    let owner_index = process_record_index(table, owner)?;
    table[owner_index].execution.pending_cancel()
}

pub(super) struct CancelTarget {
    pub(super) owner: ProcessId,
    pub(super) cpu_mask: u64,
    pub(super) pids: [Option<ProcessId>; 32],
    pub(super) count: usize,
    pub(super) overflow: bool,
}

pub(super) fn arm_group_cancel(table: &mut [ProcessRecord], pid: ProcessId, code: i32) -> CancelTarget {
    let mut target = CancelTarget {
        owner: pid,
        cpu_mask: 0,
        pids: [None; 32],
        count: 0,
        overflow: false,
    };
    let Some(index) = process_record_index(table, pid) else {
        return target;
    };
    let is_owner = table[index].owner.is_none();
    target.owner = table[index].owner.unwrap_or(pid);
    for record in table.iter_mut() {
        let matches = if is_owner {
            record.pid == pid || record.owner == Some(pid)
        } else {
            record.pid == pid
        };
        if matches && !record.execution.finalizing()
            && !matches!(record.state, ProcessState::Dead | ProcessState::Reaped)
        {
            record.execution.request_cancel(code);
            if target.count < target.pids.len() {
                target.pids[target.count] = Some(record.pid);
                target.count += 1;
            } else {
                target.overflow = true;
            }
            if let Some(cpu) = record.execution.active_cpu() {
                if cpu < 64 {
                    target.cpu_mask |= 1u64 << cpu;
                }
            }
        }
    }
    target
}

/// Arms cancellation across a process group, wakes parked waiters belonging to
/// that group, and requests a reschedule IPI on any other CPU running a member.
pub(super) fn cancel_group_and_notify(pid: ProcessId, code: i32) -> CancelTarget {
    let target = {
        let mut table = process_table();
        arm_group_cancel(&mut table, pid, code)
    };
    let _ = parking::cancel_waiters(target.owner, &target.pids[..target.count], target.overflow);
    let self_cpu = crate::cpu::index();
    for cpu in 0..64 {
        if cpu != self_cpu && (target.cpu_mask & (1u64 << cpu)) != 0 {
            let _ = crate::cpu::reschedule::request(cpu);
        }
    }
    target
}

/// The Arc pins object identity, the ticket grants a single CPU admission.
/// A lease cannot migrate, even before it has entered HAL.
pub(super) struct Lease {
    pid: ProcessId,
    task: registry::Task,
    ticket: Ticket,
    #[cfg(feature = "boot-smoke-tests")]
    pub(super) sample: scheduler_profile::TaskSample,
    _cpu_bound: PhantomData<*mut ()>,
}
impl Lease {
    pub(super) fn reserve(
        pid: ProcessId,
        record: &mut ProcessRecord,
    ) -> Result<Self, ProcessError> {
        if record.state != ProcessState::Ready {
            return Err(ProcessError::NotRunnable);
        }
        let ticket = record
            .execution
            .reserve(crate::cpu::index())
            .ok_or(ProcessError::NotRunnable)?;
        Ok(Self {
            pid,
            task: record.process.clone().expect("verified task"),
            ticket,
            #[cfg(feature = "boot-smoke-tests")]
            sample: Default::default(),
            _cpu_bound: PhantomData,
        })
    }
    pub(super) fn pid(&self) -> ProcessId {
        self.pid
    }

    pub(super) fn start(&mut self) -> Result<(), ProcessError> {
        let cpu = crate::cpu::index();
        let mut process = self.task.lock();
        let from = {
            let mut table = process_table();
            let index =
                process_record_index(&table, self.pid).ok_or(ProcessError::NoSuchProcess)?;
            registry::verify(&table[index], &self.task)?;
            if let Some(owner) = table[index].owner {
                let owner_index =
                    process_record_index(&table, owner).ok_or(ProcessError::NoSuchProcess)?;
                if matches!(
                    table[owner_index].state,
                    ProcessState::Dead | ProcessState::Reaped
                ) {
                    return Err(ProcessError::NotRunnable);
                }
            }
            if group_cancel_code(&table, self.pid).is_some() {
                return Err(ProcessError::NotRunnable);
            }
            let record = &mut table[index];
            if record.state != ProcessState::Ready
                || !record.execution.start(self.ticket, cpu)
            {
                return Err(ProcessError::NotRunnable);
            }
            let from = record.state;
            record.state = ProcessState::Running;
            record.has_run = true;
            process.state = ProcessState::Running;
            from
        };
        #[cfg(feature = "boot-smoke-tests")]
        if scheduler_profile::active() {
            self.sample = core::mem::take(&mut process.schedule_sample);
            self.sample.last_cpu = process.ready_preference.last_cpu;
        }
        process.ready_preference.last_cpu = Some(cpu);
        process.ready_preference.woken = false;
        drop(process);
        scheduler::remove(self.pid);
        log_process_transition(self.pid, from, ProcessState::Running, "enter-user");
        Ok(())
    }
    pub(super) fn returned(&mut self) {
        let mut table = process_table();
        let index =
            process_record_index(&table, self.pid).expect("entered task retired before HAL return");
        assert!(registry::verify(&table[index], &self.task).is_ok());
        table[index].execution.returned(self.ticket);
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let ready = {
            let mut table = process_table();
            process_record_index(&table, self.pid)
                .map(|index| {
                    let cancelled = group_cancel_code(&table, self.pid).is_some();
                    let record = &mut table[index];
                    // A task that returned Ready from HAL still needs a
                    // dispatcher to consume a cancellation that raced the
                    // return. An abandoned reservation has never entered.
                    let had_entered = record.execution.entered();
                    registry::verify(record, &self.task).is_ok()
                        && record.execution.release(self.ticket)
                        && record.state == ProcessState::Ready
                        && (had_entered || !cancelled)
                })
                .unwrap_or(false)
        };
        if ready {
            let _ = scheduler::enqueue_ready(self.pid);
        }
    }
}

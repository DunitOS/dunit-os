#!/usr/bin/env python3
"""Compile the actual execution state: contended admission and HAL handoff."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from dunit_cli import ROOT


class ExecutionOwnership(unittest.TestCase):
    def test_shared_task_lifecycle(self):
        with tempfile.TemporaryDirectory() as folder:
            binary = Path(folder) / 'task-lifecycle'
            subprocess.run([os.environ.get('RUSTC', 'rustc'), '--edition=2021', '--test',
                            str(ROOT / 'tools/test_task_lifecycle_host.rs'), '-o', str(binary)], check=True)
            subprocess.run([str(binary)], check=True, timeout=30)

    def compile_leases(self, send=False):
        source=(ROOT/'tools/test_execution_host.rs.in').read_text()
        for name,path in [('ARCH','kernel/src/arch/mod.rs'),('ADMISSION','kernel/src/execution_admission.rs'),('LIFECYCLE','kernel/src/task_lifecycle.rs'),('SYNC','kernel/src/sync.rs'),('REGISTRY','kernel/src/process/registry.rs'),
                          ('EXECUTION','kernel/src/process/execution.rs')]:
            source=source.replace('@'+name+'@',json.dumps(str(ROOT/path)))
        source=source.replace('@SEND@','std::thread::spawn(move||drop(lease));' if send else 'drop(lease);')
        with tempfile.TemporaryDirectory() as folder:
            path=Path(folder)/'leases.rs';path.write_text(source)
            result=subprocess.run([os.environ.get('RUSTC','rustc'),'--edition=2021',str(path),'-o',str(path.with_suffix(''))],capture_output=True,text=True)
            if not send and result.returncode==0:
                subprocess.run([str(path.with_suffix(''))],check=True,timeout=30)
            return result

    def test_actual_registry_locks_and_leases(self):
        result=self.compile_leases()
        self.assertEqual(result.returncode,0,result.stderr)

    def test_execution_lease_cannot_migrate(self):
        result=self.compile_leases(send=True)
        self.assertNotEqual(result.returncode,0)
        self.assertIn('cannot be sent between threads',result.stderr)

    def test_shared_admission_without_process_lifecycle(self):
        # The private ARM operator calls this exact no-allocator state. It has
        # no synthetic PID, cancellation or registry record.
        source = r'''
#[path=@ADMISSION@] mod admission;
use admission::Admission;
fn main() {
    let mut slot = Admission::new();
    let stopped = slot.reserve(2).unwrap();
    assert!(!slot.entered() && slot.active_cpu().is_none());
    assert!(slot.release(stopped));
    let next = slot.reserve(2).unwrap();
    assert!(!slot.start(stopped, 2));
    assert!(!slot.release(stopped));
    assert!(!slot.start(next, 3));
    assert!(slot.start(next, 2));
    assert!(slot.entered() && slot.active_cpu() == Some(2));
    assert!(slot.reserve(2).is_none());
    assert!(!slot.release(next));
    assert!(!slot.retire_returned(2));
    assert!(!slot.begin_retirement(None));
    slot.returned(next);
    assert!(slot.entered() && slot.active_cpu().is_none());
    assert!(slot.reserve(3).is_none());
    assert!(!slot.retire_returned(3));
    assert!(!slot.begin_retirement(None));
    assert!(slot.retire_returned(2));
    assert!(!slot.busy());
    let revoked = slot.reserve(1).unwrap();
    assert!(slot.begin_retirement(None));
    assert!(!slot.start(revoked, 1));
    assert!(!slot.release(revoked));
    // Subsequent reentry cannot alias a retired or cancelled generation.
    let resumed = slot.reserve(1).unwrap();
    assert!(slot.start(resumed, 1));
    slot.returned(resumed);
    assert!(slot.begin_retirement(Some(1)));
    assert!(slot.release(resumed));
    assert!(!slot.busy());
    println!("shared owner admission: abandon, reentry, active/returned exclusion, generation and CPU identity OK");
}
'''.replace('@ADMISSION@', json.dumps(str(ROOT/'kernel/src/execution_admission.rs')))
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder)/'admission.rs'
            path.write_text(source)
            subprocess.run([os.environ.get('RUSTC','rustc'),'--edition=2021',str(path),'-o',str(path.with_suffix(''))],check=True)
            subprocess.run([str(path.with_suffix(''))],check=True,timeout=30)

    def test_exclusive_admission_handoff_and_stale_tickets(self):
        source = r'''
#[path=@ADMISSION@] mod execution_admission;
#[path=@LIFECYCLE@] mod task_lifecycle;
#[path=@STATE@] mod state;
use state::State;
use std::sync::{Arc,Mutex,Barrier,atomic::{AtomicUsize,Ordering}};
fn main() {
    let mut state=State::default();
    let old=state.reserve(0).unwrap();
    assert!(state.busy());assert!(!state.entered());
    assert!(!state.start(old,1)); // a reservation cannot migrate
    assert!(!state.retire_returned(0));
    assert!(state.start(old,0));assert!(state.entered());
    assert!(!state.start(old,0)); // one ticket cannot enter twice
    assert!(!state.retire_returned(0)); // active HAL/FPU cannot be retired
    assert!(!state.release(old)); // even the owner cannot release active hardware
    assert!(state.reserve(1).is_none());
    // Ready/Blocked is separate metadata; wake-before-return cannot grant a CPU.
    assert!(state.reserve(0).is_none());
    state.returned(old);assert!(state.busy());assert!(state.entered());
    assert!(state.reserve(1).is_none()); // exit bookkeeping still owns admission
    assert!(!state.retire_returned(1));
    assert!(state.retire_returned(0));assert!(!state.busy());
    let new=state.reserve(0).unwrap();
    assert!(!state.start(old,0));assert!(!state.release(old));
    assert!(state.start(new,0));state.returned(new);assert!(state.release(new));
    let abandoned=state.reserve(3).unwrap();assert!(state.release(abandoned));
    assert!(!state.busy()); // an unused frame does not strand a Ready task

    // Active-CPU tracking and cancellation clearing on finalization entry.
    let active=state.reserve(5).unwrap();
    assert_eq!(state.active_cpu(),None);
    assert!(state.start(active,5));
    assert_eq!(state.active_cpu(),Some(5));
    state.request_cancel(-9);
    state.request_cancel(-15); // sticky first kill code
    assert_eq!(state.pending_cancel(),Some(-9));
    assert!(state.retirement_blocked());
    assert!(!state.retire_cancelled());
    assert!(!state.begin_finalization(None));
    state.returned(active);
    assert_eq!(state.active_cpu(),None);
    assert!(state.begin_finalization(Some(5)));
    assert!(state.finalizing());
    assert_eq!(state.pending_cancel(),None);
    assert!(state.release(active));
    assert!(state.complete_finalization());
    assert!(!state.retirement_blocked());

    let reserved=state.reserve(0).unwrap();
    state.request_cancel(-9);
    assert!(state.begin_finalization(None));
    assert!(!state.start(reserved,0));
    assert!(state.retire_cancelled());
    assert!(state.complete_finalization());

    let owner = state.reserve(0).unwrap();
    assert!(state.start(owner,0));
    state.returned(owner);
    assert!(state.begin_finalization(Some(0)));
    state.defer_group_cleanup();
    assert!(!state.claim_group_cleanup());
    assert!(state.release(owner));
    assert!(!state.complete_finalization());
    state.release_group_dispatch();
    assert!(state.claim_group_cleanup());
    assert!(!state.claim_group_cleanup());
    assert!(state.complete_finalization());

    let state=Arc::new(Mutex::new(State::default()));
    let in_hal=Arc::new(AtomicUsize::new(0));let completed=Arc::new(AtomicUsize::new(0));
    let barrier=Arc::new(Barrier::new(8));
    let workers:Vec<_>=(0..8).map(|cpu| {
        let state=state.clone();let in_hal=in_hal.clone();let completed=completed.clone();let barrier=barrier.clone();
        std::thread::spawn(move|| {
            barrier.wait();
            for _ in 0..1000 {
                let ticket=loop {
                    if let Some(ticket)=state.lock().unwrap().reserve(cpu) { break ticket; }
                    std::thread::yield_now();
                };
                assert!(state.lock().unwrap().start(ticket,cpu));
                assert_eq!(in_hal.fetch_add(1,Ordering::SeqCst),0);
                std::thread::yield_now(); // simulated hardware interval, no metadata lock
                assert_eq!(in_hal.fetch_sub(1,Ordering::SeqCst),1);
                state.lock().unwrap().returned(ticket);
                std::thread::yield_now(); // return bookkeeping still excludes all other CPUs
                assert!(state.lock().unwrap().release(ticket));
                completed.fetch_add(1,Ordering::SeqCst);
            }
        })
    }).collect();
    for worker in workers {worker.join().unwrap();}
    assert_eq!(completed.load(Ordering::SeqCst),8000);assert!(!state.lock().unwrap().busy());
    println!("execution: 8000 exclusive entries, CPU/generation identity, wake-before-return and deferred retirement OK");
}
'''.replace('@STATE@',json.dumps(str(ROOT/'kernel/src/process/execution_state.rs'))).replace('@ADMISSION@',json.dumps(str(ROOT/'kernel/src/execution_admission.rs'))).replace('@LIFECYCLE@',json.dumps(str(ROOT/'kernel/src/task_lifecycle.rs')))
        with tempfile.TemporaryDirectory() as folder:
            path=Path(folder)/'execution.rs';path.write_text(source)
            subprocess.run([os.environ.get('RUSTC','rustc'),'--edition=2021',str(path),'-o',str(path.with_suffix(''))],check=True)
            subprocess.run([str(path.with_suffix(''))],check=True,timeout=30)


if __name__=='__main__':
    unittest.main()

#!/usr/bin/env python3
"""Execution admission/handoff with original hardware, PMM and registry checks."""
from dunit_cli import ROOT
from test_process_registry import manifest as registry_manifest
from test_smp_boot import main as run_native


def manifest(cpus):
    result = registry_manifest(cpus)
    result['required'].append('[TASK-EXECUTION] exclusive admission, return handoff and retirement gates OK')
    result['forbidden'].append('[TASK-EXECUTION] FAIL')
    result['required'].append('[PARKING] checkpoint, stale wake and registration identity OK')
    result['forbidden'].append('[PARKING] FAIL')
    result['required'].append('[IPC-LOCK] bounded FIFO, attachment identity and cleanup OK')
    result['forbidden'].append('[IPC-LOCK] FAIL')
    if cpus > 1:
        result['required'].append('[REMOTE-STOP] AP CPL3 IPI stop, root restore and wait publication OK')
        result['required'].append('[REMOTE-VM] AP CPL3 executes RX then faults after remote NX change OK')
        result['required'].append('[REMOTE-GROUP] owner exit, AP sibling stop and shared backing retirement OK')
        result['required'].append('[REMOTE-MIGRATION] AP handback, BSP GPR/SIMD resume and frame retirement OK')
        result['required'].append('[REMOTE-GROUP] owner exit cancelled a parked AP sibling and cleared its wait OK')
    if cpus > 2:
        result['required'].append('[REMOTE-GROUP] multiple live AP siblings stopped and retired OK')
    return result


if __name__ == '__main__':
    run_native(make_manifest=manifest, output_default=ROOT / 'build/performance/task-execution')

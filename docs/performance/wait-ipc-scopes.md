# Poll, wait-set and attached IPC guard scopes

Poll copies and validates up to 1,024 input records (8 KiB) before the park
transaction. Wait-set prepares its 64-entry request (2 KiB) and result storage
before registration. Both take their notification checkpoint before readiness
probes. A notification between the probe and registration invalidates the
checkpoint; the caller retries instead of sleeping on stale readiness. Wait-set
also retains descriptor generation across restart and retires discarded request
storage outside the task scope.

Attached IPC send copies up to 256 payload bytes before entering the capability
and publication transaction. Failed publication rolls back the inserted handle.
Wake notification and payload retirement run after the transaction. Capability
receive preflights all destinations together under one address-space pin, then
copies and consumes only while the IPC lock still identifies the same head.
This caps the copy to 264 bytes and prevents a stale receiver from changing
output. Poll retains atomic output mapping and copy for up to 8 KiB.

FD receive prefaults output, then takes task → address space → IPC. The task
lock hides the new descriptors until the exact head has been checked and
all destinations have been written. Failure rolls back allocated descriptor
slots while leaving the packet live. Redundant VFS references and the retired
packet are released after the commit guards end. A native test leaves one
free descriptor slot for a two-descriptor packet, observes `ENFILE` with
unchanged output, and successfully retries the same packet after freeing space.

The host regression harness compiles the actual syscall source against test
fixtures and checks guard placement, notification races, descriptor reuse,
receive faults and publication rollback. See
[`tools/test_syscall_wait_scopes.py`](../../tools/test_syscall_wait_scopes.py).
These checks establish structural bounds and ordering. End-to-end IRQ latency,
other copyout scopes, heap behavior in capability and queue operations,
and remote application dispatch remain open.

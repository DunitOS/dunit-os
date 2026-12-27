# Native process launch state v1

The read-only process-owner attestation is an opt-in selector of the existing
AbiQuery syscall (see abi/queries.abi). It does not create an account or UID,
mint a capability, authorize another process, or modify the process record.
The result is ORDINARY only for a registered native userspace owner with an
address space and no system-control privilege. Worker threads read their
owner, never their private thread bookkeeping. The version is explicit;
DENIED, unknown results and errors are never permission to start a framework
requiring an ordinary launch. This is not a general security attestation of
the executable, arguments, inherited environment, or scoped handles.

The legacy privileged terminal is deliberately denied. SpawnArgs creates a
new ordinary process, and exec preserves the owner state. The focused
`tools/launch_state_markers.json` and existing boot smoke run the same
Rust fixture: the privileged owner and its thread both refuse, an ordinary
spawned owner and its thread both attest, invalid versions give EINVAL,
and the ordinary process survives image replacement with its state intact.
The generated C SDK constants are in `dunit/abi_query.h` and the Rust SDK
exports `process_launch_state_v1()`. No old ABI selector or syscall
number changed.

Local x86_64 QEMU 10.0.13 BIOS TCG runs on 1 and 2 vCPUs used the exact
native release kernel ELF SHA-256
`988a410d9d72cefca28ab63412d8ddd65b819303a54a4250da1523b15cba63ff`.
Both succeeded without missing or forbidden markers. A separate actual
QtBase 6.12.1 ordinary child accepted the query, processed a queued callback
and timer, and exited zero; a privileged child was refused. An older
kernel without the selector returned ENOSYS and the same adapter refused
ordinary startup. See the Dunit-PB QtCore candidate for the native source
port and fixture evidence. No claim is made for physical hardware, QtGui,
AArch64 process service, or arbitrary Qt features.

# Private native ARM64 child exit/wait qualification

An explicit private parent selector and child selector load two independent
static VFS ELF images with separate real roots, native frames, descriptor
and cwd owners into the existing bounded task registry. The trusted
qualification loader records the actual parent identity in the child's
registry membership before publishing Ready. It does not expose Spawn,
a global PID table, reparenting, thread-group policy, or a full ARM
scheduler. The private child selector cannot be combined with a peer
selector or a common Fsck grant. Default builds never admit these jobs.

The current selected **Returned** parent authenticates a native WaitProcess
call (existing ABI 16). Requested 0 means any owned child; another ID
selects only the matching child. Live matching ownership gives EAGAIN; no
matching owned child gives ECHILD. The shared first-finished matching
selection and 8-byte little-endian status (kind:i32, code:i32) wire are also
used on production x86, preserving its existing process/Prepared, thread-group,
descriptor cleanup and ABI policy. The private ARM fixture has no
SpawnPrepared continuation or orphan/reparent policy.

Child Exit closes its hardware admission, captures/closes the actual
descriptor owner while terminal cleanup is fenced, and the registry
destroys its real root/frame/cwd. Only after cleanup does a terminal
result become observable by its parent; a generic private reaper cannot
steal it. The selected parent's status destination is validated across
the full 8-byte writable span before selecting the result. The private
BSP scope has no concurrent task or root mutation: copy checked status
into the parent's own address space before consuming the exact still-owned
terminal report. EFAULT does not consume that report. Duplicate or foreign
results are rejected. The parent cannot exit while another child record
remains; a failed qualification closes the scope and retires all backing.

This private copy-before-consume ordering is not a claim that the
production x86 multi-threaded wait is transactional under arbitrary
concurrent mapping mutation. x86 retains its existing preflight,
wait/reap, then final copy ordering; any stronger change requires the
actual x86 user-copy pin/Process ownership protocol, not a private ARM
shortcut.

The independent arm64_child_wait SDK fixtures exercise actual parent
EAGAIN before completion, child no-child ECHILD and parent self/unowned
ECHILD, real per-owner input/cwd/heap and captured output, child
Exit(37), a cross-page and null EFAULT that preserve the child's terminal
result and sentinel bytes, then one real successful any-child Wait
returning the child ID and status {0,37}. Subsequent waits ECHILD;
parent Exit(0). The host verifier compares actual child/parent byte
captures to registry identities, exact status, and retirement/copy/consume
order. No expected app names, PID constants or status code are compiled
into the kernel; the external fixture/host independently verifies them.

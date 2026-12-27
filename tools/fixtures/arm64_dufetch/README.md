# Private native dufetch diagnostic qualification

The normal Dunit SDK dufetch ELF can use local clock, current task identity
and current directory even when complete SystemStats / framebuffer providers
are absent. The native ABI still returns ENOSYS for those queries; no wire
format or global counter is synthesized. The complete x86 renderer keeps its
existing byte-exact ANSI format, and the limited report omits unavailable
resource details explicitly.

Build the actual Minimal dufetch ELF with the AArch64 SDK target and validate
it with `tools/check_userspace_elf.py --arch aarch64`. Then:

```sh
python3 tools/fixtures/arm64_dufetch/make_job.py \
    --dufetch path/to/dufetch.elf --out-dir build/dufetch-job
```

Use the existing private `arm-el0-probe` kernel, the existing registered
EL0 qualification fixture binaries, and `tools/arm64_el0_probe_image.py`
with `--archive build/dufetch-job/root-archive.bin` and
`--static-app build/dufetch-job/selector.txt`.
The explicit **private test expectation** accepts exactly one real
ENOSYS SystemStats and framebuffer query, one native monotonic query,
PID and CWD observations, no stdin reads, no unexpected syscall or stderr,
successful exit and complete existing root/stream retirement. It cannot
request file, volume, peer or child grants. Existing stream and filesystem
test selectors and their acceptance criteria remain unchanged.

The independent host verifier checks the real captured output against the
actual retired task identity and kernel monotonic sample bracket, verifies
limited fields (no fabricated memory, process, network or display facts),
and checks exact bounded return accounting:

```sh
python3 tools/fixtures/arm64_dufetch/verify_log.py \
    path/to/qemu-serial.full.log --out-dir build/dufetch-result
```

Run the ordinary kernel with identical selected module contents and
`default-markers.json` to verify that this private path is not executed.
This is not a production ARM session, scheduler or complete SystemStats
qualification.

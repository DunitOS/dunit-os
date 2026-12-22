# Bounded native crash witness

This developer-only smoke records two intentional faults in an isolated
Dunit guest, one in a PIE and one in its directly linked DSO. It is not a
general crash collector and does not read stack or application data. No
kernel, ABI, image default or loader policy changes are needed.

```sh
python3 tools/prepare_native_crash_buildid.py \
  --sysroot "$DUNIT_SYSROOT" --llvm-bin "$LLVM_BIN" --output "$CRASH_OUTPUT"
python3 tools/qemu_test.py --build --image-profile full --accel tcg \
  --markers-file tools/native_crash_buildid_markers.json \
  --initrd-overlay "$CRASH_OUTPUT/overlay" --workdir "$CRASH_RUN"
python3 tools/report_native_crash_buildid.py \
  --serial-log "$CRASH_RUN/qemu-serial.full.log" \
  --overlay "$CRASH_OUTPUT/overlay"
```

Use a separate guest boot with the supplied marker file: the two invalid
opcodes are expected only in these disposable probes. Each probe reports
exactly one pair of mapped GNU build IDs and load biases. The report
requires one kernel fault for each reported PID, the matching terminal
fault status, and clean VFS handles. It rejects further faults after
terminal readiness. A subsequent stock `exit_test` must run and exit
with its expected status and clean handles.

The offline report checks the IDs of the exact native ELF inputs, resolves
the fault address into a unique file-backed executable segment, and asks
`addr2line` for the expected witness symbol. Stable JSON contains the
module-relative ELF address, build IDs, artifact SHA-256 digests and
recovery result, not raw logs, register dumps, host paths or relocated
addresses. The reader limits input sizes and checks GNU note layout.
An application line on stdout cannot supply the kernel fault or exit
record. IDs identify these fixture builds, not a publisher or the origin
of a log. This is not a backtrace, persistent crash logging, a debug stub
or physical hardware qualification.

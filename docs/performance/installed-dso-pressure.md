# Installed System DSO pressure workload

This opt-in experiment reuses the C payload pattern from the old
`/persist/disk-pressure` test but runs entirely from the installed read-only
System. It does not change installed payloads, the production loader, Minimal
Live, or the ESP recovery archive.

## Reproduce

Build the ordinary installed Minimal inputs and the pinned musl add-on:

```sh
make iso-minimal INSTALLED_SYSTEM_V1=1
make installed-native-c
python3 tools/test_installed_dso_pressure_host.py
python3 tools/test_installed_dso_pressure.py --validate-artifacts
python3 tools/test_installed_dso_pressure.py --functional --pair
python3 tools/test_installed_dso_pressure.py --accel kvm --repeats 5 --pair
```

The functional mode runs one TCG boot per condition; it does not qualify a
benchmark series. Use a fixed KVM host for measured series with at least five
fresh boots per condition. TCG and KVM results are separate. The lane uses
OVMF, Q35/AHCI, four configured vCPUs, 512 MiB of RAM, v3 Data and no network
device. Save the run directory: it contains the exact IDs and conditions, raw
serial, QEMU/clock/topology metadata, artifact and image hashes, aggregate QMP
block I/O counters, phase timings and per-condition median/range/MAD. The test
uses new, disposable regular-file images.

### Separate BIOS/AHCI supplement

```sh
python3 tools/test_installed_dso_pressure.py --firmware bios --accel kvm
```

This explicitly uses QEMU's default PC BIOS instead of OVMF pflash, with a
required `[BOOT] firmware=BIOS` guest witness and the exact QEMU version
recorded. It schedules all five conditions (including simultaneous release),
five fresh boots each, and writes under the separate `bios-ahci-kvm` child of
the workdir. It has no functional shortcut or automatic firmware retry. The
first failure leaves that series incomplete. It does not modify the strict
UEFI default or allow one firmware's rows into the other's measurements.

Use BIOS only for a within-firmware comparison of same-node versus
distinct-node memory usage. PMM reports global free pages, not an exact RSS
or a speed result. A complete BIOS series cannot fill the strict UEFI report
gap left by intermittent pre-workload boot failures; their cause is not
established.

### Observed supplemental BIOS result

The command above passed 25/25 fresh boots, with five repetitions per
treatment in rotating order. The production base was `014b4e9` with pinned
Dunit musl `78efb09d`. QEMU 11.1.4 used its default BIOS with KVM, Q35/AHCI,
four online vCPUs available for dispatch, 512 MiB RAM, v3 Data and no NIC. The guest
reported a 10 ns HPET clock resolution. All 15 pressure boots verified that
256 MiB was resident and reclaimed as required; System and the ESP remained
unchanged.

The table reports decreases in **global guest PMM free memory**, in KiB.
Every value shown had the same minimum, median and maximum across its five
repetitions (MAD 0 KiB). Each second-gate value is the additional decrease
after the first worker was ready. “Post-prime” is the second pair in the
same VM; no host cache was flushed.

| DSO nodes, load, release | Guest-cold second gate | Guest-cold both | Post-prime second gate | Post-prime both |
| --- | ---: | ---: | ---: | ---: |
| Same, idle, serial | 8 | 2,072 | 8 | 16 |
| Distinct, idle, serial | 2,064 | 4,128 | 8 | 16 |
| Same, pressure, serial | 8 | 2,072 | 8 | 16 |
| Distinct, pressure, serial | 2,064 | 4,128 | 8 | 16 |
| Same, pressure, simultaneous | Not attributed | 2,072 | Not attributed | 16 |

In both serial cold conditions, the distinct-node control used 2,056 KiB
more than the same-node case (514 guest pages); the post-prime difference
was zero. This is a BIOS-only PMM observation, not process RSS or a speed
comparison. The separate UEFI series remain incomplete after pre-kernel
boot timeouts, including one after six of 25 boots. The diagnostic replay
was not counted as a measurement.

## What is compared

The hold-at-barrier cases compare two workers loading the same DSO path with
two workers loading byte-identical DSOs at two different V2 nodes. The
runner checks the node records, separate extents and exact compiled bytes.
Each worker validates the pathname using `dladdr` and hashes both the main
ELF and DSO's 2 MiB read-only payloads. Both remain live until the second
measurement and must exit successfully. With `--pair`, a separate treatment
releases both workers' load gates before awaiting either result. It does not
attribute the first allocation to a particular worker or prove parallel
execution. Check observed dispatch CPU count.

Each condition includes the first pair from a new VM (`guest-cold`) and a
second pair after reaping the first pair (`post-prime`). No guest probe
reads the DSO payload before the first pair; ordinary boot, loader metadata
reads and host caching still happen. Host caches are not cleared, and
`post-prime` does not assume that every DSO page stayed cached. Conditions
alternate in a fixed order. The pressure row faults in a fixed 256 MiB of
anonymous memory, checks its contents and holds it through both pairs.
It fails rather than silently reducing pressure when 64 MiB of headroom is
unavailable, and checks reclamation after unmapping.

Monotonic guest time measures pair startup through both ELF hashes, and the
DSO phase through both DSO hashes. The serial release also records the first
DSO independently and includes a PMM snapshot between gates. PMM snapshots
are global free frames, not process RSS or exact attribution. Use the
different-node control when interpreting the second allocation delta. QMP
block counts cover the full command, not individual phases or page-cache
hits. Main ELF and interpreter are still eagerly loaded. No speedup, RSS,
physical durability, P2 closure, or OP8 closure is claimed by this workload.

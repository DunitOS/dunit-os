# Compact Installed DWM proof

This opt-in profile is for fresh, controlled regular images only. It is not
the stock DWM release, a migration, Secure Boot, or evidence that the full
desktop or any physical machine is supported. Stock Live and installed
Terminal still use their original profiles. GPT/CRC and a pinned DunitFS
origin establish consistency and routing, not disk payload authenticity.

```sh
# Use a new disposable path. Never point this command at a real device.
python3 tools/install_disk.py /absolute/scratch/compact.img \
  --profile minimal --disk-root --installed-system-v1 --installed-dwm-v1 \
  --yes-i-know-this-erases-the-disk
```

The compact image adds **Dunit Minimal - Installed DWM (compact)** ahead of
**Dunit Minimal - Installed** and **Dunit Minimal - Archive Recovery** in
Limine. The new first entry becomes its timeout default; the other two entries
remain selectable with the arrow keys and Enter. Their stanzas and the rescue
archive bytes are unchanged within a build. Without the new flag there is
no graphical entry. Compact requires System v2 **and** Data v2; it rejects
either v3 opt-in and the installed Native-C add-on. Ordinary Installed Minimal
keeps its existing v3 options. Already-existing images and the Minimal Live
archive do not change.

## What is allowed

The installed-session boot selects its System by existing GPT identity,
validates both volumes and seals System read-only, then verifies a bounded static
`/system/bin/gui_server` from that exact System before publication. Only the
prepared process identity can acquire the two existing exclusive display and
input master handles, and owner checks still apply to scanout and input. The
compositor uses fixed software presentation. Ordinary app spawns have no
additional rights; spawning an identical binary with an identical flag is
not the kernel's boot launch. There is no NetRoot, raw disk/IO, administrative
grant, new syscall, wire or handle type. The kernel terminal does not drain
keyboard input while the compact compositor is running.

The compact compositor loads one immutable System document, two native local
apps (Terminal with `/system/bin/dsh` and Calculator), the stock wallpaper
and logo, two licensed fonts, selected styles and two licensed icons. The
payload intentionally omits the stock full startup set, unselected apps,
optional Lua programs, network/boot services, custom icon archives, debug
peers, extra toolchains and SDKs. There is no fallback from compact resources
to an archive or editable Data configuration. The installed root still has
read-only System, the existing writable Data aliases, and volatile run/tmp.

## Recorded software qualification

The merged candidate based on `3ae0d32` passed three BIOS/AHCI QEMU TCG
scenes with a fresh v2/v2 disk and unchanged protected partition bytes.
The graphical scene verifies Calculator **0 → 7** by pointer, two distinct
Terminal command/result pairs by keyboard, and display/input **EPERM** for
the ordinary same-path child while the original seat keeps working. A
missing layout enters exact Archive Recovery with no installed shell; a
packaged configuration fault after acquisition retires both seat leases,
exits 1 and never falls back from the published root.

That build used 55 of 64 System records and 22,417 payload blocks plus 98
metadata blocks of the existing 32 MiB System partition. Its Compact ESP
rescue matched ordinary Installed Minimal rescue byte for byte from the
same build. The separate ordinary Terminal and explicit Archive Recovery
menu controls also passed on the earlier compact candidate. The later
opt-in scanout instrumentation was checked separately on host: the
packaged Compact profile leaves these diagnostics off and preserves the
same software presentation calls. The guest record is for `3ae0d32` plus
the Compact changes, not a later kernel build.

## Reproducing the software gate

- Run `python3 tools/test_installed_system_image.py`, the file-cap/storage
  host harness and the existing ABI/GUI/config contracts. Verify the exact
  static ELFs and asset hashes actually formatted, record/sector budget, and
  unchanged rescue archive hash.
- Use `tools/qemu_test.py --disk ... --disk-bus ahci --accel tcg
  --qmp-transport stdio` for controlled software checks. Require the exact
  compact root, successful composed frames of both native applications, real
  keyboard input to the Terminal, and pointer input to the Calculator.
- From the installed Terminal window, launch
  `/system/bin/gui_server --installed-dwm-v1` as an ordinary child. Verify
  both existing acquire calls return EPERM and the original compositor keeps
  composing. Do not equate lease contention with a permission denial.
- Verify that a missing compact boot marker falls back to unchanged rescue.
  Separately, a disposable valid layout whose compositor rejects its packaged
  resources after acquiring the seat must report
  `[INSTALLED-DWM] compositor seat retired` and stop without switching the
  published root back to the archive. Boot the other menu choices as separate
  controls and compare read-only System before/after. The stop check does not
  promise cleanup of already-running ordinary client/PTY descendants; the
  existing desktop protocol does not provide a clean logout handshake here.

These gates do not establish full M5/P2, the entire firmware/bus matrix,
networking, GPU modesetting, authenticated installation, or bare-metal support.

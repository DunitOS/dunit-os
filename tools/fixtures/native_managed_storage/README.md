# Private managed Data storage fixture

This opt-in test exercises a boot-scoped DunitFS mutation domain on a real
installed SessionV1 disk. It is not a PBC service or a public ACL facility.
Normal builds have no managed domain configured. No userspace ABI or disk
format was added.

Build the x86-64 kernel with the private Cargo feature
`private-managed-storage-fixture`, link and validate the resulting ELF using
the normal kernel tooling. Build this fixture with the normal static
userspace target (core/alloc). Obtain an existing validated native fsck.dunit
ELF and the ordinary minimal rescue archive, and use the exact Limine host
tool and boot assets for that build. The fixture accepts only a new regular
disk image in a new private directory, not a physical target.

```sh
rustc --edition=2021 tools/fixtures/native_pbc/gpt_fixture.rs -o <work>/gpt_fixture
python3 tools/fixtures/native_managed_storage/make_fixture.py \
  --gpt-writer <work>/gpt_fixture --kernel <feature-kernel.elf> \
  --init-elf <native_managed_storage> --fsck-elf <fsck_dunit> \
  --rescue-archive <initrd.img> --limine-dir <limine> --out-dir <new-work>
# Use absolute paths; QEMU runs in a separate workdir.
python3 tools/qemu_test.py --disk <new-work>/installed.img --disk-bus ahci \
  --accel tcg --cpus 2 --mem 512M --qmp-transport stdio \
  --markers-file <new-work>/stage-markers.json --workdir <new-work>/stage-run \
  --boot-timeout 180 --timeout 420 --settle 1 --json
# Reboot the same disk using reopen-markers.json and a fresh workdir.
```

The immutable fixture marker configures a backend-relative directory before
the Data aliases are published. Init receives one scoped capability,
transfers an attenuated read/write handle to an ordinary worker, and closes
its own handle. Path-based mutation via both aliases, readonly-capability
creation, ordinary parent delegation, and cross-domain move are refused.
An independent ungranted process reads the bytes but cannot mutate them.
The existing native filesystem checker runs before init exits. Reopening the
same disk verifies the persisted bytes with no further changes.

Actual x86-64 BIOS/AHCI/TCG run (2027-01-01): initial stage and same-disk
reopen both passed all markers, init/worker/probe/fsck exit 0. Both fsck runs
reported generation 4, both superblocks and slot CRC valid, 4/4 nodes clean,
zero issues. System and ESP partition SHA-256 remained unchanged from the
fixture baseline; Data partition SHA-256 remained unchanged across reopen.
The feature-off release kernel linked and passed its ELF validator; the
existing file-capability host suite including managed backend cases passed
84/84 tests.

Feature kernel SHA-256:
`1d59be91cbc9f5e266cab8b89a9ed3b1b08937df8726a312e4fc3a60cd2d5d4c`.
Fixture ELF SHA-256:
`877f4c9abc371c67faba742732129163551360283c982c862f0bd479282b8cc9`.

This does not prove a native PBC service, package execution isolation, real
hardware, UEFI, sudden-power-loss durability, or active system generation
switching. The production integration remains separate.

# Native PBC transactions in a private managed Data domain

This is the actual PBC executable, rather than a synthetic journal writer,
exercised by the private installed SessionV1 fixture. The root is
`var/managed-test` in the Data backend and is visible read-only to ordinary
applications. The immutable fixture marker and feature-enabled kernel grant
one capability to fixture init. Init dispatches a single ordinary PBC worker
at a time, attenuates and transfers a store grant (and, for staging, separate
read-only source/review grants), waits for its exit, and closes all grants.

The worker accepts `--managed-once INIT_PID ROOT COMMAND ...` using an existing
attached IPC handshake. It validates the sender, exact rights and root
identity, checks the ambient mutation fence, requires input outside the
store, and performs writes only through the granted directory. The operation
uses the existing stage validation, journal publication and rollback logic.
This protocol requires a trusted supervisor; simply launching PBC does not
grant authority. Existing developer commands remain restricted to direct
children of /persist; the protected root is a nested separate domain.

`--managed-current ROOT CONTROL HEAD` is a read-only check using an explicit
trusted head pin. Ordinary applications may read the store without receiving
the write capability. No OS-generation activation, package execution,
publisher trust, native source builder, or production init configuration is
implemented here.

Build the current native PBC executable, this static test init and the
private-managed-storage-fixture kernel, as described in the adjacent
native_managed_storage fixture. Use the existing native fsck and rescue
archive and the real GPT writer. All paths refer to a new disposable image.

```sh
python3 tools/fixtures/native_managed_pbc/make_fixture.py \
  --gpt-writer <work>/gpt_fixture --kernel <feature-kernel.elf> \
  --init-elf <native_managed_pbc> --pbc-elf <pbc> --fsck-elf <fsck_dunit> \
  --rescue-archive <initrd.img> --limine-dir <limine> --out-dir <new-work>
python3 tools/qemu_test.py --disk <new-work>/installed.img --disk-bus ahci \
  --accel tcg --cpus 2 --mem 512M --qmp-transport stdio \
  --markers-file <new-work>/stage-markers.json --workdir <new-work>/stage-run \
  --boot-timeout 180 --timeout 420 --settle 1 --json > <new-work>/stage.json
python3 tools/fixtures/native_managed_pbc/check_fixture.py <new-work> stage
# Same disk, new workdir, reopen-markers.json and reopen.json; then:
python3 tools/fixtures/native_managed_pbc/check_fixture.py <new-work> reopen
```

Actual 2027-01-01 x86-64 BIOS/AHCI/TCG result: both installed QEMU sessions
passed. Incorrect root and attenuated-rights grants, bad manifest, destination
collision and stale head were refused; the manager copied fresh A and B
stages, selected A→B→A, verified original bytes and released its grants.
An independent ungranted process read and verified content but failed all
tested write/delete/truncate/create/delegation operations via both aliases.
The same image reopened with the pinned final head. Native fsck returned
generation 27, both headers and CRC valid, 31/31 nodes, no issues on both
boots. Independent offline inspection verified all three committed record
hashes, no pending record, immutable ESP/System, and byte-identical Data
across read-only reopen. The existing ordinary 24-command generation gate
also passed after the refactor, including offline verification of its ten
records and clean generation 12.

PBC ELF SHA-256 `0feb49e21912b062a219e0e1008c9ee6a4d783d520f47988acfab72e8a02091b`.
Fixture init ELF SHA-256 `e40e2af8ed3cb461f73ce00d3967af1d3d623f02c6864e02154bcd09c34588bf`.

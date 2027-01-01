# Installed protected PBC terminal profile

The ordinary installed Minimal terminal now has an explicit
`--installed-pbc-v1` option for a fresh regular image, stock System v2 and
Data v3. It is not enabled for Live/Rescue, legacy, compact DWM, native-C,
expanded System or physical devices. No ABI or filesystem format is added.

The immutable System marker declares one generic backend-relative root.
The kernel configures and seals that existing Data directory before exposing
the namespace, grants only the suspended ordinary init, and refuses legacy,
default writable mounting of the marker-bearing System, and a managed DWM
session. Kernel code does not know PBC's application name. The selected
read-only System is a local boot trust anchor, not a publisher signature.

The installed init checks the exact PBC policy and grant identity. It creates
an unnamed nonblocking CLOEXEC local-packet pair, explicitly duplicates only
the operator endpoint into the sealed System DSH, and retains the other.
Ordinary children do not inherit that endpoint; global PID messages are not
a request path. The endpoint authorizes the installed operator process, not
a user account or a cryptographically authenticated remote principal.

DSH commands send bounded private userspace requests. Init serializes actual
PBC one-shot workers, transferring only the store RW handle without TRANSFER
and separate read grants for staging inputs under the fixed PBC inbox.
The root is `/persist/var/pbc` (alias `/var/pbc`); ordinary path writes are
refused and reads are allowed. The source inbox is distinct:
`/persist/var/pbc-inbox/INPUT/{packages,review.json}`.

```
pbc init
pbc stage INPUT pbc-stage-NAME MANIFEST_PIN
pbc select pbc-stage-NAME MANIFEST_PIN HEAD
pbc rollback pbc-stage-NAME MANIFEST_PIN HEAD
pbc current HEAD
pbc reconcile BEFORE AFTER
```

All pins are obtained independently; a failure/uncertain result is not
automatically retried. The selected journal remains inert candidate data,
not a boot or application activation. Networking, native source building,
publisher authenticity, high-water and OS release generation activation are
separate requirements.

## Actual production-path test

Build the feature-off kernel, real init, DSH, PBC and existing Minimal
programs (the normal installed PBC build includes PBC but not in rescue).
The fixture uses the actual installed System profile loader, actual GPT
writer and official format/ESP checks, with only two inert inbox trees
seeded in a new disposable regular image. No replacement fixture init is used.

```sh
python3 tools/fixtures/native_pbc_production/make_fixture.py \
  --gpt-writer <work>/gpt_fixture --kernel <feature-off-kernel.elf> \
  --limine-dir <limine> --out-dir <new-work>
python3 tools/qemu_test.py --disk <new-work>/installed.img --disk-bus ahci \
  --accel tcg --cpus 2 --mem 512M --qmp-transport stdio \
  --markers-file <new-work>/stage-markers.json --workdir <new-work>/stage-run \
  --boot-timeout 180 --timeout 720 --cmd-timeout 60 --post-boot-delay 3 \
  --settle 1 --json > <new-work>/stage.json
python3 tools/fixtures/native_pbc_production/check_fixture.py <new-work> stage
# Same disk, new workdir, reopen-markers.json and reopen.json; then:
python3 tools/fixtures/native_pbc_production/check_fixture.py <new-work> reopen
```

Actual 2027-01-01 x86-64 BIOS/AHCI/TCG: 14 operator commands plus four
same-disk reopen commands passed all markers; actual production kernel has
the private fixture feature OFF. Native worker staged A and B, rejected a bad
manifest and stale head, selected A→B→A, DSH ambient create and delete returned
EACCES through both aliases, read original data and ran fsck. Both boots
reported generation 39, 40/40 nodes clean, both superblocks and slot CRC
valid. Independent raw inspection checked all three exact journal records,
four exact payload/review hashes, no denied path or bad candidate, immutable
System and ESP, and byte-identical Data across reopen. Host file-capability
suite 85/85, two grammar tests, two new profile image tests and existing
ordinary profile baseline passed. No physical PC, UEFI, malicious alternate
boot kernel, live package execution or OS activation claim.

Kernel SHA-256 `473f0fc30cfdd23e0d4988bbea90b943a8a5f53c5ed19b1f3985c4ab4c341fab`.
Init SHA-256 `0110d363ac0c8752c2f6609c4532dce59c3a3271df0c31ae51a3d0f415d582f6`.
DSH SHA-256 `d1debb695ab612c17605d4da062620b9371f9adb56e119402aa2d79ba03ac99f`.
PBC SHA-256 `0feb49e21912b062a219e0e1008c9ee6a4d783d520f47988acfab72e8a02091b`.

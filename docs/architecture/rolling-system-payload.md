# Unsigned full System-slot artifacts

The A/B update design requires a full immutable System payload, not a second
Live ISO and not the small compact DWM test profile. The host composer
`tools/build_rolling_system_payload.py` prepares a regular, fresh 256 MiB
DunitFS v3 System image, deterministic gzip, the independently built kernel
and compact rescue archive, and a readable SHA-256 inventory. It neither
installs nor signs an update.

The Minimal payload includes the same sealed installed init, protected PBC
worker and single-interface netd policy as the existing installed-System
loader, with a separate ordinary discovery executable. The DWM payload
requires an explicitly pinned archive from the **verified full DWM release
build**. It preserves stock applications, themes, fonts, assets, SDK and
runtime data. Only the exact Live installer/Welcome and stock boot-authority
roles are removed; the installed init/managed/network policy replaces them.
The exact kernel-prepared compositor is copied into the existing sealed
System location. The ordinary PBC client remains unprivileged.

For a reviewed build with all required installed-system executables and
the separately built worker at `build/pbc-private/pbc`:

```sh
python3 tools/build_rolling_system_payload.py --profile minimal \
  --source-commit <exact-commit> --output build/rolling-minimal
python3 tools/build_rolling_system_payload.py --profile dwm \
  --source-commit <exact-commit> --archive <verified-dwm-archive> \
  --archive-sha256 <exact-digest> --output build/rolling-dwm
```

The composer accepts only a fresh output directory and never accepts a target
disk or writes a slot, partition table, EFI journal or Data volume. It checks
the archive profile and native ELF inventory, refuses conflicting authority
paths or an identical discovery/worker binary, enforces node and extent
bounds, verifies the gzip decompression against the raw image, and publishes
its unsigned receipt last. The source commit field is build provenance, not
a signature or trust grant.

A production A/B release must separately supply the approved signed catalogue,
verified boot chain and correct A/B-capable kernel, protected update/health
authority, secure public network route and power-loss-safe journal. A host
payload build or a QEMU-only test key must never be treated as a production
upgrade or successful physical installation.

Host boundary test:

```sh
python3 tools/test_rolling_system_payload.py
```

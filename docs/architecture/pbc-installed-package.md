# Installed first package generation

In the protected installed-session test profile, the sealed network fetcher
downloads a fixed reviewed bzip2 binary capsule to the volatile inbox. DSH
routes `pbc -i bzip2 --binary` through the existing PID 1 PBC broker. An
unprivileged worker independently validates the capsule and prepares a fresh
volatile input. Only then may the broker initialize and stage a protected,
content-verified generation, and select the reviewed first head.

`pbc run bzip2 -h` opens that exact pinned head read-only, verifies its
candidate files, and runs the native executable without managed write
authority. No automatic binary fallback is provided for `pbc -i bzip2`:
the source compiler context is not yet provisioned in this installed profile.

The QEMU integration runner `tools/test_pbc_installed_package.py` performs
a fresh protected NVMe installation, an offline unfetched refusal (without
creating generation control), a TLS fetch from an isolated test peer,
selection and native execution, a duplicate refusal, and a cold offline
reopen of the same generation. It verifies clean filesystem metadata,
unchanged ESP/System/GPT fences, and denial of ambient protected writes.
The test-only certificate and capsule are not release assets.

This is a fixed first-package integration boundary, not a general package
resolver, public repository trust policy, production release, or operating
system rolling-update mechanism.

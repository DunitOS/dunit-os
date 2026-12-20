# Optional native C fixtures on installed Minimal

This add-on is for a **new regular-file image** with the
[installed Minimal session](installed-minimal-v1-image.md). It does not
change Minimal Live, the legacy installed terminal, the System v2 format,
the Data partition, or Archive Recovery. It does not modify existing images
or accept physical disk targets.

Prepare the official `toolchains/dunit-musl` submodule at the repository's
pinned commit `78efb09d71557b7b932fda61d0faa20c9fca93a2`. The opt-in producer
checks the pin and clean checkout, then uses its Dunit sysroot builder. A
missing or wrong checkout fails rather than downloading a toolchain or using
Linux musl. TinyCC is not needed for this target.

```bash
python3 tools/install_disk.py build/minimal-native-c-v1.img --profile minimal \
  --disk-root --installed-system-v1 --installed-native-c-v1 \
  --yes-i-know-this-erases-the-disk
```

For `--no-build`, prepare the installed Minimal session as usual and run
`make installed-native-c` separately. The installer reads only the producer's
fixed `build/installed-native-c/` artifacts, checks its pin and file digests,
and checks the actual ELF types, dependencies, interpreter and RUNPATH before
staging. These checks verify local artifact consistency, not a signature or
code origin at boot.

The [add-on manifest](../images/minimal/installed-native-c-v1.json) adds only:

- `/apps/native-c/bin/musl_ldso` (PIE) and `musl_ldso_nopie` (`ET_EXEC`).
- `/system/lib/ld-musl-x86_64.so.1`, `libc.so`, `libdunit_test_dep.so` and
  `libdunit_test_plugin.so`. The pinned interpreter and libc are byte-identical
  regular files; no symlinks are needed.

Init and dsh remain static. All six files are on read-only System, not Data
or the ESP; the two-file rescue archive is byte-for-byte unchanged. The full
System tree must still fit v2's 64 records and partition capacity. The image
is staged and cannot overwrite a concurrently created output.

Run `python3 tools/test_installed_native_c_image.py` for host checks. They use
local synthetic ELF files to test packaging and rejection; native linking and
guest execution are separate proofs.

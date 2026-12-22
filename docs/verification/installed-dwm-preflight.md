# Read-only installed DWM preflight

This planner inventories the tracked production DWM profile and projects its
files onto the installed-root hierarchy. It writes JSON to stdout only. It does
not format a disk, generate an initrd, rewrite the live configuration, start a
service, provide a new launcher, or grant a process authority.

```sh
python3 tools/preflight_installed_dwm.py > installed-dwm-plan.json
python3 tools/test_preflight_installed_dwm.py
```

Add `--userspace-dir build/userspace` only for an existing build of all stock DWM
programs. The tool then checks each input as a static Dunit ELF and fingerprints
the exact bytes. Without that argument, executable sizes are unknown, not
zero. Tracked profiles, configuration, selected assets, and present application
manifests always have byte lengths and SHA-256 fingerprints. These fingerprints
measure source identity, not authorization or trust. The planner fails on
missing declared inputs, an invalid program, duplicate or unsafe paths, and an
unresolved reference in the stock default configuration.

## Result at `99da7b7`

The stock-source projection has 242 file destinations and 342 total DunitFS
records including parents. The 21 projected but unmeasured binaries, absent
application manifests, and deferred toolchain/runtime/service files are **not**
included in the measured payload. The measured files already occupy 186,662
512-byte blocks including file padding (about 91.1 MiB). Current System has
65,536 blocks (32 MiB).

| Current geometry | Record capacity | Metadata blocks | Measured lower bound with metadata |
| --- | ---: | ---: | ---: |
| DunitFS v2 | 64 | 98 | 186,760 blocks |
| DunitFS v3 | 1,024 | 1,058 | 187,720 blocks |

V3 has enough records for these projected paths, but a larger table alone
cannot fit the payload. Most bytes are the four large Chameleon icon archives
selected by the stock profile. The tool counts them all; it does not prune
anything to make a budget pass. Estimates use the exact current partition
geometry, not a proposed larger partition with a different bitmap size.

Each ordinary program gets a proposed `/apps/<id>/bin/<binary>` destination;
system tools go under `/system/bin`. The current DWM initrd has two names for
some desktop data files; the report records both live names against one
proposed canonical `/system/share` file. It does not create either spelling.
Installer and boot-only programs and manifests are explicitly deferred, as is
the legacy exec-path file: none are silently repurposed as installed System or
rescue payload. The report lists each stock path used by the desktop defaults
and the proposed target, plus apps whose installed metadata is still missing.

## Minimum next desktop checkpoint (design only)

Start with a separately declared compact tier: the compositor, Terminal and
one ordinary app, the selected SDK theme and fonts, one wallpaper and a small
icon set with license files. Name and account for each omitted stock package
rather than silently pruning the DWM release. Use the same System bounds and
a separate unchanged rescue archive. Before adding a graphical boot path:

1. Review an explicit installed-only resource and app binding. The existing
   catalog derives `/app/<binary>` and existing DWM/SDK asset paths use
   `/assets`; the projected `/apps/<id>/bin` and `/system/share` paths are not
   runtime fallbacks. Keep the Live defaults unchanged. Verify exact asset
   bytes and app executable inputs from read-only System before any launch.
2. Review a narrowly scoped, separate compositor start policy. The installed
   Minimal init is terminal-only and receives no display/input or boot grants.
   Do not automatically import the Live service manifest or network bootstrap
   authority to make a desktop appear to work.
3. Run a private disk-only boot with the selected assets and app, read-only
   System and explicit rescue, then qualify the firmware/bus matrix. The
   source audit is not that acceptance result.

This preflight does not approve any new initrd, filesystem format, partition
geometry, namespace alias or privilege policy.

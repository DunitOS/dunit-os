# PBC in the normal Live images

Both DWM and Minimal package a native `/app/pbc`. The DWM Terminal resolves the short command; the Minimal kernel shell uses an explicit path.

| DWM Terminal | Minimal shell |
| --- | --- |
| `pbc -s FFprobe` | `exec /app/pbc -s FFprobe` |
| `pbc --search bzip2` | `exec /app/pbc --search bzip2` |
| `pbc --verify-source bzip2 /path/to/bzip2-1.0.8.tar.gz` | `exec /app/pbc --verify-source bzip2 /path/to/bzip2-1.0.8.tar.gz` |

**What these operations do.** A search opens no connection. It lists recipe metadata from an offline snapshot of [Dunit-PB](https://github.com/DunitOS/Dunit-PB/tree/79f9fa0ff27e4170b3fa52a8d7c713ff692ae40e) (71 package recipes). A result is not an installed package or a binary offer. The snapshot pins names, targets, versions, commands, descriptions, source hashes and recipe hashes. Public origin and exact commit appear in search output. Searches are bounded and case-insensitive; a non-matching query succeeds with zero hits. Archive verification reads one regular file of at most 256 MiB and compares its SHA-256 to that recipe's archive pin; it neither extracts nor installs anything. Git-commit recipes have no archive pin and are refused.

**What is not enabled.** Stock Live `-i` (including `-i dwm`), remove and upgrade return failure and change nothing. `--fetch-source bzip2` also refuses without an admitted HTTPS policy and its service; there are no production package-fetch roots in these image profiles. The release executable is explicitly built with `release-discovery`; it cannot enter an existing fixture or protected managed mutation path. Unrelated grants, installed session definitions, service rights, package-execution policy, TLS roots and capabilities are unchanged. Existing separate protected/test builds continue to use their full worker and their explicitly scoped inputs. The full worker is built explicitly by `make pbc-managed` into `build/pbc-private/pbc`, outside the general Live executable directory. The opt-in installed build invokes that target; its Live archive still contains discovery-only PBC. The independent installed rescue inventory is unchanged. Never publish that special-purpose ISO as the stock Minimal release.

**Maintainer refresh.** Review an exact commit of the official repository, then create the snapshot from a local Git object database, not an arbitrary checkout or scripts:
```sh
python3 tools/pbc_search_snapshot.py --repo /path/to/Dunit-PB --commit 79f9fa0ff27e4170b3fa52a8d7c713ff692ae40e --out userspace/system_apps/pbc/catalog/dunit.idx --check
```
For a new reviewed commit, generate to a fresh path without `--check`, inspect the complete diff, and refresh the pinned witness and documentation together. A hash pin is not a repository signature or package installation authority. No recipe code runs during projection.

**Testing.** The two release acceptance jobs boot the actual candidate ISOs, not the fixture images:
```sh
python3 tools/test_pbc_release.py --iso build/dunit_minimal.iso --profile minimal --workdir build/pbc-release-minimal
python3 tools/test_pbc_release.py --iso build/dunit_dwm.iso --profile dwm --workdir build/pbc-release-dwm
```
The latter opens an ordinary graphical Terminal using input events. Both check search hits, absence of false hits, failed mutation, bad archive refusal, and the complete stock archive/installer composition.

**What must exist for installing DWM without reinstalling.** A desktop is a protected OS role, not just a user application: it needs manifests, native libraries and assets, path bindings, a supervisor retaining networking/package management, a reviewed display/input seat and a bootable rollback slot. Current installed terminal and current compact DWM seat do not compose these properties. Enabling an ambient raw-disk or networking privilege in `pbc` does not solve this. Deliver an authenticated *system* payload into the inactive protected generation, verify its complete graph and space budget, trial boot it, retain user data and roll back on failure. A source-recipe listing or an unsigned private fixture is not this capability.

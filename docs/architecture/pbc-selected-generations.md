# Selected package generation execution

The installed protected package store supports selecting and rolling back
reviewed package graphs using explicit trusted journal-head hashes. `pbc run
PACKAGE --head HEAD` (or `pbc run PACKAGE -h --head HEAD`) checks the supplied
head against the committed journal, refuses pending reconciliation, rechecks
the entire selected review and file graph, and resolves only an executable
explicitly declared as `app/PACKAGE` by that review. The executable runs in
an ordinary child without a protected write or network capability. This is
not a general executable permission or package signing policy. The legacy
`pbc run bzip2 -h` still requests its original pinned first generation.

`tools/fixtures/pbc_generation_two/make_graph.py` combines two exact historical
package reviews with a fixed native zlib roundtrip witness. The witness is
host-cross-linked to the previously reviewed native libz.a; the fixture
makes no claim that zlib itself is compiled inside this guest. The combined
review explicitly records its inputs rather than changing the originals.

`tools/test_pbc_real_generations.py` exercises a disposable installed NVMe
image. Only the ordinary second-graph inbox is seeded before the first
installed boot. Guest commands perform the actual protected candidate and
journal writes, first binary HTTPS install, selection, declared native
execution, stale-head and library-only rejection, offline rollback and cold
reopen. An independent host reader checks each retained file and commit hash,
Data metadata, the ESP/System/GPT fences, and unchanged cold-reopen Data.

This selects packages, not operating system images. The fixture is isolated;
it is not a public repository authority or a fully qualified rolling release.

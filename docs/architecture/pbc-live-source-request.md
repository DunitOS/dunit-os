# Fixed Live source download on a package command

The isolated sealed source profile may opt into the exact
`/system/boot-services/pbc-fetch-on-request.policy`. It is not a generic
TOML auto-start service. The existing network supervisor admits only the
fixed scoped, one-shot HTTPS worker and refuses a competing generic
fetcher. The native PBC command first checks the reviewed compiler/SDK
context and makes one exclusive volatile request directory. Only then
does init start the sealed worker and grant its existing outbound scope.

The ordinary request directory and result are **untrusted notifications**,
not an authenticated operator endpoint. They contain no route, package
arguments, digest, credentials or grants. An ordinary process may trigger
the fixed public-source transfer or deny its use for that boot; it cannot
choose the endpoint or authorize arbitrary data. The worker's exact
source policy, reviewed compressed digest and bound are fixed by the selected
fixture.
The supervisor consumes its decision once in memory, retains a child
whose retirement is uncertain, and publishes a fresh result after
reaping rather than automatically retrying it. PBC has an absolute
90-second monotonic notification deadline and independently verifies the
entire pinned source archive, all reviewed members and final outputs.
It never treats the advisory result as a trust decision.

`tools/test_pbc_source_request.py` runs the source install command as an
ordinary native process. The isolated test proves no fetch before the
command; one worker grant; real pinned HTTPS bytes before the native
build; exact four package output files; and a real compressed roundtrip.
An absent link and a corrupt source response fail without extraction,
build or a candidate. The positive compact desktop fixture also leaves
the attached ordinary virtual NVMe byte-identical. The installed binary
request shares the one-shot lifecycle, but retains its separate private
operator endpoint.

This is not a stock DWM release, a general authenticated Live operator
channel, production PKI qualification, a general build recipe or an
installed source/OS rolling update. The test certificate never ships.

The second closed source fixture selects only the exact zlib test policy
at catalog admission and again before the ordinary request. The source
archive is not present at boot, and the same one-shot lifecycle is
retained. A separate bounded parser checks the fixed GitHub source archive
and the native library outputs; wrong package, binary fallback, duplicate
and changed immutable SDK are rejected without another fetch. See
[the zlib fixture](../../tools/fixtures/pbc_source_zlib/README.md).

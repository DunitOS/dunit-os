# Operator-triggered installed HTTPS package fixture

The optional protected installed test profile can now start its existing
one-shot HTTPS fetcher only after the private DSH/init broker receives
`pbc -i bzip2 --binary`. The trigger is explicitly marked in the immutable
System image. The endpoint, size, digest, net-connect scope and isolated
test trust store are unchanged; ordinary PBC never receives network or
protected write authority. The broker still independently validates all
fetched bytes before creating a protected journal or candidate.

No implicit retry follows a failed request. The supervisor retains a
child whose retirement is uncertain, refuses the transaction and does
not issue another grant. A normal cold boot without a new request starts
no package fetcher. Source installation on this installed profile is
still explicitly unsupported rather than falling back to a binary.

`tools/test_pbc_installed_on_request.py` uses disposable regular virtual
NVMe images. It confirms: fresh installation; no transfer before a
request; absent link and corrupt response refusal without a protected
candidate; a real TLS transfer, first generation and native execution;
duplicate rejection and cold, offline execution. The fresh-DHCP negative
and positive peers use separate copies of the pre-network fixture because
the installed network service persists its lease. It also checks mirrored
Data metadata and unchanged ESP/System/GPT fences.

This is not a public repository trust policy or a full rolling OS update.

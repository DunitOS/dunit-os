# Single-endpoint network diagnostic

`dnet probe HOST PORT [--timeout-ms 100..30000]` checks one specified TCP
endpoint through the existing native SDK and netd. Use a DNS hostname or one
literal IPv4/IPv6 address (bracketed IPv6 is accepted; no URL, subnet/range,
wildcard or interface-scope syntax). Default deadline: 10,000 ms. It reports
DNS lookup duration and the first returned address, or that DNS was skipped
for a literal. It then tries that **one** address/port and closes the socket
without sending application data. No address sweep or retry; the ordinary
`dnet connect` remains the multi-address connection workflow. A successful
probe confirms the TCP handshake, not HTTP/TLS or Internet health.

The shared monotonic deadline covers waiting for the existing grant, DNS and
TCP connection. It is not a real-time scheduler bound. Exit codes: `0` TCP
connected, `2` invalid arguments, `3` grant unavailable/denied, `4` DNS failed,
`5` TCP failed, `1` local clock or output error. Native errno are printed with
an actionable stage-specific explanation without inventing `ECONNREFUSED` or
other errors absent from the existing ABI. Use `nmcli diagnose` for existing
read-only link/address/route/DNS configuration evidence. A literal probe may
work when hostname resolution fails. IPv6 scope selection remains the existing
native routing contract; explicit zone syntax is not part of this tool.

An existing scoped `NET_CONNECT` grant is required, with outbound TCP and DNS
scope for a hostname. The tool cannot acquire ambient privileges or create a
grant, modify network configuration, use raw networking or listen. In an
ordinary terminal with no grant, it reports permission denied. The legacy
dnet status, DNS, ping, connect, capture and config validation interfaces are
unchanged.

The private `dnet_probe_fixture` binary is built only with Cargo feature
`probe-fixture`; its packaging is never part of the ordinary application. It
exercises the very same parser/diagnostic core through the actual existing
supervisor-delivered scoped grant, with the fixed local `net-probe` boot
catalog overlay and `tools/qemu_test.py --net-probe --markers-file
 tools/net_probe_markers.json` against a private prepared ISO. The local peer
validates one DNS answer, one DNS miss, one normal TCP handshake and one
explicit TCP deadline using documentation addresses; no external destination
or DNS. The native fixture checks diagnostic exit codes and elapsed deadline.

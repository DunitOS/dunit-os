"""Normal isolated DHCP DORA and real carrier re-acquisition.

Both offers/ACKs are legitimate long leases, on the same local link. No NAK,
conflict, malformed packets or synthetic renewal is introduced. Existing
carrier TCP/UDP/DNS wire oracle is reused with the current leased address.
"""
from net_dhcp_transport import (ACK, BROADCAST, DISCOVER, DNS, FIRST, OFFER,
                                REQUEST, SECOND, SERVER, ZERO, parse_ipv4,
                                parse_request, reply)
from net_link_recovery_transport import NetLinkRecoveryPeer

DNS_B=bytes((192,0,2,54))


class NetDhcpLinkRecoveryPeer(NetLinkRecoveryPeer):
    addresses = (FIRST, SECOND)
    dns_servers = (DNS, DNS_B)
    # The guest fixture's total 70s deadline is well below this DNS TTL,
    # so the changed answer cannot be attributed to ordinary cache expiry.
    dns_ttl = 180
    probe_starts_epoch = False

    def __init__(self, workdir):
        super().__init__(workdir)
        self.transactions = []

    def _completed(self):
        return (super()._completed() and self.announcements == [2, 2]
                and len(self.transactions) == 2
                and all(t["stages"] == ["DISCOVER", "OFFER", "REQUEST", "ACK"]
                        for t in self.transactions))

    def _finish_exchange(self):
        result = super()._finish_exchange()
        result["protocols"].insert(2, "DHCPv4")
        result["dhcp_transactions"] = self.transactions
        return result

    def _arp(self, connection, frame):
        if (len(self.transactions) != self.phase + 1
                or self.transactions[-1]["stages"][-1] != "ACK"):
            raise ValueError("address probe before a legitimate DHCP ACK")
        if not super()._arp(connection, frame):
            raise ValueError("ARP did not belong to the current DHCP address and server set")
        if self.announcements[self.phase] > 2:
            raise ValueError("extra DHCP address announcement")

    def _ipv4(self, connection, frame):
        if frame[23] == 17:
            src, dst, _ = parse_ipv4(frame, 17)
            if src == ZERO and dst == BROADCAST:
                self._dhcp(connection, frame)
                return
        super()._ipv4(connection, frame)

    def _dhcp(self, connection, frame):
        fresh = (not self.transactions
                 or self.transactions[-1]["stages"][-1] == "ACK")
        if fresh:
            request = parse_request(frame, DISCOVER, ZERO, BROADCAST)
            requested = request.options.get(55, b"")
            if (50 in request.options or 54 in request.options
                    or any(tag not in requested for tag in (1, 3, 6, 121))
                    or requested.index(121) > requested.index(3)):
                raise ValueError("DHCP DISCOVER retained lease or omitted configuration options")
            if self.transactions:
                if self.phase != 0 or self.announcements[0] != 2:
                    raise ValueError("unexpected extra DHCP acquisition")
                if request.xid == self.transactions[0]["xid"]:
                    raise ValueError("DHCP carrier recovery reused old transaction")
                self._begin_next_epoch()
            address = self.addresses[self.phase]
            dns = self.dns_servers[self.phase]
            self.transactions.append({"xid": request.xid,
                                      "address": ".".join(map(str, address)),
                                      "server": ".".join(map(str, SERVER)),
                                      "dns": ".".join(map(str, dns)),
                                      "lease_seconds": 120,
                                      "stages": ["DISCOVER"]})
            self._send(connection, self._lease_reply(OFFER))
            self.transactions[-1]["stages"].append("OFFER")
        else:
            request = parse_request(frame, REQUEST, ZERO, BROADCAST)
            current = self.transactions[-1]
            if (current["stages"] != ["DISCOVER", "OFFER"]
                    or request.xid != current["xid"]
                    or request.options.get(50) != self.addresses[self.phase]
                    or request.options.get(54) != SERVER):
                raise ValueError("DHCP REQUEST did not select this valid offer")
            current["stages"].append("REQUEST")
            self._send(connection, self._lease_reply(ACK))
            current["stages"].append("ACK")

    def _lease_reply(self, kind):
        # Distinguish carrier loss from ordinary timer-driven renewal.
        return reply(kind, self.transactions[-1]["xid"], self.addresses[self.phase],
                     dns=self.dns_servers[self.phase], lease_seconds=120,
                     renew_seconds=60, rebind_seconds=105)

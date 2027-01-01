"""One controlled, isolated Ethernet peer for installed protected netd."""
from __future__ import annotations

import threading
import time
from net_dhcp_transport import (NetDhcpPeer, FIRST, SERVER, ZERO, BROADCAST,
    OFFER, REQUEST, ACK, parse_request, reply)

class InstalledDhcpPeer(NetDhcpPeer):
    def __init__(self,workdir,phase):
        super().__init__(workdir)
        if phase not in ("seed","recover"):raise ValueError("invalid installed DHCP test phase")
        self.phase=phase
        self._expected_stages=("installed_dhcp_acquired","installed_arp_icmp")
        self.complete=threading.Event()

    def wait_complete(self,timeout):
        deadline = time.monotonic() + timeout
        while not self.complete.is_set() and self._thread.is_alive() and time.monotonic() < deadline:
            self.complete.wait(min(0.1, max(0, deadline-time.monotonic())))
        return self.complete.is_set() and tuple(self._stages)==self._expected_stages

    def _exchange(self,connection):
        if self.phase=="seed":
            first=self._discover(connection)
            if not self._settle_initial_link():return
            discover=self._discover(connection)
            if discover.xid!=first.xid:
                raise ValueError("DHCP retry changed transaction")
            self._send(connection,reply(OFFER,discover.xid,FIRST,include_routes=False,
                lease_seconds=180,renew_seconds=90,rebind_seconds=150))
            request=parse_request(self._receive(connection),REQUEST,ZERO,BROADCAST)
            if request.xid!=discover.xid or request.options.get(50)!=FIRST or request.options.get(54)!=SERVER:
                raise ValueError("installed netd did not select exact DHCP offer")
        else:
            first=self._reboot_request(connection,FIRST)
            if not self._settle_initial_link():return
            request=self._reboot_request(connection,FIRST)
            if request.xid!=first.xid:raise ValueError("installed DHCP reboot changed transaction")
        self._send(connection,reply(ACK,request.xid,FIRST,include_routes=False,
            lease_seconds=180,renew_seconds=90,rebind_seconds=150))
        # IPv4 RFC 5227 uses three probes; IPv6 DAD setting is unrelated.
        for _ in range(3):
            self._expect_acd(connection,FIRST,ZERO)
        self._expect_acd(connection,FIRST,FIRST)
        self._expect_acd(connection,FIRST,FIRST)
        self._stages.append("installed_dhcp_acquired")
        self._probe_address(connection,FIRST,1)
        self._stages.append("installed_arp_icmp")
        self.complete.set()
        # Keep the isolated link established until the harness closes it.
        self._stop.wait()

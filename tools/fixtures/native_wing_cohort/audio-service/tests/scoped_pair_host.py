#!/usr/bin/env python3
"""Exercise the two fixed endpoints of one real PCM service process (host only)."""
import contextlib
import errno
import os
from pathlib import Path
import socket
import struct
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
BIN = ROOT / 'out/wing-pair-host'
SINGLE = ROOT / 'out/wing-native-pcm-service-host'
PAIR_ARG = '--dunit-private-wing-audio-pair'
SINGLE_ARG = '--dunit-private-wing-audio'
CLEAN = {k: v for k, v in os.environ.items() if k not in (
    'DUNIT_NET_ROOT', 'DUNIT_NET_SUPERVISOR', 'DUNIT_NET_COUNT')}
SLOTS = (23, 24)
MAGIC = 0x4d435044
HELLO, DATA, START, END, STATUS = 1, 2, 3, 7, 8


def endpoints():
    return socket.socketpair(socket.AF_UNIX, socket.SOCK_SEQPACKET |
                             socket.SOCK_NONBLOCK | socket.SOCK_CLOEXEC)


@contextlib.contextmanager
def start(sink, *, exe=BIN, arg=PAIR_ARG, skip=(), bad=None, extra=False, net=False):
    # Wires are created here by the trusted fixture parent just as they must be
    # created as genuinely separate pairs by PID1; no endpoint IDs in PCM.
    wire = [endpoints(), endpoints()]
    inherited = []
    proc = None
    try:
        if any(fd.fileno() in (*SLOTS, 25) for pair in wire for fd in pair):
            raise RuntimeError('test socket allocation collided with fixed startup slots')
        for (service, _), n in zip(wire, SLOTS):
            if n in skip:
                continue
            if bad == n:
                r, w = os.pipe2(os.O_NONBLOCK | os.O_CLOEXEC)
                try:
                    os.dup2(r, n)
                finally:
                    os.close(r); os.close(w)
            else:
                os.dup2(service.fileno(), n)
            inherited.append(n)
        if extra:
            os.dup2(wire[0][0].fileno(), 25)
            inherited.append(25)
        env = dict(CLEAN, DUNIT_NET_COUNT='1') if net else CLEAN
        proc = subprocess.Popen([str(exe), '--test-sink', str(sink), arg],
                                pass_fds=inherited, env=env, stderr=subprocess.PIPE)
        for n in inherited:
            os.close(n)
        inherited.clear()
        for service, client in wire:
            service.close()
            client.settimeout(4)
        yield proc, [w[1] for w in wire]
    finally:
        for n in inherited:
            os.close(n)
        for pair in wire:
            for fd in pair:
                fd.close()
        if proc is not None:
            if proc.poll() is None:
                proc.kill()
            proc.wait()
            proc.stderr.close()


class Client:
    def __init__(self, fd):
        self.fd = fd
        self.seq = 0

    def send(self, op, body=b''):
        self.seq += 1
        packet = struct.pack('<IHHII', MAGIC, 1, op, self.seq, len(body)) + body
        assert self.fd.send(packet) == len(packet)
        resp = self.fd.recv(4096)
        assert len(resp) == 48
        assert struct.unpack_from('<IHHII', resp) == (MAGIC, 1, op | 0x8000, self.seq, 32)
        fields = struct.unpack_from('<IIIIQQ', resp, 16)
        assert fields[0] == 0, (op, fields)
        return fields

    def hello(self):
        assert self.send(HELLO, struct.pack('<IHH', 48000, 2, 1))[:5] == (0, 1, 8192, 0, 0)

    def play_and_drain(self, frames):
        assert self.send(START)[1] == 2
        self.send(DATA, frames)
        self.send(END)
        end = time.monotonic() + 4
        while time.monotonic() < end:
            status = self.send(STATUS)
            if status[1] == 5:
                assert status[4] == len(frames) // 4
                return
            assert status[1] == 4
            time.sleep(.005)
        raise AssertionError('device drain timed out')


def vector(which):
    if which == 'initial':
        return b''.join(struct.pack('<hh', i, -i) for i in range(1, 961))
    assert which == 'replacement'
    return b''.join(struct.pack('<hh', -i, i) for i in range(2, 514))


def run_peer_child(fd, which):
    # The fixture parent only uses fd24 for the service; each independent
    # Web stand-in has the same *local* slot 23 and never inherits both.
    os.dup2(fd.fileno(), 23, inheritable=True)
    try:
        peer = subprocess.Popen([sys.executable, '-B', __file__, '--client', which],
                                pass_fds=(23,), env=CLEAN)
    finally:
        os.close(23)
    fd.close()
    try:
        assert peer.wait(timeout=6) == 0
        return peer.pid
    finally:
        if peer.poll() is None:
            peer.kill(); peer.wait()


def wait(proc, want):
    status = proc.wait(timeout=4)
    assert status == want, (status, proc.stderr.read())


def run(root):
    for i, kwargs in enumerate(({'skip': (23,)}, {'skip': (24,)}, {'bad': 23}, {'bad': 24},
                                {'extra': True}, {'net': True}, {'arg': SINGLE_ARG},
                                {'exe': SINGLE}, {'exe': SINGLE, 'arg': SINGLE_ARG})):
        sink = root / ('refusal-%d' % i)
        sink.touch()
        with start(sink, **kwargs) as (proc, _):
            wait(proc, 2)
        assert not sink.stat().st_size
    print('SCOPED_PCM_FIXED_REFUSALS_PASS 9 actual processes; no sink bytes')
    # Short distinguishable non-musical test vectors. Each segment must be
    # emitted exactly once, only by the slot which enqueued it.
    a = vector('initial')
    b = vector('replacement')
    for mode in ('replace', 'no-swap', 'bad-old'):
        sink = root / mode
        sink.touch()
        with start(sink) as (proc, wires):
            first, second = map(Client, wires)
            first.hello()
            if mode == 'no-swap':
                # Drop the parked peer BEFORE original finishes. Its EOF is
                # confined to that slot, and original still owns its stream.
                wires[1].close()
                first.play_and_drain(a); wires[0].close()
                expected = a
            else:
                # New peer may HELLO while old is alive. Its sequence starts
                # at 1 and it cannot see the previous slot's pending samples.
                second.hello()
                first.play_and_drain(a)
                if mode == 'bad-old':
                    wires[0].send(b'bad PCM request')
                    assert wires[0].recv(4096) == b''
                wires[0].close()
                assert second.send(STATUS)[:5] == (0, 1, 8192, 0, 0)
                second.play_and_drain(b); wires[1].close()
                expected = a + b
            wait(proc, 0)
        assert sink.read_bytes() == expected
        print('SCOPED_PCM_SLOT_LIFETIME_PASS', mode, len(expected) // 4, 'exact frames')

    sink = root / 'separate-children'
    sink.touch()
    with start(sink) as (service, wires):
        old = run_peer_child(wires[0], 'initial')
        assert service.poll() is None, 'service exited despite reserved second peer'
        new = run_peer_child(wires[1], 'replacement')
        assert len({service.pid, old, new}) == 3
        wait(service, 0)
    assert sink.read_bytes() == a + b
    print('SCOPED_PCM_DISTINCT_CHILDREN_HOST_PASS old/replacement each inherited only fd23;'
          ' same actual service, all three exit 0, 1472 exact frames')


if __name__ == '__main__':
    if len(sys.argv) == 3 and sys.argv[1] == '--client':
        # No descriptor identities or peers are discovered from argv.
        for n in (24, 25):
            try: os.fstat(n)
            except OSError as e:
                if e.errno != errno.EBADF: raise
            else: raise RuntimeError(f'unexpected inherited fd {n}')
        with socket.socket(fileno=23) as fd:
            fd.settimeout(4)
            peer = Client(fd)
            peer.hello(); peer.play_and_drain(vector(sys.argv[2]))
        sys.exit(0)
    assert len(sys.argv) == 1
    # Use an isolated test process; do not overwrite inherited fds in a runner.
    for n in (*SLOTS, 25):
        try: os.fstat(n)
        except OSError as e:
            if e.errno != errno.EBADF: raise
        else: raise RuntimeError(f'test fd {n} already occupied')
    with tempfile.TemporaryDirectory(prefix='wing-pcm-pair-') as tmp:
        run(Path(tmp))

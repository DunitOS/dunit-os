#!/usr/bin/env python3
"""Check real ARM boot deadline queue witness and pre-delivery retry records."""
import argparse
from pathlib import Path
import re


def verify(serial, expected_retries=None, expected_failure=None):
    proof = re.findall(
        r"^\[ARM-WAIT-PROOF\] attempt=(\d+) expired_masked=(\d+) cancelled_due=(\d+) first_due=(\d+) first_seen=(\d+) tail_due=(\d+) tail_seen=(\d+) IRQs=2$",
        serial, re.M,
    )
    retries = re.findall(
        r"^\[ARM-WAIT-RETRY\] deadline queue attempt=(\d+) stage=([a-z0-9-]+) zero IRQs, exact pending generations retired$",
        serial, re.M,
    )
    failures = re.findall(r"^\[ARM-WAIT-FAIL\] deadline queue stage=([a-z0-9-]+) attempt=(\d+).*$", serial, re.M)
    success = "[Green Tea] ARM bounded wait queue: 2 GIC deliveries, 3 completions, no early/cancelled wake; FIFO, checkpoint, generation, rearm OK; no scheduler; masked expired compare cancelled"
    if len(retries) > 2 or [int(r[0]) for r in retries] != list(range(1, len(retries) + 1)):
        raise ValueError("non-contiguous or unbounded retry witness")
    if expected_retries is not None and len(retries) != expected_retries:
        raise ValueError("unexpected number of actual retry records")
    if expected_failure is not None:
        if proof or success in serial or failures != [(expected_failure, str(len(retries)+1))]:
            raise ValueError("expected one named terminal failure and no successful proof")
        return f"named failure={expected_failure}; {len(retries)} exact zero-delivery retries; no success witness"
    if len(proof) != 1 or failures or serial.count(success) != 1:
        raise ValueError("one real two-delivery proof required")
    attempt, crossed, cancelled, first, seen, tail, last = map(int, proof[0])
    if not (attempt == len(retries) + 1 and cancelled <= crossed < first <= seen < tail <= last):
        raise ValueError("real masked/IRQ/monotonic sequence invalid")
    return (f"attempt={attempt} retries={len(retries)} masked_expiry_lateness_ns={crossed-cancelled} "
            f"first_IRQ_lateness_ns={seen-first} tail_IRQ_lateness_ns={last-tail}; two IRQs, exact FIFO/cancel/rearm proof")


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("serial",type=Path)
    parser.add_argument("--expect-retries",type=int)
    parser.add_argument("--expect-failure")
    args=parser.parse_args()
    print(verify(args.serial.read_text(),args.expect_retries,args.expect_failure))

if __name__=="__main__":
    main()

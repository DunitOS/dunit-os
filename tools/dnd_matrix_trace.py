#!/usr/bin/env python3
"""Read one existing matrix drag's broker decisions; never certify matrix success."""

import argparse
from dataclasses import dataclass
import json
from pathlib import Path
import re

# These values and the adjacent Result/DragAction effects are defined by
# protocols/gui-v1/src/transfer{.rs,/broker.rs,/values.rs}. The existing
# compositor trace prints arg0, not arg1 or host pointer-up time.
ALL_FORMATS = (1 << 32) - 1
MAX_FORMATS = 16
STATUS = {0: "ok", 1: "denied", 2: "invalid", 3: "stale", 4: "busy",
          5: "unsupported", 6: "cancelled", 7: "too_large", 8: "source_gone",
          9: "target_gone", 10: "timeout", 11: "failed"}
RX = re.compile(r"(?:\[STDOUT\] )?\[XFR\] rx pid=([0-9]{1,10}) kind=([A-Za-z]+) "
                r"transfer=([0-9]{1,20}) captured=(true|false)")
TX = re.compile(r"(?:\[STDOUT\] )?\[XFR\] tx pid=([0-9]{1,10}) kind=([A-Za-z]+) "
                r"transfer=([0-9]{1,20}) arg0=([0-9]{1,10})")


@dataclass(frozen=True)
class Event:
    line: int
    direction: str
    pid: int
    kind: str
    transfer: int
    arg0: int | None = None
    captured: bool = False

    def is_(self, direction, pid, kind, transfer):
        return (self.direction, self.pid, self.kind, self.transfer) == (direction, pid, kind, transfer)


def events(serial):
    for line, text in enumerate(serial.splitlines(), 1):
        if rx := RX.fullmatch(text):
            pid, kind, transfer, captured = rx.groups()
            yield Event(line, "rx", int(pid), kind, int(transfer), captured=captured == "true")
        elif tx := TX.fullmatch(text):
            pid, kind, transfer, arg0 = tx.groups()
            yield Event(line, "tx", int(pid), kind, int(transfer), int(arg0))
        elif re.match(r"(?:\[STDOUT\] )?\[XFR\] (?:rx|tx) ", text):
            # A truncated/new wire trace breaks adjacency; it cannot be
            # treated like an unrelated ordinary serial line.
            yield Event(line, "unknown", 0, "", 0)


def diagnose(serial, transfer, source_pid, target_pid):
    """Caller supplies known endpoints; no guessing a PID from GUI-PRESENT."""
    if not (0 < transfer < 1 << 64 and 0 < source_pid < 1 << 32
            and 0 < target_pid < 1 << 32 and source_pid != target_pid):
        raise ValueError("expected one nonzero transfer and two distinct nonzero PIDs")
    trace = list(events(serial))
    grants = [i for i in range(1, len(trace))
              if trace[i-1].is_("rx", source_pid, "DragOffer", 0) and trace[i-1].captured
              and trace[i].is_("tx", source_pid, "Result", transfer) and trace[i].arg0 == 0]
    if len(grants) != 1:
        raise ValueError("trace lacks a unique captured source offer bound to that transfer")
    grant = grants[0]
    report = {
        "transfer": transfer, "source_pid": source_pid, "target_pid": target_pid,
        "source_grant_line": trace[grant].line, "target_enter_lines": [],
        "target_decisions": [], "target_drop_lines": [], "target_complete_lines": [],
        "cancellations": [],
    }
    active = False
    dropped = False
    cancelled = False
    for i, event in enumerate(trace[grant+1:], grant+1):
        nxt = trace[i+1] if i+1 < len(trace) else None
        if event.direction == "tx" and event.transfer == transfer:
            if event.kind == "DragEnter":
                active = event.pid == target_pid and not cancelled and not dropped
                if active:
                    report["target_enter_lines"].append(event.line)
            elif event.kind == "DragLeave" and event.pid == target_pid:
                active = False
            elif event.kind == "DragDrop" and event.pid == target_pid and active:
                report["target_drop_lines"].append(event.line)
                dropped = True
                active = False
            elif event.kind == "Cancelled" and event.pid in (source_pid, target_pid):
                cancelled = True
                active = False
                report["cancellations"].append({
                    "line": event.line, "pid": event.pid, "status": event.arg0,
                    "meaning": STATUS.get(event.arg0, "unknown"),
                })
        elif event.is_("rx", target_pid, "DragAccept", transfer):
            if nxt is None or not nxt.is_("tx", target_pid, "Result", transfer):
                continue
            decision = {
                "request_line": event.line, "result_line": nxt.line, "status": nxt.arg0,
                "after_cancel": cancelled, "outcome": STATUS.get(nxt.arg0, "unknown"),
            }
            if nxt.arg0 == 0:
                decision["outcome"] = "unconfirmed"
                action = trace[i+2] if i+2 < len(trace) else None
                if active and not cancelled and action is not None and action.is_(
                    "tx", source_pid, "DragAction", transfer
                ):
                    if action.arg0 == ALL_FORMATS:
                        decision.update(outcome="reject", action_line=action.line)
                    elif 0 <= action.arg0 < MAX_FORMATS:
                        decision.update(outcome="accept", action_line=action.line,
                                        format_index=action.arg0)
            report["target_decisions"].append(decision)
        elif event.is_("rx", target_pid, "Complete", transfer) and dropped and not cancelled:
            if nxt is not None and nxt.is_("tx", target_pid, "Result", transfer) and nxt.arg0 == 0:
                report["target_complete_lines"].append(event.line)
    return report


def ready_to_drop(serial, target_x):
    """The live drag in this case has accepted a format at its final peer.

    A successful Result alone can acknowledge a rejection, and a delayed
    acceptance after cancellation is stale. Track the newest offer and peer;
    a decision from the source window must not unlock a cross-window drop.
    The existing exact post-drop readback remains the success criterion.
    """
    trace = list(events(serial))
    grant = None
    for i in range(1, len(trace)):
        source, result = trace[i-1:i+1]
        if (source.direction == "rx" and source.kind == "DragOffer"
                and source.transfer == 0 and source.captured
                and result.is_("tx", source.pid, "Result", result.transfer)
                and result.transfer and result.arg0 == 0):
            grant = (i, source.pid, result.transfer)
    if grant is None:
        return False

    start, source, transfer = grant
    peer = None
    motion_x = None
    accepted = False
    for i in range(start+1, len(trace)):
        event = trace[i]
        if event.direction == "unknown":
            return False
        if event.transfer != transfer:
            continue
        if event.direction == "tx":
            if event.kind in ("Cancelled", "DragDrop", "Finished"):
                return False
            if event.kind == "DragEnter":
                peer = event.pid
                accepted, motion_x = False, None
            elif event.kind == "DragLeave" and event.pid == peer:
                peer = None
                accepted, motion_x = False, None
            elif event.kind == "DragMotion" and event.pid == peer:
                motion_x = event.arg0
        if (peer is not None and peer != source
                and event.is_("rx", peer, "DragAccept", transfer)
                and i+2 < len(trace)):
            result, action = trace[i+1:i+3]
            if (result.is_("tx", peer, "Result", transfer) and result.arg0 == 0
                    and action.is_("tx", source, "DragAction", transfer)):
                accepted = 0 <= action.arg0 < MAX_FORMATS
    return peer is not None and peer != source and motion_x == target_x and accepted


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("serial", type=Path)
    parser.add_argument("--transfer", required=True, type=int)
    parser.add_argument("--source-pid", required=True, type=int)
    parser.add_argument("--target-pid", required=True, type=int)
    args = parser.parse_args()
    try:
        report = diagnose(args.serial.read_text(errors="replace"), args.transfer,
                          args.source_pid, args.target_pid)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()

"""Simulate Codex Live snapshot scheduling from local bridge logs, without inference.

    python3 tests/live_frames.py .local/live-eval/k*.log .local/paired20/{old,new}/k*.log

Use elapsed seconds from bridge readiness and one JSON event per line. Prefer
timestamps captured at bridge stdout. Logs from the Rust polling harness already
include its scheduling delay. Supply only traces with the same audio duration.
"""
import argparse
from decimal import Decimal, InvalidOperation
import json
import math
from pathlib import Path
import statistics
from typing import NamedTuple


NS_PER_MS = 1_000_000
MODES = {"poll_40ms": (False, 40), "wake_40ms": (True, 40), "wake_20ms": (True, 20),
         "wake_16ms": (True, 16)}


class Arrival(NamedTuple):
    ns: int
    target: bool
    first: bool


def arrivals(lines):
    events = []
    first = True
    previous = Decimal(0)
    for line in lines:
        seconds, payload = line.split(" ", 1)
        try:
            stamp = Decimal(seconds)
        except InvalidOperation:
            raise ValueError("Invalid bridge timestamp") from None
        if not stamp.is_finite() or stamp < previous or stamp > 2**63 / 1e9:
            raise ValueError("Invalid or decreasing bridge timestamp")
        previous = stamp
        event = json.loads(payload)
        if event["event"] == "ready" and not events:
            continue
        if (event["event"] not in ("delta", "done")
                or event["role"] not in ("user", "assistant")
                or not isinstance(event["text"], str)):
            raise ValueError("Invalid or failed transcript event")
        target = event["role"] == "assistant"
        initial = first and target and any(c.isalnum() for c in event["text"])
        events.append(Arrival(round(stamp * 1_000_000_000), target, initial))
        if initial:
            first = False
    if not events:
        raise ValueError("No transcript events")
    return events


def simulate(events, duration_ms, pcm_ms, wake, tick_ms):
    """Mirror frame_wait/recv_timeout in src/main.rs with a virtual clock."""
    if min(duration_ms, pcm_ms, tick_ms) <= 0:
        raise ValueError("Duration and intervals must be positive")
    duration, pcm, tick = (ms * NS_PER_MS for ms in (duration_ms, pcm_ms, tick_ms))
    idle = 20 * NS_PER_MS if wake and tick_ms == 16 else tick
    next_pcm = min(pcm, duration)
    now = last_frame = seen = published = frames = 0
    active, drain = [], []
    first = None
    while published < len(events):
        # A pending frame keeps its original deadline across intervening
        # callbacks. Otherwise an idle timeout starts anew on each wake.
        pending = seen > published
        due = last_frame + tick if pending else now + idle
        if wake and seen < len(events):
            due = min(due, events[seen].ns)
        if next_pcm is not None:
            due = min(due, next_pcm)
            if due == next_pcm:
                next_pcm = min(next_pcm + pcm, duration) if due < duration else None
        elif not wake and not pending:
            # Skip empty polls following EOF, preserving the idle tick phase.
            due += (events[seen].ns - now - 1) // tick * tick
        now = due
        while seen < len(events) and events[seen].ns <= now:
            seen += 1
        if seen == published or now - last_frame < tick:
            continue
        for event in events[published:seen]:
            if event.target:
                delay = (now - event.ns) / NS_PER_MS
                (active if event.ns <= duration else drain).append(delay)
                if event.first:
                    first = delay
        published = seen
        last_frame = now
        frames += 1
    return dict(frames=frames, first=first, active=active, drain=drain)


def distribution(samples):
    data = sorted(v for v in samples if v is not None)
    return dict(count=len(data), missing=len(samples) - len(data),
                median=statistics.median(data) if data else None,
                p95=data[math.ceil(len(data) * .95) - 1] if data else None,
                maximum=data[-1] if data else None)


def compare(traces, duration_ms=18000, pcm_ms=20):
    results = {}
    for mode, (wake, tick) in MODES.items():
        runs = [simulate(events, duration_ms, pcm_ms, wake, tick) for events in traces]
        results[mode] = dict(
            snapshots=sum(r["frames"] for r in runs),
            first_target_ms=distribution([r["first"] for r in runs]),
            active_target_ms=distribution([t for r in runs for t in r["active"]]),
            drain_target_ms=distribution([t for r in runs for t in r["drain"]]),
        )
    return dict(simulated=True, traces=len(traces), duration_ms=duration_ms, pcm_ms=pcm_ms,
                metric="assistant event arrival to next scheduled snapshot",
                assumptions=[
                    "A frame at zero, periodic PCM callbacks through EOF, then idle ticks.",
                    "All deltas and done events dirty the frame. Equal timestamps batch together.",
                    "First target requires a letter or digit. Drain counts arrivals after EOF.",
                    "A snapshot can coalesce revisions. No OS, queue, rendering or network cost.",
                ], schedules=results)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", nargs="+", type=Path)
    parser.add_argument("--duration-ms", type=int, default=18000)
    parser.add_argument("--pcm-ms", type=int, default=20)
    args = parser.parse_args()
    if len({p.resolve() for p in args.logs}) != len(args.logs):
        parser.error("Duplicate trace")
    traces = [arrivals(p.read_text(encoding="utf-8").splitlines()) for p in args.logs]
    print(json.dumps(compare(traces, args.duration_ms, args.pcm_ms), indent=2, allow_nan=False))

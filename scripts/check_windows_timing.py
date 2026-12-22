"""Exercise the real Windows observer pipes with timed marks, without scoring a UI."""

from collections import Counter
from dataclasses import dataclass
import subprocess
import sys
import time
from unittest.mock import patch

import capture_m1_accuracy as observer
import check_m1_accuracy as gate


TRIALS = 6
PANES = gate.PANES["windows"]


@dataclass(frozen=True)
class Interval:
    start: int
    end: int


def trial():
    marks = []

    def timed_enter(_):
        # Delay the first mark beyond the skew limit to expose any baseline
        # taken at readiness. Record actual clock times for both endpoints.
        time.sleep(1 if marks else 0.5)
        marks.append(time.time_ns() // 1_000_000)
        return ""

    with patch.object(observer, "prompt", timed_enter):
        _, _, data = observer.marked_snapshot("windows", points_only=False)
    if len(marks) != 2:
        raise gate.InputError("expected two independent marks")
    metrics = observer.snapshot_metrics(data, "windows", PANES["CPU"] + PANES["GPU"])
    return Interval(*marks), metrics


def verify():
    counts = Counter()
    misses = Counter()
    previous = {}
    previous_mark = None
    for number in range(1, TRIALS + 1):
        marks, metrics = trial()
        if previous_mark is not None and marks.start < previous_mark:
            raise gate.InputError("overlapping marks")
        previous_mark = marks.end
        ends = {}
        for name, metric in metrics.items():
            status, reading = gate.parse_agent_metric(metric, "windows", name)
            if status == "unavailable" and name in PANES["GPU"]:
                continue
            if status != "measured":
                raise gate.InputError(f"trial {number}: no {name} ({metric['reason']})")
            if reading.start is not None:
                aligned = (reading.start >= marks.start and reading.start >= previous.get(name, 0)
                           and gate.aligned(reading, marks))
            else:
                aligned = (abs(reading.end - marks.end) <= gate.MAX_INSTANT_SKEW_MS
                           and (name not in previous or reading.end - previous[name] >= gate.MIN_WINDOW_MS))
            previous[name] = reading.end
            ends[name] = reading.end
            if aligned:
                counts[name] += 1
            else:
                misses[name] += 1
        gate.check_gpu_memory_bounds(metrics)
        for pane in ("CPU", "GPU"):
            times = [ends[name] for name in PANES[pane] if name in ends]
            if times and max(times) - min(times) > gate.MAX_INSTANT_SKEW_MS:
                raise gate.InputError("excessive pane skew")

    for name in PANES["CPU"] + PANES["GPU"]:
        if misses[name]:
            print(f"{name} mistimed {misses[name]}/{TRIALS}")
        else:
            state = "aligned" if counts[name] == TRIALS else "unverified"
            print(f"{name} {state} {counts[name]}/{TRIALS}")
    if misses:
        raise gate.InputError("measurement outside the timing limits")
    if any(counts[name] != TRIALS for name in PANES["CPU"]):
        raise gate.InputError("incomplete CPU coverage")
    if 0 < counts["busiest_engine_usage"] < TRIALS:
        raise gate.InputError("partial GPU rate coverage")


def main():
    if sys.platform != "win32" or sys.argv[1:]:
        print("Run check_windows_timing.py on Windows without arguments.", file=sys.stderr)
        return 2
    try:
        verify()
    except (gate.InputError, observer.Incomplete, OSError, subprocess.TimeoutExpired) as error:
        # The texts of an InputError hold no measured values, times or paths. Others can.
        why = error if isinstance(error, gate.InputError) else type(error).__name__
        print(f"Windows observer timing check failed: {why}. Check the matching local build and counters.",
              file=sys.stderr)
        return 1
    print("Timing only. No Task Manager observations or accuracy scores.")
    return 0


if __name__ == "__main__":
    sys.exit(main())

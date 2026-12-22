"""Mark local UI updates and compare them with the fixed M1 agent, one pane at a time."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from decimal import Decimal, ROUND_HALF_UP
from io import BytesIO
import json
import os
from pathlib import Path
import re
import subprocess
import sys
from threading import Event
import time
from uuid import uuid4

import check_m1_accuracy as gate


ROOT = Path(__file__).resolve().parents[1]
PLATFORMS = {"darwin": "macos", "win32": "windows"}
OBSERVATIONS = {
    "macos": {
        "CPU": "Idle",
        "Memory": "Memory Used, Swap Used and Physical Memory",
    },
    "windows": {
        "CPU": "Usage, Up time and Logical processors",
        "Memory": "Available memory and usable physical capacity",
        "GPU": ("the busiest physical GPU percentage and the sums of dedicated memory in use and capacity "
                "across the same physical GPUs. Exclude software adapters"),
    },
}
BYTE_UNITS = {
    "B": 1, "KB": 1000, "MB": 1000**2, "GB": 1000**3, "TB": 1000**4,
    "KiB": 1024, "MiB": 1024**2, "GiB": 1024**3, "TiB": 1024**4,
}
SNAPSHOT_FIELDS = ("version", "agent_version", "platform", "run_id", "seq", "taken_at_unix_ms",
                   "boot_ms", "awake_ms", "device", "metrics", "gpus")
# The agent has these for each GPU. From Task Manager the observer enters one number for all of them.
COMBINED = {"busiest_engine_usage": max, "vram_used": sum, "vram_total": sum, "temperature": max}
MAX_SNAPSHOT_BYTES = 64 * 1024
AGENT_TIMEOUT_SECONDS = 5
READY = b"ready\n"
MARK_TIMEOUT_SECONDS = 60
TEMPERATURE_PAIRS = 3


class Incomplete(Exception):
    """A refresh or reading could not be recorded."""


def prompt(label):
    print(label, file=sys.stderr, end=" ", flush=True)
    line = sys.stdin.readline(80)
    if not line or line.strip() == "?":
        raise Incomplete
    if not line.endswith("\n"):
        raise gate.InputError("expected a short line")
    return line.strip()


def mark(label):
    if prompt(label):
        raise gate.InputError("press Enter at the refresh or type ? to stop")
    return time.time_ns() // 1_000_000


def percent(label, *, idle=False):
    text = prompt(label)
    if not re.fullmatch(r"[0-9]{1,3}(?:\.[0-9]{1,6})?", text) or Decimal(text) > 100:
        raise gate.InputError("expected a percentage from 0 to 100 without a percent sign")
    value = Decimal(text)
    return float(100 - value if idle else value)


def byte_count(label):
    match = re.fullmatch(r"([0-9]{1,16}(?:\.[0-9]{1,6})?) *([A-Za-z]+)", prompt(label))
    if not match or match[2] not in BYTE_UNITS:
        raise gate.InputError("expected a memory amount and explicit unit such as 8 GiB")
    value = Decimal(match[1]) * BYTE_UNITS[match[2]]
    return int(value.to_integral_value(rounding=ROUND_HALF_UP))


def uptime_seconds():
    match = re.fullmatch(
        r"(?:([0-9]{1,8}):)?([01]?[0-9]|2[0-3]):([0-5][0-9]):([0-5][0-9])",
        prompt("Up time (D:HH:MM:SS or HH:MM:SS)?"),
    )
    if not match:
        raise gate.InputError("expected elapsed days, hours, minutes and seconds")
    days, hours, minutes, seconds = (int(part or 0) for part in match.groups())
    return ((days * 24 + hours) * 60 + minutes) * 60 + seconds


def logical_processors():
    count = prompt("Logical processors?")
    if not re.fullmatch(r"[0-9]{1,16}", count) or not gate.safe_integer(int(count), minimum=1):
        raise gate.InputError("expected a positive logical processor count")
    return int(count)


def transcribe(platform, pane):
    if pane == "CPU":
        if platform == "macos":
            return {"cpu_usage": percent("Idle percentage?", idle=True)}
        return {
            "cpu_usage": percent("CPU usage percentage?"),
            "uptime": uptime_seconds(),
            "cpu_logical_cores": logical_processors(),
        }
    if pane == "Memory":
        if platform == "macos":
            return {
                "memory_used": byte_count("Memory Used?"),
                "swap_used": byte_count("Swap Used?"),
                "memory_total": byte_count("Physical Memory?"),
            }
        available = byte_count("Available memory?")
        total = byte_count("Usable physical capacity?")
        return {"memory_total": total, "memory_used": total - available}
    return {
        "busiest_engine_usage": percent("Busiest adapter percentage?"),
        "vram_used": byte_count("Combined dedicated GPU memory in use?"),
        "vram_total": byte_count("Combined dedicated GPU memory capacity?"),
    }


def native_number(text):
    # The agent emits round-trippable f64. Do not round an invalid response into a pass.
    number = Decimal(text)
    if not gate.safe_decimal(number, gate.MAX_SAFE_INTEGER) or Decimal(str(float(number))) != number:
        raise gate.InputError("invalid agent number")
    return number


def snapshot_metrics(data, platform, names):
    if len(data) > MAX_SNAPSHOT_BYTES:
        raise gate.InputError("agent response too large")
    try:
        snapshot = json.loads(
            data.decode("utf-8"), object_pairs_hook=gate.unique_object,
            parse_constant=gate.reject_constant, parse_float=native_number,
        )
    except (ValueError, ArithmeticError, RecursionError):
        raise gate.InputError("invalid agent JSON") from None
    gate.require_fields(snapshot, SNAPSHOT_FIELDS, "agent snapshot")
    metrics, gpus = snapshot["metrics"], snapshot["gpus"]
    if (type(snapshot["version"]) is not int or snapshot["version"] != 2
            or not isinstance(snapshot["agent_version"], str) or not snapshot["agent_version"]
            or snapshot["platform"] != platform or not isinstance(metrics, dict) or not isinstance(gpus, list)):
        raise gate.InputError("expected a local v2 snapshot")
    for gpu in gpus:
        gate.require_fields(gpu, ("key", "name", "metrics"), "agent GPU")
        if not isinstance(gpu["metrics"], dict):
            raise gate.InputError("expected a local v2 snapshot")
    gpus = [gpu["metrics"] for gpu in gpus]
    for name in names:
        if not all(name in readings for readings in (gpus if name in COMBINED else [metrics])):
            raise gate.InputError("expected a local v2 snapshot with the required metrics")
    # Keep percentage limits even on panes outside the current selection.
    for metric in (metric for readings in (metrics, *gpus) for metric in readings.values()):
        if (isinstance(metric, dict) and metric.get("unit") == "percent"
                and "value" in metric and not gate.safe_percent(metric["value"])):
            raise gate.InputError("invalid agent percentage")
    return {name: combined(name, metrics.get("gpu_count"), [readings[name] for readings in gpus])
            if name in COMBINED else metrics[name] for name in names}


def combined(name, count, readings):
    """One Windows reading for all GPUs. It is unavailable if any of them has none."""
    unit, source = gate.unit_and_source("windows", name)
    parsed = [gate.parse_agent_metric(metric, "windows", name)[1] for metric in readings]
    if not isinstance(count, dict):
        raise gate.InputError("expected the number of GPUs")
    if count.get("status") == "unavailable":
        # The agent could not list every GPU.
        attempted, reason = count.get("attempted_at_unix_ms"), count.get("reason")
    elif not gate.safe_integer(count.get("value")) or count["value"] != len(readings):
        raise gate.InputError("unexpected number of GPUs")
    elif not readings:
        attempted, reason = count.get("observed_at_unix_ms"), "not_present"
    elif None in parsed:
        return readings[parsed.index(None)]
    else:
        # The agent reads all GPUs in one pass.
        if len({(reading.start, reading.end) for reading in parsed}) > 1:
            raise gate.InputError("GPU readings from different times")
        return dict(readings[0], value=COMBINED[name](reading.value for reading in parsed))
    return {"status": "unavailable", "unit": unit, "source": source,
            "attempted_at_unix_ms": attempted, "reason": reason}


def selected_metrics(data, platform, pane):
    selected = snapshot_metrics(data, platform, gate.PANES[platform][pane])
    for name, metric in selected.items():
        gate.parse_agent_metric(metric, platform, name)
        if isinstance(metric.get("value"), Decimal):
            metric["value"] = float(metric["value"])
    if pane == "Memory":
        gate.check_memory_bounds(selected)
    elif pane == "GPU":
        gate.check_gpu_memory_bounds(selected)
    return selected


def remaining_timeout(started):
    # Subtract elapsed time first. Adding the budget to a large clock value
    # can round the remaining wait above the limit even on the same tick.
    elapsed = time.monotonic() - started
    return max(0, AGENT_TIMEOUT_SECONDS - elapsed)


def start_on_mark(agent, reader):
    # Only the child pipes use a worker. Keep both UI marks on the same
    # terminal thread, and never pass a reference timestamp to the agent.
    started = time.monotonic()
    pending = reader.submit(agent.stderr.read, len(READY))
    if pending.result(timeout=remaining_timeout(started)) != READY:
        raise gate.InputError("local agent did not signal readiness")
    ready_at = time.monotonic()
    start = mark("Ready. Enter at the first refresh within 60 seconds.")
    if time.monotonic() - ready_at >= MARK_TIMEOUT_SECONDS:
        raise Incomplete
    if agent.stdin.write(b"G") != 1:
        raise gate.InputError("local agent could not start")
    agent.stdin.flush()
    agent.stdin.close()
    return start


def second_mark(agent, reader, on_mark):
    label = "Enter at the next refresh. Remember the displayed readings."
    if not on_mark:
        return mark(label)

    # A console read can wait indefinitely. Keep it on the main thread, but
    # bound a stalled child's lifetime even if the operator steps away.
    marked = Event()

    def guard_child():
        limit = gate.MAX_WINDOW_MS / 1000 + AGENT_TIMEOUT_SECONDS
        if not marked.wait(limit) and agent.poll() is None:
            agent.kill()
            agent.wait(timeout=AGENT_TIMEOUT_SECONDS)
            raise gate.InputError("local agent stalled before the second mark")

    guard = reader.submit(guard_child)
    try:
        return mark(label)
    finally:
        marked.set()
        guard.result()


def marked_snapshot(platform, *, points_only):
    binary = ROOT / "target" / "debug" / ("t3th3r.exe" if platform == "windows" else "t3th3r")
    command = [str(binary), "agent", "--once", "--json"]
    on_mark = platform == "windows" and not points_only
    if on_mark:
        command.append("--on-mark")
    else:
        start = mark("Enter at the first refresh.")
    control = subprocess.PIPE if on_mark else subprocess.DEVNULL
    with subprocess.Popen(
        command, cwd=ROOT, stdin=control, stdout=subprocess.PIPE, stderr=control,
    ) as agent, ThreadPoolExecutor(max_workers=1) as reader:
        try:
            if on_mark:
                start = start_on_mark(agent, reader)
            end = second_mark(agent, reader, on_mark)
            # Point readings retain only the second mark. Check their interval now.
            if points_only and not gate.MIN_WINDOW_MS <= end - start <= gate.MAX_WINDOW_MS:
                raise Incomplete
            # A bounded pipe read works on both Windows and macOS. Kill the child
            # before joining the reader if the deadline or byte limit is hit.
            started = time.monotonic()
            pending = reader.submit(agent.stdout.read, MAX_SNAPSHOT_BYTES + 1)
            data = pending.result(timeout=remaining_timeout(started))
            if len(data) > MAX_SNAPSHOT_BYTES:
                raise gate.InputError("agent response too large")
            if agent.wait(timeout=remaining_timeout(started)):
                raise gate.InputError("local agent failed")
            if on_mark:
                extra = reader.submit(agent.stderr.read, 1)
                if extra.result(timeout=remaining_timeout(started)):
                    raise gate.InputError("unexpected local agent response")
        finally:
            if agent.poll() is None:
                agent.kill()
    return start, end, data


def observe(platform, pane):
    start, end, data = marked_snapshot(platform, points_only=pane == "Memory")
    selected = selected_metrics(data, platform, pane)
    reference = {}
    for name, value in transcribe(platform, pane).items():
        unit, _ = gate.METRICS[platform][name]
        reading = {"value": value, "unit": unit, "observed_at_unix_ms": end}
        if unit == "percent":
            reading["window_start_unix_ms"] = start
        reference[name] = reading
    if pane == "GPU":
        gate.check_gpu_memory_bounds(reference)
    return selected, reference


def observe_temperature():
    _, end, data = marked_snapshot("windows", points_only=True)
    selected = snapshot_metrics(data, "windows", ("temperature",))
    status, agent = gate.parse_agent_metric(selected["temperature"], "windows", "temperature")
    text = prompt("Highest main GPU temperature at the second refresh (Celsius, number only)?")
    if not text:
        raise Incomplete
    if not re.fullmatch(r"[0-9]{1,3}(?:\.[0-9])?", text):
        raise gate.InputError("expected Celsius with at most one fractional digit")
    reference = gate.parse_reading(
        {"value": Decimal(text), "unit": "celsius", "observed_at_unix_ms": end}, "celsius",
    )
    return status, agent, reference


def temperature_summary(decision, results, too_close):
    print(f"Supplemental Windows GPU temperature {decision} (Task Manager, in memory only)")
    for scenario, result in results.items():
        print(f"{scenario} temperature {result.summary()}")
    if any(too_close.values()):
        print(f"agent_too_close={too_close['agent']} reference_too_close={too_close['reference']}")


def compare_gpu_temperature():
    print("Supplemental Task Manager check, in memory only. Use idle and approved steady conditions.\n"
          "Mark consecutive one-second refreshes. Enter ? if a reading or its definition is uncertain.\n"
          "Exclude software and display-only adapters, hot-spot and memory temperatures.", file=sys.stderr)
    if prompt("Can you see comparable main GPU Celsius readings for ALL the same physical render GPUs "
              "at the same refresh? Type yes to confirm.").lower() != "yes":
        raise Incomplete

    results = {scenario: gate.MetricResult() for scenario in gate.SCENARIOS}
    previous = {}
    too_close = {"agent": 0, "reference": 0}
    interrupted = False
    try:
        for scenario, result in results.items():
            for number in range(1, TEMPERATURE_PAIRS + 1):
                print(f"{scenario} / GPU temperature / {number} of {TEMPERATURE_PAIRS}", file=sys.stderr)
                status, agent, reference = observe_temperature()
                # Preserve aligned misses even if spacing or another pair makes the run incomplete.
                for side, reading in (("agent", agent), ("reference", reference)):
                    if reading is None:
                        continue
                    if side in previous and reading.end - previous[side] < gate.MIN_WINDOW_MS:
                        too_close[side] += 1
                        if reading.end == previous[side]:
                            result.counts[f"reused_{side}"] += 1
                    previous[side] = reading.end
                outcome = status if agent is None else result.score(agent, reference)
                result.counts[outcome] += 1
    except (Incomplete, KeyboardInterrupt):
        interrupted = True
    except (gate.InputError, OSError, subprocess.TimeoutExpired, UnicodeError):
        # There is no saved file to recover earlier misses from. Preserve only
        # finished aggregates and let main return the original invalid result.
        if any(result.counts for result in results.values()):
            temperature_summary("INVALID", results, too_close)
        raise

    complete = all(result.counts["passed"] + result.counts["outside_tolerance"] == TEMPERATURE_PAIRS
                   for result in results.values())
    if interrupted or any(too_close.values()) or not complete:
        decision, code = "INCOMPLETE", 3
    elif any(result.counts["outside_tolerance"] for result in results.values()):
        decision, code = "FAIL", 1
    else:
        decision, code = "PASS", 0
    temperature_summary(decision, results, too_close)
    return code


def collect(platform):
    samples = []
    for scenario in gate.SCENARIOS:
        rows = [
            {"scenario": scenario, "agent": {}, "reference": {}}
            for _ in range(gate.MIN_CPU_PAIRS)
        ]
        for pane in gate.PANES[platform]:
            for number, row in enumerate(rows, 1):
                print(f"{scenario} / {pane} / {number} of {len(rows)}", file=sys.stderr)
                print(f"At the second refresh, note {OBSERVATIONS[platform][pane]}.", file=sys.stderr)
                selected, reference = observe(platform, pane)
                row["agent"].update(selected)
                row["reference"].update(reference)
        samples.extend(rows)
    return {"version": gate.CAPTURE_VERSION, "platform": platform, "evidence": "physical", "samples": samples}


def private_directory():
    folder = Path.cwd().resolve(strict=True)
    if folder.is_relative_to(ROOT) or folder.drive.startswith("\\\\"):
        raise gate.InputError("run --save from a private local directory outside the checkout")
    info = folder.stat()
    if os.name == "posix" and (info.st_mode & 0o077 or info.st_uid != os.getuid()):
        raise gate.InputError("choose a private directory owned by the current user")
    return folder, info


def verify_destination(target):
    folder, info = private_directory()
    original, previous = target
    if folder != original or not os.path.samestat(info, previous):
        raise gate.InputError("private save directory changed during capture")


def save_capture(target, platform, encoded):
    verify_destination(target)
    folder, original = target
    name = f"m1-{platform}-{uuid4().hex}.json"
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL
    with ExitStack() as stack:
        if os.name == "posix":
            directory = os.open(folder, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
            stack.callback(os.close, directory)
            if not os.path.samestat(os.fstat(directory), original):
                raise gate.InputError("private save directory changed during capture")
            descriptor = os.open(name, flags, 0o600, dir_fd=directory)
        else:
            descriptor = os.open(folder / name, flags | os.O_BINARY, 0o600)
        file = stack.enter_context(os.fdopen(descriptor, "wb"))
        verify_destination(target)
        file.write(encoded)
    print(f"Private capture created in the current directory as {name}", file=sys.stderr)


def main():
    try:
        if sys.argv[1:] not in ([], ["--save"], ["--gpu-temperature"]):
            raise gate.InputError("usage: capture_m1_accuracy.py [--save | --gpu-temperature]")
        platform = PLATFORMS.get(sys.platform)
        if not platform or not sys.stdin.isatty() or not sys.stderr.isatty():
            raise gate.InputError("use an interactive local terminal on macOS or Windows")
        if sys.argv[1:] == ["--gpu-temperature"]:
            if platform != "windows":
                raise gate.InputError("--gpu-temperature requires Windows")
            return compare_gpu_temperature()
        folder = private_directory() if sys.argv[1:] == ["--save"] else None
        print("Use authorized idle and steady conditions. Mark consecutive one-second UI updates.\n"
              "Enter percentages without %, memory with units (e.g. 8 GiB). Type ? if unsure.",
              file=sys.stderr)
        encoded = json.dumps(collect(platform), allow_nan=False, indent=2).encode("utf-8") + b"\n"
        capture = gate.read_capture(BytesIO(encoded))
        results = gate.compare(capture)
        if folder is not None:
            save_capture(folder, platform, encoded)
        return gate.report(capture, *results)
    except (Incomplete, KeyboardInterrupt):
        print("M1 accuracy INCOMPLETE (observation interrupted, uncertain or mistimed)", file=sys.stderr)
        return 3
    except gate.InputError as error:
        print(f"M1 accuracy INVALID ({error})", file=sys.stderr)
        return 2
    except (OSError, subprocess.TimeoutExpired, UnicodeError):
        print("M1 accuracy INVALID (check the local build, terminal and private directory)", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())

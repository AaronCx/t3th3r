"""Compare native M1 agent metrics with independent references supplied on stdin."""

from collections import Counter
from dataclasses import dataclass, field
from decimal import Decimal, InvalidOperation, ROUND_CEILING, ROUND_UP, localcontext
from fractions import Fraction
from itertools import pairwise
import json
import sys


MAX_INPUT_BYTES = 1024 * 1024
CAPTURE_VERSION = 3
MAX_SAMPLES = 256
MAX_SAFE_INTEGER = 2**53 - 1
MAX_DECIMAL_DIGITS = 128
MAX_DECIMAL_EXPONENT = 512
MIN_CPU_PAIRS = 3
MIN_WINDOW_MS = 750
MAX_WINDOW_MS = 1500
MAX_ENDPOINT_SKEW_MS = 250
MAX_INSTANT_SKEW_MS = 500
MAX_ERROR_PERCENT = 5
MAX_ISSUE_LINES = 32
SCENARIOS = ("idle", "steady")
METRICS = {
    "macos": {
        "cpu_usage": ("percent", "mach_cpu"),
        "memory_total": ("bytes", "macos_sysctl"),
        "memory_used": ("bytes", "mach_vm"),
        "swap_used": ("bytes", "macos_sysctl"),
    },
    "windows": {
        "cpu_usage": ("percent", "windows_pdh"),
        "cpu_logical_cores": ("count", "windows_system_info"),
        "uptime": ("seconds", "windows_tick_count"),
        "memory_total": ("bytes", "windows_memory"),
        "memory_used": ("bytes", "windows_memory"),
        "gpu_usage": ("percent", "windows_pdh"),
        "gpu_memory_used": ("bytes", "windows_pdh"),
        "gpu_memory_total": ("bytes", "windows_d3dkmt"),
    },
}
GIB = 1024**3
# The last digit each UI shows, in the metric's unit. Its GB is 2**30 bytes.
# References are read off that display, so half of this step is rounding, not agent error.
# Task Manager rounds to the nearest digit, as a real comparison showed.
DISPLAY_STEPS = {
    # Activity Monitor: hundredths of a percent and of a GB.
    "macos": {
        "cpu_usage": Fraction(1, 100),
        "memory_total": Fraction(GIB, 100),
        "memory_used": Fraction(GIB, 100),
        "swap_used": Fraction(GIB, 100),
    },
    # Task Manager: whole percents, tenths of a GB and whole seconds.
    "windows": {
        "cpu_usage": Fraction(1),
        "cpu_logical_cores": Fraction(0),  # An exact count. Nothing is rounded.
        "uptime": Fraction(1),
        "memory_total": Fraction(GIB, 10),
        "memory_used": Fraction(GIB, 10),
        "gpu_usage": Fraction(1),
        "gpu_memory_used": Fraction(GIB, 10),
        "gpu_memory_total": Fraction(GIB, 10),
    },
}
# References that can be made of two displayed numbers: capacity minus Available, or a sum over two GPUs.
# Each number can be half a step off.
TWO_NUMBERS = {
    "macos": (),
    "windows": ("memory_used", "gpu_memory_used", "gpu_memory_total"),
}
PANES = {
    "macos": {
        "CPU": ("cpu_usage",),
        "Memory": ("memory_total", "memory_used", "swap_used"),
    },
    "windows": {
        "CPU": ("cpu_usage", "cpu_logical_cores", "uptime"),
        "Memory": ("memory_total", "memory_used"),
        "GPU": ("gpu_usage", "gpu_memory_used", "gpu_memory_total"),
    },
}
OUTCOMES = (
    "passed",
    "outside_tolerance",
    "unaligned",
    "unavailable",
    "unsupported",
    "reused_reference",
    "reused_agent",
)


class InputError(ValueError):
    """A rejected input with a diagnostic that never contains the input itself."""


@dataclass(frozen=True)
class Reading:
    value: int | Decimal
    end: int
    start: int | None


@dataclass
class MetricResult:
    display_step: Fraction = Fraction(0)
    max_rounding: Fraction = Fraction(0)
    report_unit: int = 1
    pairs: int = 0
    total_difference: Fraction = Fraction(0)
    total_reference: Fraction = Fraction(0)
    counts: Counter = field(default_factory=Counter)
    max_error_percent: Fraction | None = None
    max_skew_ms: int | None = None
    zero_references: int = 0
    zero_mismatches: int = 0

    def score(self, agent, reference):
        skew = abs(agent.end - reference.end)
        if reference.start is not None:
            skew = max(skew, abs(agent.start - reference.start))
        self.max_skew_ms = max(self.max_skew_ms or 0, skew)
        if not aligned(agent, reference):
            return "unaligned"
        # Exact even at the tolerance boundary and for very small readings.
        expected = Fraction(reference.value)
        difference = Fraction(agent.value) - expected
        self.pairs += 1
        self.total_difference += difference
        self.total_reference += expected
        error = abs(difference)
        passed = error <= expected * MAX_ERROR_PERCENT / 100 + self.display_step / 2
        if expected == 0:
            self.zero_references += 1
            self.zero_mismatches += int(not passed)
        else:
            self.max_error_percent = max(self.max_error_percent or Fraction(0), error / expected * 100)
        return "passed" if passed else "outside_tolerance"

    def average_passed(self):
        # The larger of the two limits, not their sum. Rounding alone never fails this:
        # an average of rounding errors is at most as large as the largest of them.
        limit = max(self.total_reference * MAX_ERROR_PERCENT / 100, self.pairs * self.max_rounding)
        return abs(self.total_difference) <= limit

    def summary(self):
        details = " ".join(f"{key}={self.counts[key]}" for key in OUTCOMES)
        error = self.max_error_percent
        display = "n/a"
        if error is not None:
            # Round the reported upper bound up so a narrow failure never displays as 5%.
            with localcontext(prec=6, rounding=ROUND_CEILING):
                display = str(Decimal(error.numerator) / Decimal(error.denominator))
        skew = self.max_skew_ms if self.max_skew_ms is not None else "n/a"
        average = "n/a"
        if self.pairs:
            mean = self.total_difference / self.pairs / self.report_unit
            # Round away from zero so a narrow failure never displays as the limit.
            with localcontext(prec=6, rounding=ROUND_UP):
                average = f"{Decimal(mean.numerator) / Decimal(mean.denominator):+}" if mean else "0"
        return (f"{details} max_error_pct={display} zero_references={self.zero_references} "
                f"zero_mismatches={self.zero_mismatches} max_skew_ms={skew} mean_diff={average}")


def unique_object(items):
    obj = {}
    for key, value in items:
        if key in obj:
            raise InputError("duplicate JSON key")
        obj[key] = value
    return obj


def reject_constant(_):
    raise InputError("non-finite JSON number")


def require_fields(obj, fields, label):
    if not isinstance(obj, dict) or obj.keys() != set(fields):
        raise InputError(f"unexpected or missing {label} fields")


def read_capture(stdin):
    try:
        data = stdin.read(MAX_INPUT_BYTES + 1)
    except OSError:
        raise InputError("could not read stdin") from None
    if len(data) > MAX_INPUT_BYTES:
        raise InputError("stdin exceeds 1 MiB")

    try:
        capture = json.loads(
            data.decode("utf-8"),
            object_pairs_hook=unique_object,
            parse_constant=reject_constant,
            parse_float=Decimal,
        )
    except InputError:
        raise
    except (ValueError, InvalidOperation, RecursionError):
        raise InputError("expected a UTF-8 JSON capture") from None

    require_fields(capture, ("version", "platform", "evidence", "samples"), "capture")
    version = capture["version"]
    if type(version) is int and version in (1, 2):
        raise InputError(f"capture version {version} is obsolete. Recollect with capture version {CAPTURE_VERSION}")
    if type(version) is not int or version != CAPTURE_VERSION:
        raise InputError(f"expected capture version {CAPTURE_VERSION}")
    if capture["platform"] not in ("macos", "windows"):
        raise InputError("expected macos or windows")
    if capture["evidence"] not in ("synthetic", "physical"):
        raise InputError("expected synthetic or physical evidence")
    if not isinstance(capture["samples"], list) or len(capture["samples"]) > MAX_SAMPLES:
        raise InputError("expected an array of up to 256 samples")
    return capture


def safe_integer(value, minimum=0):
    return type(value) is int and minimum <= value <= MAX_SAFE_INTEGER


def safe_decimal(value, maximum):
    if type(value) is int:
        return 0 <= value <= maximum
    if not isinstance(value, Decimal) or not value.is_finite() or not 0 <= value <= maximum:
        return False
    parts = value.as_tuple()
    return len(parts.digits) <= MAX_DECIMAL_DIGITS and abs(parts.exponent) <= MAX_DECIMAL_EXPONENT


def safe_percent(value):
    return safe_decimal(value, 100)


def safe_temperature(value):
    # Exact multiples of one tenth. Avoid Decimal context rounding at the boundary.
    return safe_decimal(value, 200) and value > 0 and (Fraction(value) * 10).denominator == 1


def parse_reading(metric, unit, extra_fields=(), *, minimum=0):
    fields = ("value", "unit", "observed_at_unix_ms", *extra_fields)
    if unit == "percent":
        fields += ("window_start_unix_ms",)
    require_fields(metric, fields, "reading")

    value = metric["value"]
    end = metric["observed_at_unix_ms"]
    start = metric.get("window_start_unix_ms")
    if metric["unit"] != unit:
        raise InputError("unexpected reading unit")
    if unit == "percent":
        valid = safe_percent(value)
    elif unit == "celsius":
        valid = safe_temperature(value)
    else:
        valid = safe_integer(value, minimum)
    if not valid:
        raise InputError("reading value is out of range or has the wrong type")
    if not safe_integer(end, minimum=1) or (unit == "percent" and not safe_integer(start, minimum=1)):
        raise InputError("reading timestamp is out of range or has the wrong type")
    return Reading(value, end, start)


def parse_agent_metric(metric, platform, name):
    # Supplemental only. METRICS remains the exact v3 capture contract.
    if platform == "windows" and name == "temperature":
        unit, source = "celsius", "windows_d3dkmt"
    else:
        unit, source = METRICS[platform][name]
    expected_status = "estimated" if platform == "macos" and name == "memory_used" else "measured"
    minimum = 1 if name == "cpu_logical_cores" else 0
    if not isinstance(metric, dict):
        raise InputError("expected an agent metric object")
    status = metric.get("status")
    if status == "unsupported":
        require_fields(metric, ("status", "unit", "source"), "unsupported agent metric")
        if metric["unit"] != unit or metric["source"] is not None:
            raise InputError("unexpected unsupported agent metric unit or source")
        return status, None
    if metric.get("source") != source or metric.get("unit") != unit:
        raise InputError("unexpected agent metric unit or source")
    if status == "unavailable":
        require_fields(metric, ("status", "unit", "source", "attempted_at_unix_ms"), "unavailable agent metric")
        if not safe_integer(metric["attempted_at_unix_ms"], minimum=1):
            raise InputError("attempted timestamp is out of range or has the wrong type")
        return status, None
    if status != expected_status:
        raise InputError("unexpected agent metric status")
    return status, parse_reading(metric, unit, ("status", "source"), minimum=minimum)


def window_duration_valid(reading):
    return MIN_WINDOW_MS <= reading.end - reading.start <= MAX_WINDOW_MS


def aligned(agent, reference):
    if reference.start is None:
        return abs(agent.end - reference.end) <= MAX_INSTANT_SKEW_MS
    return (
        window_duration_valid(agent)
        and window_duration_valid(reference)
        and abs(agent.start - reference.start) <= MAX_ENDPOINT_SKEW_MS
        and abs(agent.end - reference.end) <= MAX_ENDPOINT_SKEW_MS
    )


def overlapping_samples(windows):
    overlaps = []
    previous_end = 0
    for start, end, number in sorted(windows):
        if start < previous_end:
            overlaps.append(number)
        previous_end = max(end, previous_end)
    return overlaps


def check_memory_bounds(metrics):
    total = metrics["memory_total"].get("value")
    used = metrics["memory_used"].get("value")
    if total == 0 or (total is not None and used is not None and used > total):
        raise InputError("inconsistent physical memory readings")


def check_gpu_memory_bounds(metrics):
    total = metrics["gpu_memory_total"].get("value")
    used = metrics["gpu_memory_used"].get("value")
    if total is not None and used is not None and used > total:
        raise InputError("inconsistent dedicated GPU memory readings")


def point_timing_issues(samples, platform):
    points = [name for name, (unit, _) in METRICS[platform].items() if unit != "percent"]
    for side in ("agent", "reference"):
        times = {name: [] for name in points}
        for number, sample in enumerate(samples, 1):
            readings = sample[side]
            for name in points:
                if "observed_at_unix_ms" in readings[name]:
                    times[name].append((readings[name]["observed_at_unix_ms"], number))
            for pane in PANES[platform].values():
                first = last = None
                for name in pane:
                    observed = readings[name].get("observed_at_unix_ms")
                    if observed is None:
                        continue
                    first = min(first, observed) if first is not None else observed
                    last = max(last, observed) if last is not None else observed
                    if last - first > MAX_INSTANT_SKEW_MS:
                        yield number, name, f"{side}_pane_skew"
                        break
        for name, observations in times.items():
            for (previous, _), (current, number) in pairwise(sorted(observations)):
                # Exact duplicates are already counted as reused readings.
                if 0 < current - previous < MIN_WINDOW_MS:
                    yield number, name, f"{side}_too_close"


def new_result(platform, name):
    step = DISPLAY_STEPS[platform][name]
    return MetricResult(
        display_step=step,
        max_rounding=step if name in TWO_NUMBERS[platform] else step / 2,
        report_unit=GIB if METRICS[platform][name][0] == "bytes" else 1,
    )


def compare(capture):
    platform = capture["platform"]
    metrics = METRICS[platform]
    results = {
        scenario: {name: new_result(platform, name) for name in metrics}
        for scenario in SCENARIOS
    }
    issues = []
    seen_reference_times = {name: set() for name in metrics}
    seen_agent_times = {name: set() for name in metrics}
    agent_windows = {name: [] for name, (unit, _) in metrics.items() if unit == "percent"}
    reference_windows = {name: [] for name in agent_windows}

    for number, sample in enumerate(capture["samples"], 1):
        require_fields(sample, ("scenario", "agent", "reference"), "sample")
        scenario = sample["scenario"]
        if scenario not in SCENARIOS:
            raise InputError("expected idle or steady scenario")
        require_fields(sample["agent"], metrics, "agent metric set")
        require_fields(sample["reference"], metrics, "reference metric set")

        for name, (unit, _) in metrics.items():
            result = results[scenario][name]
            minimum = 1 if name == "cpu_logical_cores" else 0
            status, agent = parse_agent_metric(sample["agent"][name], platform, name)
            reference = parse_reading(sample["reference"][name], unit, minimum=minimum)
            reference_time = (reference.start, reference.end)
            if reference_time in seen_reference_times[name]:
                result.counts["reused_reference"] += 1
                issues.append((number, name, "reused_reference"))
            seen_reference_times[name].add(reference_time)

            if unit == "percent" and window_duration_valid(reference):
                reference_windows[name].append((*reference_time, number))
            if agent is None:
                result.counts[status] += 1
                issues.append((number, name, status))
                continue
            agent_time = (agent.start, agent.end)
            if agent_time in seen_agent_times[name]:
                result.counts["reused_agent"] += 1
                issues.append((number, name, "reused_agent"))
            seen_agent_times[name].add(agent_time)
            if unit == "percent" and window_duration_valid(agent):
                agent_windows[name].append((*agent_time, number))

            outcome = result.score(agent, reference)
            result.counts[outcome] += 1
            if outcome != "passed":
                issues.append((number, name, outcome))
        check_memory_bounds(sample["agent"])
        check_memory_bounds(sample["reference"])
        if platform == "windows":
            check_gpu_memory_bounds(sample["agent"])
            check_gpu_memory_bounds(sample["reference"])

    overlaps = {}
    for name in agent_windows:
        agent = overlapping_samples(agent_windows[name])
        reference = overlapping_samples(reference_windows[name])
        overlaps[name] = len(agent), len(reference)
        issues.extend((number, name, "agent_overlap") for number in agent)
        issues.extend((number, name, "reference_overlap") for number in reference)
    issues.extend(point_timing_issues(capture["samples"], platform))
    return results, overlaps, issues


def report(capture, results, overlaps, issues):
    cpu_pairs = {
        scenario: metrics["cpu_usage"].counts["passed"] + metrics["cpu_usage"].counts["outside_tolerance"]
        for scenario, metrics in results.items()
    }
    averages = [
        (scenario, name) for scenario, metrics in results.items()
        for name, result in metrics.items() if not result.average_passed()
    ]
    causes = Counter(reason for _, _, reason in issues)
    causes.update("average_outside_tolerance" for _ in averages)
    misses = {"outside_tolerance", "average_outside_tolerance"}
    if any(pairs < MIN_CPU_PAIRS for pairs in cpu_pairs.values()) or causes.keys() - misses:
        status, exit_code = "INCOMPLETE", 3
    elif causes:
        status, exit_code = "FAIL", 1
    else:
        status, exit_code = "PASS", 0

    evidence = capture["evidence"]
    evidence_label = (
        "synthetic evidence, no hardware proof" if evidence == "synthetic" else "declared physical evidence"
    )
    print(f"M1 accuracy {status} ({evidence_label})")
    print(f"platform={capture['platform']} samples={len(capture['samples'])}")
    if capture["platform"] == "windows":
        print("GPU temperature is scored separately with capture_m1_accuracy.py --gpu-temperature")
    for scenario, metrics in results.items():
        print(f"{scenario} cpu_pairs={cpu_pairs[scenario]} required={MIN_CPU_PAIRS}")
        for name, result in metrics.items():
            print(f"{scenario} {name} {result.summary()}")
    for name, (agent, reference) in overlaps.items():
        print(f"{name} agent_overlaps={agent} reference_overlaps={reference}")
    if causes:
        print("issues " + " ".join(f"{reason}={count}" for reason, count in sorted(causes.items())))
    for scenario, name in averages:
        print(f"scenario={scenario} metric={name} issue=average_outside_tolerance")
    for number, name, reason in sorted(issues)[:MAX_ISSUE_LINES]:
        print(f"sample={number} metric={name} issue={reason}")
    if len(issues) > MAX_ISSUE_LINES:
        print(f"additional_issues={len(issues) - MAX_ISSUE_LINES}")
    return exit_code


def main():
    try:
        if len(sys.argv) != 1:
            raise InputError("supply the capture on stdin without arguments")
        capture = read_capture(sys.stdin.buffer)
        results = compare(capture)
    except InputError as error:
        print(f"M1 accuracy INVALID ({error})", file=sys.stderr)
        return 2
    return report(capture, *results)


if __name__ == "__main__":
    sys.exit(main())

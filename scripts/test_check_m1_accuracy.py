from decimal import Decimal, ROUND_HALF_UP
import json
from pathlib import Path
from random import Random
import subprocess
import sys
import unittest

from check_m1_accuracy import (
    CAPTURE_VERSION, MAX_INPUT_BYTES, MAX_ISSUE_LINES, MAX_SAFE_INTEGER, MIN_CPU_PAIRS, Reading, compare,
)


SCRIPT = Path(__file__).with_name("check_m1_accuracy.py")
FIXTURES = SCRIPT.parent.parent / "tests" / "fixtures" / "m1-accuracy"
PROCEDURE = SCRIPT.parent.parent / "docs" / "m1-accuracy.md"
NEW_METRICS = (
    ("macos", "swap_used"), ("windows", "cpu_logical_cores"), ("windows", "uptime"),
    ("windows", "vram_total"),
)


GIB = 1024**3
# What each UI shows, stated here independently of the checker.
SHOWN_PERCENT = {"macos": Decimal("0.01"), "windows": Decimal(1)}
SHOWN_BYTES = {"macos": Decimal("0.01") * GIB, "windows": Decimal("0.1") * GIB}


def fixture(platform="macos"):
    return (FIXTURES / f"{platform}-synthetic.json").read_bytes()


def shown(value, step):
    return (value / step).to_integral_value(rounding=ROUND_HALF_UP) * step


def shown_percent(platform, value):
    if platform == "macos":
        # Activity Monitor shows Idle. The observer enters 100 minus that number.
        return 100 - shown(100 - value, SHOWN_PERCENT[platform])
    return shown(value, SHOWN_PERCENT[platform])


def shown_amount(platform, value):
    return int(shown(Decimal(value), SHOWN_BYTES[platform]).to_integral_value(rounding=ROUND_HALF_UP))


def perfect_capture(platform, rows=60):
    """An agent with no error at all, next to references rounded the way the UI shows them."""
    def percent(value):
        return shown_percent(platform, value)

    def amount(value):
        return shown_amount(platform, value)

    template = json.loads(fixture(platform))["samples"][0]
    samples = []
    for index in range(rows):
        sample = json.loads(json.dumps(template))
        sample["scenario"] = "idle" if index < rows // 2 else "steady"
        busy = Decimal(index) * Decimal("0.137")
        total = 16 * GIB - 87_654_321
        used = 3 * GIB + index * 45_678_901
        truth = {"cpu_usage": busy, "memory_total": total, "memory_used": used}
        reference = {"cpu_usage": percent(busy), "memory_total": amount(total), "memory_used": amount(used)}
        if platform == "macos":
            truth["swap_used"] = index * 1_234_567
            reference["swap_used"] = amount(truth["swap_used"])
        else:
            # The observer enters usable capacity minus Available, both as displayed.
            reference["memory_used"] = amount(total) - amount(total - used)
            truth["busiest_engine_usage"] = busy / 3
            truth["vram_used"] = index * 12_345_678
            truth["vram_total"] = 12 * GIB - 98_765_432
            reference["busiest_engine_usage"] = percent(truth["busiest_engine_usage"])
            for name in ("vram_used", "vram_total"):
                reference[name] = amount(truth[name])
        for side, values in (("agent", truth), ("reference", reference)):
            for name, metric in sample[side].items():
                if name in values:
                    value = values[name]
                    metric["value"] = float(value) if isinstance(value, Decimal) else value
                for field in ("observed_at_unix_ms", "window_start_unix_ms"):
                    if field in metric:
                        metric[field] += index * 3000
        samples.append(sample)
    return {"version": CAPTURE_VERSION, "platform": platform, "evidence": "synthetic", "samples": samples}


def with_values(platform, scenario, name, pairs):
    """The bundled capture with other values for one metric in one scenario."""
    capture = json.loads(fixture(platform))
    rows = [sample for sample in capture["samples"] if sample["scenario"] == scenario]
    for row, (agent, reference) in zip(rows, pairs, strict=True):
        row["agent"][name]["value"] = agent
        row["reference"][name]["value"] = reference
    return capture


def judged(platform, name, pairs):
    """Whether single pairs, and then the average as well, accept these values."""
    results, _, _ = compare({"platform": platform, "samples": []})
    result = results["idle"][name]
    outcomes = {result.score(Reading(agent, 2000, 1000), Reading(reference, 2000, 1000))
                for agent, reference in pairs}
    by_pair = outcomes == {"passed"}
    return by_pair, by_pair and result.average_passed()


class AccuracyCheckTests(unittest.TestCase):
    def check_capture(self, capture, exit_code):
        if not isinstance(capture, bytes):
            capture = json.dumps(capture).encode("utf-8")
        result = subprocess.run(
            [sys.executable, "-B", str(SCRIPT)], input=capture, capture_output=True, text=False,
            check=False, timeout=10,
        )
        stdout = result.stdout.decode("utf-8")
        stderr = result.stderr.decode("utf-8")
        self.assertEqual(result.returncode, exit_code, (stdout, stderr))
        if exit_code == 2:
            self.assertEqual(stdout, "")
            self.assertIn("M1 accuracy INVALID", stderr)
        else:
            self.assertEqual(stderr, "")
        return stdout or stderr

    def test_synthetic_passes_for_both_platforms_without_observations_in_output(self):
        for platform in ("macos", "windows"):
            with self.subTest(platform=platform):
                report = self.check_capture(fixture(platform), 0)
                self.assertIn("PASS (synthetic evidence, no hardware proof)", report)
                self.assertIn(f"platform={platform} samples=6", report)
                self.assertIn("idle cpu_pairs=3 required=3", report)
                self.assertIn("steady memory_used passed=3", report)
                self.assertIn("max_error_pct=5 zero_references=0 zero_mismatches=0 max_skew_ms=100", report)
                self.assertNotIn("1700000001000", report)
                self.assertNotIn("17179869184", report)
                if platform == "windows":
                    self.assertIn("GPU temperature is scored separately", report)
                    self.assertIn("idle cpu_logical_cores passed=3", report)
                    self.assertIn("steady uptime passed=3", report)
                    self.assertIn("idle busiest_engine_usage passed=3", report)
                    self.assertIn("steady vram_used passed=3", report)
                    self.assertIn("idle vram_total passed=3", report)
                    self.assertIn("steady vram_total passed=3", report)
                    self.assertIn("max_error_pct=n/a zero_references=3 zero_mismatches=0", report)
                    self.assertNotIn("4294967296", report)
                else:
                    self.assertNotIn("temperature", report)
                    self.assertIn("steady swap_used passed=3", report)

    def test_supplemental_temperature_cannot_enter_v4_evidence(self):
        for side in ("agent", "reference"):
            with self.subTest(side=side):
                capture = json.loads(fixture("windows"))
                reading = {"value": 118.5, "unit": "celsius", "observed_at_unix_ms": 1700000001000}
                if side == "agent":
                    reading.update(status="measured", source="windows_d3dkmt")
                capture["samples"][0][side]["temperature"] = reading
                report = self.check_capture(capture, 2)
                self.assertIn(f"missing {side} metric set fields", report)
                self.assertNotIn("118.5", report)

    def test_legacy_capture_requires_recollection(self):
        for platform in ("macos", "windows"):
            for version in (1, 2, 3):
                with self.subTest(platform=platform, version=version):
                    capture = json.loads(fixture(platform))
                    capture["version"] = version
                    capture["evidence"] = "physical"
                    for sample in capture["samples"]:
                        for side in ("agent", "reference"):
                            for metric_platform, name in NEW_METRICS:
                                if platform == metric_platform and (
                                        version == 1 or (version == 2 and name == "vram_total")):
                                    del sample[side][name]
                    report = self.check_capture(capture, 2)
                    self.assertIn(f"capture version {version} is obsolete", report)
                    self.assertIn(f"Recollect with capture version {CAPTURE_VERSION}", report)
                    self.assertNotIn("1700000001000", report)

    def test_physical_label_uses_same_checks(self):
        capture = json.loads(fixture())
        capture["evidence"] = "physical"
        self.assertIn("PASS (declared physical evidence)", self.check_capture(capture, 0))

    def test_used_memory_requires_the_native_status_on_each_platform(self):
        for platform, wrong_status in (("macos", "measured"), ("windows", "estimated")):
            with self.subTest(platform=platform):
                capture = json.loads(fixture(platform))
                capture["samples"][0]["agent"]["memory_used"]["status"] = wrong_status
                report = self.check_capture(capture, 2)
                self.assertIn("unexpected agent metric status", report)

    def test_a_perfect_agent_whose_references_are_rounded_like_the_display_passes(self):
        for platform in ("macos", "windows"):
            with self.subTest(platform=platform):
                report = self.check_capture(perfect_capture(platform), 0)
                self.assertIn("PASS", report)
                self.assertNotIn("issue=", report)

    def test_display_rounding_does_not_excuse_a_real_error(self):
        for platform, name, agent, reference in (
            ("macos", "cpu_usage", 5.3, 5), ("macos", "cpu_usage", 0.006, 0),
            ("macos", "memory_total", 17 * GIB, 16 * GIB), ("macos", "memory_used", 6 * GIB, 8 * GIB),
            ("macos", "swap_used", 6 * 1024**2, 0),
            ("windows", "cpu_usage", 5.8, 5), ("windows", "cpu_usage", 46.9, 50),
            ("windows", "cpu_logical_cores", 9, 8), ("windows", "uptime", 107, 100),
            ("windows", "memory_total", 17 * GIB, 16 * GIB), ("windows", "memory_used", 6 * GIB, 8 * GIB),
            ("windows", "busiest_engine_usage", 0.51, 0), ("windows", "busiest_engine_usage", 1.6, 1),
            ("windows", "busiest_engine_usage", 0, 1),
            ("windows", "vram_used", 3 * GIB // 5, GIB // 2),
            ("windows", "vram_total", 11 * GIB, 12 * GIB),
        ):
            with self.subTest(platform=platform, name=name, agent=agent, reference=reference):
                capture = perfect_capture(platform)
                sample = capture["samples"][0]
                sample["agent"][name]["value"] = agent
                sample["reference"][name]["value"] = reference
                report = self.check_capture(capture, 1)
                self.assertIn(f"sample=1 metric={name} issue=outside_tolerance", report)
                self.assertIn("issues outside_tolerance=1", report.splitlines())

    def test_average_difference_is_reported_with_its_sign(self):
        report = self.check_capture(fixture("windows"), 0).splitlines()
        for start, difference in (
            ("idle cpu_usage ", "+0.25"), ("steady cpu_usage ", "-1"), ("steady busiest_engine_usage ", "-2"),
            ("idle busiest_engine_usage ", "0"), ("idle uptime ", "0"),
            # Memory is in GB of 2**30 bytes, like the display.
            ("idle memory_used ", "-0.0352832"), ("steady vram_used ", "+0.00745059"),
        ):
            with self.subTest(start=start):
                line = next(line for line in report if line.startswith(start))
                self.assertTrue(line.endswith(f" mean_diff={difference}"), line)

        # A one-sided miss that rounding could explain passes, but it is visible.
        for reference in (0, 1):
            with self.subTest(reference=reference):
                pairs = ((reference + 0.4, reference),) * 3
                report = self.check_capture(with_values("windows", "idle", "busiest_engine_usage", pairs), 0)
                line = next(line for line in report.splitlines() if line.startswith("idle busiest_engine_usage "))
                self.assertTrue(line.endswith(" mean_diff=+0.4"), line)

    def test_average_must_be_within_five_percent_or_half_a_digit(self):
        for platform, name, pairs, exit_code in (
            # Half a point is the larger limit up to 10%, and 5% is above it.
            ("windows", "cpu_usage", ((1.5, 1),) * 3, 0),
            ("windows", "cpu_usage", ((1.500001, 1),) * 3, 1),
            ("windows", "cpu_usage", ((10.5, 10),) * 3, 0),
            ("windows", "cpu_usage", ((10.500001, 10),) * 3, 1),
            ("windows", "cpu_usage", ((9.499999, 10),) * 3, 1),
            ("windows", "cpu_usage", ((42, 40),) * 3, 0),
            ("windows", "cpu_usage", ((42.000001, 40),) * 3, 1),
            ("windows", "busiest_engine_usage", ((0.5, 0),) * 3, 0),
            # Misses in both directions cancel out. One-sided ones do not.
            ("windows", "cpu_usage", ((10.9, 10), (9.1, 10), (10, 10)), 0),
            ("windows", "cpu_usage", ((10.9, 10), (10.7, 10), (10, 10)), 1),
            ("macos", "cpu_usage", ((0.055, 0.05),) * 3, 0),
            ("macos", "cpu_usage", ((0.0551, 0.05),) * 3, 1),
            ("macos", "swap_used", ((11 * GIB // 200, GIB // 20),) * 3, 0),
            ("macos", "swap_used", ((111 * GIB // 2000, GIB // 20),) * 3, 1),
        ):
            with self.subTest(platform=platform, name=name, pairs=pairs):
                report = self.check_capture(with_values(platform, "idle", name, pairs), exit_code)
                line = f"scenario=idle metric={name} issue=average_outside_tolerance"
                self.assertEqual(line in report.splitlines(), bool(exit_code), report)
                # No single pair is at fault here.
                self.assertIn(f"idle {name} passed=3 outside_tolerance=0", report)
                self.assertNotIn("sample=", report)
                if exit_code:
                    self.assertIn("M1 accuracy FAIL", report)
                    self.assertIn("issues average_outside_tolerance=1", report.splitlines())

    def test_average_allows_for_two_rounded_numbers_behind_one_reference(self):
        # RAM used is capacity minus Available, and GPU memory can be a sum over two GPUs.
        # Each displayed number can be half a digit off, so together a whole digit: 0.1 GB.
        for name in ("memory_used", "vram_used", "vram_total"):
            for agent, reference, exit_code in ((1.59, 1.5, 0), (1.61, 1.5, 1), (4.2, 4, 0), (4.21, 4, 1)):
                with self.subTest(name=name, agent=agent, reference=reference):
                    pairs = ((int(agent * GIB), int(reference * GIB)),) * 3
                    capture = with_values("windows", "steady", name, pairs)
                    for sample in capture["samples"][3:]:
                        for side in ("agent", "reference"):
                            if name == "vram_used":
                                sample[side]["vram_total"]["value"] = 8 * GIB
                    report = self.check_capture(capture, exit_code)
                    self.assertEqual(f"scenario=steady metric={name} issue=average_outside_tolerance" in report,
                                     bool(exit_code), report)

    def test_each_scenario_has_its_own_average(self):
        capture = with_values("windows", "idle", "cpu_usage", ((10.9, 10),) * 3)
        for sample in capture["samples"][3:]:
            sample["agent"]["cpu_usage"]["value"] = 9.1
            sample["reference"]["cpu_usage"]["value"] = 10
        report = self.check_capture(capture, 1)
        for scenario in ("idle", "steady"):
            self.assertIn(f"scenario={scenario} metric=cpu_usage issue=average_outside_tolerance", report)

    def test_average_uses_aligned_pairs_only_and_stays_visible_when_incomplete(self):
        capture = with_values("windows", "idle", "cpu_usage", ((10.9, 10), (10.9, 10), (1, 10)))
        capture["samples"][2]["reference"]["cpu_usage"]["observed_at_unix_ms"] += 201
        report = self.check_capture(capture, 3)
        line = next(line for line in report.splitlines() if line.startswith("idle cpu_usage "))
        self.assertTrue(line.endswith(" mean_diff=+0.9"), line)
        self.assertIn("scenario=idle metric=cpu_usage issue=average_outside_tolerance", report)

    def test_an_exact_agent_never_fails_through_rounding(self):
        # Simulated true values: idle, steady and standing still, from the fewest pairs allowed upwards.
        rng = Random(20261221)
        total = 16 * GIB - 87_654_321

        def used_memory(value):
            # Windows: capacity minus Available, both as displayed.
            return shown_amount("windows", total) - shown_amount("windows", total - value)

        for kind, low, high, spread in (("idle", 0, 6, 0.6), ("steady", 8, 95, 1.5), ("still", 0, 100, 0)):
            for count in (MIN_CPU_PAIRS, 5, 10):
                for _ in range(1000):
                    level = rng.uniform(low, high)
                    load = [Decimal(min(100, max(0, rng.gauss(level, spread)))) for _ in range(count)]
                    for platform, name, display in (
                        ("macos", "cpu_usage", shown_percent), ("windows", "cpu_usage", shown_percent),
                        ("macos", "swap_used", shown_amount), ("windows", "vram_used", shown_amount),
                    ):
                        # The load counts displayed digits, so small amounts are covered too.
                        values = load if display is shown_percent else [
                            int(value * SHOWN_BYTES[platform]) for value in load]
                        pairs = [(value, display(platform, value)) for value in values]
                        self.assertEqual(judged(platform, name, pairs), (True, True), (platform, name, kind, pairs))
                    # From 1 GB, the documented limit for a reference made of two numbers.
                    values = [GIB + int(value * SHOWN_BYTES["windows"]) for value in load]
                    pairs = [(value, used_memory(value)) for value in values]
                    self.assertEqual(judged("windows", "memory_used", pairs), (True, True), (kind, pairs))

    def test_a_biased_agent_is_caught_earlier(self):
        # Percent of simulated runs that fail: by single pairs alone, then with the average as well.
        # Readings are whole percents, as in Task Manager. The procedure must show exactly these rows.
        runs = 2000
        rng = Random(20261221)
        still = "9.5% to 10.5%, standing still"
        cases = (
            ("8% too high", "About 10%, changing", 10, 10, 1, "1.08", "0", (3,), 67, 95),
            ("6% too high", "About 20%, changing", 20, 20, 1, "1.06", "0", (3,), 52, 87),
            ("8% too high", still, 9.5, 10.5, 0, "1.08", "0", (3, 30), 31, 78),
            # Close to zero the display is too coarse. Changing values and more pairs help, not the average.
            ("0.4 points too high", "About 1.5%, changing", 1.5, 1.5, 1, "1", "0.4", (3,), 68, 68),
            ("0.4 points too high", "About 1.5%, changing", 1.5, 1.5, 1, "1", "0.4", (10,), 98, 98),
            # The price: a true error below 5% can end up above 5% of the rounded average.
            # It peaks near 10%, where 5% and half a digit are the same size.
            ("3% too high", "About 10%, changing", 10, 10, 1, "1.03", "0", (3,), 0, 11),
            ("4% too high", "About 5%, changing", 5, 5, 1, "1.04", "0", (3,), 0, 4),
            ("4% too high", "About 10%, changing", 10, 10, 1, "1.04", "0", (3,), 0, 27),
            ("4% too high", "About 10%, changing", 10, 10, 1, "1.04", "0", (10,), 0, 13),
            ("4% too high", "About 20%, changing", 20, 20, 1, "1.04", "0", (3,), 0, 14),
            ("4% too high", "About 50%, changing", 50, 50, 1, "1.04", "0", (3,), 0, 0),
            ("1% too high", still, 9.5, 10.5, 0, "1.01", "0", (3, 30), 0, 10),
            ("4% too high", still, 9.5, 10.5, 0, "1.04", "0", (3, 30), 0, 40),
        )
        table = PROCEDURE.read_text(encoding="utf-8").split("| With the average |\n", 1)[1].split("\n\n", 1)[0]
        # The first two lines are the column alignment and the agent without an error, which has its own test.
        self.assertEqual(table.splitlines()[2:], [
            f"| {error} | {reading} | {' or '.join(map(str, counts))} | {by_pair}% | {with_average}% |"
            for error, reading, _, _, _, _, _, counts, by_pair, with_average in cases])

        for error, reading, low, high, spread, factor, offset, counts, by_pair, with_average in cases:
            for count in counts:
                with self.subTest(error=error, reading=reading, count=count):
                    caught = [0, 0]
                    for _ in range(runs):
                        level = rng.uniform(low, high)
                        true = [Decimal(max(0, rng.gauss(level, spread))) for _ in range(count)]
                        pairs = [(value * Decimal(factor) + Decimal(offset), shown_percent("windows", value))
                                 for value in true]
                        for index, passed in enumerate(judged("windows", "cpu_usage", pairs)):
                            caught[index] += not passed
                    self.assertAlmostEqual(100 * caught[0] / runs, by_pair, delta=3)
                    self.assertAlmostEqual(100 * caught[1] / runs, with_average, delta=3)

    def test_exact_percent_limits_and_extra_pair(self):
        # 5% of 5 is 0.25. Half of a hundredth, the last digit shown, adds 0.005.
        # The other idle pairs agree, so only the first one is at its limit.
        capture = json.dumps(with_values("macos", "idle", "cpu_usage", ((4.745, 5), (5, 5), (5, 5)))).encode()
        self.check_capture(capture, 0)
        self.check_capture(capture.replace(b'"value": 4.745', b'"value": 5.255', 1), 0)
        for number in (b"4.7449999999999999999", b"5.2550000000000000001"):
            with self.subTest(number=number):
                out_of_tolerance = capture.replace(b'"value": 4.745', b'"value": ' + number, 1)
                report = self.check_capture(out_of_tolerance, 1)
                self.assertIn("idle cpu_usage passed=2 outside_tolerance=1", report)
                self.assertIn("max_error_pct=5.10001 ", report)
                self.assertIn("sample=1 metric=cpu_usage issue=outside_tolerance", report)

        capture = json.loads(fixture())
        extra = json.loads(fixture())["samples"][0]
        for side in ("agent", "reference"):
            for metric in extra[side].values():
                for field in ("observed_at_unix_ms", "window_start_unix_ms"):
                    if field in metric:
                        metric[field] += 30000
        extra["agent"]["cpu_usage"]["value"] = 6
        capture["samples"].append(extra)
        report = self.check_capture(capture, 1)
        self.assertIn("idle cpu_usage passed=3 outside_tolerance=1", report)
        self.assertIn("idle cpu_pairs=4 required=3", report)

    def test_zero_percent_reference_allows_half_a_displayed_percent(self):
        for number, misses in ((b"5e-324", 0), (b"0.5", 0), (b"0.5000000000000000001", 1)):
            with self.subTest(number=number):
                capture = fixture("windows").replace(
                    b'"value": 0, "unit": "percent", "source"',
                    b'"value": ' + number + b', "unit": "percent", "source"', 1)
                report = self.check_capture(capture, misses)
                self.assertIn(f"idle busiest_engine_usage passed={3 - misses} outside_tolerance={misses}", report)
                self.assertIn(f"max_error_pct=n/a zero_references=3 zero_mismatches={misses}", report)

    def test_gpu_capacity_zero_reference_allows_half_a_displayed_tenth_of_a_gb(self):
        capture = json.loads(fixture("windows"))
        for sample in capture["samples"][:3]:
            for side in ("agent", "reference"):
                sample[side]["vram_used"]["value"] = 0
                sample[side]["vram_total"]["value"] = 0
        for value, misses in ((0, 0), (53_687_091, 0), (53_687_092, 1)):
            with self.subTest(value=value):
                capture["samples"][0]["agent"]["vram_total"]["value"] = value
                report = self.check_capture(capture, misses)
                line = next(line for line in report.splitlines() if line.startswith("idle vram_total "))
                self.assertIn(f"passed={3 - misses} outside_tolerance={misses}", line)
                self.assertIn(f"max_error_pct=n/a zero_references=3 zero_mismatches={misses}", line)

    def test_mixed_timing_and_accuracy_problems_are_diagnosed_separately(self):
        capture = json.loads(fixture())
        first, second = capture["samples"][:2]
        first["agent"]["cpu_usage"]["value"] = 100
        first["reference"]["cpu_usage"]["observed_at_unix_ms"] += 201
        second["agent"]["cpu_usage"]["value"] = 6
        report = self.check_capture(capture, 3)
        line = next(line for line in report.splitlines() if line.startswith("idle cpu_usage "))
        self.assertIn("outside_tolerance=1 unaligned=1", line)
        self.assertIn("max_skew_ms=301", line)
        self.assertIn("max_error_pct=20 ", line)
        self.assertIn("sample=1 metric=cpu_usage issue=unaligned", report)
        self.assertIn("sample=2 metric=cpu_usage issue=outside_tolerance", report)

    def test_zero_only_and_no_aligned_readings_have_no_relative_error(self):
        capture = json.loads(fixture())
        for sample in capture["samples"]:
            sample["agent"]["cpu_usage"] = {
                "unit": "percent", "status": "unavailable", "source": "mach_cpu",
                "attempted_at_unix_ms": 1700000002000, "reason": "no_window",
            }
        report = self.check_capture(capture, 3)
        self.assertIn("max_error_pct=n/a zero_references=0 zero_mismatches=0 max_skew_ms=n/a mean_diff=n/a", report)
        self.assertIn("sample=6 metric=cpu_usage issue=unavailable", report)

    def test_summary_is_bounded_and_reports_all_counts(self):
        capture = json.loads(fixture("windows"))
        capture["samples"] = [capture["samples"][0]] * 12
        report = self.check_capture(capture, 3)
        self.assertIn("reused_reference=11 reused_agent=11", report)
        self.assertIn("sample=2 metric=cpu_usage issue=agent_overlap", report)
        self.assertIn("sample=2 metric=cpu_usage issue=reference_overlap", report)
        self.assertEqual(report.count("sample="), MAX_ISSUE_LINES)
        self.assertIn(f"additional_issues={11 * (16 + 4) - MAX_ISSUE_LINES}", report)

    def test_misaligned_windows_and_instants_are_incomplete(self):
        for name, field in (("cpu_usage", "window_start_unix_ms"),
                            ("cpu_usage", "observed_at_unix_ms"),
                            ("memory_total", "observed_at_unix_ms"),
                            ("busiest_engine_usage", "window_start_unix_ms"),
                            ("vram_used", "observed_at_unix_ms"),
                            ("vram_total", "observed_at_unix_ms")):
            with self.subTest(name=name, field=field):
                capture = json.loads(fixture("windows"))
                sample = capture["samples"][0]
                skew = 250 if sample["agent"][name]["unit"] == "percent" else 500
                sample["reference"][name][field] = sample["agent"][name][field] + skew
                self.check_capture(capture, 0)
                sample["reference"][name][field] += 1
                report = self.check_capture(capture, 3)
                self.assertIn(f"idle {name} passed=2 outside_tolerance=0 unaligned=1", report)

    def test_window_duration_bounds_apply_to_both_sources(self):
        for side in ("agent", "reference"):
            for duration in (749, 750, 1500, 1501):
                with self.subTest(side=side, duration=duration):
                    capture = json.loads(fixture("windows"))
                    sample = capture["samples"][0]
                    for capture_side in ("agent", "reference"):
                        metric = sample[capture_side]["cpu_usage"]
                        endpoint = 1700000001000
                        metric["observed_at_unix_ms"] = endpoint
                        metric["window_start_unix_ms"] = endpoint - min(1500, max(750, duration))
                    sample[side]["cpu_usage"]["window_start_unix_ms"] = endpoint - duration
                    self.check_capture(capture, 0 if 750 <= duration <= 1500 else 3)

    def test_native_unavailable_never_passes_and_needs_a_reason(self):
        capture = json.loads(fixture("windows"))
        unavailable = {
            "status": "unavailable", "unit": "percent", "source": "windows_pdh",
            "attempted_at_unix_ms": 1700000001000, "reason": "synthetic-reason",
        }
        capture["samples"][0]["agent"]["busiest_engine_usage"] = unavailable
        report = self.check_capture(capture, 3)
        self.assertIn("idle busiest_engine_usage passed=2 outside_tolerance=0 unaligned=0 unavailable=1", report)
        self.assertNotIn("synthetic-reason", report)
        for reason in ("", None, 1):
            with self.subTest(reason=reason):
                unavailable["reason"] = reason
                self.assertIn("expected a reason", self.check_capture(capture, 2))
        del unavailable["reason"]
        self.assertIn("missing unavailable agent metric fields", self.check_capture(capture, 2))

    def test_the_unsupported_status_of_older_snapshots_is_invalid(self):
        for source in ("windows_pdh", None):
            with self.subTest(source=source):
                capture = json.loads(fixture("windows"))
                capture["samples"][0]["agent"]["vram_used"] = {
                    "status": "unsupported", "unit": "bytes", "source": source,
                }
                self.assertIn("unexpected agent metric", self.check_capture(capture, 2))

    def test_each_scenario_needs_three_pairs(self):
        capture = json.loads(fixture())
        capture["samples"].pop(0)
        report = self.check_capture(capture, 3)
        self.assertIn("idle cpu_pairs=2 required=3", report)

        capture["samples"] = []
        report = self.check_capture(capture, 3)
        self.assertIn("steady cpu_pairs=0 required=3", report)

    def test_missing_required_metric_or_window_is_invalid(self):
        for side, missing in (("agent", "cpu_usage"), ("reference", "vram_used")):
            with self.subTest(side=side):
                capture = json.loads(fixture("windows"))
                del capture["samples"][0][side][missing]
                self.check_capture(capture, 2)
        capture = json.loads(fixture())
        del capture["samples"][0]["agent"]["cpu_usage"]["window_start_unix_ms"]
        self.check_capture(capture, 2)

    def test_new_metrics_are_required_on_both_sides(self):
        for platform, name in NEW_METRICS:
            for side in ("agent", "reference"):
                with self.subTest(name=name, side=side):
                    capture = json.loads(fixture(platform))
                    del capture["samples"][0][side][name]
                    self.assertIn(f"missing {side} metric set fields", self.check_capture(capture, 2))

    def test_new_metrics_require_measured_readings(self):
        for platform, name in NEW_METRICS:
            for status in ("estimated", "unavailable"):
                with self.subTest(name=name, status=status):
                    capture = json.loads(fixture(platform))
                    agent = capture["samples"][0]["agent"]
                    reading = agent[name]
                    if status == "estimated":
                        reading["status"] = status
                        self.assertIn("unexpected agent metric status", self.check_capture(capture, 2))
                    else:
                        agent[name] = {
                            "status": status, "unit": reading["unit"], "source": reading["source"],
                            "attempted_at_unix_ms": reading["observed_at_unix_ms"], "reason": "read_failed",
                        }
                        report = self.check_capture(capture, 3)
                        self.assertIn(f"sample=1 metric={name} issue={status}", report)

    def test_point_metrics_use_the_exact_tolerance(self):
        # Largest whole difference allowed: 5% of the reference plus half of the last digit shown.
        # The processor count is shown exactly, so it gets no rounding allowance.
        for platform, name, reference, limit in (
            ("macos", "memory_total", 100 * GIB, 5_374_077_829), ("macos", "memory_used", 100 * GIB, 5_374_077_829),
            ("macos", "swap_used", 100 * GIB, 5_374_077_829),
            ("windows", "memory_total", 100 * GIB, 5_422_396_211), ("windows", "memory_used", 100 * GIB, 5_422_396_211),
            ("windows", "vram_total", 100 * GIB, 5_422_396_211),
            ("windows", "uptime", 110, 6), ("windows", "uptime", 100, 5), ("windows", "cpu_logical_cores", 110, 5),
        ):
            for difference, exit_code in ((-limit, 0), (limit, 0), (-limit - 1, 1), (limit + 1, 1)):
                with self.subTest(platform=platform, name=name, reference=reference, difference=difference):
                    capture = json.loads(fixture(platform))
                    sample = capture["samples"][0]
                    for side in ("agent", "reference"):
                        # Used memory may not exceed the total.
                        if name == "memory_used":
                            sample[side]["memory_total"]["value"] = 200 * GIB
                        elif name == "vram_total":
                            sample[side]["vram_used"]["value"] = 90
                    sample["agent"][name]["value"] = reference + difference
                    sample["reference"][name]["value"] = reference
                    report = self.check_capture(capture, exit_code)
                    if exit_code:
                        self.assertIn(f"sample=1 metric={name} issue=outside_tolerance", report)

    def test_overlapping_rate_windows_are_incomplete(self):
        for side, metric in (("agent", "cpu_usage"), ("reference", "cpu_usage"),
                             ("agent", "busiest_engine_usage"), ("reference", "busiest_engine_usage")):
            with self.subTest(side=side, metric=metric):
                capture = json.loads(fixture("windows"))
                first = capture["samples"][0][side][metric]
                following = capture["samples"][3][side][metric]
                following["window_start_unix_ms"] = first["observed_at_unix_ms"] - 1
                following["observed_at_unix_ms"] = first["observed_at_unix_ms"] + 999
                report = self.check_capture(capture, 3)
                expected = "agent_overlaps=1 reference_overlaps=0" if side == "agent" else (
                    "agent_overlaps=0 reference_overlaps=1"
                )
                self.assertIn(f"{metric} {expected}", report)

    def test_adjacent_rate_windows_are_independent(self):
        capture = json.loads(fixture())
        for side in ("agent", "reference"):
            first = capture["samples"][0][side]["cpu_usage"]
            following = capture["samples"][1][side]["cpu_usage"]
            following["window_start_unix_ms"] = first["observed_at_unix_ms"]
            following["observed_at_unix_ms"] = first["observed_at_unix_ms"] + 1000
        self.check_capture(capture, 0)

    def test_reused_reference_is_incomplete_even_if_values_match(self):
        for name in ("memory_used", "cpu_usage", "vram_used", "vram_total", "busiest_engine_usage"):
            with self.subTest(name=name):
                capture = json.loads(fixture("windows"))
                first = capture["samples"][0]
                following = capture["samples"][1]
                following["reference"][name] = dict(first["reference"][name])
                following["agent"][name] = dict(first["agent"][name])
                report = self.check_capture(capture, 3)
                self.assertIn(f"idle {name} passed=3 outside_tolerance=0 unaligned=0 "
                              "unavailable=0 reused_reference=1", report)

    def test_reused_instant_on_agent_side_is_incomplete(self):
        capture = json.loads(fixture())
        first, second = capture["samples"][:2]
        second["agent"]["memory_used"] = dict(first["agent"]["memory_used"])
        second["reference"]["memory_used"]["observed_at_unix_ms"] = (
            first["reference"]["memory_used"]["observed_at_unix_ms"] + 1
        )
        report = self.check_capture(capture, 3)
        self.assertIn("reused_reference=0 reused_agent=1", report)

    def test_one_ui_refresh_cannot_supply_six_independent_points(self):
        capture = json.loads(fixture("windows"))
        for index, sample in enumerate(capture["samples"]):
            for side in ("agent", "reference"):
                for name in ("memory_total", "memory_used", "vram_used", "vram_total"):
                    sample[side][name]["observed_at_unix_ms"] = 1700000000000 + index
        report = self.check_capture(capture, 3)
        self.assertIn("sample=2 metric=memory_total issue=agent_too_close", report)
        self.assertIn("agent_too_close=20", report)
        self.assertIn("reference_too_close=20", report)
        self.assertIn("additional_issues=20", report)

        capture = json.loads(fixture("windows"))
        for side in ("agent", "reference"):
            previous, current = capture["samples"][-2:]
            for name in ("vram_used", "vram_total"):
                current[side][name]["observed_at_unix_ms"] = previous[side][name]["observed_at_unix_ms"] + 1
        report = self.check_capture(capture, 3)
        self.assertIn("sample=6 metric=vram_used issue=reference_too_close", report)
        self.assertIn("sample=6 metric=vram_total issue=reference_too_close", report)

    def test_point_spacing_on_each_side_independent_of_row_order(self):
        for side in ("agent", "reference"):
            for gap in (749, 750):
                with self.subTest(side=side, gap=gap):
                    capture = json.loads(fixture())
                    first, following = capture["samples"][:2]
                    for stream in ("agent", "reference"):
                        for name in ("memory_total", "memory_used", "swap_used"):
                            time = first[stream][name]["observed_at_unix_ms"]
                            following[stream][name]["observed_at_unix_ms"] = time + (gap if stream == side else 750)
                    capture["samples"].reverse()
                    report = self.check_capture(capture, 3 if gap < 750 else 0)
                    if gap < 750:
                        self.assertIn(f"sample=5 metric=memory_used issue={side}_too_close", report)
                        self.assertIn(f"sample=5 metric=swap_used issue={side}_too_close", report)

    def test_windows_cpu_points_need_the_same_spacing_as_byte_readings(self):
        for side in ("agent", "reference"):
            for gap in (749, 750):
                with self.subTest(side=side, gap=gap):
                    capture = json.loads(fixture("windows"))
                    first, following = capture["samples"][:2]
                    for stream in ("agent", "reference"):
                        endpoint = first[stream]["cpu_usage"]["observed_at_unix_ms"]
                        usage = following[stream]["cpu_usage"]
                        usage["window_start_unix_ms"] = endpoint
                        usage["observed_at_unix_ms"] = endpoint + 750
                        for name in ("cpu_logical_cores", "uptime"):
                            following[stream][name]["observed_at_unix_ms"] = endpoint + (gap if stream == side else 750)
                    report = self.check_capture(capture, 3 if gap < 750 else 0)
                    if gap < 750:
                        for name in ("cpu_logical_cores", "uptime"):
                            self.assertIn(f"sample=2 metric={name} issue={side}_too_close", report)

    def test_each_pane_must_represent_a_single_refresh(self):
        for platform, name in (("windows", "memory_used"), ("windows", "vram_used"), *NEW_METRICS):
            for drift in (500, 501, 86400000):
                with self.subTest(name=name, drift=drift):
                    capture = json.loads(fixture(platform))
                    for side in ("agent", "reference"):
                        capture["samples"][0][side][name]["observed_at_unix_ms"] += drift
                    report = self.check_capture(capture, 3 if drift > 500 else 0)
                    if drift > 500:
                        for side in ("agent", "reference"):
                            self.assertIn(f"sample=1 metric={name} issue={side}_pane_skew", report)

    def test_three_metric_panes_enforce_the_full_timestamp_spread_on_each_side(self):
        for platform, early, late in (("macos", "memory_used", "swap_used"),
                                      ("windows", "cpu_logical_cores", "uptime"),
                                      ("windows", "vram_used", "vram_total")):
            for side in ("agent", "reference"):
                for spread in (500, 501):
                    with self.subTest(platform=platform, side=side, spread=spread):
                        capture = json.loads(fixture(platform))
                        readings = capture["samples"][0][side]
                        readings[early]["observed_at_unix_ms"] -= 250
                        readings[late]["observed_at_unix_ms"] += spread - 250
                        report = self.check_capture(capture, 3 if spread > 500 else 0)
                        if spread > 500:
                            self.assertIn(f"sample=1 metric={late} issue={side}_pane_skew", report)

    def test_memory_total_is_positive_and_used_is_bounded(self):
        for side in ("agent", "reference"):
            for total in (0, 1):
                with self.subTest(side=side, total=total):
                    capture = json.loads(fixture())
                    capture["samples"][0][side]["memory_total"]["value"] = total
                    report = self.check_capture(capture, 2)
                    self.assertIn("inconsistent physical memory readings", report)

    def test_gpu_used_memory_is_bounded_on_both_sides(self):
        for side in ("agent", "reference"):
            for total in (0, 1):
                with self.subTest(side=side, total=total):
                    capture = json.loads(fixture("windows"))
                    capture["samples"][0][side]["vram_total"]["value"] = total
                    self.assertIn("inconsistent dedicated GPU memory readings", self.check_capture(capture, 2))

        capture = json.loads(fixture("windows"))
        for side in ("agent", "reference"):
            metrics = capture["samples"][0][side]
            metrics["vram_used"]["value"] = metrics["vram_total"]["value"]
        self.check_capture(capture, 0)

        capture["samples"][0]["agent"]["vram_used"] = {
            "status": "unavailable", "unit": "bytes", "source": "windows_pdh",
            "attempted_at_unix_ms": 1700000002500, "reason": "read_failed",
        }
        capture["samples"][0]["agent"]["vram_total"]["value"] = 0
        report = self.check_capture(capture, 3)
        self.assertIn("sample=1 metric=vram_used issue=unavailable", report)

    def test_gpu_capacity_requires_its_own_source_and_point_shape(self):
        synthetic_invalid_source = "synthetic-invalid-capacity-source"
        for source in ("windows_pdh", synthetic_invalid_source, None):
            for status in ("measured", "unavailable"):
                with self.subTest(source=source, status=status):
                    capture = json.loads(fixture("windows"))
                    reading = capture["samples"][0]["agent"]["vram_total"]
                    reading.update(status=status, source=source)
                    if status == "unavailable":
                        reading["attempted_at_unix_ms"] = reading.pop("observed_at_unix_ms")
                        reading["reason"] = "read_failed"
                        del reading["value"]
                    report = self.check_capture(capture, 2)
                    self.assertIn("unexpected agent metric unit or source", report)
                    self.assertNotIn(synthetic_invalid_source, report)
        for side in ("agent", "reference"):
            with self.subTest(side=side):
                capture = json.loads(fixture("windows"))
                reading = capture["samples"][0][side]["vram_total"]
                reading["window_start_unix_ms"] = reading["observed_at_unix_ms"] - 1000
                self.assertIn("unexpected or missing reading fields", self.check_capture(capture, 2))

    def test_invalid_capture_returns_only_safe_diagnostics(self):
        secret = b"private-sample-text"
        for capture in (
            b"{" + secret,
            b"\xff" + secret,
            b'{"' + secret + b'":1,"' + secret + b'":2}',
            b"[" * 2000 + secret + b"]" * 2000,
            fixture().replace(b'"source": "mach_cpu"', b'"source": "' + secret + b'"', 1),
            fixture().replace(b'"source": "mach_cpu"', b'"source": "mach_cpu", "' + secret + b'":0', 1),
            fixture().replace(b'"status": "measured"', b'"status": "estimated"', 1),
            fixture().replace(b'"unit": "percent"', b'"unit": "bytes"', 1),
            fixture().replace(f'"version": {CAPTURE_VERSION}'.encode(), b'"version": true', 1),
        ):
            with self.subTest(capture_prefix=capture[:15]):
                report = self.check_capture(capture, 2)
                self.assertNotIn(secret.decode(), report)
                self.assertNotIn("1700000001000", report)

    def test_invalid_numeric_types_and_bounds(self):
        for number in (b"-1", b"100.1", b"1e10000", b"1e-99999999", b"NaN", b"Infinity", b"true", b'"5"'):
            with self.subTest(percent=number):
                self.check_capture(fixture().replace(b'"value": 5.25', b'"value": ' + number, 1), 2)
        for value in (-1, True, 1.5, MAX_SAFE_INTEGER + 1):
            with self.subTest(bytes=value):
                capture = json.loads(fixture())
                capture["samples"][0]["agent"]["memory_total"]["value"] = value
                self.check_capture(capture, 2)
        for value in (0, True, 1.5, MAX_SAFE_INTEGER + 1):
            with self.subTest(timestamp=value):
                capture = json.loads(fixture())
                capture["samples"][0]["agent"]["memory_total"]["observed_at_unix_ms"] = value
                self.check_capture(capture, 2)

    def test_new_metrics_have_safe_integer_bounds(self):
        for platform, name in NEW_METRICS:
            minimum = 1 if name == "cpu_logical_cores" else 0
            invalid = (minimum - 1, True, 1.0, MAX_SAFE_INTEGER + 1)
            for side in ("agent", "reference"):
                for value in invalid:
                    with self.subTest(name=name, side=side, value=value):
                        capture = json.loads(fixture(platform))
                        capture["samples"][0][side][name]["value"] = value
                        self.assertIn("reading value is out of range", self.check_capture(capture, 2))
            for value in (minimum, MAX_SAFE_INTEGER):
                with self.subTest(name=name, value=value):
                    capture = json.loads(fixture(platform))
                    for side in ("agent", "reference"):
                        metrics = capture["samples"][0][side]
                        metrics[name]["value"] = value
                        if name == "vram_total":
                            metrics["vram_used"]["value"] = 0
                    self.check_capture(capture, 0)

    def test_stdin_and_sample_count_are_bounded(self):
        capture = fixture()
        self.check_capture(capture.ljust(MAX_INPUT_BYTES, b" "), 0)
        report = self.check_capture(capture.ljust(MAX_INPUT_BYTES + 1, b" "), 2)
        self.assertIn("stdin exceeds 1 MiB", report)

        capture = json.loads(capture)
        capture["samples"] = [{}] * 257
        self.assertIn("up to 256 samples", self.check_capture(capture, 2))


if __name__ == "__main__":
    unittest.main()

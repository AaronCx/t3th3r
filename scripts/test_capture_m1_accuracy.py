from contextlib import redirect_stderr, redirect_stdout
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import MagicMock, patch

import capture_m1_accuracy as observer
import check_m1_accuracy as gate
import check_windows_timing as timing


GPU_READINGS = ("busiest_engine_usage", "vram_used", "vram_total", "temperature")


class Terminal(io.StringIO):
    def isatty(self):
        return True


def agent_snapshot(platform, metrics, *gpus):
    """A format 2 snapshot. Nothing but the selected readings may leave it."""
    secret = {"value": "private-extra", "source": "private-extra"}
    return {
        "version": 2, "agent_version": "test-build", "platform": platform, "run_id": "private-extra",
        "seq": 1, "taken_at_unix_ms": 1700000000000, "boot_ms": 2, "awake_ms": 1,
        "device": dict.fromkeys(("os_version", "model", "cpu_name", "form_factor"), secret),
        "metrics": metrics,
        "gpus": [{"key": f"private-extra-{index}", "name": secret, "metrics": gpu}
                 for index, gpu in enumerate(gpus)],
    }


def gpu_count(value, at):
    return {"status": "measured", "unit": "count", "source": "windows_d3dkmt",
            "observed_at_unix_ms": at, "value": value}


def every_metric(snapshot):
    for metrics in (snapshot["metrics"], *(gpu["metrics"] for gpu in snapshot["gpus"])):
        yield from metrics.values()


def holder(snapshot, name):
    """The metrics of the first GPU for one of its readings, else those of the machine."""
    return snapshot["gpus"][0]["metrics"] if name in GPU_READINGS else snapshot["metrics"]


def add_second_gpu(snapshot, **values):
    """Another GPU with other values, read at the same moments."""
    first = snapshot["gpus"][0]["metrics"]
    second = {name: dict(first[name], value=value) for name, value in values.items()}
    snapshot["gpus"].append({"key": "private-extra-second", "name": None, "metrics": second})
    snapshot["metrics"]["gpu_count"]["value"] = 2
    return second


def session(platform):
    """Replay each fixture pane at its own pair of consecutive simulated refreshes."""
    path = observer.ROOT / "tests" / "fixtures" / "m1-accuracy" / f"{platform}-synthetic.json"
    samples = json.loads(path.read_bytes())["samples"]
    lines, snapshots, ticks = [], [], []
    for group in (samples[:3], samples[3:]):
        for pane in ("CPU", "Memory", "GPU"):
            if pane == "GPU" and platform == "macos":
                continue
            for row in group:
                start = 1700000000000 + 3000 * len(snapshots)
                ticks.extend([start * 1_000_000, (start + 1000) * 1_000_000])
                lines.extend(["", ""])
                reference = row["reference"]
                if pane == "CPU":
                    usage = reference["cpu_usage"]["value"]
                    lines.append(str(100 - usage if platform == "macos" else usage))
                    if platform == "windows":
                        days, remainder = divmod(reference["uptime"]["value"], 86400)
                        hours, remainder = divmod(remainder, 3600)
                        minutes, seconds = divmod(remainder, 60)
                        lines.extend([f"{days}:{hours:02}:{minutes:02}:{seconds:02}", "8"])
                elif pane == "Memory":
                    if platform == "macos":
                        lines.extend(["8.1 GB", "256 MiB", "16 GiB"])
                    else:
                        lines.extend(["9079869184 B", "16 GiB"])
                else:
                    lines.extend([str(reference["busiest_engine_usage"]["value"]), "500 MB", "4 GiB"])
                metrics = {name: dict(metric) for name, metric in row["agent"].items()}
                for metric in metrics.values():
                    metric["observed_at_unix_ms"] = start + 1020
                    if "window_start_unix_ms" in metric:
                        metric["window_start_unix_ms"] = start + 20
                metrics["unselected"] = {"value": "private-extra"}
                gpu = {name: metrics.pop(name) for name in GPU_READINGS if name in metrics}
                if platform == "windows":
                    metrics["gpu_count"] = gpu_count(1, start + 1020)
                snapshots.append(agent_snapshot(platform, metrics, *([gpu] if gpu else [])))
    return lines, snapshots, ticks


def temperature_session():
    """Simulated Task Manager readings and agents are test evidence only."""
    lines, snapshots, ticks = ["yes"], [], []
    for index in range(6):
        end = 1700000001000 + index * 3000
        ticks.extend([(end - 1000) * 1_000_000, end * 1_000_000])
        lines.extend(["", "", "102"])
        snapshots.append(agent_snapshot("windows", {"gpu_count": gpu_count(1, end)}, {"temperature": {
            "status": "measured", "unit": "celsius", "source": "windows_d3dkmt",
            "observed_at_unix_ms": end, "value": 107.1,
        }}))
    return lines, snapshots, ticks


class WindowsTimingTests(unittest.TestCase):
    def probe(self, snapshots, expected, ticks=None):
        # Use the real two-mark path and gate, substituting only the clock and
        # the subprocess output. No terminal, native calls or scored references.
        # The timed Enter and the observer each consult the clock.
        clock = iter(tick for tick in (ticks or session("windows")[2]) for _ in range(2))
        records = iter(snapshots)

        def measured_snapshot(platform, *, points_only):
            self.assertEqual(platform, "windows")
            self.assertFalse(points_only)
            first, second = observer.mark("first"), observer.mark("second")
            return first, second, json.dumps(next(records)).encode()

        with (
            patch.object(sys, "argv", ["check_windows_timing.py"]),
            patch.object(sys, "platform", "win32"),
            patch.object(observer, "marked_snapshot", side_effect=measured_snapshot) as launch,
            patch.object(timing.time, "sleep"),
            patch.object(timing.time, "time_ns", side_effect=clock),
            redirect_stdout(io.StringIO()) as out, redirect_stderr(io.StringIO()) as err,
        ):
            self.assertEqual(timing.main(), expected)
        if expected == 0:
            self.assertEqual(launch.call_count, 6)
        for text in ("private-extra", "1700000000000", "4294967296"):
            self.assertNotIn(text, out.getvalue() + err.getvalue())
        return out.getvalue() + err.getvalue()

    def test_native_probe_says_why_it_stopped(self):
        _, snapshots, _ = session("windows")
        cpu = snapshots[2]["metrics"]["cpu_usage"]
        snapshots[2]["metrics"]["cpu_usage"] = {
            "status": "unavailable", "source": "windows_pdh", "unit": "percent",
            "attempted_at_unix_ms": cpu["observed_at_unix_ms"], "reason": "read_failed",
        }
        failed = "Windows observer timing check failed: {}. Check the matching local build and counters.\n"
        self.assertEqual(self.probe(snapshots, 1), failed.format("trial 3: no cpu_usage (read_failed)"))

        # The text of a system error can hold a local path.
        missing = FileNotFoundError(2, "No such file", "private-extra")
        with (
            patch.object(sys, "argv", ["check_windows_timing.py"]), patch.object(sys, "platform", "win32"),
            patch.object(observer, "marked_snapshot", side_effect=missing),
            redirect_stderr(io.StringIO()) as err,
        ):
            self.assertEqual(timing.main(), 1)
        self.assertEqual(err.getvalue(), failed.format("FileNotFoundError"))

    def test_native_probe_checks_both_rate_endpoints_even_on_the_last_trial(self):
        for name in ("cpu_usage", "busiest_engine_usage"):
            for offset in (250, 251, 270, -1):
                with self.subTest(name=name, offset=offset):
                    _, snapshots, ticks = session("windows")
                    last = holder(snapshots[5], name)[name]
                    start = ticks[10] // 1_000_000
                    last.update(window_start_unix_ms=start + offset, observed_at_unix_ms=start + offset + 1000)
                    out = self.probe(snapshots, 0 if offset == 250 else 1)
                    if offset == 250:
                        self.assertIn(f"{name} aligned 6/6", out)
                    else:
                        self.assertIn(f"{name} mistimed 1/6", out)
            _, snapshots, ticks = session("windows")
            holder(snapshots[0], name)[name]["observed_at_unix_ms"] = ticks[1] // 1_000_000 + 251
            self.probe(snapshots, 1)

    def test_native_probe_distinguishes_absent_and_partial_gpu_coverage(self):
        _, snapshots, _ = session("windows")
        for index, snapshot in enumerate(snapshots[:6]):
            gpu = snapshot["gpus"][0]["metrics"]
            gpu["busiest_engine_usage"] = {
                "status": "unavailable", "source": "windows_pdh", "unit": "percent",
                "attempted_at_unix_ms": gpu["busiest_engine_usage"]["observed_at_unix_ms"],
                "reason": "no_window",
            }
            if index == 0:
                self.probe(snapshots, 1)
        out = self.probe(snapshots, 0)
        self.assertIn("cpu_usage aligned 6/6", out)
        self.assertIn("busiest_engine_usage unverified 0/6", out)
        self.assertIn("vram_used aligned 6/6", out)

    def test_native_probe_accepts_a_runner_without_a_gpu(self):
        _, snapshots, _ = session("windows")
        for snapshot in snapshots:
            snapshot["gpus"] = []
            snapshot["metrics"]["gpu_count"]["value"] = 0
        out = self.probe(snapshots, 0)
        self.assertIn("cpu_usage aligned 6/6", out)
        for name in gate.PANES["windows"]["GPU"]:
            self.assertIn(f"{name} unverified 0/6", out)

    def test_native_probe_enforces_pane_span_and_point_spacing(self):
        for point_name, rate_name in (("uptime", "cpu_usage"), ("vram_used", "busiest_engine_usage")):
            for span in (500, 501):
                with self.subTest(point=point_name, span=span):
                    _, snapshots, ticks = session("windows")
                    metrics = holder(snapshots[0], point_name)
                    end = ticks[1] // 1_000_000
                    metrics[point_name]["observed_at_unix_ms"] = end + 500
                    metrics[rate_name]["observed_at_unix_ms"] = end + 500 - span
                    self.probe(snapshots, 0 if span == 500 else 1)

            for gap in (0, 749, 750):
                with self.subTest(point=point_name, gap=gap):
                    _, snapshots, ticks = session("windows")
                    # Adjacent, disjoint rate windows. Move just one point in
                    # each pane within its allowed individual and pane skews.
                    ticks[2:4] = [ticks[1], ticks[1] + 1_000_000_000]
                    for index in (0, 1):
                        start = ticks[2 * index] // 1_000_000
                        for metric in every_metric(snapshots[index]):
                            if "observed_at_unix_ms" in metric:
                                metric["observed_at_unix_ms"] = start + 1000
                            if "window_start_unix_ms" in metric:
                                metric["window_start_unix_ms"] = start
                        point = holder(snapshots[index], point_name)[point_name]
                        point["observed_at_unix_ms"] = ticks[1] // 1_000_000 + 500 + index * gap
                    self.probe(snapshots, 0 if gap == 750 else 1, ticks)


class CaptureTests(unittest.TestCase):
    def run_session(self, platform, lines, snapshots, ticks, *, folder=None, code=0, flags=(), launches=None):
        stdout, stderr = io.StringIO(), Terminal()
        tty = Terminal("\n".join(lines) + "\n")
        processes = []
        events = []
        expected_sequences = []
        rate_panes = ("CPU", "GPU")
        panes = tuple(gate.PANES[platform])

        def launch(command, **kwargs):
            suffix = "t3th3r.exe" if platform == "windows" else "t3th3r"
            pane = panes[len(processes) // gate.MIN_CPU_PAIRS % len(panes)]
            on_mark = platform == "windows" and not flags and pane in rate_panes
            self.assertEqual(command, [
                str(observer.ROOT / "target" / "debug" / suffix), "agent", "--once", "--json",
            ] + (["--on-mark"] if on_mark else []))
            self.assertEqual(kwargs["cwd"], observer.ROOT)
            self.assertIs(kwargs["stdin"], subprocess.PIPE if on_mark else subprocess.DEVNULL)
            self.assertIs(kwargs["stderr"], subprocess.PIPE if on_mark else subprocess.DEVNULL)
            self.assertIs(kwargs["stdout"], subprocess.PIPE)
            self.assertFalse(kwargs.get("shell"))
            data = json.dumps(snapshots[len(processes)]).encode()
            agent = MagicMock()
            agent.__enter__.return_value = agent
            agent.poll.return_value = agent.wait.return_value = 0

            def read(limit):
                self.assertEqual(limit, observer.MAX_SNAPSHOT_BYTES + 1)
                self.assertEqual(stdout.getvalue(), "")
                events.append("read")
                return data[:limit]

            agent.stdout.read.side_effect = read
            if on_mark:
                def read_stderr(limit):
                    if limit == 6:
                        events.append("ready")
                        return b"ready\n"
                    self.assertEqual(limit, 1)
                    return b""

                def trigger(data):
                    self.assertEqual(data, b"G")
                    events.append("trigger")
                    return len(data)

                agent.stderr.read.side_effect = read_stderr
                agent.stdin.write.side_effect = trigger
                agent.stdin.flush.side_effect = lambda: events.append("flush")
                agent.stdin.close.side_effect = lambda: events.append("close")
                expected_sequences.extend(["launch", "ready", "mark", "trigger", "flush", "close", "mark", "read"])
            else:
                expected_sequences.extend(["mark", "launch", "mark", "read"])
            processes.append(agent)
            events.append("launch")
            return agent

        clock = iter(ticks)

        def refresh():
            events.append("mark")
            return next(clock)

        args = ["capture", *flags]
        if folder is not None:
            args.append("--save")
        with (
            patch.object(sys, "argv", args), patch.object(sys, "stdin", tty),
            patch.dict(observer.PLATFORMS, {sys.platform: platform}),
            patch.object(Path, "cwd", return_value=folder or observer.ROOT),
            patch.object(observer.time, "time_ns", side_effect=refresh),
            patch.object(observer.subprocess, "Popen", side_effect=launch),
            redirect_stdout(stdout), redirect_stderr(stderr),
        ):
            actual = observer.main()
        self.assertEqual(actual, code, (stdout.getvalue(), stderr.getvalue()))
        self.assertEqual(events, expected_sequences)
        if launches is not None:
            self.assertEqual(len(processes), launches)
        elif code != 2:
            self.assertEqual(len(processes), 12 if platform == "macos" else 18)
        for process in processes:
            process.kill.assert_not_called()
            process.__exit__.assert_called_once()
            self.assertTrue(0 <= process.wait.call_args.kwargs["timeout"] <= 5)
            if process.stdin.write.called:
                self.assertEqual([args for args, _ in process.stderr.read.call_args_list], [(6,), (1,)])
            else:
                process.stderr.read.assert_not_called()
        for raw in ("private-extra", "1700000000000", "17179869184", "9079869184", "4294967296"):
            self.assertNotIn(raw, stdout.getvalue() + stderr.getvalue())
        return stdout.getvalue(), stderr.getvalue()

    def run_temperature(self, lines, snapshots, ticks, code=0, launches=6):
        with patch.object(observer, "save_capture") as save, patch.object(observer, "private_directory") as folder:
            out, err = self.run_session("windows", lines, snapshots, ticks, code=code,
                                        flags=("--gpu-temperature",), launches=launches)
            save.assert_not_called()
            folder.assert_not_called()
        for raw in ("102", "107.1", "1700000001000", "private-extra", "Traceback"):
            self.assertNotIn(raw, out + err)
        return out, err

    def test_temperature_requires_windows_confirmation_and_no_save(self):
        with patch.object(observer, "private_directory") as folder:
            for platform, flags in (("macos", ("--gpu-temperature",)),
                                    ("windows", ("--gpu-temperature", "--save")),
                                    ("windows", ("--save", "--gpu-temperature"))):
                out, err = self.run_session(platform, [], [], [], flags=flags, launches=0, code=2)
                self.assertEqual(out, "")
                self.assertIn("INVALID", err)
            folder.assert_not_called()
        for answer in ("?", "", "no", "private-extra"):
            out, err = self.run_temperature([answer], [], [], code=3, launches=0)
            self.assertEqual(out, "")
            self.assertIn("INCOMPLETE", err)
            self.assertIn("ALL the same physical render GPUs", err)
            self.assertIn("Exclude software and display-only", err)

    def test_temperature_exact_limits_above_100_and_range_endpoints(self):
        for value, code in ((96.8, 1), (96.9, 0), (107.1, 0), (107.2, 1)):
            with self.subTest(value=value):
                lines, snapshots, ticks = temperature_session()
                snapshots[0]["gpus"][0]["metrics"]["temperature"]["value"] = value
                for index, endpoint in ((1, 0.1), (2, 200)):
                    snapshots[index]["gpus"][0]["metrics"]["temperature"]["value"] = endpoint
                    lines[3 + index * 3] = str(endpoint)
                out, err = self.run_temperature(lines, snapshots, ticks, code)
                self.assertIn("temperature FAIL" if code else "temperature PASS", out)
                self.assertIn(f"idle temperature passed={3 - code} outside_tolerance={code}", out)
                self.assertIn("steady temperature passed=3", out)
                self.assertIn("max_error_pct=5 ", out)
                self.assertEqual(err.count("Highest main GPU temperature"), 6)
                self.assertNotIn(str(value), out + err)

    def test_temperature_incomplete_preserves_aligned_misses(self):
        for problem in ("?", "", "unavailable", "second GPU", "skew"):
            with self.subTest(problem=problem):
                lines, snapshots, ticks = temperature_session()
                snapshots[0]["gpus"][0]["metrics"]["temperature"]["value"] = 107.2
                metric = snapshots[-1]["gpus"][0]["metrics"]
                if problem in ("?", ""):
                    lines[-1] = problem
                elif problem == "skew":
                    metric["temperature"]["observed_at_unix_ms"] += 501
                else:
                    if problem == "second GPU":
                        metric = add_second_gpu(snapshots[-1])
                    metric["temperature"] = {
                        "status": "unavailable", "unit": "celsius", "source": "windows_d3dkmt",
                        "attempted_at_unix_ms": 1700000016000, "reason": "not_present",
                    }
                out, _ = self.run_temperature(lines, snapshots, ticks, 3)
                self.assertIn("temperature INCOMPLETE", out)
                self.assertIn("idle temperature passed=2 outside_tolerance=1", out)
                self.assertIn("steady temperature passed=2", out)
                if problem in ("unavailable", "second GPU"):
                    self.assertIn("unavailable=1", out)
                if problem == "skew":
                    self.assertIn("unaligned=1", out)

    def test_temperature_skew_and_spacing_across_scenarios(self):
        for side in ("agent", "reference"):
            for gap in (0, 749, 750):
                with self.subTest(side=side, gap=gap):
                    lines, snapshots, ticks = temperature_session()
                    last_idle = ticks[5] // 1_000_000
                    agent_gap = gap if side == "agent" else 750
                    reference_gap = gap if side == "reference" else 750
                    snapshots[3]["gpus"][0]["metrics"]["temperature"]["observed_at_unix_ms"] = last_idle + agent_gap
                    end = last_idle + reference_gap
                    ticks[6:8] = [(end - 750) * 1_000_000, end * 1_000_000]
                    ticks[0] -= 500_000_000
                    snapshots[-1]["gpus"][0]["metrics"]["temperature"]["observed_at_unix_ms"] -= 500
                    out, _ = self.run_temperature(lines, snapshots, ticks, 3 if gap < 750 else 0)
                    if gap < 750:
                        self.assertIn(f"{side}_too_close=1", out)
                    else:
                        self.assertIn("max_skew_ms=500", out)

    def test_temperature_rejects_invalid_native_readings_and_transcriptions(self):
        for fields in (None, {"status": "estimated"}, {"unit": "percent"}, {"source": "private-extra"},
                       {"window_start_unix_ms": 1}, {"private-extra": 42}, {"observed_at_unix_ms": True},
                       {"value": True}, {"value": "102"}, {"value": 0}, {"value": 200.1}, {"value": 99.99}):
            with self.subTest(fields=fields):
                lines, snapshots, ticks = temperature_session()
                if fields is None:
                    del snapshots[0]["gpus"][0]["metrics"]["temperature"]
                else:
                    snapshots[0]["gpus"][0]["metrics"]["temperature"].update(fields)
                out, err = self.run_temperature(lines, snapshots, ticks, 2, launches=1)
                self.assertEqual(out, "")
                self.assertNotIn("Highest main GPU temperature", err)
        for text in ("NaN", "1e2", "0", "200.1", "100.01", "private-extra"):
            lines, snapshots, ticks = temperature_session()
            lines[3] = text
            self.run_temperature(lines, snapshots, ticks, 2, launches=1)

    def test_temperature_late_invalid_pair_keeps_prior_misses(self):
        for side in ("agent", "reference"):
            with self.subTest(side=side):
                lines, snapshots, ticks = temperature_session()
                snapshots[0]["gpus"][0]["metrics"]["temperature"]["value"] = 107.2
                if side == "agent":
                    snapshots[-1]["gpus"][0]["metrics"]["temperature"]["source"] = "private-extra"
                else:
                    lines[-1] = "private-extra"
                out, err = self.run_temperature(lines, snapshots, ticks, code=2)
                self.assertIn("temperature INVALID", out)
                self.assertIn("idle temperature passed=2 outside_tolerance=1", out)
                self.assertIn("steady temperature passed=2 outside_tolerance=0", out)
                self.assertNotIn("107.2", out + err)
                self.assertNotIn("temperature PASS", out)

    def test_temperature_timeout_keeps_prior_summary_private(self):
        pair = ("measured", gate.Reading(67, 1000, None), gate.Reading(60, 1000, None))
        timeout = subprocess.TimeoutExpired("private-extra", 5)
        with patch.object(observer, "observe_temperature", side_effect=[pair, timeout]):
            out, err = self.run_temperature(["yes"], [], [], code=2, launches=0)
        self.assertIn("temperature INVALID", out)
        self.assertIn("idle temperature passed=0 outside_tolerance=1", out)
        self.assertIn("INVALID", err)

    def test_temperature_bad_refresh_stops_child_before_transcription(self):
        for interval in (749, 1501):
            with (
                self.subTest(interval=interval),
                patch.object(observer, "mark", side_effect=[1000, 1000 + interval]),
                patch.object(observer.subprocess, "Popen") as launch,
                patch.object(observer, "prompt") as prompt,
            ):
                child = launch.return_value.__enter__.return_value
                child.poll.return_value = None
                with self.assertRaises(observer.Incomplete):
                    observer.observe_temperature()
                child.kill.assert_called_once()
                child.stdout.read.assert_not_called()
                prompt.assert_not_called()

    def test_windows_core_omits_temperature_and_still_bounds_percentages(self):
        lines, snapshots, ticks = session("windows")
        temperature = temperature_session()[1][0]["gpus"][0]["metrics"]["temperature"]
        for snapshot in snapshots:
            snapshot["gpus"][0]["metrics"]["temperature"] = temperature
        with tempfile.TemporaryDirectory() as directory:
            folder = Path(directory)
            out, err = self.run_session("windows", lines, snapshots, ticks, folder=folder)
            path, = folder.glob("m1-windows-*.json")
            self.assertNotIn(b"temperature", path.read_bytes())
            self.assertNotIn("107.1", out + err)
            self.assertIn("GPU temperature is scored separately", out)
        payload = json.dumps(snapshots[0]).encode()
        for token in (b"107.10000000000000001", b"1e10000", b"0e-513", b"NaN", b"Infinity",
                      b"107.1" + b"0" * 128):
            with self.subTest(token=token), self.assertRaises(gate.InputError):
                observer.selected_metrics(payload.replace(b"107.1", token), "windows", "CPU")
        snapshots[0]["gpus"][0]["metrics"]["busiest_engine_usage"]["value"] = 100.1
        for pane in ("CPU", "GPU"):
            with self.assertRaises(gate.InputError):
                observer.selected_metrics(json.dumps(snapshots[0]).encode(), "windows", pane)

    def test_complete_observations_in_memory_by_default(self):
        with patch.object(observer, "save_capture") as save:
            for platform in ("macos", "windows"):
                with self.subTest(platform=platform):
                    out, err = self.run_session(platform, *session(platform))
                    self.assertIn("PASS (declared physical evidence)", out)
                    self.assertIn("steady memory_used passed=3", out)
                    if platform == "windows":
                        self.assertIn("steady vram_total passed=3", out)
                        self.assertIn("across the same physical GPUs. Exclude software adapters", err)
                        self.assertIn("Busiest adapter percentage? Combined dedicated GPU memory in use? "
                                      "Combined dedicated GPU memory capacity?", err)
            save.assert_not_called()

    def test_saved_capture_is_minimal_replayable_and_keeps_failures(self):
        with tempfile.TemporaryDirectory() as directory:
            folder = Path(directory)
            for platform in ("macos", "windows"):
                lines, snapshots, ticks = session(platform)
                snapshots[0]["metrics"]["cpu_usage"]["value"] = 9
                out, err = self.run_session(platform, lines, snapshots, ticks, folder=folder, code=1)
                path, = folder.glob(f"m1-{platform}-*.json")
                self.assertIn(path.name, err)
                self.assertNotIn(str(folder), err)
                if os.name == "posix":
                    self.assertEqual(path.stat().st_mode & 0o077, 0)
                self.assertNotIn(b"private-extra", path.read_bytes())
                with path.open("rb") as file:
                    capture = gate.read_capture(file)
                self.assertEqual(capture["version"], 4)
                row = capture["samples"][0]
                self.assertEqual(set(row["agent"]), set(gate.METRICS[platform]))
                self.assertEqual(row["reference"]["cpu_usage"]["value"], 5)
                self.assertEqual(row["reference"]["memory_used"]["value"], 8100000000)
                if platform == "macos":
                    self.assertEqual(row["reference"]["swap_used"]["value"], 256 * 1024**2)
                else:
                    self.assertEqual(row["reference"]["cpu_logical_cores"]["value"], 8)
                    self.assertEqual(row["reference"]["uptime"]["value"], 86400)
                    self.assertEqual(row["agent"]["vram_total"], snapshots[6]["gpus"][0]["metrics"]["vram_total"])
                    self.assertEqual(row["reference"]["vram_total"], {
                        "value": 4 * 1024**3, "unit": "bytes",
                        "observed_at_unix_ms": row["reference"]["busiest_engine_usage"]["observed_at_unix_ms"],
                    })
                self.assertNotEqual(row["reference"]["cpu_usage"]["observed_at_unix_ms"],
                                    row["reference"]["memory_used"]["observed_at_unix_ms"])
                with redirect_stdout(io.StringIO()) as replay:
                    self.assertEqual(gate.report(capture, *gate.compare(capture)), 1)
                self.assertEqual(out, replay.getvalue())

    def test_unaligned_and_unavailable_are_retained(self):
        lines, snapshots, ticks = session("windows")
        ticks[1] += 300_000_000
        snapshots[6]["gpus"][0]["metrics"]["busiest_engine_usage"] = {
            "unit": "percent", "source": "windows_pdh", "status": "unavailable",
            "attempted_at_unix_ms": 1700000019000, "reason": "no_window",
        }
        out, _ = self.run_session("windows", lines, snapshots, ticks, code=3)
        self.assertIn("idle cpu_usage passed=2 outside_tolerance=0 unaligned=1", out)
        self.assertIn("idle busiest_engine_usage passed=2 outside_tolerance=0 unaligned=0 unavailable=1", out)

    def test_macos_supplemental_metrics_stay_out_of_ui_evidence(self):
        lines, snapshots, ticks = session("macos")
        for index, snapshot in enumerate(snapshots):
            metrics = snapshot["metrics"]
            point = metrics["memory_total"]
            metrics["memory_pressure"] = dict(point, unit="level", value=2)
            if index % 2:
                metrics["gpu_wired_limit"] = dict(point, value=7340032)
                metrics["system_fan_speed"] = dict(point, unit="rpm", source="macos_smc", value=1739)
                usage = dict(metrics["cpu_usage"], source="macos_ioreport", value=73.421)
                gpu = {
                    "active_residency": usage,
                    "core_power": dict(usage, status="estimated", unit="watts", value=12.367),
                }
            else:
                missing = {"status": "unavailable", "attempted_at_unix_ms": point["observed_at_unix_ms"]}
                metrics["gpu_wired_limit"] = dict(
                    missing, unit="bytes", source="macos_sysctl", reason="system_default")
                metrics["system_fan_speed"] = dict(
                    missing, unit="rpm", source="macos_smc", reason="read_failed")
                gpu = {name: dict(missing, unit=unit, source="macos_ioreport", reason="no_window")
                       for name, unit in (("active_residency", "percent"), ("core_power", "watts"))}
            snapshot["gpus"] = [{"key": "apple", "name": None, "metrics": gpu}]
        with tempfile.TemporaryDirectory() as directory, patch.object(observer, "uuid4") as unique:
            # The printed filename must never randomly contain a tested RPM.
            unique.return_value.hex = "a" * 32
            folder = Path(directory)
            out, err = self.run_session("macos", lines, snapshots, ticks, folder=folder)
            path, = folder.glob("m1-macos-*.json")
            saved = path.read_text(encoding="utf-8")
            capture = json.loads(saved)
            self.assertEqual(capture["version"], 4)
            for sample in capture["samples"]:
                for side in ("agent", "reference"):
                    self.assertEqual(set(sample[side]), {"cpu_usage", "memory_total", "memory_used", "swap_used"})
            for text in (saved, out, err):
                for field in ("memory_pressure", "gpu_wired_limit", "system_default", "7340032",
                              "active_residency", "macos_ioreport", "73.421", "core_power", "watts", "12.367",
                              "fan_speed", "macos_smc", "rpm", "1739"):
                    self.assertNotIn(field, text)

    def test_windows_gpu_zero_capacity_is_a_measured_point(self):
        lines, snapshots, ticks = session("windows")
        first_capacity = lines.index("4 GiB")
        lines[first_capacity - 1:first_capacity + 1] = ["0 B", "0 B"]
        readings = snapshots[6]["gpus"][0]["metrics"]
        readings["vram_total"]["value"] = 0
        readings["vram_used"]["value"] = 0
        out, _ = self.run_session("windows", lines, snapshots, ticks)
        line = next(line for line in out.splitlines() if line.startswith("idle vram_total "))
        self.assertIn("passed=3 outside_tolerance=0", line)
        self.assertIn("zero_references=1 zero_mismatches=0 max_skew_ms=20", line)

    def test_invalid_gpu_capacity_is_rejected_before_saving(self):
        for problem in ("missing", "source", "agent_bounds", "reference_bounds"):
            with self.subTest(problem=problem), tempfile.TemporaryDirectory() as directory:
                folder = Path(directory)
                lines, snapshots, ticks = session("windows")
                readings = snapshots[6]["gpus"][0]["metrics"]
                if problem == "missing":
                    del readings["vram_total"]
                    expected = "expected a local v2 snapshot with the required metrics"
                elif problem == "source":
                    readings["vram_total"]["source"] = "private-extra"
                    expected = "unexpected agent metric unit or source"
                else:
                    if problem == "agent_bounds":
                        readings["vram_total"]["value"] = 0
                    else:
                        lines[lines.index("4 GiB")] = "499 MB"
                    expected = "inconsistent dedicated GPU memory readings"
                out, err = self.run_session("windows", lines, snapshots, ticks, folder=folder, code=2)
                self.assertEqual(out, "")
                self.assertIn(expected, err)
                self.assertEqual(list(folder.iterdir()), [])

    def test_two_gpus_are_compared_with_one_combined_number(self):
        lines, snapshots, ticks = session("windows")
        # Task Manager still shows the same sums and the same busiest GPU.
        for snapshot in snapshots:
            first = snapshot["gpus"][0]["metrics"]
            usage, used = first["busiest_engine_usage"]["value"], first["vram_used"]["value"]
            add_second_gpu(snapshot, busiest_engine_usage=usage, vram_used=used - 1000, vram_total=3 * 1024**3)
            first["busiest_engine_usage"]["value"] = 0
            first["vram_used"]["value"] = 1000
            first["vram_total"]["value"] = 1024**3
        with tempfile.TemporaryDirectory() as directory:
            folder = Path(directory)
            out, _ = self.run_session("windows", lines, snapshots, ticks, folder=folder)
            path, = folder.glob("m1-windows-*.json")
            self.assertNotIn(b"private-extra", path.read_bytes())
        self.assertEqual(out, self.run_session("windows", *session("windows"))[0])

    def test_combined_gpu_readings_need_every_gpu(self):
        def combined(snapshot, names=GPU_READINGS):
            return observer.snapshot_metrics(json.dumps(snapshot).encode(), "windows", names)

        def two_gpus():
            snapshot = session("windows")[1][6]
            gpu = snapshot["gpus"][0]["metrics"]
            gpu["temperature"] = temperature_session()[1][0]["gpus"][0]["metrics"]["temperature"]
            for name, value in (("busiest_engine_usage", 12.5), ("vram_used", 7), ("vram_total", 100)):
                gpu[name]["value"] = value
            return snapshot, add_second_gpu(
                snapshot, busiest_engine_usage=30, vram_used=5, vram_total=0, temperature=40.5)

        snapshot, second = two_gpus()
        first = snapshot["gpus"][0]["metrics"]
        expected = {"busiest_engine_usage": 30, "vram_used": 12, "vram_total": 100, "temperature": 107.1}
        self.assertEqual({name: float(metric["value"]) for name, metric in combined(snapshot).items()}, expected)
        self.assertEqual(combined(snapshot)["vram_used"], dict(first["vram_used"], value=12))

        # One GPU without a value could be the busiest one, and it is missing in a sum.
        for name in GPU_READINGS:
            for gpu in (first, second):
                with self.subTest(name=name, first=gpu is first):
                    value = gpu[name]
                    gpu[name] = {
                        "status": "unavailable", "unit": value["unit"], "source": value["source"],
                        "attempted_at_unix_ms": 1700000000000, "reason": "incomplete",
                    }
                    readings = combined(snapshot)
                    self.assertEqual(readings.pop(name), gpu[name])
                    self.assertEqual({metric["status"] for metric in readings.values()}, {"measured"})
                    del gpu[name]
                    with self.assertRaisesRegex(gate.InputError, "with the required metrics"):
                        combined(snapshot)
                    gpu[name] = value

        # The same holds for a GPU that the agent could not list, and without any GPU.
        listed = snapshot["metrics"]["gpu_count"]
        snapshot["metrics"]["gpu_count"] = {
            "status": "unavailable", "unit": "count", "source": "windows_d3dkmt",
            "attempted_at_unix_ms": 1700000000000, "reason": "incomplete",
        }
        no_gpu = dict(snapshot, gpus=[], metrics={"gpu_count": dict(listed, value=0)})
        for incomplete, reason in ((snapshot, "incomplete"), (no_gpu, "not_present")):
            for name, metric in combined(incomplete).items():
                with self.subTest(name=name, reason=reason):
                    self.assertEqual(gate.parse_agent_metric(metric, "windows", name), ("unavailable", None))
                    self.assertEqual(metric["reason"], reason)

        # A snapshot that contradicts itself is invalid.
        for problem in ("count", "no count", "time", "source"):
            with self.subTest(problem=problem), self.assertRaises(gate.InputError):
                snapshot, second = two_gpus()
                if problem == "count":
                    snapshot["metrics"]["gpu_count"]["value"] = 1
                elif problem == "no count":
                    del snapshot["metrics"]["gpu_count"]
                elif problem == "time":
                    second["vram_used"]["observed_at_unix_ms"] += 1
                else:
                    second["vram_used"]["source"] = "private-extra"
                combined(snapshot)

    def test_reject_checkout_directory_before_launch(self):
        for folder in (observer.ROOT, observer.ROOT / "scripts"):
            out, err = self.run_session("macos", [], [], [], folder=folder, code=2)
            self.assertEqual(out, "")
            self.assertIn("private local directory", err)

    def test_replaced_directory_or_existing_file_cannot_receive_a_capture(self):
        with tempfile.TemporaryDirectory() as directory:
            folder = Path(directory) / "private"
            folder.mkdir(mode=0o700)
            with patch.object(Path, "cwd", return_value=folder):
                original = observer.private_directory()
                folder.rename(folder.with_name("previous"))
                folder.mkdir(mode=0o700)
                with self.assertRaisesRegex(gate.InputError, "directory changed"):
                    observer.save_capture(original, "macos", b"synthetic")
                self.assertEqual(list(folder.iterdir()), [])
                destination = observer.private_directory()
                existing = folder / "m1-macos-fixed.json"
                existing.write_bytes(b"original")
                with patch.object(observer, "uuid4") as unique, self.assertRaises(FileExistsError):
                    unique.return_value.hex = "fixed"
                    observer.save_capture(destination, "macos", b"synthetic")
                self.assertEqual(existing.read_bytes(), b"original")

    @unittest.skipUnless(os.name == "posix", "POSIX directory modes")
    def test_directory_permission_change_cancels_save(self):
        with tempfile.TemporaryDirectory() as directory:
            folder = Path(directory) / "private"
            folder.mkdir(mode=0o700)
            with patch.object(Path, "cwd", return_value=folder):
                destination = observer.private_directory()
                folder.chmod(0o750)
                with self.assertRaisesRegex(gate.InputError, "private directory"):
                    observer.save_capture(destination, "macos", b"synthetic")
                self.assertEqual(list(folder.iterdir()), [])

    def test_noninteractive_input_cannot_launch_an_agent(self):
        with (
            patch.object(sys, "argv", ["capture"]), patch.object(sys, "stdin", io.StringIO()),
            redirect_stderr(Terminal()), patch.object(observer.subprocess, "Popen") as launch,
        ):
            self.assertEqual(observer.main(), 2)
            launch.assert_not_called()

    def test_untrusted_fields_do_not_reach_file_or_diagnostics(self):
        lines, snapshots, ticks = session("macos")
        snapshots[0]["metrics"]["cpu_usage"]["private-extra"] = "private-extra"
        with tempfile.TemporaryDirectory() as directory:
            folder = Path(directory)
            out, err = self.run_session("macos", lines, snapshots, ticks, folder=folder, code=2)
            self.assertEqual(list(folder.iterdir()), [])
            self.assertEqual(out, "")
            self.assertIn("INVALID", err)

    def test_nested_metric_is_rejected_before_transcription_and_serialization(self):
        nested = b"[" * 500 + b'"private-extra"' + b"]" * 500
        agent = MagicMock()
        agent.__enter__.return_value = agent
        agent.wait.return_value = agent.poll.return_value = 0
        agent.stdout.read.return_value = (
            json.dumps(agent_snapshot("macos", {"cpu_usage": "nested"})).encode()
            .replace(b'"nested"', nested)
        )
        with (
            tempfile.TemporaryDirectory() as directory,
            patch.object(Path, "cwd", return_value=Path(directory)),
            patch.object(sys, "argv", ["capture", "--save"]),
            patch.object(sys, "stdin", Terminal("\n\n")),
            patch.dict(observer.PLATFORMS, {sys.platform: "macos"}),
            patch.object(observer.subprocess, "Popen", return_value=agent),
            patch.object(observer, "transcribe") as transcribe,
            patch.object(observer.json, "dumps") as serialize,
            redirect_stdout(io.StringIO()) as out, redirect_stderr(Terminal()) as err,
        ):
            self.assertEqual(observer.main(), 2)
            transcribe.assert_not_called()
            serialize.assert_not_called()
            self.assertEqual(list(Path(directory).iterdir()), [])
            self.assertEqual(out.getvalue(), "")
            self.assertIn("M1 accuracy INVALID", err.getvalue())
            for private in ("private-extra", "Traceback", directory, str(observer.ROOT)):
                self.assertNotIn(private, err.getvalue())

    def test_snapshot_envelope_and_number_validation(self):
        _, snapshots, _ = session("macos")
        sample = json.dumps(snapshots[0]).encode()
        for bad in (
            b"\xff", b"[]", b"{}" * (observer.MAX_SNAPSHOT_BYTES // 2 + 1),
            sample.replace(b'"macos"', b'"windows"'),
            sample.replace(b'"version": 2', b'"version": true'),
            sample.replace(b'"version": 2', b'"version": 1'),
            sample.replace(b'"version": 2', b'"version": 3'),
            sample.replace(b'"version": 2', b'"version": 2, "version": 2'),
            sample.replace(b'"gpus": []', b'"gpus": {}'),
            sample.replace(b'"gpus": []', b'"gpus": [1]'),
            sample.replace(b'"gpus": []', b'"gpus": [], "future": 1'),
            sample.replace(b'"test-build"', b'null'),
            sample.replace(b'"test-build"', b'""'),
            sample.replace(b'"cpu_usage"', b'"missing"'),
            sample.replace(b"5.25", b"NaN"),
            sample.replace(b"5.25", b"5.2500000000000000001"),
        ):
            self.assertNotEqual(bad, sample)
            with self.assertRaises(gate.InputError):
                observer.selected_metrics(bad, "macos", "CPU")

    def test_strict_display_conversions(self):
        for text, expected in (("1.5 KiB", 1536), ("1.5KB", 1500), ("0.5 B", 1),
                               ("2 GiB", 2147483648), ("0.001 MiB", 1049)):
            with patch.object(observer, "prompt", return_value=text):
                self.assertEqual(observer.byte_count("unit"), expected)
        with patch.object(observer, "prompt", return_value="99.123456"):
            self.assertEqual(observer.percent("Idle", idle=True), 0.876544)
        for parser, values in (
            (observer.byte_count, ("8", "1 GB extra", "-1 GB", "inf B", "1,5 MB", "1 gb")),
            (observer.percent, ("NaN", "3%", "-2", "1e1", "100.001", "5.0000001")),
        ):
            for text in values:
                with patch.object(observer, "prompt", return_value=text), self.assertRaises(gate.InputError):
                    parser("display")

    def test_windows_cpu_pane_counts_and_elapsed_time(self):
        for text, expected in (
            ("00:00:00", 0), ("02:03:04", 7384), ("1:23:59:59", 172799), ("15:0:00:01", 1296001),
        ):
            with patch.object(observer, "prompt", return_value=text):
                self.assertEqual(observer.uptime_seconds(), expected)
        for reader, values in (
            (observer.uptime_seconds, ("", "10", "24:00:00", "1:12:60:00", "1:00:00:60", "-1:09:03:00")),
            (observer.logical_processors, ("-1", "0", "1.5", "eight", "9007199254740992")),
        ):
            for value in values:
                with patch.object(observer, "prompt", return_value=value), self.assertRaises(gate.InputError):
                    reader()

    def test_observe_shares_one_timeout_between_read_and_wait(self):
        # Adding five seconds to this tick and subtracting the tick rounds above five.
        start = 123.002
        for submitted_at, read_at, read_timeout, wait_timeout in (
            (0, 0, 5, 5),
            (1, 3, 4, 2),
            (1, 6, 4, 0),
            (6, 6, 0, 0),
        ):
            tick = start
            agent = MagicMock()
            agent.__enter__.return_value = agent
            agent.poll.return_value = agent.wait.return_value = 0
            reader = MagicMock()
            reader.__enter__.return_value = reader
            pending = reader.submit.return_value

            def monotonic():
                self.assertEqual(mark.call_count, 2)
                return tick

            def submit(*args):
                nonlocal tick
                tick = start + submitted_at
                return pending

            def result(*, timeout):
                nonlocal tick
                tick = start + read_at
                return b"{}"

            reader.submit.side_effect = submit
            pending.result.side_effect = result
            with (
                self.subTest(submitted_at=submitted_at, read_at=read_at),
                patch.object(observer, "time", SimpleNamespace(monotonic=monotonic)),
                patch.object(observer, "mark", side_effect=[1, 1001]) as mark,
                patch.object(observer.subprocess, "Popen", return_value=agent),
                patch.object(observer, "ThreadPoolExecutor", return_value=reader),
                patch.object(observer, "selected_metrics", return_value={}),
                patch.object(observer, "transcribe", return_value={}),
            ):
                observer.observe("macos", "CPU")
                agent.wait.assert_called_once_with(timeout=wait_timeout)
                pending.result.assert_called_once_with(timeout=read_timeout)

    def test_uncertain_refresh_timeout_and_interrupt_reap_the_child(self):
        for failure in (observer.Incomplete(), KeyboardInterrupt(), TimeoutError(), subprocess.TimeoutExpired("local", 5)):
            agent = MagicMock()
            agent.__enter__.return_value = agent
            agent.poll.return_value = None
            marks = [1, 1001] if isinstance(failure, (TimeoutError, subprocess.TimeoutExpired)) else [1, failure]
            agent.stdout.read.return_value = b"{}"
            if isinstance(failure, TimeoutError):
                agent.stdout.read.side_effect = failure
            agent.wait.side_effect = failure
            with (
                patch.object(observer, "mark", side_effect=marks),
                patch.object(observer.subprocess, "Popen", return_value=agent),
                self.assertRaises(type(failure)),
            ):
                observer.observe("macos", "CPU")
            agent.kill.assert_called_once()
            agent.__exit__.assert_called_once()

    def test_memory_requires_consecutive_marks_even_when_the_agent_finishes_early(self):
        for interval in (0, 520, 749, 750, 1500, 1501):
            agent = MagicMock()
            agent.__enter__.return_value = agent
            agent.poll.return_value = agent.wait.return_value = 0
            agent.stdout.read.return_value = b"{}"
            with (
                self.subTest(interval=interval),
                patch.object(observer.subprocess, "Popen", return_value=agent),
                patch.object(observer, "mark", side_effect=[1000, 1000 + interval]),
                patch.object(observer, "selected_metrics", return_value={}),
                patch.object(observer, "transcribe", return_value={}) as transcribe,
            ):
                if 750 <= interval <= 1500:
                    observer.observe("macos", "Memory")
                    transcribe.assert_called_once()
                else:
                    with self.assertRaises(observer.Incomplete):
                        observer.observe("macos", "Memory")
                    transcribe.assert_not_called()
                agent.__exit__.assert_called_once()

    def test_mistimed_memory_pane_ends_attempt_as_incomplete(self):
        lines, snapshots, ticks = session("macos")
        ticks[7] = ticks[6] + 520_000_000
        with (
            patch.object(sys, "argv", ["capture"]),
            patch.object(sys, "stdin", Terminal("\n".join(lines) + "\n")),
            patch.dict(observer.PLATFORMS, {sys.platform: "macos"}),
            patch.object(observer.subprocess, "Popen") as launch,
            patch.object(observer.time, "time_ns", side_effect=ticks),
            redirect_stdout(io.StringIO()) as out, redirect_stderr(Terminal()) as err,
        ):
            child = launch.return_value.__enter__.return_value
            child.poll.return_value = child.wait.return_value = 0
            child.stdout.read.side_effect = [json.dumps(snapshot).encode() for snapshot in snapshots[:3]]
            self.assertEqual(observer.main(), 3)
            self.assertEqual(launch.call_count, 4)
            self.assertEqual(child.stdout.read.call_count, 3)
            self.assertEqual(out.getvalue(), "")
            self.assertIn("INCOMPLETE", err.getvalue())

    def test_oversized_agent_is_stopped_at_the_byte_limit(self):
        agent = MagicMock()
        agent.__enter__.return_value = agent
        agent.poll.return_value = None
        agent.stdout.read.side_effect = lambda limit: b"x" * limit
        with (
            patch.object(observer, "mark", side_effect=[1, 1001]),
            patch.object(observer.subprocess, "Popen", return_value=agent),
            self.assertRaisesRegex(gate.InputError, "response too large"),
        ):
            observer.observe("macos", "Memory")
        agent.stdout.read.assert_called_once_with(observer.MAX_SNAPSHOT_BYTES + 1)
        agent.wait.assert_not_called()
        agent.kill.assert_called_once()
        agent.__exit__.assert_called_once()

    def test_nonzero_exit_cannot_be_scored(self):
        agent = MagicMock()
        agent.__enter__.return_value = agent
        agent.stdout.read.return_value = b"private-extra"
        agent.stderr.read.side_effect = [b"ready\n", b""]
        agent.stdin.write.return_value = 1
        agent.poll.return_value = agent.wait.return_value = 1
        with (
            patch.object(observer, "mark", side_effect=[1, 1001]),
            patch.object(observer.subprocess, "Popen", return_value=agent),
            self.assertRaisesRegex(gate.InputError, "^local agent failed$"),
        ):
            observer.observe("windows", "GPU")
        agent.kill.assert_not_called()
        agent.__exit__.assert_called_once()

    def test_windows_rate_marks_ignore_cold_start_and_keep_native_windows(self):
        _, snapshots, ticks = session("windows")
        for pane, index, readings in (
            ("CPU", 0, ("5", "1:00:00:00", "8")),
            ("GPU", 2 * gate.MIN_CPU_PAIRS, ("10", "500 MB", "4 GiB")),
        ):
            with self.subTest(pane=pane):
                start, end = (tick // 1_000_000 for tick in ticks[2 * index:2 * index + 2])
                now = start - 3000
                agent = MagicMock()
                agent.__enter__.return_value = agent
                agent.poll.return_value = agent.wait.return_value = 0
                agent.stdout.read.return_value = json.dumps(snapshots[index]).encode()
                agent.stdin.write.return_value = 1

                def read_stderr(limit):
                    nonlocal now
                    if limit == 6:
                        now += 3000
                        return b"ready\n"
                    self.assertEqual(limit, 1)
                    return b""

                def refresh_time():
                    nonlocal now
                    marked = now
                    now += 1000
                    return marked * 1_000_000

                agent.stderr.read.side_effect = read_stderr
                with (
                    patch.object(observer, "prompt", side_effect=["", "", *readings]),
                    patch.object(observer.time, "time_ns", side_effect=refresh_time),
                    patch.object(observer.subprocess, "Popen", return_value=agent),
                ):
                    selected, reference = observer.observe("windows", pane)
                names = gate.PANES["windows"][pane]
                self.assertEqual(selected, {name: holder(snapshots[index], name)[name] for name in names})
                usage_name = names[0]
                usage = reference[usage_name]
                self.assertEqual((usage["window_start_unix_ms"], usage["observed_at_unix_ms"]), (start, end))
                for name in set(names) - {usage_name}:
                    self.assertEqual(reference[name]["observed_at_unix_ms"], end)
                    self.assertNotIn("window_start_unix_ms", reference[name])

    def test_windows_rate_abort_before_trigger_reaps_prepared_child(self):
        for cause in ("cancelled", "expired"):
            agent = MagicMock()
            agent.__enter__.return_value = agent
            agent.poll.return_value = None
            agent.stderr.read.return_value = b"ready\n"
            elapsed = 0

            def first_mark(_):
                nonlocal elapsed
                if cause == "cancelled":
                    raise observer.Incomplete
                elapsed = 60
                return 1000

            with (
                self.subTest(cause=cause),
                patch.object(observer.subprocess, "Popen", return_value=agent),
                patch.object(observer.time, "monotonic", side_effect=lambda: elapsed),
                patch.object(observer, "mark", side_effect=first_mark) as mark,
                self.assertRaises(observer.Incomplete),
            ):
                observer.marked_snapshot("windows", points_only=False)
            self.assertEqual(mark.call_count, 1)
            agent.stdin.write.assert_not_called()
            agent.stdout.read.assert_not_called()
            agent.kill.assert_called_once()
            agent.__exit__.assert_called_once()

    def test_windows_rate_readiness_failure_never_prompts_or_triggers(self):
        for pane in ("CPU", "GPU"):
            for failure, code in (
                (b"wrong!", 2), (b"ready", 2), (b"", 2),
                (TimeoutError("private-extra"), 2), (KeyboardInterrupt(), 3),
            ):
                agent = MagicMock()
                agent.__enter__.return_value = agent
                agent.poll.return_value = None
                agent.stderr.read.side_effect = [failure]
                with (
                    self.subTest(pane=pane, failure=failure),
                    patch.object(sys, "argv", ["capture", "--save"]),
                    patch.object(sys, "stdin", Terminal()),
                    patch.dict(observer.PLATFORMS, {sys.platform: "windows"}),
                    patch.object(observer, "private_directory"),
                    patch.object(observer, "save_capture") as save,
                    patch.object(observer, "collect", side_effect=lambda platform: observer.observe(platform, pane)),
                    patch.object(observer, "mark") as mark,
                    patch.object(observer, "transcribe") as transcribe,
                    patch.object(observer.subprocess, "Popen", return_value=agent),
                    redirect_stdout(io.StringIO()) as out, redirect_stderr(Terminal()) as err,
                ):
                    self.assertEqual(observer.main(), code)
                    self.assertEqual(out.getvalue(), "")
                    self.assertIn("INCOMPLETE" if code == 3 else "INVALID", err.getvalue())
                    for private in ("wrong!", "private-extra", "Traceback", str(observer.ROOT)):
                        self.assertNotIn(private, err.getvalue())
                    mark.assert_not_called()
                    transcribe.assert_not_called()
                    save.assert_not_called()
                agent.stderr.read.assert_called_once_with(6)
                agent.stdin.write.assert_not_called()
                agent.stdout.read.assert_not_called()
                agent.kill.assert_called_once()
                agent.__exit__.assert_called_once()

    def test_windows_rate_failures_after_readiness_cannot_be_scored(self):
        for pane in ("CPU", "GPU"):
            for problem, code in (("uncertain", 3), ("trigger", 2), ("extra stderr", 2), ("exit", 2)):
                agent = MagicMock()
                agent.__enter__.return_value = agent
                agent.poll.return_value = None
                agent.wait.return_value = 0
                agent.stdin.write.return_value = 1
                agent.stdout.read.return_value = b"private-extra"
                agent.stderr.read.side_effect = [b"ready\n", b"s" if problem == "extra stderr" else b""]
                second = observer.Incomplete() if problem == "uncertain" else 1001
                if problem == "trigger":
                    agent.stdin.write.side_effect = BrokenPipeError("private-extra")
                elif problem == "exit":
                    agent.poll.return_value = agent.wait.return_value = 1
                with (
                    self.subTest(pane=pane, problem=problem),
                    patch.object(sys, "argv", ["capture"]),
                    patch.object(sys, "stdin", Terminal()),
                    patch.dict(observer.PLATFORMS, {sys.platform: "windows"}),
                    patch.object(observer, "collect", side_effect=lambda platform: observer.observe(platform, pane)),
                    patch.object(observer, "mark", side_effect=[1, second]),
                    patch.object(observer, "selected_metrics") as validate,
                    patch.object(observer, "transcribe") as transcribe,
                    patch.object(observer.subprocess, "Popen", return_value=agent),
                    redirect_stdout(io.StringIO()) as out, redirect_stderr(Terminal()) as err,
                ):
                    self.assertEqual(observer.main(), code)
                    self.assertEqual(out.getvalue(), "")
                    self.assertIn("INCOMPLETE" if code == 3 else "INVALID", err.getvalue())
                    for private in ("private-extra", "Traceback", str(observer.ROOT)):
                        self.assertNotIn(private, err.getvalue())
                    validate.assert_not_called()
                    transcribe.assert_not_called()
                agent.stdin.write.assert_called_once_with(b"G")
                if problem in ("uncertain", "trigger"):
                    agent.stdout.read.assert_not_called()
                    agent.stderr.read.assert_called_once_with(6)
                if problem == "exit":
                    agent.kill.assert_not_called()
                else:
                    agent.kill.assert_called_once()
                agent.__exit__.assert_called_once()

    def test_pipe_bounds_and_timeout_with_real_synthetic_children(self):
        popen = subprocess.Popen
        children = []
        _, snapshots, _ = session("macos")
        payload = json.dumps(snapshots[0])
        examples = (
            ("import sys\nprint(sys.argv[1])", None),
            ("print('x' * 131072)", gate.InputError),
            ("import time\ntime.sleep(10)", TimeoutError),
        )
        for source, error in examples:
            def synthetic_child(command, **kwargs):
                self.assertEqual(command[1:], ["agent", "--once", "--json"])
                child = popen([sys.executable, "-I", "-B", "-c", source, payload], **kwargs)
                children.append(child)
                return child

            with (
                self.subTest(error=error),
                patch.object(observer, "mark", side_effect=[1700000000000, 1700000001000]),
                patch.object(observer, "prompt", return_value="95"),
                patch.object(observer, "AGENT_TIMEOUT_SECONDS", 0.2 if error is TimeoutError else 5),
                patch.object(observer.subprocess, "Popen", side_effect=synthetic_child),
            ):
                if error:
                    with self.assertRaises(error):
                        observer.observe("macos", "CPU")
                else:
                    selected, reference = observer.observe("macos", "CPU")
                    self.assertEqual(selected["cpu_usage"], snapshots[0]["metrics"]["cpu_usage"])
                    self.assertEqual(reference["cpu_usage"]["value"], 5)
                self.assertIsNotNone(children[-1].returncode)
                self.assertTrue(children[-1].stdout.closed)

    def test_stalled_child_exits_while_the_second_prompt_is_unanswered(self):
        popen = subprocess.Popen
        source = ("import sys, time\n"
                  "sys.stderr.buffer.write(b'ready\\n')\n"
                  "sys.stderr.buffer.flush()\n"
                  "sys.stdin.buffer.read(2)\n"
                  "time.sleep(10)")
        child = None

        def launch(command, **kwargs):
            nonlocal child
            child = popen([sys.executable, "-I", "-B", "-c", source], **kwargs)
            return child

        def delayed_mark(_):
            if not child.stdin.closed:
                return 1000
            try:
                child.wait(timeout=4)
            except subprocess.TimeoutExpired:
                self.fail("child still running at unanswered second prompt")
            return 5000

        with (
            patch.object(observer.subprocess, "Popen", side_effect=launch),
            patch.object(observer, "mark", side_effect=delayed_mark) as mark,
            patch.object(observer, "AGENT_TIMEOUT_SECONDS", 1),
            self.assertRaises(gate.InputError),
        ):
            observer.marked_snapshot("windows", points_only=False)
        self.assertIsNotNone(child.returncode)
        self.assertEqual(mark.call_count, 2)

    def test_windows_rate_pipes_with_real_synthetic_children(self):
        popen = subprocess.Popen
        _, snapshots, _ = session("windows")
        payload = json.dumps(snapshots[0])
        source = """
import sys
import time

mode, payload = sys.argv[1:]
if mode == "partial readiness":
    sys.stderr.buffer.write(b"re")
    sys.stderr.buffer.flush()
    time.sleep(3)
    raise SystemExit(1)

sys.stderr.buffer.write(b"ready\\n")
sys.stderr.buffer.flush()
if sys.stdin.buffer.read(2) != b"G":
    raise SystemExit(1)
if mode == "hung snapshot":
    time.sleep(3)
elif mode == "oversized snapshot":
    print("x" * 131072)
else:
    print(payload)
"""
        for pane, mode, error in (
            ("CPU", "sample", None), ("GPU", "sample", None),
            ("CPU", "partial readiness", TimeoutError),
            ("GPU", "hung snapshot", TimeoutError),
            ("GPU", "oversized snapshot", gate.InputError),
        ):
            child = None

            def synthetic_child(command, **kwargs):
                nonlocal child
                self.assertEqual(command[1:], ["agent", "--once", "--json", "--on-mark"])
                child = popen([sys.executable, "-I", "-B", "-c", source, mode, payload], **kwargs)
                return child

            readings = ("5", "1:00:00:00", "8") if pane == "CPU" else ("10", "500 MB", "4 GiB")
            with (
                self.subTest(pane=pane, mode=mode),
                patch.object(observer, "mark", side_effect=[1700000000000, 1700000001000]) as mark,
                patch.object(observer, "prompt", side_effect=readings),
                patch.object(observer, "AGENT_TIMEOUT_SECONDS", 0.5 if error is TimeoutError else 5),
                patch.object(observer.subprocess, "Popen", side_effect=synthetic_child),
            ):
                if error:
                    with self.assertRaises(error):
                        observer.observe("windows", pane)
                else:
                    selected, reference = observer.observe("windows", pane)
                    name = gate.PANES["windows"][pane][0]
                    self.assertEqual(selected[name], holder(snapshots[0], name)[name])
                    self.assertEqual(reference[name]["observed_at_unix_ms"], 1700000001000)
                self.assertEqual(mark.call_count, 0 if mode == "partial readiness" else 2)
                self.assertIsNotNone(child.returncode)
                for stream in (child.stdin, child.stdout, child.stderr):
                    self.assertTrue(stream.closed)

    def test_absent_or_uncertain_observation_is_incomplete(self):
        for line in ("?", ""):
            with (
                patch.object(sys, "argv", ["capture"]), patch.object(sys, "stdin", Terminal(line)),
                patch.dict(observer.PLATFORMS, {sys.platform: "macos"}),
                redirect_stderr(Terminal()) as err, patch.object(observer.subprocess, "Popen") as launch,
            ):
                self.assertEqual(observer.main(), 3)
                self.assertIn("INCOMPLETE", err.getvalue())
                launch.assert_not_called()


if __name__ == "__main__":
    unittest.main()

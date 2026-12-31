from contextlib import redirect_stderr, redirect_stdout
from datetime import datetime, timedelta, timezone
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

import check_background_agent as check


FIRST, SECOND, THIRD = ("0" * 31 + digit for digit in "123")
SAME = "cpu_usage=0 memory_used=0"


def timing(seconds, **changes):
    """An invented line without any problem, apart from the changes. A change to None leaves the field out."""
    fields = {
        "awake_ms": seconds * 1000 + 3, "slept_ms": 0, "paused_ms": 0, "samples": seconds,
        "median_ms": 1000, "min_ms": 998, "max_ms": 1004, "cpu_usage": 0, "memory_used": 0,
    } | changes
    return "timing " + " ".join(f"{name}={value}" for name, value in fields.items() if value is not None)


def started(run_id, pid):
    return f"started version=0.1.0 run_id={run_id} pid={pid}"


class Invented(check.Machine):
    """A computer with a clock that only the script moves. A kill begins a story: what happens then and when."""

    def __init__(self, home):
        super().__init__(home / "data", home / "logs" / "agent.log", home / "agent")
        for folder in (self.pause.parent, self.log.parent):
            folder.mkdir()
        self.seconds = 0
        self.agents = {101}
        self.killed = []
        self.story = []
        self.cpu_share = 0.005
        self.memory = 20_000_000
        self.own_memory = 10_000_000
        self.handles = 200

    def tell(self, line, age=timedelta()):
        time_text = (datetime.now(timezone.utc) - age).strftime("%Y-%m-%dT%H:%M:%SZ")
        with open(self.log, "a", encoding="utf-8") as log:
            log.write(f"{time_text} {line}\n")

    def comes_back(self, *lines, after=8, run_id=SECOND, pid=202):
        """The agent comes back, and writes each line at its second of the new run."""
        self.story = [(after, lambda: (self.agents.add(pid), self.tell(started(run_id, pid))))]
        self.story += [(after + second, lambda line=line: self.tell(line)) for second, line in lines]

    def now(self):
        return self.seconds

    def wait(self, seconds):
        self.seconds += seconds
        while self.killed and self.story and self.story[0][0] <= self.seconds:
            self.story.pop(0)[1]()

    def usage(self, pid):
        if pid not in self.agents:
            return None
        return check.Usage(self.seconds, self.seconds * self.cpu_share, self.memory)

    def kill(self, pid):
        if pid not in self.agents:
            return False
        self.agents.remove(pid)
        self.killed.append(pid)
        self.seconds = 0
        return True

    def size(self, pid):
        return check.Size(self.own_memory, self.handles) if pid in self.agents else None


class MachineCase(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix="t3th3r & measure ")
        self.addCleanup(folder.cleanup)
        self.home = Path(folder.name)
        self.machine = Invented(self.home)
        self.machine.tell(started(FIRST, 101), age=timedelta(hours=2))
        self.machine.tell(timing(60))

    def run_script(self, *arguments):
        out = io.StringIO()
        with redirect_stdout(out), redirect_stderr(out):
            code = check.main(arguments, self.machine)
        return code, out.getvalue()

    def assert_run(self, code, text, *arguments):
        result, output = self.run_script(*arguments)
        self.assertEqual(result, code, output)
        self.assertIn(text, output)
        # The first call with --running has nothing to compare yet.
        self.assertEqual("PASS" in output, code == 0 and "Saved" not in output)
        return output


class MeasureTests(MachineCase):
    def test_a_good_agent_passes_after_one_minute(self):
        # Another reading that is always missing is no problem.
        self.machine.comes_back((61, timing(60, system_power="60:not_present")))
        output = self.assert_run(0, "system_power=60:not_present")
        self.assertEqual(self.machine.killed, [101])
        self.assertIn("back after 8 seconds", output)
        self.assertLess(self.machine.seconds, 75)

    def test_full_scores_the_ten_minutes_after_the_first_line(self):
        first = timing(60, cpu_usage="1:no_window")
        self.machine.comes_back((61, first), (661, timing(600)))
        self.assert_run(0, "samples=600", "--full")
        self.assertEqual(self.machine.killed, [101])

        self.machine.comes_back((61, timing(60)), (661, timing(600, cpu_usage="600:read_failed")),
                                run_id=THIRD, pid=303)
        self.assert_run(1, "FAIL  cpu_usage", "--full")
        self.assertEqual(self.machine.killed, [101, 202])

    def test_each_limit_of_the_timing_line(self):
        for failed, changes in (
            ([], {"median_ms": 980}),
            ([], {"median_ms": 1020}),
            (["median"], {"median_ms": 979}),
            (["median"], {"median_ms": 1021}),
            ([], {"awake_ms": 600_000, "samples": 594}),
            (["samples"], {"awake_ms": 600_001, "samples": 594}),
            ([], {"cpu_usage": "6:no_window", "memory_used": "6:read_failed"}),
            (["cpu_usage"], {"cpu_usage": "7:no_window"}),
            (["cpu_usage"], {"cpu_usage": "600:read_failed"}),
            (["memory_used"], {"memory_used": "7:read_failed"}),
            ([], {"slept_ms": 1000}),
        ):
            with self.subTest(changes):
                self.assertEqual(self.failed(timing(600, **changes), *self.usages(0.005, 1)), failed)

    @staticmethod
    def failed(line, *usages):
        """The first word of each result outside its limit."""
        return [text.split()[0].rstrip(":") for passed, text in check.score(line, *usages) if not passed]

    @staticmethod
    def usages(cpu_share, *memory):
        # The CPU time before the measurement does not count.
        return check.Usage(50, 7, memory[0]), check.Usage(650, 7 + 600 * cpu_share, memory[-1])

    def test_the_limits_of_what_the_agent_uses(self):
        for failed, usages in (
            ([], self.usages(0.0099, 49_999_999)),
            (["CPU"], self.usages(0.01, 1)),
            (["memory"], self.usages(0.005, 50_000_000, 1)),
            (["memory"], self.usages(0.005, 1, 50_000_000)),
        ):
            with self.subTest(usages):
                self.assertEqual(self.failed(timing(600), *usages), failed)

    def test_what_the_agent_uses_can_fail_a_run(self):
        self.machine.cpu_share = 0.02
        self.machine.comes_back((61, timing(60)))
        self.assert_run(1, "FAIL  CPU")

    def test_a_line_that_says_too_little_is_undecided(self):
        for changes in (
            {"cpu_usage": None}, {"memory_used": None},
            # The agent leaves the spacing out if no step was usable.
            {"median_ms": None, "min_ms": None, "max_ms": None},
            {"paused_ms": 1}, {"slept_ms": 1001}, {"samples": "many"},
        ):
            with self.subTest(changes):
                self.setUp()
                self.machine.comes_back((61, timing(60, **changes)))
                self.assert_run(2, "Could not measure")

    def test_an_agent_that_does_not_come_back_fails(self):
        self.assert_run(1, "did not come back within 75 seconds")
        self.assertEqual(self.machine.killed, [101])
        self.assertAlmostEqual(self.machine.seconds, 75, delta=1)

    def test_an_agent_that_comes_back_at_the_last_moment_is_measured(self):
        self.machine.comes_back((61, timing(60)), after=74)
        self.assert_run(0, "back after 74 seconds")

    def test_an_agent_that_ends_during_the_measurement_fails(self):
        self.machine.comes_back((30, started(THIRD, 303)), (61, timing(60)))
        self.assert_run(1, "ended during the measurement")

        self.setUp()
        self.machine.comes_back()
        self.machine.story.append((30, lambda: self.machine.agents.clear()))
        self.assert_run(1, "ended during the measurement")

    def test_an_agent_without_a_timing_line_is_undecided(self):
        self.machine.comes_back((5, "panic at native.rs:123"))
        self.assert_run(2, "no timing line")

    def test_the_log_can_begin_anew_during_the_measurement(self):
        self.machine.comes_back((61, timing(60)))
        old = self.machine.log.with_name("agent.old.log")
        self.machine.story.insert(1, (20, lambda: self.machine.log.rename(old)))
        self.assert_run(0, "PASS")

    def test_a_line_that_is_not_complete_yet_does_not_count(self):
        self.machine.comes_back()
        half = f"2026-01-31T10:01:21Z {timing(60, cpu_usage=None, memory_used=None)}"
        self.machine.story += [(61, lambda: self.append(half)), (62, lambda: self.append(f" {SAME}\n"))]
        self.assert_run(0, "PASS")

    def append(self, text):
        with open(self.machine.log, "a", encoding="utf-8") as log:
            log.write(text)


class SafetyTests(MachineCase):
    def assert_nothing_killed(self, text, *arguments):
        self.assert_run(2, text, *arguments)
        self.assertEqual(self.machine.killed, [])

    def test_another_program_behind_the_pid_is_left_alone(self):
        self.machine.agents = {202}
        self.assert_nothing_killed("not running")

    def test_no_log_and_a_log_without_a_start(self):
        for text in (None, "", f"2026-01-31T10:00:00Z {timing(60)}\n",
                     # These numbers would name whole groups of processes.
                     f"2026-01-31T10:00:00Z {started(FIRST, 0)}\n", f"2026-01-31T10:00:00Z {started(FIRST, -1)}\n"):
            with self.subTest(text):
                self.machine.log.unlink(missing_ok=True)
                if text is not None:
                    self.machine.log.write_text(text, encoding="utf-8")
                self.assert_nothing_killed("no start of an agent")

    def test_a_paused_agent_is_left_alone(self):
        self.machine.pause.touch()
        self.assert_nothing_killed("paused")

    def test_the_last_start_counts(self):
        self.machine.tell(started(THIRD, 303))
        self.assert_nothing_killed("not running")

    def test_a_pause_ends_the_load_at_once(self):
        ended = []

        class Busy:
            def __init__(self, *_, **__):
                pass

            def kill(self):
                ended.append(machine.seconds)

            def communicate(self):
                pass

        machine = self.machine
        for paused_at, arguments in ((3, ["--load"]), (40, ["--load"]), (300, ["--full", "--load"])):
            with self.subTest(paused_at), patch.object(check.subprocess, "Popen", Busy), \
                    patch.object(check.os, "cpu_count", lambda: 3):
                self.setUp()
                machine = self.machine
                machine.comes_back((61, timing(60)), (661, timing(600)))
                machine.story.append((paused_at, machine.pause.touch))
                machine.story.sort(key=lambda event: event[0])
                self.assert_run(2, "paused", *arguments)
                self.assertEqual(len(ended), 3)
                self.assertLessEqual(max(ended), paused_at + 1)
                ended.clear()

    def test_wrong_options_and_systems(self):
        for arguments in (["--half"], ["--running"], ["--running", "file", "--full"],
                          ["--running", "file", "--load"], ["file"]):
            with self.subTest(arguments), self.assertRaises(SystemExit) as end, redirect_stderr(io.StringIO()):
                check.main(arguments, self.machine)
            self.assertEqual(end.exception.code, 2)
        self.assertEqual(self.machine.killed, [])
        with patch.object(check.sys, "platform", "linux"), redirect_stderr(io.StringIO()) as said:
            self.assertEqual(check.main([]), 2)
        self.assertIn("only on macOS and Windows", said.getvalue())


class GrowthTests(MachineCase):
    def setUp(self):
        super().setUp()
        self.file = self.home / "first call.json"

    def call(self, code, text):
        self.assert_run(code, text, "--running", str(self.file))
        self.assertEqual(self.machine.killed, [])

    def test_a_later_call_compares_the_same_process(self):
        self.call(0, "Saved")
        saved = self.file.read_bytes()
        self.machine.own_memory += 5_000_000
        self.machine.handles += 50
        self.call(0, "memory")
        self.machine.own_memory += 1
        self.call(1, "FAIL  memory")
        self.machine.own_memory -= 1
        self.machine.handles += 1
        self.call(1, "FAIL  handles")
        # Less is always fine, and no later call changes the file.
        self.machine.own_memory = self.machine.handles = 1
        self.call(0, "handles")
        self.assertEqual(self.file.read_bytes(), saved)

    def test_a_system_without_handles_compares_only_the_memory(self):
        self.machine.handles = None
        self.call(0, "Saved")
        self.call(0, "memory")
        self.machine.own_memory += 5_000_001
        self.call(1, "FAIL  memory")

    def test_the_first_call_needs_an_agent_that_has_run_for_an_hour(self):
        self.machine.tell(started(SECOND, 101), age=timedelta(minutes=59))
        self.call(2, "for an hour")
        self.assertFalse(self.file.exists())

    def test_an_agent_that_was_started_again_fails(self):
        self.call(0, "Saved")
        for run_id, pid in ((SECOND, 101), (FIRST, 202)):
            self.machine.tell(started(run_id, pid), age=timedelta(hours=2))
            self.call(1, "started again")

    def test_an_agent_that_does_not_run_is_undecided(self):
        for _ in range(2):
            self.machine.agents = set()
            self.call(2, "not running")
            self.machine.agents = {101}
            self.call(0, "")

    def test_a_paused_agent_is_undecided(self):
        for _ in range(2):
            self.machine.pause.touch()
            self.call(2, "paused")
            self.machine.pause.unlink()
            self.call(0, "")

    def test_an_agent_that_takes_no_samples_is_undecided(self):
        # Its process, its memory and its handles stay the same.
        for _ in range(2):
            for age in (timedelta(minutes=11, seconds=1), None):
                self.last_timing_line(age)
                self.call(2, "no timing line in the last 11 minutes")
            # Awake, there is one every 10 minutes.
            self.last_timing_line(timedelta(minutes=10, seconds=30))
            self.call(0, "")

    def last_timing_line(self, age):
        self.machine.log.unlink()
        self.machine.tell(started(FIRST, 101), age=timedelta(hours=2))
        if age:
            self.machine.tell(timing(600), age=age)
        self.machine.tell("resumed")

    def test_a_file_from_something_else_is_undecided_and_stays(self):
        for text in ("", "text", "[]", "{}", json.dumps({"pid": 101, "run_id": FIRST, "memory": "much"})):
            with self.subTest(text):
                self.file.write_text(text, encoding="utf-8")
                self.call(2, "Could not measure")
                self.assertEqual(self.file.read_text(encoding="utf-8"), text)


class LoadTests(unittest.TestCase):
    """With real processes. Each inherits a pipe that only ends when all of them have ended."""

    CODE = ("import os, sys, check_background_agent as check\n"
            "check.os.cpu_count = lambda: 2\n"
            "with check.load(True) as busy:\n"
            "    print(len(busy), all(one.poll() is None for one in busy), flush=True)\n"
            "    {end}\n")

    def test_the_load_ends_with_the_script_also_if_that_is_killed(self):
        for end in ("pass", "os._exit(0)", "os.kill(os.getpid(), 9)"):
            with self.subTest(end):
                result = subprocess.run([sys.executable, "-B", "-c", self.CODE.format(end=end)],
                                        cwd=Path(check.__file__).parent, capture_output=True, text=True, timeout=30)
                self.assertEqual((result.stdout.strip(), result.stderr), ("2 True", ""))

    def test_without_the_option_there_is_no_load(self):
        with check.load(False) as busy:
            self.assertEqual(busy, [])


class NativeCase:
    """Asks the real system about a process that looks like the installed agent, in a home folder of its own."""

    def setUp(self):
        # Windows can hold the program of an ended process for a moment.
        folder = tempfile.TemporaryDirectory(prefix="t3th3r & native ü ", ignore_cleanup_errors=True)
        self.addCleanup(folder.cleanup)
        self.machine = self.SYSTEM(Path(folder.name).resolve())
        self.machine.program.parent.mkdir(parents=True)
        self.agent = self.start(self.machine.program)
        self.other = self.start(self.machine.program.with_name("other-agent"))

    def spawn(self, command, **options):
        process = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL,
                                   stderr=subprocess.DEVNULL, **options)
        self.addCleanup(lambda: (process.kill(), process.wait(), process.stdin.close()))
        return process

    def test_only_the_installed_agent_is_measured_and_killed(self):
        # A new process can take a moment.
        end = time.monotonic() + 30
        while (first := self.machine.usage(self.agent.pid)) is None and time.monotonic() < end:
            time.sleep(0.1)
        time.sleep(0.2)
        second = self.machine.usage(self.agent.pid)
        for usage in (first, second):
            self.assertGreaterEqual(usage.cpu_s, 0)
            self.assertTrue(100_000 < usage.memory < 1_000_000_000, usage)
        self.assertTrue(0.2 <= second.clock_s - first.clock_s < 60, (first, second))

        size = self.machine.size(self.agent.pid)
        self.assertTrue(100_000 < size.memory < 1_000_000_000, size)
        self.assertEqual(size.handles is None, sys.platform == "darwin")

        self.assertIsNone(self.machine.usage(self.other.pid))
        self.assertIsNone(self.machine.size(self.other.pid))
        self.assertFalse(self.machine.kill(self.other.pid))
        self.assertTrue(self.machine.kill(self.agent.pid))
        self.assertNotEqual(self.agent.wait(timeout=30), 0)
        self.assertIsNone(self.other.poll())

        self.assertIsNone(self.machine.usage(self.agent.pid))
        self.assertIsNone(self.machine.size(self.agent.pid))
        self.assertFalse(self.machine.kill(self.agent.pid))


@unittest.skipUnless(sys.platform == "darwin", "needs macOS")
class MacTests(NativeCase, unittest.TestCase):
    SYSTEM = check.Mac

    def start(self, program):
        # A shell under the name of the program. It runs the file `agent` and waits for its input.
        # Only once, because writing empties it first, and a shell that reads it at that moment ends.
        file = program.parent / "agent"
        if not file.exists():
            file.write_text("read line\n", encoding="utf-8")
        return self.spawn([str(program), "agent", "run"], executable="/bin/sh", cwd=program.parent)

    def test_the_same_program_with_another_command_is_not_the_agent(self):
        once = self.spawn([str(self.machine.program), "agent", "once"], executable="/bin/sh",
                          cwd=self.machine.program.parent)
        time.sleep(0.2)
        self.assertFalse(self.machine.kill(once.pid))
        self.assertIsNone(once.poll())

    def test_the_files_are_where_the_agent_puts_them(self):
        machine = check.Mac(Path("/home"))
        library = Path("/home/Library")
        self.assertEqual(machine.program, library / "Application Support/T3TH3R/bin/t3th3r-agent")
        self.assertEqual(machine.pause, library / "Application Support/T3TH3R/agent.pause")
        self.assertEqual(machine.log, library / "Logs/T3TH3R/agent.log")


@unittest.skipUnless(sys.platform == "win32", "needs Windows")
class WindowsTests(NativeCase, unittest.TestCase):
    SYSTEM = check.Windows

    def start(self, program):
        # A copy of the command prompt waits for its input.
        program = program.with_suffix(".exe")
        shutil.copyfile(os.environ["COMSPEC"], program)
        return self.spawn([str(program), "/d", "/q", "/k"])

    def test_a_few_milliseconds_of_work_count(self):
        # Windows itself counts processor time in steps of 15.6 ms, so there this would be 0 or 15.6.
        works = ("import sys, time\nfor line in sys.stdin:\n    end = time.perf_counter() + 0.007\n"
                 "    while time.perf_counter() < end: pass")
        # In a virtual environment, `sys.executable` only starts the real one.
        self.machine.program = Path(sys._base_executable).resolve()
        agent = self.spawn([str(self.machine.program), "-I", "-c", works])
        time.sleep(2)
        first = self.machine.usage(agent.pid)
        agent.stdin.write(b"\n")
        agent.stdin.flush()
        time.sleep(0.5)
        worked = self.machine.usage(agent.pid).cpu_s - first.cpu_s
        self.assertTrue(0.003 < worked < 0.013, worked)

    def test_the_files_are_where_the_agent_puts_them(self):
        machine = check.Windows(Path(r"C:\local"))
        self.assertEqual(machine.program, Path(r"C:\local\Programs\T3TH3R\t3th3r-agent.exe"))
        self.assertEqual(machine.pause, Path(r"C:\local\T3TH3R\agent.pause"))
        self.assertEqual(machine.log, Path(r"C:\local\T3TH3R\logs\agent.log"))


if __name__ == "__main__":
    unittest.main()

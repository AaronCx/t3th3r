"""Check the installed background agent: its spacing, its missing readings, and what it uses itself.

    check_background_agent.py [--full] [--load]
    check_background_agent.py --running FILE

Without --running this KILLS the installed agent, waits until the system starts it again, and measures
the new one. The exit code is 0 for a pass, 1 for a value outside its limit, and 2 if it could not measure.
"""

import argparse
from contextlib import contextmanager
import ctypes
from dataclasses import asdict, dataclass
from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import time


RETURN_SECONDS = 75
# The time of the first `timing` line in a run and of the next one, and how much later they may come.
FIRST_SECONDS, NEXT_SECONDS, LATE_SECONDS = 60, 600, 30
LOOK_EVERY_SECONDS = 0.5
COMMAND_SECONDS = 30

MEDIAN_MS = (980, 1020)
MIN_SAMPLES_PERCENT = 99
MAX_MISSING_PERCENT = 1
MAX_CPU_PERCENT = 1
MAX_MEMORY_BYTES = 50_000_000
MAX_SLEEP_MS = 1000
MIN_AGE = timedelta(hours=1)
# Awake, the agent writes a `timing` line every 10 minutes.
MAX_SILENCE = timedelta(minutes=11)
MAX_GROWTH_BYTES = 5_000_000
MAX_GROWTH_HANDLES = 50

# A PID of 0 or below would name a group of processes.
STARTED = re.compile(r"(\S+) started version=\S+ run_id=(\S+) pid=([1-9]\d*)")
NOT_RUNNING = "The installed agent is not running. Try again in a minute."

# Keeps one core busy. It ends with this script, even if that is killed, because its input then ends.
BUSY = """
import os, sys, threading
threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0))).start()
while True: pass
"""


class Undecided(Exception):
    """There is no result, neither good nor bad."""


class Failed(Exception):
    """The agent itself did something wrong."""


@dataclass(frozen=True)
class Run:
    """The last start of an agent in the log, and what the log says after it."""
    since: datetime
    id: str
    pid: int
    lines: list[str]
    # When the last `timing` line came.
    timed: datetime | None


@dataclass(frozen=True)
class Usage:
    clock_s: float
    cpu_s: float
    memory: int


@dataclass(frozen=True)
class Size:
    """What only the process itself uses. A Mac has no handles."""
    memory: int
    handles: int | None


def utc(text):
    return datetime.strptime(text, "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc)


class Machine:
    """The files and the processes of one system. The tests have one with an invented agent."""

    now = staticmethod(time.monotonic)
    wait = staticmethod(time.sleep)

    def __init__(self, data, log, program):
        self.pause = data / "agent.pause"
        self.log = log
        self.program = program

    def last_run(self):
        # The new log first: if it becomes the old one in between, its lines are only there twice.
        texts = []
        for file in (self.log, self.log.with_name("agent.old.log")):
            try:
                texts.insert(0, file.read_text(encoding="utf-8", errors="replace"))
            except FileNotFoundError:
                pass
        # The last piece is empty, or a line that the agent is still writing.
        lines = [line for text in texts for line in text.split("\n")[:-1]]
        for index in reversed(range(len(lines))):
            if start := STARTED.fullmatch(lines[index]):
                after = [line.partition(" ")[::2] for line in lines[index + 1:]]
                timed = [time for time, text in after if text.startswith("timing ")]
                return Run(utc(start[1]), start[2], int(start[3]), [text for _, text in after],
                           utc(timed[-1]) if timed else None)
        raise Undecided("The log has no start of an agent. Install the agent first.")

    # The next three do nothing and give None or False if the PID is not the installed agent.

    def usage(self, pid):
        raise NotImplementedError

    def size(self, pid):
        raise NotImplementedError

    def kill(self, pid):
        raise NotImplementedError


class Mac(Machine):
    def __init__(self, home):
        library = home / "Library"
        data = library / "Application Support/T3TH3R"
        super().__init__(data, library / "Logs/T3TH3R/agent.log", data / "bin/t3th3r-agent")

    def ask(self, *command):
        # This language has a point in its numbers.
        result = subprocess.run(command, env={"LC_ALL": "en_US.UTF-8"}, stdin=subprocess.DEVNULL,
                                capture_output=True, encoding="utf-8", errors="replace", timeout=COMMAND_SECONDS)
        return result.stdout.strip() if result.returncode == 0 else ""

    def usage(self, pid):
        clock = self.now()
        fields = self.ask("/bin/ps", "-ww", "-o", "time=,rss=,args=", "-p", str(pid)).split(None, 2)
        if len(fields) != 3 or fields[2] != f"{self.program} agent run":
            return None
        minutes, seconds = fields[0].split(":")
        return Usage(clock, int(minutes) * 60 + float(seconds), int(fields[1]) * 1024)

    def size(self, pid):
        if not self.usage(pid):
            return None
        shown = self.ask("/usr/bin/top", "-l", "1", "-pid", str(pid), "-stats", "mem").rpartition("\n")[2]
        # A whole number of KiB or MiB, such as `9876K` or `12M`.
        memory = re.fullmatch(r"(\d+)([BKMG])[+-]?", shown.strip())
        if not memory:
            raise Undecided("The system did not say how much memory the agent uses.")
        return Size(int(memory[1]) * 1024 ** "BKMG".index(memory[2]), None)

    def kill(self, pid):
        if not self.usage(pid):
            return False
        os.kill(pid, signal.SIGKILL)
        return True


class Windows(Machine):
    QUERY = 0x1000  # PROCESS_QUERY_LIMITED_INFORMATION

    def __init__(self, local):
        data = local / "T3TH3R"
        super().__init__(data, data / "logs/agent.log", local / "Programs/T3TH3R/t3th3r-agent.exe")
        self.cycles_per_second = None

    @staticmethod
    def cycles(ask, handle):
        count = ctypes.c_uint64()
        return count.value if ask(ctypes.c_void_p(handle), ctypes.byref(count)) else None

    def measure_cycles(self, kernel):
        """How many cycles one core counts in a second. Whatever interrupts a turn makes it smaller."""
        # Microsoft advises against this, because some processors change the speed of this counter. Current x64
        # ones do not.
        thread, best = kernel.GetCurrentThread(), 0
        for _ in range(20):
            first, begin = self.cycles(kernel.QueryThreadCycleTime, thread), time.perf_counter()
            while (seconds := time.perf_counter() - begin) < 0.02:
                pass
            best = max(best, (self.cycles(kernel.QueryThreadCycleTime, thread) - first) / seconds)
        return best

    def ask(self, pid, command):
        """Runs PowerShell with the agent as `$agent`. Its open handle keeps the PID from getting a new owner."""
        script = (f"$ErrorActionPreference = 'Stop'; $agent = [Diagnostics.Process]::GetProcessById({pid}); "
                  "$null = $agent.Handle; "
                  f"if ($agent.MainModule.FileName -ne $env:T3TH3R_PROGRAM) {{ exit 3 }}; {command}")
        shell = Path(os.environ["SYSTEMROOT"], "System32/WindowsPowerShell/v1.0/powershell.exe")
        result = subprocess.run([shell, "-NoProfile", "-NonInteractive", "-Command", script],
                                env=os.environ | {"T3TH3R_PROGRAM": str(self.program)}, stdin=subprocess.DEVNULL,
                                capture_output=True, text=True, errors="replace", timeout=COMMAND_SECONDS)
        return [int(number) for number in result.stdout.split()] if result.returncode == 0 else None

    def usage(self, pid):
        # The processor time of Windows is no use here. It looks only 64 times a second at who is working, and can miss
        # an agent every time that works for 2 ms each second. Cycles count everything.
        kernel = ctypes.WinDLL("kernel32")
        kernel.OpenProcess.restype = kernel.GetCurrentThread.restype = ctypes.c_void_p
        # The same for both ends of a measurement, or a small difference would count for the whole life of the agent.
        self.cycles_per_second = self.cycles_per_second or self.measure_cycles(kernel)
        # The open handle keeps the PID from getting a new owner.
        if not (agent := kernel.OpenProcess(self.QUERY, False, pid)):
            return None
        try:
            numbers = self.ask(pid, "$agent.WorkingSet64")
            clock, cycles = time.perf_counter(), self.cycles(kernel.QueryProcessCycleTime, agent)
        finally:
            kernel.CloseHandle(ctypes.c_void_p(agent))
        if numbers is None or cycles is None:
            return None
        return Usage(clock, cycles / self.cycles_per_second, *numbers)

    def size(self, pid):
        numbers = self.ask(pid, "$agent.PrivateMemorySize64; $agent.HandleCount")
        return None if numbers is None else Size(*numbers)

    def kill(self, pid):
        return self.ask(pid, "$agent.Kill()") is not None


@contextmanager
def load(wanted):
    """One busy process for each logical core."""
    busy = []
    try:
        for _ in range(os.cpu_count() if wanted else 0):
            busy.append(subprocess.Popen([sys.executable, "-I", "-c", BUSY], stdin=subprocess.PIPE,
                                         stderr=subprocess.DEVNULL))
        yield busy
    finally:
        for process in busy:
            process.kill()
        for process in busy:
            process.communicate()


def stop_if_paused(machine):
    if machine.pause.exists():
        raise Undecided("The agent is paused. Run this again later.")


def wait_for(machine, seconds, find):
    """What `find` gives, or None after this time."""
    end = machine.now() + seconds
    while True:
        stop_if_paused(machine)
        if found := find():
            return found
        if machine.now() >= end:
            return None
        machine.wait(LOOK_EVERY_SECONDS)


def usage_during(machine, run):
    if usage := machine.usage(run.pid):
        return usage
    raise Failed("The agent ended during the measurement. See its log.")


def timing_line(machine, run, number, seconds):
    """The `timing` line with this number in the run."""
    def find():
        now = machine.last_run()
        if now.id != run.id:
            raise Failed("The agent ended during the measurement and was started again. See its log.")
        lines = [line for line in now.lines if line.startswith("timing ")]
        return lines[number] if len(lines) > number else None

    if line := wait_for(machine, seconds + LATE_SECONDS, find):
        return line
    usage_during(machine, run)
    raise Undecided("The agent runs, but its log got no timing line.")


def measure(machine, full):
    """Kills the agent and measures the next one."""
    old = machine.last_run()
    stop_if_paused(machine)
    if not machine.kill(old.pid):
        raise Undecided(NOT_RUNNING)
    killed = machine.now()
    print(f"Stopped the agent. The system must start it again within {RETURN_SECONDS} seconds.", flush=True)

    def find():
        run = machine.last_run()
        return run if run.id != old.id else None

    run = wait_for(machine, RETURN_SECONDS, find)
    if not run:
        raise Failed(f"The agent did not come back within {RETURN_SECONDS} seconds.")
    before = machine.usage(run.pid)
    if not before:
        raise Undecided(NOT_RUNNING)
    print(f"It was back after {machine.now() - killed:.0f} seconds. Measuring for one minute.", flush=True)
    line = timing_line(machine, run, 0, FIRST_SECONDS)
    if full:
        # The first minute also has the cost of the start, so only the time after it counts.
        before = usage_during(machine, run)
        print("Measuring for ten more minutes. Only these count.", flush=True)
        line = timing_line(machine, run, 1, NEXT_SECONDS)
    after = usage_during(machine, run)
    print(line)
    return score(line, before, after)


def score(line, before, after):
    """Compares a `timing` line and the usage at both ends with the limits."""
    fields = dict(field.split("=", 1) for field in line.split()[1:])

    def number(name):
        if name not in fields:
            raise Undecided(f"The timing line has no {name}.")
        return int(fields[name].partition(":")[0])

    if number("paused_ms"):
        raise Undecided("The agent was paused during the measurement. Run this again.")
    if number("slept_ms") > MAX_SLEEP_MS:
        raise Undecided("The computer slept during the measurement. Run this again.")
    samples, awake_ms, median = number("samples"), number("awake_ms"), number("median_ms")
    cpu = 100 * (after.cpu_s - before.cpu_s) / (after.clock_s - before.clock_s)
    memory = max(before.memory, after.memory)
    low, high = MEDIAN_MS
    results = [
        (low <= median <= high, f"median time between two samples: {median} ms ({low} to {high})"),
        (samples * 1000 * 100 >= awake_ms * MIN_SAMPLES_PERCENT,
         f"samples: {samples} in {awake_ms / 1000:.1f} seconds (at least {MIN_SAMPLES_PERCENT}%)"),
    ]
    for name in ("cpu_usage", "memory_used"):
        missing = number(name)
        results.append((missing * 100 <= samples * MAX_MISSING_PERCENT,
                        f"{name} missing: {missing} of {samples} samples (at most {MAX_MISSING_PERCENT}%)"))
    return results + [
        (cpu < MAX_CPU_PERCENT, f"CPU of the agent: {cpu:.2f}% of one core (under {MAX_CPU_PERCENT}%)"),
        (memory < MAX_MEMORY_BYTES, f"memory of the agent: {memory:,} bytes (under {MAX_MEMORY_BYTES:,})"),
    ]


def growth(machine, file):
    """Kills nothing. The first call saves what the agent uses, and a later one compares."""
    stop_if_paused(machine)
    run = machine.last_run()
    first = None
    if file.exists():
        try:
            saved = json.loads(file.read_text(encoding="utf-8"))
            first = Size(saved["memory"], saved["handles"])
            same = (saved["run_id"], saved["pid"]) == (run.id, run.pid)
        except (KeyError, TypeError, ValueError):
            raise Undecided("This file is not from a first call.") from None
        if not same:
            raise Failed("The agent was started again since the first call. See its log.")
    size = machine.size(run.pid)
    if not size:
        raise Undecided(NOT_RUNNING)
    now = datetime.now(timezone.utc)
    if first is None and now - run.since < MIN_AGE:
        raise Undecided("The agent must have run for an hour before the first call.")
    # An agent that hangs is still the same process and uses no more than before.
    if not run.timed or now - run.timed > MAX_SILENCE:
        raise Undecided("The agent wrote no timing line in the last 11 minutes. If it was paused or the computer "
                        "slept, try again in 11 minutes. Otherwise it no longer takes samples.")
    if first is None:
        with open(file, "x", encoding="utf-8") as output:
            json.dump({"run_id": run.id, "pid": run.pid} | asdict(size), output)
        print("Saved. Call this again later with the same file.")
        return []
    more = size.memory - first.memory
    results = [(more <= MAX_GROWTH_BYTES,
                f"memory since the first call: {more:+,} bytes (at most {MAX_GROWTH_BYTES:+,})")]
    if size.handles is not None:
        more = size.handles - first.handles
        results.append((more <= MAX_GROWTH_HANDLES,
                        f"handles since the first call: {more:+} (at most {MAX_GROWTH_HANDLES:+})"))
    return results


def this_machine():
    if sys.platform == "darwin":
        return Mac(Path.home())
    if sys.platform == "win32":
        return Windows(Path(os.environ["LOCALAPPDATA"]))
    raise Undecided("This works only on macOS and Windows.")


def main(arguments=None, machine=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--full", action="store_true", help="measure ten more minutes, and score only those")
    parser.add_argument("--load", action="store_true", help="keep every core busy while it measures")
    parser.add_argument("--running", metavar="FILE", type=Path,
                        help="kill nothing: the first call saves what the agent uses, a later one compares")
    options = parser.parse_args(arguments)
    if options.running and (options.full or options.load):
        parser.error("--running goes with no other option")
    try:
        machine = machine or this_machine()
        if options.running:
            results = growth(machine, options.running)
        else:
            with load(options.load):
                results = measure(machine, options.full)
    except Failed as problem:
        print(f"FAIL: {problem}")
        return 1
    except Undecided as problem:
        print(f"Could not measure: {problem}", file=sys.stderr)
        return 2
    except (OSError, ValueError, subprocess.TimeoutExpired) as error:
        print(f"Could not measure: {type(error).__name__}.", file=sys.stderr)
        return 2
    for passed, text in results:
        print("ok   " if passed else "FAIL ", text)
    passed = all(passed for passed, _ in results)
    if results:
        print("PASS" if passed else "FAIL")
    return 0 if passed else 1


if __name__ == "__main__":
    sys.exit(main())

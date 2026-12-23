from collections import defaultdict
from contextlib import closing, redirect_stderr, redirect_stdout
from dataclasses import dataclass, field
from datetime import datetime, timezone
import io
import json
from pathlib import Path
import re
import sqlite3
import tempfile
import threading
import unittest

import check_m2_gate as check


HUB = Path(__file__).resolve().parents[1] / "crates/hub/src"
# When every run here begins, in milliseconds. It is the border of a slot of 10 seconds.
BEGAN = 1_700_049_600_000
MINUTE, HOUR = 60, 3_600
# Most tests need only a short run.
SHORT = ("--hours", "2", "--stretch-hours", "0.5")


def schema():
    """The files with the steps of the hub's tables, in the order in which the hub runs them."""
    names = re.findall(r'include_str!\("(schema-\d+\.sql)"\)', (HUB / "database.rs").read_text(encoding="utf-8"))
    return [(HUB / name).read_text(encoding="utf-8") for name in names]


def at(seconds):
    return BEGAN + round(seconds * 1000)


def utc(seconds):
    return datetime.fromtimestamp(at(seconds) / 1000, timezone.utc).isoformat()


@dataclass
class Bucket:
    run_id: str
    first_seq: int
    # The true times of the first and the last sample.
    first: int
    last: int
    boot: tuple[int, int]
    awake: tuple[int, int]
    n: int = 1
    max_step: int = 0
    max_wake_step: int = 0
    paused: int = 0
    # The number of values for each metric, source and status.
    values: dict = field(default_factory=lambda: defaultdict(int))
    # How late its request was.
    delay: int = 0


class Machine:
    """An invented machine with an agent. It makes its rows by the rules of the real agent. All methods take seconds."""

    def __init__(self, fleet, name, begins, wall_error, up):
        self.fleet, self.name = fleet, name
        self.time = at(begins)
        self.booted, self.slept = self.time - round(up * 1000), 0
        # What its own clock is wrong by. Only the borders of its buckets depend on that.
        self.wall_error = round(wall_error * 1000)
        self.sources = {"cpu_usage": ("invented_cpu", "measured"), "memory_used": ("invented_memory", "estimated")}
        self.rows = []
        self.runs = 0
        self.start_agent()

    def start_agent(self):
        self.runs += 1
        # Like the random IDs of the real agent, these are not in the order of time.
        self.run_id = f"{self.name} {9 - self.runs}"
        self.seq = 0
        self.open = self.last = None
        self.sample(0)

    def clocks(self):
        boot = self.time - self.booted
        return boot, boot - self.slept

    def sample(self, awake, slept=0, paused=0):
        """One sample, after this time awake and this sleep."""
        self.time += round((awake + slept) * 1000)
        self.slept += round(slept * 1000)
        self.seq += 1
        slot = (self.time + self.wall_error) // 10_000
        boot, awake_ms = self.clocks()
        if not self.open or self.open[0] != slot:
            row = Bucket(self.run_id, self.seq, self.time, self.time, (boot, boot), (awake_ms, awake_ms), n=0)
            self.rows.append(row)
            self.open = slot, row
        row = self.open[1]
        row.n += 1
        row.last, row.boot, row.awake = self.time, (row.boot[0], boot), (row.awake[0], awake_ms)
        if self.last:
            step = awake_ms - self.last[1] - round(paused * 1000)
            if boot - self.last[0] - (awake_ms - self.last[1]) > 1000:
                row.max_wake_step = max(row.max_wake_step, step)
            else:
                row.max_step = max(row.max_step, step)
            row.paused += round(paused * 1000)
        self.last = boot, awake_ms
        for metric, (source, status) in self.sources.items():
            row.values[metric, source, status] += 1

    def run(self, seconds):
        """A sample each second."""
        while seconds > 0:
            if seconds < 10 or (self.time + self.wall_error + 1000) % 10_000 >= 1000:
                self.sample(1)
                seconds -= 1
                continue
            # A whole bucket at once is faster.
            self.sample(1)
            row = self.open[1]
            self.time += 9_000
            self.seq += 9
            self.last = boot, awake = self.clocks()
            row.n, row.last, row.boot, row.awake = 10, self.time, (row.boot[0], boot), (row.awake[0], awake)
            row.max_step = max(row.max_step, 1000)
            for key in row.values:
                row.values[key] = 10
            seconds -= 10

    def until(self, seconds):
        self.run((at(seconds) - self.time) // 1000)
        return self

    def pause(self, seconds, slept=0, log=(-0.4, -0.7), late=0):
        """The agent sees the file with its next sample. `log` is how far the two lines in the log are from the real
        beginning and end. None leaves one out. `late` is how long the first sample takes after the end."""
        self.open = None
        begin = (self.time - BEGAN) / 1000 + 1
        for command, time, distance in zip(("pause", "resume"), (begin, begin + seconds + slept), log):
            if distance is not None:
                self.fleet.command(self.name, command, time + distance)
        self.sample(1 + seconds + late, slept, seconds)

    def begin_pause(self):
        """A pause that does not end yet."""
        self.open = None
        self.fleet.command(self.name, "pause", (self.time - BEGAN) / 1000 + 0.6)

    def start_again(self, after, reboot=False):
        self.time += round(after * 1000)
        if reboot:
            self.booted, self.slept = self.time - 40_000, 0
        self.start_agent()

    def lose(self, metric, count):
        """Takes values away, from the third row on."""
        for row in self.rows[2:]:
            for key in row.values:
                if key[0] == metric:
                    taken = min(count, row.values[key])
                    row.values[key] -= taken
                    count -= taken
        assert not count


class Fleet:
    def __init__(self, folder):
        self.folder = Path(folder)
        self.database = self.folder / "hub & 100%.db"
        self.machines, self.log = [], []
        # When the run begins.
        self.began = 0

    def machine(self, name="A PC", begins=-100, wall_error=0, up=5_000):
        self.machines.append(Machine(self, name, begins, wall_error, up))
        return self.machines[-1]

    def command(self, name, command, seconds):
        self.log.append({"at": utc(seconds), "machine": name, "command": command})

    def store(self, version=len(schema())):
        """Writes a new database with everything that the machines have made, like the hub of this version does it."""
        self.database.unlink(missing_ok=True)
        with closing(sqlite3.connect(self.database)) as db:
            db.execute("PRAGMA synchronous = OFF")
            for step in schema()[:version]:
                db.executescript(step)
            db.execute(f"PRAGMA user_version = {version}")
            series, values = {}, defaultdict(int)
            for node, machine in enumerate(self.machines, 1):
                db.execute("INSERT INTO nodes(id, node_id, name) VALUES (?, ?, ?)", (node, f"id {node}", machine.name))
                rows = []
                for row in machine.rows:
                    first_ms = row.first + row.delay
                    slot = (first_ms + (row.last - row.first) // 2) // 10_000 * 10
                    rows.append((node, row.run_id, row.first_seq, row.first_seq + row.n - 1, row.n, slot, first_ms,
                                 *row.boot, *row.awake, row.max_step, row.max_wake_step, row.paused))
                    for key, n in row.values.items():
                        if n:
                            values[slot, series.setdefault((node, *key), len(series) + 1)] += n
                db.executemany(f"INSERT INTO buckets VALUES ({', '.join('?' * 14)})", rows)
            db.executemany("INSERT INTO series(id, node, metric, gpu, source, unit, status) "
                           "VALUES (?, ?, ?, '', ?, 'x', ?)",
                           [(number, *key) for key, number in series.items()])
            db.executemany("INSERT INTO p10(t, series, n, sum, lo, hi) VALUES (?, ?, ?, 1.0, 1.0, 1.0)",
                           [(slot, number, n) for (slot, number), n in values.items()])
            db.commit()


class GateCase(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix="t3th3r & gate ")
        self.addCleanup(folder.cleanup)
        self.fleet = Fleet(folder.name)

    def files(self):
        run, log = self.fleet.folder / "run.json", self.fleet.folder / "pauses.jsonl"
        names = [machine.name for machine in self.fleet.machines]
        run.write_text(json.dumps({"began": utc(self.fleet.began), "machines": names}), encoding="utf-8")
        log.write_text("".join(json.dumps(line) + "\n" for line in self.fleet.log), encoding="utf-8")
        return run, log

    def script(self, *arguments, now):
        out = io.StringIO()
        with redirect_stdout(out), redirect_stderr(out):
            code = check.main([str(argument) for argument in arguments], now)
        return code, out.getvalue()

    def judged(self, *options, now=None):
        """Without a time, the script runs 5 seconds after the last sample."""
        self.fleet.store()
        run, log = self.files()
        now = max(machine.time for machine in self.fleet.machines) + 5_000 if now is None else at(now)
        code, output = self.script(self.fleet.database, run, "--pauses", log, *options, now=now)
        word = {0: "PASS: ", 1: "FAIL: ", 2: "NO RESULT"}[code]
        self.assertTrue(output.splitlines()[-1].startswith(word), output)
        return code, output

    def assert_run(self, code, *texts, options=SHORT, now=None):
        found, output = self.judged(*options, now=now)
        self.assertEqual(found, code, output)
        for text in texts:
            self.assertIn(text, output)
        if code != 1:
            self.assertNotIn("GAP", output)
            self.assertNotIn("FAIL", output)
        return output

    def examined(self, now):
        self.fleet.store()
        return check.examine(self.fleet.database, *self.files(), check.Limits(2, 0.5), at(now))

    def moment(self, seconds):
        return check.moment(at(seconds), True)


class RunTests(GateCase):
    def test_three_machines_without_a_gap_pass_after_24_hours(self):
        for number, name in enumerate(("A Mac", "A laptop", "A PC")):
            self.fleet.machine(name, begins=-100 - number, wall_error=number / 3, up=5_000 * number).until(24 * HOUR)
        output = self.assert_run(0, "Counted: 24 h 00 min of 24 h 00 min. Left: 0 min 00 s.", "A laptop: ok",
                                 "PASS: nothing is missing on 3 machine(s).", options=())
        self.assertNotIn("Earliest", output)
        self.assertIn("24 h 00 min of 8 h 00 min. Done.", output)
        self.assertEqual(check.Limits(), check.Limits(24, 8))

    def test_a_second_before_the_end_there_is_no_result(self):
        machine = self.fleet.machine()
        machine.until(24 * HOUR - 1)
        self.assert_run(2, "Counted: 23 h 59 min of 24 h 00 min. Left: 1 min 00 s.",
                        f"Earliest end of the run: {self.moment(24 * HOUR)[:-3]}",
                        "NO RESULT YET: the run still goes on.",
                        options=(), now=24 * HOUR - 0.5)
        machine.run(1)
        self.assert_run(0, options=())

    def test_a_sample_every_3_seconds_fails(self):
        self.fleet.machine("A Mac").until(24 * HOUR)
        slow = self.fleet.machine("A PC")
        while slow.time <= at(24 * HOUR):
            slow.sample(3)
        output = self.assert_run(1, "A Mac: ok", "A PC: FAIL", "FAIL: samples for 33.3", "See A PC.", options=())
        self.assertNotIn("GAP", output)

    def test_what_happens_after_the_end_does_not_count(self):
        machine = self.fleet.machine()
        machine.until(2 * HOUR + 30)
        machine.start_again(500)
        machine.run(100)
        self.assert_run(0)

    def test_rows_of_an_older_run_do_not_count(self):
        machine = self.fleet.machine(begins=-3 * HOUR)
        machine.sample(300)
        machine.until(-60)
        machine.start_again(40, reboot=True)
        machine.until(2 * HOUR)
        self.assert_run(0)

        # A restart after the beginning does.
        self.fleet.machines.clear()
        machine = self.fleet.machine()
        machine.until(1)
        machine.start_again(3)
        machine.until(2 * HOUR + 10)
        self.assert_run(1, "the agent was started again")

        # So does one in the row that the beginning cuts in two.
        self.fleet.machines.clear()
        self.fleet.began = 5
        machine = self.fleet.machine()
        machine.until(7)
        machine.start_again(2)
        machine.until(2 * HOUR + 20)
        self.assert_run(1, "the agent was started again")

    def test_two_agents_at_the_same_time_fail(self):
        # Both began before the run, and each one alone would pass.
        for order in (1, -1):
            machine = self.fleet.machine(begins=-300, up=5_000)
            machine.until(2 * HOUR + 10)
            other = Machine(self.fleet, "A PC", begins=-200, wall_error=0, up=5_100)
            other.start_again(1)
            other.until(2 * HOUR + 10)
            machine.rows += [row for row in other.rows if row.run_id == other.run_id]
            for row in machine.rows:
                row.run_id = row.run_id[::order]
            self.assert_run(1, "A PC: FAIL", "the agent was started again")
            self.fleet.machines.clear()

    def test_a_machine_that_came_later_gives_no_result(self):
        self.fleet.machine("A Mac").until(2 * HOUR)
        for begins, code in ((5, 0), (5.001, 2)):
            late = self.fleet.machine("A PC", begins=begins)
            late.until(2 * HOUR + 10)
            texts = () if not code else ("A Mac: ok", "A PC: no result", "It was not there when the run began",
                                         "this run can no longer pass. See A PC. Begin a new run.")
            self.assert_run(code, *texts)
            self.fleet.machines.pop()
        # It came only after the end.
        self.fleet.machine("A PC", begins=2 * HOUR + 60).run(20)
        self.assert_run(2, "It was not there when the run began")
        self.fleet.machines.pop()
        # Its older run ended long before.
        late = self.fleet.machine("A PC", begins=-500)
        late.run(100)
        late.start_again(600)
        late.until(2 * HOUR + 10)
        self.assert_run(2, "It was not there when the run began")

    def test_a_machine_that_is_silent_gives_no_result_yet(self):
        self.fleet.machine("A Mac").until(2 * HOUR + 100)
        machine = self.fleet.machine("A PC")
        machine.until(HOUR)
        silent = f"It has sent nothing since {self.moment(HOUR)}."
        self.assertNotIn(silent, self.assert_run(2, "Counted: 1 h 00 min", "run still goes on", now=HOUR + 60))
        self.assert_run(2, silent, "Counted: 1 h 00 min", "run still goes on", now=HOUR + 61)
        self.assert_run(2, silent, "not all machines have sent everything", now=2 * HOUR + 100)

        # The hub was away for this hour, and everything comes later, in requests of different speed.
        first = len(machine.rows)
        machine.until(2 * HOUR + 100)
        for number, row in enumerate(machine.rows[first:]):
            row.delay = (3_000, 200, 9_000, 0)[number // 100]
        self.assert_run(0)

    def test_a_machine_without_any_row_gives_no_result_yet(self):
        self.fleet.machine("A Mac").until(HOUR)
        self.fleet.machine("A PC").rows.clear()
        self.assert_run(2, "It has sent nothing since the run began.", "Counted: 0 min 00 s")

    def test_two_machines_with_the_same_start_stay_apart(self):
        first, second = (self.fleet.machine(name) for name in ("A Mac", "A PC"))
        for row in second.rows:
            row.run_id = first.run_id
        second.run_id = first.run_id
        first.until(2 * HOUR)
        second.until(HOUR)
        second.sample(6)
        second.until(2 * HOUR)
        self.assert_run(1, "A Mac: ok", "A PC: FAIL", "6 s awake without a sample")

    def test_a_wrong_clock_on_a_machine_changes_nothing(self):
        self.fleet.machine("A Mac").until(2 * HOUR)
        # Its buckets begin in the middle of the slots of the hub, so some slots get two rows and some none.
        machine = self.fleet.machine("A PC", begins=-100.51, wall_error=-5)
        machine.until(HOUR)
        # Someone corrects the clock, first by days and then by a little.
        machine.wall_error = -3 * 86_400_000 - 5_000
        machine.until(HOUR + 1000)
        machine.wall_error += 3_700
        machine.until(2 * HOUR + 10)
        for number, row in enumerate(machine.rows):
            row.delay = 40 * (number % 3)
        self.fleet.store()
        with closing(sqlite3.connect(self.fleet.database)) as db:
            doubled = db.execute("SELECT count(*) - count(DISTINCT t) FROM buckets WHERE node = 2").fetchone()[0]
        self.assertGreater(doubled, 100)
        self.assert_run(0, "CPU usage in 100.00% of its samples")

    def test_a_clock_of_the_hub_that_jumps_gives_no_result(self):
        for jump in (HOUR, -HOUR, 61, -61):
            machine = self.fleet.machine()
            machine.until(HOUR)
            first = len(machine.rows)
            machine.until(4 * HOUR)
            for row in machine.rows[first:]:
                row.delay = jump * 1000
            self.assert_run(2, "clock of the hub or of this machine jumped", "can no longer pass", now=6 * HOUR)
            self.fleet.machines.clear()


class RuleTests(GateCase):
    def finish(self, machine, seconds=2 * HOUR + 10):
        machine.until(seconds)

    def test_a_restart_fails(self):
        for reboot, text in ((False, "the agent was started again"), (True, "the computer was started again")):
            machine = self.fleet.machine()
            machine.until(HOUR)
            machine.start_again(3, reboot)
            self.finish(machine)
            self.assert_run(1, f"{self.moment(HOUR)}  GAP: {text}, and the next sample is from {self.moment(HOUR + 3)}")
            self.fleet.machines.clear()

    def test_a_restart_during_a_pause_fails(self):
        machine = self.fleet.machine()
        machine.until(HOUR)
        machine.begin_pause()
        self.fleet.command("A PC", "resume", HOUR + 600)
        machine.start_again(600.5)
        self.finish(machine, 2 * HOUR + 800)
        self.assert_run(1, "the agent was started again", "note: the log has a pause here, but")

    def test_one_missing_sample_fails(self):
        machine = self.fleet.machine()
        # The last sample of a row.
        machine.until(HOUR - 1)
        machine.seq += 1
        self.finish(machine)
        self.assert_run(1, f"{self.moment(HOUR - 1)}  GAP: 1 samples never reached the hub")

        # So does a row that is missing.
        self.fleet.machines.clear()
        machine = self.fleet.machine()
        self.finish(machine)
        del machine.rows[200]
        self.assert_run(1, "GAP: 10 samples never reached the hub")

    def test_the_longest_step(self):
        for awake, slept, code in ((5, 0, 0), (5.001, 0, 1), (5.001, 1, 1), (5.001, 1.001, 0),
                                   (30, 60, 0), (30.001, 60, 1)):
            with self.subTest(awake=awake, slept=slept):
                machine = self.fleet.machine()
                machine.until(HOUR)
                machine.sample(awake, slept)
                self.finish(machine)
                where = " around a sleep" if slept > 1 else ""
                texts = [f"GAP: {awake:g} s awake without a sample{where} (at most {30 if where else 5} s)"] * code
                self.assert_run(code, *texts)
                self.fleet.machines.clear()

    def test_a_stall_inside_one_row_fails(self):
        machine = self.fleet.machine()
        machine.until(HOUR)
        machine.sample(8.5)
        self.finish(machine)
        self.assertEqual([row.n for row in machine.rows if row.max_step == 8_500], [3])
        self.assert_run(1, f"{self.moment(HOUR)}  GAP: 8.5 s awake without a sample (at most 5 s)")

    def test_a_long_sleep_with_7_seconds_awake_is_no_gap(self):
        machine = self.fleet.machine()
        machine.until(HOUR)
        machine.sample(7, slept=600)
        self.finish(machine)
        self.assert_run(0, f"{self.moment(HOUR)}  asleep for 10 min", "sleeps: 1, 10 min in all")

        # A short sleep can be inside a row.
        machine.sample(1, slept=3)
        self.finish(machine, 2 * HOUR + 30)
        self.assertGreater(machine.rows[-3].n, 1)
        self.assert_run(0, "sleeps: 1, 10 min in all")
        self.fleet.machines.clear()
        machine = self.fleet.machine()
        self.finish(machine, HOUR + 2)
        machine.sample(1, slept=3)
        self.finish(machine)
        self.assert_run(0, "sleeps: 1, 3 s in all")

    def test_samples_for_99_percent_of_the_seconds(self):
        # With the pause of 9 seconds the machine is awake for exactly 7,200 seconds.
        for lost, code, text in ((72, 0, "samples for 99.00% of"), (73, 1, "FAIL: samples for 98.98% of")):
            machine = self.fleet.machine()
            machine.until(HOUR)
            for _ in range(lost):
                machine.sample(2)
            machine.pause(9)
            self.finish(machine, 2 * HOUR + 20)
            self.assert_run(code, text)
            self.fleet.machines.clear()
            self.fleet.log.clear()

    def test_readings_in_99_percent_of_the_samples(self):
        # 720 rows with 7,200 samples touch a run of 7,190 seconds.
        options = ("--hours", repr(7_190 / 3_600), "--stretch-hours", "0.5")
        for metric, name in check.METRICS.items():
            for lost, code, text in ((72, 0, f"{name} in 99.00% of"), (73, 1, f"FAIL: {name} in 98.98% of")):
                machine = self.fleet.machine(begins=0)
                self.finish(machine)
                machine.lose(metric, lost)
                self.assert_run(code, text, options=options)
                self.fleet.machines.clear()

    def test_a_metric_that_is_never_there_fails(self):
        machine = self.fleet.machine()
        del machine.sources["cpu_usage"]
        self.finish(machine)
        self.assert_run(1, "the CPU usage in 0.0", "the used memory in 100.00% of its samples")

    def test_another_source_or_status_in_the_middle_still_counts_once(self):
        machine = self.fleet.machine()
        machine.until(HOUR + 4)
        machine.sources["cpu_usage"] = ("another_source", "measured")
        machine.until(HOUR + 7)
        machine.sources["cpu_usage"] = ("another_source", "estimated")
        self.finish(machine)
        self.assert_run(0, "the CPU usage in 100.00% of its samples")

    def test_values_from_before_the_run_do_not_fill_gaps(self):
        # The run begins in the middle of a slot, and an older run of the agent has values in the same slot.
        machine = self.fleet.machine()
        machine.until(2)
        machine.start_again(1)
        self.finish(machine)
        new = next(row for row in machine.rows if row.run_id == machine.run_id)
        new.values.clear()
        self.fleet.store()
        self.fleet.began = 2.5
        run, _ = self.files()
        result = check.examine(self.fleet.database, run, limits=check.Limits(2, 0.5), now=at(3 * HOUR))
        self.assertEqual(result.code, 0)
        with closing(sqlite3.connect(self.fleet.database)) as db:
            rows = [row for row in result.machines[0].rows if row.end >= at(2.5)]
            self.assertEqual((rows[0].start, rows[0].slot), (at(3), at(0) // 1000))
            found = check.readings(db, result.machines[0], rows, "cpu_usage", result.now)
        samples = sum(row.samples for row in rows[1:])
        self.assertEqual(found, (samples, samples))

    def test_sleep_of_20_minutes(self):
        for slept, code in ((19 * MINUTE, 0), (20 * MINUTE, 0), (20 * MINUTE + 0.001, 2), (21 * MINUTE, 2)):
            with self.subTest(slept=slept):
                machine = self.fleet.machine()
                machine.until(1000)
                machine.sample(1, slept - 600)
                machine.until(HOUR)
                machine.sample(1, 600)
                self.finish(machine)
                texts = ["in the counted hours (at most 20 min)", "can no longer pass"] if code else []
                self.assert_run(code, "sleeps: 2, ", *texts)
                self.fleet.machines.clear()

    def test_only_sleep_in_the_counted_hours_counts(self):
        # It sleeps before the run and into it, and again at the end and after it.
        machine = self.fleet.machine(begins=-2 * HOUR)
        machine.until(-HOUR)
        machine.sample(1, HOUR + 599)
        machine.until(2 * HOUR - 600)
        machine.sample(1, HOUR)
        machine.run(20)
        self.assert_run(0)

        # Another machine sleeps for half an hour while this one is in a pause.
        self.fleet.machines.clear()
        machine = self.fleet.machine("A PC")
        machine.until(HOUR)
        machine.pause(HOUR)
        other = self.fleet.machine("A Mac")
        other.until(HOUR + 10 * MINUTE)
        other.sample(1, 30 * MINUTE)
        for one in (machine, other):
            self.finish(one, 3 * HOUR + 10)
        self.assert_run(0, "asleep for 30 min")


class PauseTests(GateCase):
    def test_the_first_moment_with_all_the_hours(self):
        def end(*pauses):
            pauses = check.union([(begin * HOUR * 1000, end * HOUR * 1000) for begin, end in pauses])
            return check.end_of_run(0, pauses, check.Limits(24, 8)) / HOUR / 1000

        self.assertEqual(end(), 24)
        self.assertEqual(end((5, 6)), 25)
        # A pause that begins at the end comes too late to change it.
        self.assertEqual(end((24, 30)), 24)
        self.assertEqual(end((1, 2), (9, 10), (17, 18), (25, 26)), 34)
        self.assertEqual(end((1, 2), (10, 11), (18, 19), (27, 28)), 27)
        # The second one is inside the first one, and the third one touches it.
        self.assertEqual(end((5, 9), (6, 7), (9, 10)), 29)

    def test_a_pause_at_the_beginning_of_the_run(self):
        # The hours begin with the run, or at the end of a pause that goes on into it.
        for seconds, first in ((50, 0.5), (59, 0.5), (60, 1), (100, 41)):
            with self.subTest(seconds=seconds):
                self.fleet.began = 0.5
                machine = self.fleet.machine()
                machine.until(-60)
                machine.pause(seconds)
                machine.until(2 * HOUR + 100)
                self.assertEqual(self.examined(3 * HOUR).end, at(first + 2 * HOUR))
                self.assert_run(0)
                self.fleet.machines.clear()
                self.fleet.log.clear()

    def test_a_gap_just_before_the_run_does_not_count(self):
        # The row after the gap begins at 1 second.
        for began, code in ((0.5, 1), (5, 0)):
            self.fleet.began = began
            machine = self.fleet.machine()
            machine.until(-90)
            machine.pause(90, log=(None, None))
            machine.until(2 * HOUR + 20)
            self.assert_run(code)
            self.fleet.machines.clear()

    def test_a_pause_makes_the_run_longer(self):
        machine = self.fleet.machine("A PC")
        machine.until(HOUR + 4)
        machine.pause(1000)
        machine.until(2 * HOUR + 999)
        self.fleet.machine("A Mac").until(2 * HOUR + 1100)
        self.assert_run(2, "Counted: 1 h 59 min of 2 h 00 min", "run still goes on", now=2 * HOUR + 999.5)
        machine.run(1)
        self.assert_run(0, f"{self.moment(HOUR + 5)}  paused for 16 min 40 s", "pauses: 1, 16 min 40 s in all")

    def test_a_pause_with_a_sleep_in_it(self):
        machine = self.fleet.machine()
        machine.until(HOUR)
        machine.pause(100, slept=2 * HOUR)
        machine.until(4 * HOUR + 110)
        self.assert_run(0, "paused for 2 h 1 min", "sleeps: 0")

    def test_the_log_must_fit_within_5_seconds(self):
        cases = [((begin, end), 0) for begin, end in ((-5, -5), (5, 5))]
        cases += [((begin, end), 1) for begin, end in (
            (None, None), (-5.001, 0), (5.001, 0), (0, -5.001), (0, 5.001), (0, None), (None, 0))]
        for log, code in cases:
            with self.subTest(log=log):
                machine = self.fleet.machine()
                machine.until(HOUR)
                machine.pause(120, log=log)
                machine.until(2 * HOUR + 200)
                texts = [f"{self.moment(HOUR)}  GAP: paused for 2 min, but the log does not confirm it",
                         "FAIL: samples for 98.3"]
                self.assert_run(code, *texts * code)
                self.fleet.machines.clear()
                self.fleet.log.clear()

    def test_a_first_sample_that_comes_late_does_not_move_the_pause(self):
        # The awake time in this step can be before or after the pause. Rule 3 still limits it.
        cases = [(3.9, 0, log, 0) for log in ((-0.4, -0.7), (-5, -5), (5, 5))]
        cases += [(28.9, 60, log, 0) for log in ((-0.4, -0.7), (-5, -5), (5, 5))]
        cases += [(3.9, 0, log, 1) for log in ((-5.001, 0), (0, -5.001), (8.901, 0), (0, 8.901))]
        for late, slept, log, code in cases:
            with self.subTest(late=late, log=log):
                self.fleet.machines.clear()
                self.fleet.log.clear()
                machine = self.fleet.machine()
                machine.until(HOUR)
                machine.pause(120, slept, log, late)
                machine.until(2 * HOUR + 300)
                self.assert_run(code, *["paused for 2 min, but the log does not confirm it"] * code)
        self.fleet.machines.clear()
        self.fleet.log.clear()
        machine = self.fleet.machine()
        machine.until(HOUR)
        machine.pause(120, late=4.1)
        machine.until(2 * HOUR + 300)
        self.assert_run(1, "GAP: 5.1 s awake without a sample", "  paused for 2 min\n")

    def test_a_pause_that_goes_on_after_its_end_in_the_log(self):
        # The agent did not see the first end. A second pause long after it must not hide that. The lines of one
        # command that has to try more than once are near each other, and only the last one says what came out of it.
        for lines, code in (([(30, "resume"), (60, "pause")], 1),
                            ([(30, "resume"), (55.001, "pause")], 1),
                            ([(30, "resume"), (55, "pause")], 0),
                            ([(30, "resume"), (50, "resume"), (70, "resume"), (90, "pause")], 0),
                            ([(30, "resume"), (50, "resume"), (100, "pause")], 1),
                            ([(580, "resume"), (590, "resume")], 0),
                            ([(560, "resume"), (590, "resume")], 1),
                            # At the same time the order of the lines says what came last.
                            ([(30, "resume"), (30, "pause")], 0),
                            ([(30, "pause"), (30, "resume")], 1),
                            ([(-9, "pause"), (5, "pause"), (10, "pause"), (300, "pause")], 0)):
            with self.subTest(lines=lines):
                self.fleet.machines.clear()
                self.fleet.log.clear()
                machine = self.fleet.machine()
                machine.until(HOUR)
                for seconds, command in lines:
                    self.fleet.command("A PC", command, HOUR + seconds)
                machine.pause(600)
                machine.until(2 * HOUR + 700)
                output = self.assert_run(code, *["paused for 10 min, but the log does not confirm it"] * code)
                if not code:
                    self.assertNotIn("note", output)

    def test_a_pause_of_another_machine_excuses_nothing(self):
        machine = self.fleet.machine("A PC")
        machine.until(HOUR)
        machine.pause(60)
        for line in self.fleet.log:
            line["machine"] = "A Mac"
        machine.until(2 * HOUR + 100)
        self.fleet.machine("A Mac").until(2 * HOUR + 100)
        self.assert_run(1, "A PC: FAIL", "A Mac: ok", "note: the log has a pause here, but the agent did not pause")

    def test_a_pause_without_the_log_is_only_a_gap_if_it_is_long(self):
        machine = self.fleet.machine()
        machine.until(HOUR)
        machine.pause(4, log=(None, None))
        machine.until(2 * HOUR + 10)
        self.assert_run(0, "paused for 4 s, but the log does not confirm it")

        # The other limits of a step are the same too.
        for seconds, slept, code in ((29, 60, 0), (29.001, 60, 1), (4.001, 0, 1)):
            self.fleet.machines.clear()
            machine = self.fleet.machine()
            machine.until(HOUR)
            machine.pause(seconds, slept, log=(None, None))
            machine.until(2 * HOUR + 10)
            self.assert_run(code, f"paused for {seconds} s, but the log does not confirm it")

    def test_a_line_in_the_log_without_a_pause_changes_nothing(self):
        machine = self.fleet.machine()
        self.fleet.command("A PC", "pause", HOUR)
        self.fleet.command("A PC", "resume", HOUR + 1000)
        machine.until(2 * HOUR)
        self.assert_run(0, f"{self.moment(HOUR)}  note: the log has a pause here, but", "pauses: 0")

        # And it excuses no gap at the same time.
        self.fleet.machines.clear()
        machine = self.fleet.machine()
        machine.until(HOUR)
        machine.sample(1000)
        machine.until(3 * HOUR)
        self.assert_run(1, "GAP: 16 min 40 s awake without a sample")

    def test_a_crash_or_a_stall_beside_a_pause_fails(self):
        for before in (True, False):
            for crash in (True, False):
                with self.subTest(before=before, crash=crash):
                    machine = self.fleet.machine()
                    bad = (lambda: machine.start_again(20)) if crash else (lambda: machine.sample(20))
                    machine.until(HOUR)
                    if before:
                        bad()
                    machine.pause(600)
                    if not before:
                        bad()
                    machine.until(2 * HOUR + 700)
                    text = "GAP: the agent was started again" if crash else "GAP: 20 s awake"
                    self.assert_run(1, text, "paused for 10 min")
                    self.fleet.machines.clear()
                    self.fleet.log.clear()

    def test_a_stall_in_the_step_of_a_pause_fails(self):
        machine = self.fleet.machine()
        machine.until(HOUR)
        machine.open = None
        self.fleet.command("A PC", "pause", HOUR + 5.7)
        self.fleet.command("A PC", "resume", HOUR + 606)
        machine.sample(606, paused=600)
        machine.until(2 * HOUR + 700)
        self.assert_run(1, f"{self.moment(HOUR)}  GAP: 6 s awake without a sample", "paused for 10 min")

    def test_short_pauses_and_two_in_a_row(self):
        machine = self.fleet.machine()
        machine.until(HOUR + 5)
        # One over the border of 10 seconds, one inside, and one right after the first sample.
        for seconds in (8, 1.5, 700, 300):
            machine.pause(seconds)
        # Between two pauses there is always a sample. Here the rows of the pauses have only that one.
        self.assertEqual([row.n for row in machine.rows[-4:]], [1, 1, 1, 1])
        machine.until(2 * HOUR + 1100)
        self.assert_run(0, "pauses: 4, 16 min 49.5 s in all")

    def test_pauses_of_two_machines_that_overlap(self):
        first, second = (self.fleet.machine(name) for name in ("A Mac", "A PC"))
        first.until(HOUR)
        first.pause(600)
        second.until(HOUR + 300)
        second.pause(600)
        # From one hour and 1 second to 15 minutes later.
        end = 2 * HOUR + 900
        for seconds, code in ((end - 1, 2), (end, 0)):
            for machine in (first, second):
                machine.until(seconds)
            self.assert_run(code)

    def test_a_late_request_that_swaps_two_rows(self):
        machine = self.fleet.machine()
        machine.until(HOUR)
        machine.pause(600)
        machine.until(2 * HOUR + 700)
        # The rows before and after the pause.
        index = next(index for index, row in enumerate(machine.rows) if row.paused)
        for row in machine.rows[index - 1:index + 1] + machine.rows[50:51]:
            row.delay = 12_000
        self.fleet.store()
        with closing(sqlite3.connect(self.fleet.database)) as db:
            by_time = [seq for seq, in db.execute("SELECT first_seq FROM buckets ORDER BY first_ms")]
        self.assertNotEqual(by_time, sorted(by_time))
        self.assert_run(0, f"{self.moment(HOUR + 1)}  paused for 10 min")

        # Late requests for some minutes on both sides.
        for row in machine.rows[index - 20:index + 20]:
            row.delay = 12_000
        self.assert_run(0, f"{self.moment(HOUR + 1)}  paused for 10 min")

    def test_clocks_that_drift_apart_move_no_pause(self):
        # In a day the boot clock falls behind by 9 seconds.
        machine = self.fleet.machine()
        machine.until(23 * HOUR)
        machine.pause(600)
        machine.until(24 * HOUR + 700)
        for row in machine.rows:
            lag = (row.first - BEGAN) // 9_600
            row.boot = tuple(time - lag for time in row.boot)
            row.awake = tuple(time - lag for time in row.awake)
        self.assert_run(0, options=())

    def test_the_long_stretch(self):
        # The machine is paused each half hour, so only the last stretch can be long enough.
        def paused_often():
            self.fleet.machines.clear()
            self.fleet.log.clear()
            machine = self.fleet.machine()
            for number in range(5):
                machine.until(number * 1800 + 1788)
                machine.pause(10)
            return machine

        machine = paused_often()
        begin = (machine.time - BEGAN) / 1000
        # All two hours are there, but no stretch of half an hour.
        self.assertGreater(begin, 2 * HOUR)
        machine.until(begin + 1799)
        output = self.assert_run(2, "Counted: 2 h 5", "Left: 0 min 00 s", "of 0 h 30 min. Still open.",
                                 "The stretch now has 0 h 29 min.", "run still goes on", now=begin + 1799.5)
        end = check.moment(at(begin + 1800))
        self.assertIn(f"complete at {end}.", output)
        self.assertIn(f"Earliest end of the run: {end}", output)
        machine.run(1)
        self.assert_run(0, "of 0 h 30 min. Done.")

    def test_a_stretch_of_exactly_8_hours(self):
        # Three stretches are a second too short, so 24 hours are not enough.
        machine = self.fleet.machine()
        for hour in (8, 16, 24):
            machine.until(hour * HOUR - 2)
            machine.pause(1)
        machine.until(32 * HOUR - 1)
        output = self.assert_run(2, "Counted: 31 h 59 min of 24 h 00 min. Left: 0 min 00 s.",
                                 "7 h 59 min of 8 h 00 min. Still open.", options=(), now=32 * HOUR - 0.5)
        self.assertIn(f"Earliest end of the run: {self.moment(32 * HOUR)[:-3]}", output)
        machine.run(1)
        self.assert_run(0, "8 h 00 min of 8 h 00 min. Done.", options=())


class StateTests(GateCase):
    def test_a_pause_that_goes_on_moves_the_end(self):
        machine = self.fleet.machine("A PC")
        machine.until(HOUR)
        machine.begin_pause()
        self.fleet.machine("A Mac").until(HOUR + 1000)
        output = self.assert_run(2, "Counted: 1 h 00 min of 2 h 00 min. Left: 1 h 00 min.", "Longest", "Done.",
                                 f"Earliest end of the run: {self.moment(2 * HOUR + 1000)[:-3]}",
                                 "By the log it is in a pause since", "waits for the end of the pause of A PC",
                                 now=HOUR + 1000)
        self.assertNotIn("nothing since", output)

        # The stretch begins again after the pause.
        output = self.assert_run(2, "Longest stretch without a pause: 1 h 00 min of 1 h 30 min. Still open.",
                                 "The stretch now has 0 min 00 s.",
                                 f"complete at {self.moment(1.5 * HOUR + 1000 + HOUR)[:-3]}",
                                 options=("--hours", "2", "--stretch-hours", "1.5", "--state"), now=HOUR + 1000)
        self.assertNotIn("A PC: ", output)

    def test_a_resume_that_did_not_work_ends_nothing(self):
        machine = self.fleet.machine()
        machine.until(HOUR)
        machine.begin_pause()
        for seconds, command in ((4, "pause"), (500, "resume"), (504, "resume"), (508, "pause")):
            self.fleet.command("A PC", command, HOUR + seconds)
        self.assert_run(2, f"Earliest end of the run: {self.moment(2 * HOUR + 1000)[:-3]}",
                        f"By the log it is in a pause since {self.moment(HOUR)[:-3]}.",
                        "waits for the end of the pause", now=HOUR + 1000)
        self.assertEqual(self.examined(HOUR + 1000).end, at(2 * HOUR + 999.4))

    def test_the_first_seconds_after_a_pause_already_know_it(self):
        # The first row after the pause comes only when its 10 seconds are over.
        machine = self.fleet.machine()
        machine.until(HOUR)
        machine.begin_pause()
        self.fleet.command("A PC", "resume", HOUR + 1000)
        end = f"Earliest end of the run: {self.moment(2 * HOUR + 1000)[:-3]}"
        output = self.assert_run(2, end, "Counted: 1 h 00 min", "the run still goes on", now=HOUR + 1008)
        self.assertNotIn("nothing since", output)
        self.assert_run(2, end, "It has sent nothing since", now=HOUR + 1061)

        # A pause from before the run moves nothing.
        self.fleet.began = HOUR + 1005
        self.assertEqual(self.examined(HOUR + 1008).end, at(3 * HOUR + 1005))

    def test_a_pause_in_the_log_that_never_came_does_not_stop_the_hours(self):
        machine = self.fleet.machine()
        machine.until(HOUR)
        machine.begin_pause()
        machine.until(HOUR + 100)
        output = self.assert_run(2, "Counted: 1 h 01 min", "the run still goes on", "note: the log has a pause here")
        self.assertNotIn("in a pause", output)

        # A machine that was silent before the pause stays silent.
        self.fleet.machines.clear()
        self.fleet.machine().until(HOUR - 60)
        self.assertEqual(self.examined(HOUR + 100).end, at(2 * HOUR + 99.4))
        self.assert_run(2, "in a pause since", f"It has sent nothing since {self.moment(HOUR - 60)}.",
                        "Counted: 0 h 59 min", now=HOUR + 100)
        # Up to a minute is normal. The last row can also be on its way.
        self.fleet.machine("A Mac", begins=-50).until(HOUR + 95)
        self.fleet.machines[0].run(1)
        self.assertNotIn("nothing since", self.assert_run(2, "in a pause since", now=HOUR + 100))

    def test_a_broken_rule_shows_at_once_and_a_share_can_get_better(self):
        machine = self.fleet.machine()
        machine.until(100)
        for _ in range(100):
            machine.sample(2)
        output = self.assert_run(2, "So far only samples for", "run still goes on")
        machine.sample(6)
        machine.run(20)
        self.assert_run(1, "GAP: 6 s awake")
        self.assertNotIn("PASS", output)

    def test_other_hours_are_marked_as_a_trial(self):
        self.fleet.machine().until(2 * HOUR)
        self.assert_run(0, "This was only a trial, with other hours than 24 and 8.")

    def test_many_gaps_are_cut(self):
        machine = self.fleet.machine()
        for _ in range(30):
            machine.sample(6)
            machine.run(10)
        machine.until(2 * HOUR)
        output = self.assert_run(1, "and ")
        self.assertEqual(output.count("GAP"), check.MAX_LINES)


class InputTests(GateCase):
    def no_result(self, text, *arguments, now=3 * HOUR):
        code, output = self.script(*arguments, now=at(now))
        self.assertEqual((code, output.count("\n")), (2, 1), output)
        self.assertTrue(output.startswith("NO RESULT: "), output)
        self.assertIn(text, output)
        self.assertNotIn("Traceback", output)

    def write(self, name, text):
        file = self.fleet.folder / name
        file.write_text(text, encoding="utf-8")
        return file

    def test_the_script_knows_the_tables_of_the_hub(self):
        """If this fails, the tables of the hub have changed. Look at every query of the script, then change SCHEMAS and
        the columns here."""
        self.assertEqual(len(schema()), max(check.SCHEMAS))
        self.assertEqual(len(list(HUB.glob("schema-*.sql"))), max(check.SCHEMAS))
        with closing(sqlite3.connect(":memory:")) as db:
            for step in schema():
                db.executescript(step)
            columns = {table: [row[1] for row in db.execute(f"PRAGMA table_info({table})")]
                       for table in ("nodes", "series", "buckets", "p10")}
        self.assertEqual(columns, {
            "nodes": ["id", "node_id", "name", "facts", "may_sleep"],
            "series": ["id", "node", "metric", "gpu", "source", "unit", "status"],
            "buckets": ["node", "run_id", "first_seq", "last_seq", "n", "t", "first_ms", "first_boot_ms",
                        "last_boot_ms", "first_awake_ms", "last_awake_ms", "max_step_ms", "max_wake_step_ms",
                        "paused_ms"],
            "p10": ["t", "series", "n", "sum", "lo", "hi"],
        })

    def test_a_copy_from_an_older_hub_gives_the_same_result(self):
        self.fleet.machine().until(2 * HOUR + 100)
        outputs = []
        for version in check.SCHEMAS:
            self.fleet.store(version)
            run, log = self.files()
            outputs.append(self.script(self.fleet.database, run, "--pauses", log, *SHORT, now=at(2 * HOUR + 100)))
        self.assertEqual(outputs[0][0], 0, outputs[0][1])
        self.assertEqual(outputs, outputs[:1] * len(check.SCHEMAS))

    def test_the_example_of_the_hub_reads_the_same_here(self):
        """The rows of the first test in crates/hub/tests/storage.rs."""
        self.fleet.machine().rows.clear()
        self.fleet.store()
        with closing(sqlite3.connect(self.fleet.database)) as db:
            for numbers in ((1, 3, 3, 1700049600, 1700049607030, 5000000, 5002000, 3000000, 3002000, 1000, 0, 0),
                            (4, 13, 10, 1700049610, 1700049610030, 5003000, 5012000, 3003000, 3012000, 1000, 0, 0),
                            (14, 15, 2, 1700049620, 1700049620030, 5013000, 5014000, 3013000, 3014000, 1000, 0, 0),
                            (16, 23, 8, 1700049650, 1700049652030, 5045000, 5052000, 3045000, 3052000, 1000, 0, 30000),
                            (24, 26, 3, 1700049660, 1700049660030, 5053000, 5055000, 3053000, 3055000, 1000, 0, 0),
                            (27, 33, 7, 1700050260, 1700050263030, 5656000, 5662000, 3056000, 3062000, 1000, 1000, 0)):
                db.execute(f"INSERT INTO buckets VALUES (1, 'run', {', '.join('?' * 12)})", numbers)
            db.commit()
        self.fleet.command("A PC", "pause", 21.8)
        self.fleet.command("A PC", "resume", 51.9)
        run, log = self.files()
        run.write_text(json.dumps({"began": utc(7.03), "machines": ["A PC"]}), encoding="utf-8")
        _, output = self.script(self.fleet.database, run, "--pauses", log, now=at(700))
        self.assertIn(f"{self.moment(22.03)}  paused for 30 s\n", output)
        self.assertIn(f"{self.moment(62.03)}  asleep for 10 min\n", output)
        self.assertIn("samples for 100.00% of its seconds awake", output)
        self.assertNotIn("GAP", output)

    def test_a_database_that_is_not_usable(self):
        self.fleet.machine().until(HOUR)
        self.fleet.store()
        run, _ = self.files()
        database = self.fleet.database
        self.no_result("There is no database at this path.", self.fleet.folder / "nothing.db", run)
        self.no_result("There is no database at this path.", self.fleet.folder, run)
        self.no_result("Could not read or copy the database.", self.write("text.db", "This is no database. " * 99), run)
        self.no_result("or the hub has not run yet", self.write("empty.db", ""), run)
        newest = max(check.SCHEMAS)
        for version, text in ((newest + 1, "The database has version"), (0, "has not run yet")):
            with closing(sqlite3.connect(database)) as db:
                db.execute(f"PRAGMA user_version = {version}")
            self.no_result(text, database, run)
        with closing(sqlite3.connect(database)) as db:
            db.execute(f"PRAGMA user_version = {newest}")
            db.execute("DROP TABLE p10")
        self.no_result("Could not read or copy the database.", database, run)

    def test_rows_that_contradict_each_other(self):
        for change in ("last_seq = last_seq + 1", "last_boot_ms = last_boot_ms + 1001",
                       "last_awake_ms = last_awake_ms + 1001"):
            self.fleet.machine().until(HOUR)
            self.fleet.store()
            run, _ = self.files()
            with closing(sqlite3.connect(self.fleet.database)) as db:
                db.execute(f"UPDATE buckets SET {change} WHERE first_seq = 101")
                self.assertEqual(db.total_changes, 1)
                db.commit()
            self.no_result("Two rows of the database contradict each other.", self.fleet.database, run)
            self.fleet.machines.clear()

        machine = self.fleet.machine()
        machine.until(2 * HOUR)
        machine.rows[50].values["cpu_usage", "another_source", "measured"] = 1
        self.assert_run(2, "The database has more values than samples.")

    def test_a_run_whose_values_are_gone(self):
        self.fleet.machine().until(2 * HOUR)
        self.assert_run(0, now=30 * 24 * HOUR)
        run, _ = self.files()
        for rows in (f"t < {at(HOUR) // 1000}", "true"):
            with closing(sqlite3.connect(self.fleet.database)) as db:
                db.execute(f"DELETE FROM p10 WHERE {rows}")
                db.commit()
            self.no_result("The hub no longer has all values of this run.", self.fleet.database, run, *SHORT,
                           now=8 * 24 * HOUR)

    def test_files_that_are_not_right(self):
        self.fleet.machine().until(HOUR)
        self.fleet.store()
        run, _ = self.files()
        database = self.fleet.database
        self.no_result("Could not read the file of the run.", database, self.fleet.folder / "nothing.json")
        good = {"began": utc(0), "machines": ["A PC"]}
        for change in ({"began": None}, {"began": 5}, {"began": "2026-01-31T08:00:00"}, {"began": "noon"},
                       {"machines": []}, {"machines": "A PC"}, {"machines": [1]}, {"machines": None}):
            text = json.dumps(good | change)
            self.no_result("The file of the run must look like", database, self.write("bad.json", text))
        for text in ("", "[]", "{}", "5", "{", "[" * 100_000):
            self.no_result("The file of the run must look like", database, self.write("bad.json", text))
        for names, text in ((["A PC", "a pc"], 'no machine with the name "a pc"'),
                            (["A PC", "A PC"], "a machine twice")):
            self.no_result(text, database, self.write("bad.json", json.dumps(good | {"machines": names})))
        self.no_result("The run begins in the future.", database, run, now=-1)

        nothing = self.fleet.folder / "nothing.jsonl"
        self.no_result("Could not read the log of the pauses.", database, run, "--pauses", nothing)
        line = {"at": utc(5), "machine": "A PC", "command": "pause"}
        for change in ({"at": "2026-01-31T08:00:00"}, {"at": None}, {"machine": 1}, {"command": "stop"},
                       {"command": None}):
            text = f"{json.dumps(line)}\n\n{json.dumps(line | change)}\n"
            self.no_result("Line 3 in the log", database, run, "--pauses", self.write("bad.jsonl", text))
        for text in ('{"at": "2026-', "[]", "7"):
            self.no_result("Line 1 in the log", database, run, "--pauses", self.write("bad.jsonl", text))

    def test_other_fields_and_other_zones_are_fine(self):
        machine = self.fleet.machine("Ünser PC (2)")
        machine.until(HOUR)
        machine.pause(600)
        machine.until(2 * HOUR + 700)
        self.fleet.store()
        self.fleet.log = [line | {"note": 1, "at": datetime.fromisoformat(line["at"]).astimezone().isoformat()}
                          for line in self.fleet.log]
        run, log = self.files()
        began = utc(0).replace("+00:00", "Z")
        # Windows PowerShell writes this mark at the beginning of a file.
        text = "\ufeff" + json.dumps({"began": began, "machines": [machine.name], "note": []}, ensure_ascii=False)
        run.write_text(text, encoding="utf-8")
        code, output = self.script(self.fleet.database, run, "--pauses", log, *SHORT, now=at(3 * HOUR))
        self.assertEqual(code, 0, output)

    def test_wrong_options(self):
        for words in (["database"], ["database", "run", "--hours", "0"], ["database", "run", "--hours", "nan"],
                      ["database", "run", "--stretch-hours", "-1"], ["database", "run", "--force"]):
            with self.assertRaises(SystemExit) as end, redirect_stderr(io.StringIO()):
                check.main(words)
            self.assertEqual(end.exception.code, 2)

    def test_the_hub_can_write_at_the_same_time_and_nothing_stays_behind(self):
        self.fleet.machine().until(2 * HOUR)
        self.fleet.store()
        run, _ = self.files()
        with closing(sqlite3.connect(self.fleet.database)) as db:
            db.execute("PRAGMA journal_mode = WAL")
        is_over, rows = threading.Event(), []

        def write():
            with closing(sqlite3.connect(self.fleet.database, isolation_level=None)) as db:
                db.execute("PRAGMA synchronous = OFF")
                while not is_over.is_set():
                    number = len(rows) + 1
                    db.execute("BEGIN IMMEDIATE")
                    db.execute("INSERT INTO nodes(node_id, name) VALUES (?, ?)", (f"new {number}", f"New {number}"))
                    rows.append(number)
                    db.execute("COMMIT")

        hub = threading.Thread(target=write)
        hub.start()
        try:
            code, output = self.script(self.fleet.database, run, *SHORT, now=at(3 * HOUR))
            before = len(rows)
        finally:
            is_over.set()
            hub.join()
        self.assertEqual(code, 0, output)
        self.assertGreater(before, 0)
        with closing(sqlite3.connect(self.fleet.database)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM nodes").fetchone()[0], len(rows) + 1)
        folder = {file.name for file in self.fleet.folder.iterdir()}
        self.assertEqual({name for name in folder if not name.startswith(self.fleet.database.name)},
                         {"run.json", "pauses.jsonl"})


if __name__ == "__main__":
    unittest.main()

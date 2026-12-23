"""Check a run of 24 hours on several machines, from the database of the hub.

    check_m2_gate.py DATABASE RUN [--pauses LOG] [--state]

It copies the database first and reads only the copy, so the hub can go on. The exit code is 0 for a pass, 1 for a
broken rule, and 2 if there is no result, or not yet.

RUN is a JSON file with the beginning of the run and the names that the hub gave to its machines:

    {"began": "2026-01-31T08:00:00Z", "machines": ["A Mac", "A PC"]}

LOG has one line of JSON for each beginning and each end of an announced pause:

    {"at": "2026-01-31T12:00:00.000Z", "machine": "A PC", "command": "pause"}
    {"at": "2026-01-31T12:30:00.000Z", "machine": "A PC", "command": "resume"}

Write such a line just before you create or delete the file agent.pause on that machine. If it does not work at once,
write a line again for each new try, or the other command if you give up. Of lines that follow each other within 25 s,
only the last one says what came out of it. All times are from the clock of the computer with the hub. Other fields in
these files are ignored.

The hours of the run stand still while a machine is in an announced pause. They must contain one stretch of 8 hours
without a pause. Until then the run goes on. Outside of its announced pauses each machine must have:

1. no restart, also not during a pause
2. no missing sample number
3. at most 5 s awake between two samples, or 30 s if the computer slept in between
4. samples for at least 99% of its seconds awake
5. the CPU usage and the used memory in at least 99% of its samples
6. at most 20 minutes of sleep in the counted hours. More gives no result, because then the machines were not awake
   together for long enough.
"""

import argparse
from collections import Counter, deque
from contextlib import closing, contextmanager
from dataclasses import dataclass, field
from datetime import datetime
import json
import math
from pathlib import Path
import sqlite3
import sys
import tempfile
import time


# The versions of the tables in crates/hub that this script knows. What it reads is the same in all of them.
SCHEMAS = 1, 2

HOUR = 3_600_000
MAX_STEP, MAX_WAKE_STEP = 5_000, 30_000
MIN_PERCENT = 99
MAX_SLEEP = 20 * 60_000
# A step with more sleep than this counts as sleep. The agent uses the same number.
SLEEP = 1_000
# How far a pause of the agent can be from its lines in the log, at both ends.
LOG_DISTANCE = 5_000
# After a command in the log that did not work, the next line comes within this time.
RETRY = 25_000
# The agent takes a sample each second, and it sees the file of a pause when the next one is due.
SPACING = 1_000
# Within one start of a computer, its boot clock and the clock of the hub never move apart by more than this.
MAX_CLOCK_MOVE = 60_000
# Rows this near to each other have the same difference of the two clocks.
NEAR = 600_000
# A machine sends every 10 seconds. After this time without a row, something is wrong.
SILENT = 60_000
# How long the hub keeps the values of 10 seconds.
KEPT = 7 * 24 * HOUR
MAX_LINES = 20

METRICS = {"cpu_usage": "the CPU usage", "memory_used": "the used memory"}


class Undecided(Exception):
    """There is no result, neither good nor bad."""


@dataclass(frozen=True)
class Limits:
    hours: float = 24
    stretch_hours: float = 8


@dataclass(slots=True)
class Row:
    """A row of `buckets`: up to 10 seconds with samples. All times are in milliseconds."""
    run_id: str
    first_seq: int
    last_seq: int
    samples: int
    slot: int
    first_ms: int
    first_boot: int
    last_boot: int
    first_awake: int
    last_awake: int
    # The longest time awake between two samples, also from the row before to this one. Pauses are not in it.
    max_step: int
    # The same for steps with more than a second of sleep.
    max_wake_step: int
    paused: int
    # The rest is worked out here. The first and the last sample by the clock of the hub:
    start: int = 0
    end: int = 0
    # The row before in the same run of the agent.
    before: "Row | None" = None
    is_announced: bool = False

    def awake_since_before(self):
        return self.first_awake - self.before.last_awake

    def slept_since_before(self):
        return self.first_boot - self.before.last_boot - self.awake_since_before()

    def slept_inside(self):
        return self.last_boot - self.first_boot - (self.last_awake - self.first_awake)


COLUMNS = ("run_id, first_seq, last_seq, n, t, first_ms, first_boot_ms, last_boot_ms, first_awake_ms, last_awake_ms, "
           "max_step_ms, max_wake_step_ms, paused_ms")


@dataclass
class Machine:
    name: str
    node: int
    rows: list[Row]
    # The last pause in the log, if no row shows its end yet. The second time is None while it goes on.
    pause: tuple[int, int | None] | None = None
    # Broken rules, reasons why this run can never pass, and what is only missing so far.
    broken: list[str] = field(default_factory=list)
    void: list[str] = field(default_factory=list)
    waiting: list[str] = field(default_factory=list)
    # What happened and when, for the report.
    events: list[tuple[int, str]] = field(default_factory=list)
    facts: list[str] = field(default_factory=list)

    @property
    def last(self):
        """The time of its last sample."""
        return self.rows[-1].end if self.rows else 0

    @property
    def is_paused(self):
        return self.pause is not None and self.pause[1] is None

    def gap(self, at, text):
        self.events.append((at, f"GAP: {text}"))
        self.broken.append(text)


@dataclass
class Result:
    """The state of a run. It can still go on."""
    limits: Limits
    now: int
    began: int
    # When the run is complete, if nobody pauses from now on.
    end: int
    # All machines have sent everything up to here.
    until: int
    is_complete: bool
    # Without the ones that touch each other, for all machines together.
    pauses: list[list[int]]
    machines: list[Machine]

    @property
    def broken(self):
        return [machine.name for machine in self.machines if machine.broken]

    @property
    def void(self):
        return [machine.name for machine in self.machines if machine.void]

    @property
    def paused(self):
        return [machine.name for machine in self.machines if machine.is_paused]

    @property
    def counted(self):
        return counted(self.began, self.until, self.pauses)

    @property
    def stretches(self):
        """The time of each stretch without a pause so far. The last one can still grow."""
        return [max(0, min(end, self.until) - begin) for begin, end in between(self.began, self.pauses)]

    @property
    def has_stretch(self):
        return max(self.stretches) >= self.limits.stretch_hours * HOUR

    @property
    def stretch_end(self):
        """When the last stretch is long enough, if nobody pauses from now on."""
        begin, _ = between(self.began, self.pauses)[-1]
        return begin + round(self.limits.stretch_hours * HOUR)

    @property
    def code(self):
        if self.broken:
            return 1
        return 0 if self.is_complete and not self.void else 2


# Texts

def moment(ms, seconds=False):
    """In the time zone of this computer."""
    return datetime.fromtimestamp(ms / 1000).strftime("%Y-%m-%d %H:%M:%S" if seconds else "%Y-%m-%d %H:%M")


def length(ms):
    minutes, rest = divmod(ms, 60_000)
    if minutes >= 60:
        return f"{minutes // 60} h {minutes % 60} min"
    return " ".join([f"{minutes} min"] * (minutes > 0) + [f"{rest / 1000:g} s"] * (rest > 0 or not minutes))


def cut(ms):
    """To whole minutes, or to whole seconds if there are only a few minutes. It never rounds up, because 23 hours and
    59.9 minutes are not 24 hours."""
    unit = 60_000 if ms >= 600_000 else 1_000
    return ms // unit * unit


def hours(ms):
    minutes, seconds = divmod(ms // 1000, 60)
    return f"{minutes // 60} h {minutes % 60:02} min" if minutes >= 10 else f"{minutes} min {seconds:02} s"


def percent(part, whole):
    """Never rounded up. After a pause a sample comes at once, so there can be some more samples than seconds."""
    return f"{min(part, whole) * 10_000 // whole / 100:.2f}%" if whole else "0.00%"


# The three inputs

def unix_ms(text):
    at = datetime.fromisoformat(text)
    if at.tzinfo is None:
        raise ValueError("no time zone")
    return round(at.timestamp() * 1000)


def read_text(file, what):
    try:
        return Path(file).read_text(encoding="utf-8-sig")
    except (OSError, ValueError):
        raise Undecided(f"Could not read {what}.") from None


def read_run(file):
    """When the run began, and the names of the machines."""
    text = read_text(file, "the file of the run")
    try:
        run = json.loads(text)
        began, names = unix_ms(run["began"]), run["machines"]
        if not isinstance(names, list) or not names or not all(isinstance(name, str) for name in names):
            raise ValueError("no names")
    except (ValueError, TypeError, KeyError, OverflowError, RecursionError):
        raise Undecided('The file of the run must look like {"began": "2026-01-31T08:00:00Z", "machines": '
                        '["A Mac", "A PC"]}. The time needs its Z or its offset from UTC.') from None
    if len(set(names)) < len(names):
        raise Undecided("The file of the run has a machine twice.")
    return began, names


def read_log(file):
    """The lines of the log: time, machine and command. Without a log nobody has announced a pause."""
    lines = []
    for number, line in enumerate(read_text(file, "the log of the pauses").splitlines() if file else [], 1):
        if not line.strip():
            continue
        try:
            entry = json.loads(line)
            at, machine, command = unix_ms(entry["at"]), entry["machine"], entry["command"]
            if not isinstance(machine, str) or command not in ("pause", "resume"):
                raise ValueError("wrong values")
        except (ValueError, TypeError, KeyError, OverflowError, RecursionError):
            raise Undecided(f"Line {number} in the log of the pauses is not a pause or a resume.") from None
        lines.append((at, machine, command))
    # Lines with the same time keep their order, because the last one says what came out of a command.
    return sorted(lines, key=lambda line: line[0])


@contextmanager
def copied(database):
    """A copy of the database. Making it only reads, and the hub can store at the same time."""
    file = Path(database)
    if not file.is_file():
        raise Undecided("There is no database at this path.")
    with tempfile.TemporaryDirectory(prefix="t3th3r ") as folder:
        copy = Path(folder, "copy.db")
        with closing(sqlite3.connect(f"{file.resolve().as_uri()}?mode=ro", uri=True, isolation_level=None)) as source:
            source.execute("VACUUM INTO ?", (str(copy),))
        with closing(sqlite3.connect(copy)) as db:
            version = db.execute("PRAGMA user_version").fetchone()[0]
            if version == 0:
                raise Undecided("This is not the database of a hub, or the hub has not run yet.")
            if version not in SCHEMAS:
                raise Undecided(f"The database has version {version}, and this script knows only the versions "
                                f"{' and '.join(map(str, SCHEMAS))}. "
                                "Use the script that belongs to the hub.")
            yield db


def read_rows(db, node):
    """All rows of a machine in their order. Within a run that is the order of the numbers, because a late request can
    swap the times of two rows."""
    runs = {}
    for values in db.execute(f"SELECT {COLUMNS} FROM buckets WHERE node = ? ORDER BY 1, 2", (node,)):
        runs.setdefault(values[0], []).append(Row(*values))
    ordered = sorted(runs.values(), key=lambda rows: rows[0].first_ms)
    for rows in ordered:
        place(rows)
    return [row for rows in ordered for row in rows]


def place(rows):
    """Gives the rows of one run their time by the clock of the hub.

    `first_ms` is late by the delay of the request, never early. So the lowest difference to the boot clock in the rows
    nearby is the right one. It is not the lowest of the whole run, because two clocks drift apart in a day."""
    lowest = deque()
    next_row = 0
    for index, row in enumerate(rows):
        while next_row < len(rows) and rows[next_row].first_boot <= row.first_boot + NEAR:
            new = rows[next_row]
            while lowest and lowest[-1][1] >= new.first_ms - new.first_boot:
                lowest.pop()
            lowest.append((new.first_boot, new.first_ms - new.first_boot))
            next_row += 1
        while lowest[0][0] < row.first_boot - NEAR:
            lowest.popleft()
        origin = lowest[0][1]
        row.start, row.end = origin + row.first_boot, origin + row.last_boot
        if index:
            before = row.before = rows[index - 1]
            if (row.first_seq <= before.last_seq or row.first_boot < before.last_boot
                    or row.first_awake < before.last_awake):
                raise Undecided("Two rows of the database contradict each other.")


# The time that counts

def union(pauses):
    """The same pauses in their order, and those that touch or overlap as one."""
    merged = []
    for begin, end in sorted(pauses):
        if merged and begin <= merged[-1][1]:
            merged[-1][1] = max(end, merged[-1][1])
        else:
            merged.append([begin, end])
    return merged


def between(began, pauses):
    """The stretches without a pause. The last one has no end."""
    begins = [began] + [end for _, end in pauses]
    return list(zip(begins, [begin for begin, _ in pauses] + [math.inf]))


def counted(begin, end, pauses):
    """The time from one moment to another without the pauses."""
    return max(0, end - begin) - sum(max(0, min(end, last) - max(begin, first)) for first, last in pauses)


def end_of_run(began, pauses, limits):
    """The first moment with all the hours and with the long stretch."""
    left, stretch = round(limits.hours * HOUR), round(limits.stretch_hours * HOUR)
    all_hours = long_enough = None
    for begin, end in between(began, pauses):
        if all_hours is None and end - begin >= left:
            all_hours = begin + left
        if long_enough is None and end - begin >= stretch:
            long_enough = begin + stretch
        left -= end - begin
    return max(all_hours, long_enough)


def announced_pauses(machine, began, log):
    """The pauses that the agent marked and that the log confirms. Also looks for one that no row shows yet."""
    lines = [(at, word) for at, name, word in log if name == machine.name]
    begins, ends = ([at for at, word in lines if word == command] for command in ("pause", "resume"))
    # Each line with the one after it, if that belongs to the same attempt.
    attempts = [(at, word, following[1] if following[0] - at <= RETRY else None)
                for (at, word), following in zip(lines, lines[1:] + [(math.inf, None)])]
    real_ends = [at for at, word, following in attempts if word == "resume" and not following]
    pauses = []
    for row in machine.rows:
        if row.paused and row.before and row.start > began:
            # A sleep in the same step was in the pause, because outside of a pause the first sample comes within about
            # a second after the computer wakes.
            awake = max(0, row.awake_since_before() - row.paused)
            begin, end = row.before.end + awake, row.start
            # The step has more time awake than usual if the first sample after the pause took long. Nobody knows on
            # which side of the pause that time was, so both the beginning and the end can be this much earlier.
            earlier = max(0, awake - SPACING)
            fits = is_near(begin - earlier, begin, begins) and is_near(end - earlier, end, ends)
            row.is_announced = fits and not any(
                begin + LOG_DISTANCE < at < end - earlier - LOG_DISTANCE for at in real_ends)
            if row.is_announced:
                pauses.append((begin - earlier, begin, end))
    # What no row shows yet: from the first pause on, and until the last line if that is a resume.
    new = [(at, word) for at, word in lines if at >= machine.last - LOG_DISTANCE]
    begin = next((at for at, word in new if word == "pause"), None)
    if begin is not None:
        machine.pause = begin, new[-1][0] if new[-1][1] == "resume" else None
    for at, word, following in attempts:
        # Such a line excuses nothing. It is only good to know.
        if (word == "pause" and following != "pause" and began <= at < machine.last - LOG_DISTANCE
                and not any(first - LOG_DISTANCE <= at <= end for first, _, end in pauses)):
            machine.events.append((at, "note: the log has a pause here, but the agent did not pause like that"))
    return [(max(began, begin), end) for _, begin, end in pauses]


def is_near(first, last, times):
    """Whether one of the times is near enough to a moment that was between the first and the last."""
    return any(first - LOG_DISTANCE <= time <= last + LOG_DISTANCE for time in times)


# The rules

def judge(machine, result, db):
    """Looks at every row that touches the run, so at up to 10 seconds more at both ends. A gap in such a row counts,
    because nobody can say on which side of the border it was."""
    began, end = result.began, result.end
    if machine.last < began:
        machine.waiting.append("It has sent nothing since the run began.")
        return
    # After the end only the next row is of interest, if the end was between two rows.
    rows = [row for index, row in enumerate(machine.rows) if row.end >= began and (
        not result.is_complete or row.start <= end or index == 0 or machine.rows[index - 1].end < end)]

    if not rows[0].before and rows[0].start > began + MAX_STEP:
        machine.void.append(f"It was not there when the run began. Its first sample is from "
                            f"{moment(rows[0].start, True)}.")
    if not result.is_complete and machine.last < end:
        # Nobody expects anything during a pause, but before and after it.
        begin, until = machine.pause or (result.now, result.now)
        if machine.is_paused:
            machine.waiting.append(f"By the log it is in a pause since {moment(begin)}.")
        if max(begin - machine.last, result.now - (until or result.now)) > SILENT:
            machine.waiting.append(f"It has sent nothing since {moment(machine.last, True)}.")

    samples = awake = slept = 0
    pauses, sleeps = [], []
    for index, row in enumerate(rows):
        before = row.before
        samples += row.samples
        awake += row.last_awake
        if index and before:
            awake -= before.last_awake + row.paused * row.is_announced
        else:
            # The first sample only begins the time.
            samples -= 1
            awake -= row.first_awake
        # Not the same as a row without one before it: two agents can both have begun before the run.
        if index and row.run_id != rows[index - 1].run_id:
            old = rows[index - 1]
            moved = abs((row.start - row.first_boot) - (old.end - old.last_boot)) > MAX_CLOCK_MOVE
            machine.gap(old.end, f"the {'computer' if moved else 'agent'} was started again, and the next sample is "
                                 f"from {moment(row.start, True)}")

        step = None
        if before and row.start > began:
            # At least a part of the step to this row is in the run.
            step = row.awake_since_before() - row.paused
            asleep = row.slept_since_before()
            lost = row.first_seq - before.last_seq - 1
            if lost:
                machine.gap(before.end, f"{lost} samples never reached the hub")
            if row.is_announced:
                pauses.append(row.start - before.end - max(0, step))
                machine.events.append((row.start - pauses[-1], f"paused for {length(pauses[-1])}"))
            else:
                slept += add_sleep(machine, sleeps, asleep, before.end, row.start, result)
                if row.paused:
                    text = f"paused for {length(row.paused)}, but the log does not confirm it"
                    if step + row.paused > (MAX_WAKE_STEP if asleep > SLEEP else MAX_STEP):
                        machine.gap(before.end, text)
                    else:
                        machine.events.append((before.end, text))
        slept += add_sleep(machine, sleeps, row.slept_inside(), row.start, row.end, result)

        for longest, limit, where in ((row.max_step, MAX_STEP, ""),
                                      (row.max_wake_step, MAX_WAKE_STEP, " around a sleep")):
            if longest > limit:
                machine.gap(before.end if step == longest else row.start,
                            f"{length(longest)} awake without a sample{where} (at most {length(limit)})")

    differences = [row.start - row.first_boot for row in rows if row.run_id == rows[-1].run_id]
    if max(differences) - min(differences) > MAX_CLOCK_MOVE:
        machine.void.append("The clock of the hub or of this machine jumped, so nobody can count the hours.")
    if slept > MAX_SLEEP:
        machine.void.append(f"It slept for {length(slept)} in the counted hours (at most {length(MAX_SLEEP)}).")

    shares = [(samples * 1000, awake, "samples for {} of its seconds awake")]
    shares += [(*readings(db, machine, rows, metric, result.now), f"{name} in {{}} of its samples")
               for metric, name in METRICS.items()]
    for part, whole, text in shares:
        text = text.format(percent(part, whole))
        machine.facts.append(text)
        if whole and part * 100 >= whole * MIN_PERCENT:
            continue
        if result.is_complete:
            machine.broken.append(f"{text} (at least {MIN_PERCENT}%)")
        elif whole:
            # It can still get better.
            machine.waiting.append(f"So far only {text} (at least {MIN_PERCENT}% at the end).")
    for name, times in (("pauses", pauses), ("sleeps", sleeps)):
        machine.facts.append(f"{name}: {len(times)}" + (f", {length(sum(times))} in all" if times else ""))


def add_sleep(machine, sleeps, slept, begin, end, result):
    """Gives the part of a sleep in the counted hours. Nobody knows where in the step it was, so this is the most that
    it can be. Tiny differences come from the two clocks, which are read one after the other. They cancel out."""
    if slept <= SLEEP:
        return slept
    sleeps.append(slept)
    machine.events.append((begin, f"asleep for {length(slept)}"))
    last = min(end, result.end) if result.is_complete else end
    return min(slept, counted(max(begin, result.began), last, result.pauses))


def readings(db, machine, rows, metric, now):
    """How many samples have a reading, and how many samples were looked at.

    `p10` has the number of values for each series and slot of 10 seconds, and `buckets` has the slot of each row. A
    sample has a metric at most once, with one source and one status. If these change in the middle, the values are in
    two series, and the sum over all series of the metric still counts each sample once. At the border of the run a slot
    can also contain a row that is not looked at. Its values cannot be told apart, so such a slot is left out on both
    sides of the comparison."""
    samples, used = Counter(), Counter(row.slot for row in rows)
    for row in rows:
        samples[row.slot] += row.samples
    for slot, number in Counter(row.slot for row in machine.rows).items():
        if number > used[slot]:
            samples.pop(slot, None)
    if not samples:
        return 0, 0
    first = min(samples)
    oldest = db.execute("SELECT min(t) FROM p10").fetchone()[0]
    if first * 1000 < now - KEPT and (oldest is None or oldest > first):
        raise Undecided("The hub no longer has all values of this run. It keeps them for 7 days.")
    query = ("SELECT t, sum(p10.n) FROM p10 JOIN series ON series.id = p10.series "
             "WHERE t BETWEEN ? AND ? AND node = ? AND metric = ? AND gpu = '' GROUP BY t")
    found = {slot: n for slot, n in db.execute(query, (first, max(samples), machine.node, metric)) if slot in samples}
    if any(n > samples[slot] for slot, n in found.items()):
        raise Undecided("The database has more values than samples.")
    return sum(found.values()), sum(samples.values())


def examine(database, run_file, pauses_file=None, limits=Limits(), now=None):
    """The state of a run, also of one that still goes on. Raises Undecided if it does not understand something."""
    now = round(time.time() * 1000) if now is None else now
    began, names = read_run(run_file)
    if began > now:
        raise Undecided("The run begins in the future.")
    log = read_log(pauses_file)
    try:
        with copied(database) as db:
            nodes = dict(db.execute("SELECT name, id FROM nodes"))
            for name in names:
                if name not in nodes:
                    raise Undecided(f'The hub knows no machine with the name "{name}".')
            machines = [Machine(name, nodes[name], read_rows(db, nodes[name])) for name in names]
            pauses = [pause for machine in machines for pause in announced_pauses(machine, began, log)]
            for machine in machines:
                if machine.pause:
                    # While it goes on, the end of the run moves with every second.
                    begin, until = max(began, machine.pause[0]), machine.pause[1] or now
                    if begin < until:
                        pauses.append((begin, until))
            pauses = union(pauses)
            end = end_of_run(began, pauses, limits)
            last = min(machine.last for machine in machines)
            result = Result(limits, now, began, end, max(began, min(last, end)), last >= end, pauses, machines)
            for machine in machines:
                judge(machine, result, db)
            return result
    except (sqlite3.Error, OSError):
        raise Undecided("Could not read or copy the database.") from None


# The report

def state_lines(result):
    """What a person wants to know about the run as a whole."""
    whole, stretch = (round(number * HOUR) for number in (result.limits.hours, result.limits.stretch_hours))
    done = cut(result.counted)
    lines = [f"Counted: {hours(done)} of {hours(whole)}. Left: {hours(max(0, whole - done))}."]
    longest = f"Longest stretch without a pause: {hours(max(result.stretches))} of {hours(stretch)}."
    if result.has_stretch:
        lines.append(f"{longest} Done.")
    else:
        lines.append(f"{longest} Still open.")
        lines.append(f"The stretch now has {hours(result.stretches[-1])}. Without a pause it is complete at "
                     f"{moment(result.stretch_end)}.")
    if not result.is_complete:
        lines.append(f"Earliest end of the run: {moment(result.end)}, if nobody pauses it"
                     f"{' again' if result.pauses else ''}.")
    return lines


def machine_lines(machine):
    """The block of one machine."""
    verdict = "FAIL" if machine.broken else "no result" if machine.void or machine.waiting else "ok"
    lines = [f"{machine.name}: {verdict}"] + [f"  {fact}" for fact in machine.facts]
    events = sorted(machine.events)
    lines += [f"  {moment(at, True)}  {text}" for at, text in events[:MAX_LINES]]
    if len(events) > MAX_LINES:
        lines.append(f"  and {len(events) - MAX_LINES} more")
    # The gaps are already in the list of events.
    gaps = {text.removeprefix("GAP: ") for _, text in events}
    lines += [f"  FAIL: {text}" for text in machine.broken if text not in gaps]
    return lines + [f"  {text}" for text in machine.void + machine.waiting]


def verdict(result):
    """The last line."""
    trial = "" if result.limits == Limits() else " This was only a trial, with other hours than 24 and 8."
    if result.broken:
        return f"FAIL: at least one rule is broken. See {', '.join(result.broken)}.{trial}"
    if result.void:
        return f"NO RESULT: this run can no longer pass. See {', '.join(result.void)}. Begin a new run."
    if result.is_complete:
        return f"PASS: nothing is missing on {len(result.machines)} machine(s).{trial}"
    if result.paused:
        return f"NO RESULT YET: the run waits for the end of the pause of {', '.join(result.paused)}."
    if result.end > result.now:
        return "NO RESULT YET: the run still goes on."
    return "NO RESULT YET: not all machines have sent everything until the end of the run."


def positive(text):
    number = float(text)
    if not 0 < number <= 1000:
        raise ValueError("not a time")
    return number


def main(arguments=None, now=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("database", metavar="DATABASE", help="the file hub.db in the data folder of the hub, or a copy")
    parser.add_argument("run", metavar="RUN", help="the file of the run")
    parser.add_argument("--pauses", metavar="LOG", help="the log of the pauses. Without it no pause was announced.")
    parser.add_argument("--state", action="store_true", help="show only the hours and the last line, not each machine")
    parser.add_argument("--hours", type=positive, default=24, help="for a trial: counted hours instead of 24")
    parser.add_argument("--stretch-hours", type=positive, default=8, help="for a trial: hours of the stretch without "
                        "a pause instead of 8")
    options = parser.parse_args(arguments)
    try:
        limits = Limits(options.hours, options.stretch_hours)
        result = examine(options.database, options.run, options.pauses, limits, now)
        lines = state_lines(result)
        for machine in [] if options.state else result.machines:
            lines += ["", *machine_lines(machine)]
        lines += [""] * (not options.state) + [verdict(result)]
    except Undecided as problem:
        print(f"NO RESULT: {problem}")
        return 2
    except (OSError, ValueError, OverflowError) as error:
        print(f"NO RESULT: the script could not finish ({type(error).__name__}).")
        return 2
    print("\n".join(lines))
    return result.code


if __name__ == "__main__":
    # The name of a machine can have letters that an old Windows terminal does not know.
    sys.stdout.reconfigure(errors="replace")
    sys.exit(main())

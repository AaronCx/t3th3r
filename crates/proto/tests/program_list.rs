//! When the agent reads the processes, and how it makes the list of the programs from them. All names,
//! numbers and clocks here are invented.

use std::collections::BTreeMap;
use std::time::Duration;
use t3th3r_proto::api::Program;
use t3th3r_proto::v2::{
    Clocks, MAX_WHOLE, Moment, Pass, Process, ProgramList, Programs, Reason, Scope, Source,
};

const HOUR: i64 = 3_600_000;

fn new_list() -> ProgramList {
    ProgramList::new(Source::MACOS_LIBPROC, Scope::ACCOUNT)
}

/// All clocks this long after the start of a test.
fn at(ms: u64) -> Moment {
    Moment {
        unix_ms: 1_700_000_000_000 + ms,
        clocks: Clocks {
            boot_ms: 900_000 + ms,
            awake_ms: 300_000 + ms,
        },
    }
}

/// With the number, the start, the name, the CPU time in milliseconds and the memory.
fn process(number: u32, start: u64, name: &str, cpu_ms: u64, memory_bytes: u64) -> Process {
    Process {
        number,
        start,
        name: Some(name.into()),
        cpu_time: Duration::from_millis(cpu_ms),
        memory_bytes,
    }
}

/// On a machine with 10 processors. In a window of 5 s 1% of it is a CPU time of 0.5 s.
fn pass(processes: Vec<Process>) -> Option<Pass> {
    Some(Pass {
        processes,
        took: Duration::from_millis(2),
        logical_cpus: 10,
    })
}

type Lists = (Vec<Program>, Vec<Program>);

fn lists(programs: Programs) -> Result<Lists, Reason> {
    match programs {
        Programs::Measured {
            source,
            scope,
            by_cpu,
            by_memory,
            ..
        } => {
            assert_eq!((source, scope), (Source::MACOS_LIBPROC, Scope::ACCOUNT));
            Ok((by_cpu, by_memory))
        }
        Programs::Unavailable { source, reason, .. } => {
            assert_eq!(source, Source::MACOS_LIBPROC);
            Err(reason)
        }
    }
}

/// The list after two passes with 5 s between them.
fn after_two(first: Vec<Process>, second: Vec<Process>) -> Result<Lists, Reason> {
    let mut list = new_list();
    let none = lists(list.sample(at(0), true, || pass(first)));
    assert_eq!(none, Err(Reason::NO_WINDOW));
    lists(list.sample(at(5_000), true, || pass(second)))
}

fn row(name: &str, cpu_percent: f64, memory_bytes: u64) -> Program {
    Program {
        name: name.into(),
        cpu_percent,
        memory_bytes,
    }
}

fn names(rows: &[Program]) -> Vec<&str> {
    rows.iter().map(|row| row.name.as_str()).collect()
}

#[test]
fn all_processes_with_one_name_are_one_program() {
    let first = vec![
        process(1, 10, "Example Browser", 60_000, 1),
        process(2, 20, "Example Browser", 0, 1),
        process(3, 30, "ended", 1_000, 9_000),
    ];
    let second = vec![
        process(1, 10, "Example Browser", 60_504, 100),
        process(2, 20, "Example Browser", 1_000, 200),
        // The name is cleaned before the processes are joined.
        process(4, 5, " Example\u{200b} Browser ", 7, 1),
        process(5, 6, "model-server", 7, 5_000),
    ];
    let (by_cpu, by_memory) = after_two(first, second).unwrap();
    // 1504 ms are 3.008%.
    let browser = row("Example Browser", 3.01, 301);
    let server = row("model-server", 0.0, 5_000);
    assert!(by_cpu == [browser.clone(), server.clone()]);
    assert!(by_memory == [server, browser]);
}

#[test]
fn only_the_time_of_this_window_counts() {
    let mut list = new_list();
    let mut sample = |ms, processes| {
        let programs = list.sample(at(ms), true, || pass(processes));
        lists(programs).map(|(by_cpu, _)| by_cpu)
    };
    let first = vec![
        process(1, 10, "goes back", 9_000, 1),
        process(2, 20, "shell", 4_000, 1),
        process(3, 30, "ended", 8_000, 1),
        // The newest one.
        process(9, 90, "still", 100, 1),
    ];
    assert_eq!(sample(0, first), Err(Reason::NO_WINDOW));
    let second = |more: u64| {
        vec![
            process(1, 10, "goes back", 4_000, 1),
            // This one is now another program.
            process(2, 20, "tool", 5_000 + more, 1),
            // Another process with a number from before.
            process(3, 91, "new", 250 + more, 1),
            // It was there, but the agent did not see it.
            process(4, 90, "missed", 7_000 + more, 1),
        ]
    };
    let expected = [
        row("tool", 2.0, 1),
        row("new", 0.5, 1),
        row("goes back", 0.0, 1),
        row("missed", 0.0, 1),
    ];
    assert!(sample(5_000, second(0)).unwrap() == expected);
    // From here on they are all known.
    let expected = [
        row("missed", 1.0, 1),
        row("new", 1.0, 1),
        row("tool", 1.0, 1),
        row("goes back", 0.0, 1),
    ];
    let mut sorted = sample(10_000, second(500)).unwrap();
    // "tool" and "new" keep their lines, so sort only by name here.
    sorted[..3].sort_by(|a, b| a.name.cmp(&b.name));
    assert!(sorted == expected);
}

#[test]
fn a_process_without_a_name_is_left_out_and_the_pass_is_good() {
    let nameless = |number, name: Option<&str>| Process {
        name: name.map(String::from),
        ..process(number, 1, "", 1_000, 5_000)
    };
    let second = vec![
        nameless(1, None),
        nameless(2, Some("")),
        nameless(3, Some(" \u{200b}\n")),
        process(4, 5, "example", 0, 1),
        // Nobody can write this number in JSON.
        process(5, 6, "too large", 0, MAX_WHOLE + 1),
        process(6, 6, "sum", 0, u64::MAX),
        process(7, 6, "sum", 0, u64::MAX),
    ];
    let expected = vec![row("example", 0.0, 1)];
    assert!(after_two(Vec::new(), second) == Ok((expected.clone(), expected)));
    // No program at all is a list too, but not a failed one.
    let none = after_two(Vec::new(), vec![nameless(1, None)]);
    assert_eq!(none, Ok((Vec::new(), Vec::new())));
}

#[test]
fn only_windows_takes_two_spellings_for_one_name() {
    let processes = || {
        vec![
            process(1, 1, "example-server", 0, 1),
            process(2, 2, "Example-Server", 0, 2),
            process(3, 3, "example-SERVER", 0, 4),
        ]
    };
    let (_, by_memory) = after_two(processes(), processes()).unwrap();
    let two = ["example-SERVER", "Example-Server", "example-server"];
    assert_eq!(names(&by_memory), two);

    let mut list = ProgramList::new(Source::WINDOWS_PROCESS_LIST, Scope::MACHINE);
    list.sample(at(0), true, || pass(processes()));
    let programs = list.sample(at(5_000), true, || pass(processes()));
    let Programs::Measured {
        source,
        scope,
        by_memory,
        ..
    } = programs
    else {
        panic!("no list");
    };
    let expected = (Source::WINDOWS_PROCESS_LIST, Scope::MACHINE);
    assert_eq!((source, scope), expected);
    assert!(by_memory == [row("Example-Server", 0.0, 7)]);
}

/// The process with the spelling in the list ends, but the program goes on.
#[test]
fn a_program_keeps_its_line_with_another_spelling() {
    let mut list = ProgramList::new(Source::WINDOWS_PROCESS_LIST, Scope::MACHINE);
    let mut sample = |ms, processes| match list.sample(at(ms), true, || pass(processes)) {
        Programs::Measured {
            by_cpu, by_memory, ..
        } => [by_cpu, by_memory].map(|rows| names(&rows).join(" ")),
        Programs::Unavailable { .. } => Default::default(),
    };
    let both = |cpu_ms, other_ms| {
        vec![
            process(1, 1, "Example-Server", cpu_ms, 10),
            process(2, 2, "example-SERVER", cpu_ms, 100),
            process(3, 3, "other", other_ms, 105),
        ]
    };
    sample(0, both(0, 0));
    // 2.0% and 1.5%.
    let expected = ["Example-Server other", "Example-Server other"];
    assert_eq!(sample(5_000, both(500, 750)), expected);
    // 1.5% and 2.0%.
    let mut processes = both(1_250, 1_750);
    processes.remove(0);
    let expected = ["example-SERVER other", "example-SERVER other"];
    assert_eq!(sample(10_000, processes), expected);
}

/// 5 s on 10 processors are 50 s of CPU time.
#[test]
fn more_cpu_time_than_the_machine_has_is_a_failed_pass() {
    let after = |used: &[u64]| {
        let processes = |used: &[u64]| -> Vec<_> {
            let processes = used.iter().zip(1..);
            let new = |(ms, number): (&u64, u32)| process(number, 1, &format!("p{number}"), *ms, 1);
            processes.map(new).collect()
        };
        let first = processes(&vec![0; used.len()]);
        after_two(first, processes(used)).map(|(by_cpu, _)| by_cpu)
    };
    // Both reads take a moment, so a little more is possible. No program has more than 100%.
    assert!(after(&[50_500]).unwrap() == [row("p1", 100.0, 1)]);
    let two = [row("p2", 60.0, 1), row("p1", 45.0, 1)];
    assert!(after(&[22_500, 30_000]).unwrap() == two);
    assert_eq!(after(&[22_501, 30_000]), Err(Reason::READ_FAILED));
    assert_eq!(after(&[53_000]), Err(Reason::READ_FAILED));
    // A process without a name uses the processors too.
    let with_nameless = |ms| {
        let nameless = Process {
            name: None,
            ..process(2, 1, "", ms, 1)
        };
        vec![process(1, 1, "p1", ms, 1), nameless]
    };
    let after = |ms| after_two(with_nameless(0), with_nameless(ms)).map(|(by_cpu, _)| by_cpu);
    assert!(after(26_250).unwrap() == [row("p1", 52.5, 1)]);
    assert_eq!(after(26_251), Err(Reason::READ_FAILED));

    // The pass before stays the start of the window.
    let mut list = new_list();
    let mut sample = |ms, cpu_ms| {
        let processes = vec![process(1, 1, "example", cpu_ms, 1)];
        lists(list.sample(at(ms), true, || pass(processes)))
    };
    assert_eq!(sample(0, 0), Err(Reason::NO_WINDOW));
    assert_eq!(sample(1_000, 999_999), Err(Reason::READ_FAILED));
    let (by_cpu, _) = sample(2_000, 2_000).unwrap();
    assert!(by_cpu == [row("example", 10.0, 1)]);

    // A machine without processors is a broken pass.
    let mut list = new_list();
    let mut sample = |ms| {
        let none = |pass: Pass| Pass {
            logical_cpus: 0,
            ..pass
        };
        let processes = vec![process(1, 1, "example", 0, 1)];
        lists(list.sample(at(ms), true, || pass(processes).map(none)))
    };
    assert_eq!(sample(0), Err(Reason::NO_WINDOW));
    assert_eq!(sample(1_000), Err(Reason::READ_FAILED));
}

/// Invented programs, each with one process. Each step takes 5 s. A program that is missing in a step has
/// ended, and begins as a new process later.
struct Machine {
    list: ProgramList,
    steps: u64,
    /// How many processes there were so far.
    started: u64,
    /// The start and the CPU time in milliseconds of each program that runs.
    running: BTreeMap<String, (u64, u64)>,
}

impl Machine {
    fn new() -> Self {
        let mut machine = Self {
            list: new_list(),
            steps: 0,
            started: 0,
            running: BTreeMap::new(),
        };
        assert_eq!(machine.try_step(&[]), Err(Reason::NO_WINDOW));
        machine
    }

    /// Each program with its CPU usage in hundredths of a percent and its memory.
    fn try_step(&mut self, programs: &[(&str, u64, u64)]) -> Result<Lists, Reason> {
        let mut before = std::mem::take(&mut self.running);
        let mut processes = Vec::new();
        for (name, cpu, memory) in programs {
            let (start, used) = before.remove(*name).unwrap_or_else(|| {
                self.started += 1;
                (self.started, 0)
            });
            let used = used + cpu * 5;
            self.running.insert(name.to_string(), (start, used));
            processes.push(process(1, start, name, used, *memory));
        }
        let now = at(self.steps * 5_000);
        self.steps += 1;
        lists(self.list.sample(now, true, || pass(processes)))
    }

    fn step(&mut self, programs: &[(&str, u64, u64)]) -> Lists {
        self.try_step(programs).unwrap()
    }

    /// The names by CPU, with these hundredths of a percent.
    fn by_cpu(&mut self, programs: &[(&str, u64)]) -> String {
        let programs: Vec<_> = programs
            .iter()
            .map(|(name, cpu)| (*name, *cpu, 1))
            .collect();
        names(&self.step(&programs).0).join(" ")
    }

    fn by_memory(&mut self, programs: &[(&str, u64)]) -> String {
        let programs: Vec<_> = programs
            .iter()
            .map(|(name, size)| (*name, 0, *size))
            .collect();
        names(&self.step(&programs).1).join(" ")
    }
}

#[test]
fn a_program_keeps_its_line_until_another_one_is_clearly_larger() {
    let old = [("a", 900), ("b", 800), ("c", 700), ("d", 600), ("e", 500)];
    let mut machine = Machine::new();
    assert_eq!(machine.by_cpu(&old), "a b c d e");
    let new = [
        ("a", 100),
        ("b", 190),
        ("c", 280),
        ("d", 370),
        ("e", 460),
        ("f", 550),
    ];
    assert_eq!(machine.by_cpu(&new), "f e c d b");

    // Less than one point is not enough, one point is.
    let mut machine = Machine::new();
    for (a, b, expected) in [
        (500, 400, "a b"),
        (400, 499, "a b"),
        (400, 500, "b a"),
        (599, 500, "b a"),
        (600, 500, "a b"),
        (0, 0, "a b"),
        (0, 99, "a b"),
    ] {
        assert_eq!(machine.by_cpu(&[("a", a), ("b", b)]), expected, "{a} {b}");
    }
}

#[test]
fn memory_must_be_a_tenth_more() {
    let old = [("a", 900), ("b", 800), ("c", 700), ("d", 600), ("e", 500)];
    let mut machine = Machine::new();
    assert_eq!(machine.by_memory(&old), "a b c d e");
    // Each one has 9% more than the one before.
    let new = [
        ("a", 100_000),
        ("b", 109_000),
        ("c", 118_810),
        ("d", 129_502),
        ("e", 141_157),
        ("f", 153_861),
    ];
    assert_eq!(machine.by_memory(&new), "f e c d b");

    let mut machine = Machine::new();
    for (a, b, expected) in [
        (1_000, 900, "a b"),
        (1_000, 1_099, "a b"),
        (1_000, 1_100, "b a"),
        (1_209, 1_100, "b a"),
        (1_210, 1_100, "a b"),
        (0, 0, "a b"),
        (0, 1, "b a"),
        // Nothing is not a tenth more than nothing.
        (0, 0, "b a"),
        (MAX_WHOLE, MAX_WHOLE / 2, "a b"),
    ] {
        let programs = [("a", a), ("b", b)];
        assert_eq!(machine.by_memory(&programs), expected, "{a} {b}");
    }
}

#[test]
fn a_program_that_ends_leaves_its_line_to_the_largest_one() {
    let mut machine = Machine::new();
    let programs = [
        ("a", 700),
        ("b", 600),
        ("c", 500),
        ("d", 400),
        ("e", 300),
        ("f", 200),
        ("g", 100),
    ];
    assert_eq!(machine.by_cpu(&programs), "a b c d e");
    let left: Vec<_> = programs
        .into_iter()
        .filter(|(name, _)| *name != "c")
        .collect();
    assert_eq!(machine.by_cpu(&left), "a b d e f");
    assert_eq!(machine.by_cpu(&left[..2]), "a b");
    assert_eq!(machine.by_cpu(&[]), "");
    assert_eq!(machine.by_cpu(&programs), "a b c d e");
}

#[test]
fn equal_programs_are_in_the_order_of_their_names() {
    let mut machine = Machine::new();
    let equal =
        |names: &'static str| -> Vec<_> { names.split(' ').map(|one| (one, 100)).collect() };
    assert_eq!(machine.by_cpu(&equal("g e c a b d f")), "a b c d e");
    // From then on they stay.
    assert_eq!(machine.by_cpu(&equal("e d c b")), "b c d e");
    assert_eq!(machine.by_cpu(&equal("a b c d e")), "b c d e a");
}

/// Numbers that look random, the same ones in each run.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        // The generator of Knuth. Its high bits are the good ones.
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (self.0 >> 33) % limit
    }
}

#[test]
fn no_program_below_a_line_is_clearly_larger() {
    let mut random = Random(1);
    let mut machine = Machine::new();
    let all: Vec<String> = (0..300).map(|number| format!("p{number}")).collect();
    for _ in 0..1_000 {
        // Small ones, so that many are about equal. Some programs are missing each time.
        let mut programs = Vec::new();
        for name in &all {
            if random.below(20) > 0 {
                programs.push((name.as_str(), random.below(33), 1 << random.below(40)));
            }
        }
        // A few large ones that are close to each other.
        for _ in 0..8 {
            let one = random.below(programs.len() as u64) as usize;
            let memory = (1 << 41) + random.below(1 << 40);
            programs[one] = (programs[one].0, 100 + random.below(400), memory);
        }
        let (by_cpu, by_memory) = machine.step(&programs);
        assert_eq!((by_cpu.len(), by_memory.len()), (5, 5));
        for line in 0..5 {
            for (name, cpu, memory) in &programs {
                if !names(&by_cpu[..=line]).contains(name) {
                    let shown = (by_cpu[line].cpu_percent * 100.0).round() as u64;
                    assert!(*cpu < shown + 100, "line {line}");
                }
                if !names(&by_memory[..=line]).contains(name) {
                    let shown = by_memory[line].memory_bytes;
                    assert!(memory * 10 < shown * 11, "line {line}");
                }
            }
        }
    }
}

/// An agent that takes a sample each second, up to 20 ms late. The first pass is before the first
/// sample.
struct Run {
    list: ProgramList,
    random: Random,
    now: Moment,
    late_ms: u64,
    seconds: u64,
    /// The second of each pass, with its boot clock and its awake clock.
    passes: Vec<(u64, u64, u64)>,
    works: bool,
}

/// The seconds of the two passes that a list comes from, or why there is none.
type Answer = Result<(u64, u64), Reason>;

impl Run {
    /// At the end of the second 8. The next pass is due at 11.
    fn new(seed: u64) -> Self {
        let mut run = Self {
            list: new_list(),
            random: Random(seed),
            now: at(0),
            late_ms: 0,
            seconds: 0,
            passes: Vec::new(),
            works: true,
        };
        assert_eq!(run.sample(), Err(Reason::NO_WINDOW));
        run.expect(1..=5, Ok((0, 1)));
        run.expect(6..=8, Ok((1, 6)));
        run
    }

    fn pass_time(&mut self, ms: u64, is_awake: bool) {
        self.now.unix_ms += ms;
        self.now.clocks.boot_ms += ms;
        if is_awake {
            self.now.clocks.awake_ms += ms;
        }
    }

    /// Goes on by so many seconds without a sample, up to 20 ms late.
    fn wait(&mut self, seconds: u64) {
        let late_ms = self.random.below(21);
        self.pass_time(seconds * 1_000 + late_ms - self.late_ms, true);
        self.late_ms = late_ms;
        self.seconds += seconds;
    }

    fn sample(&mut self) -> Answer {
        let now = self.now;
        let (seconds, works, passes) = (self.seconds, self.works, &mut self.passes);
        let programs = self.list.sample(now, true, || {
            passes.push((seconds, now.clocks.boot_ms, now.clocks.awake_ms));
            pass(vec![process(1, 1, "example", 0, 1)]).filter(|_| works)
        });
        match programs {
            Programs::Measured {
                window_start_unix_ms,
                observed_at_unix_ms,
                by_cpu,
                ..
            } => {
                assert_eq!(names(&by_cpu), ["example"]);
                // Exactly one pass has this age, and exactly one was so long before it.
                let boot_ms = now.clocks.boot_ms - (now.unix_ms - observed_at_unix_ms);
                let end = self.passes.iter().find(|pass| pass.1 == boot_ms).unwrap();
                let awake_ms = end.2 - (observed_at_unix_ms - window_start_unix_ms);
                let start = self.passes.iter().find(|pass| pass.2 == awake_ms).unwrap();
                Ok((start.0, end.0))
            }
            Programs::Unavailable {
                attempted_at_unix_ms,
                reason,
                ..
            } => {
                let age = now.clocks.boot_ms - self.passes.last().unwrap().1;
                assert_eq!(now.unix_ms - attempted_at_unix_ms, age);
                Err(reason)
            }
        }
    }

    /// Takes the samples of these seconds.
    fn expect(&mut self, seconds: std::ops::RangeInclusive<u64>, answer: Answer) {
        for second in seconds {
            self.wait(second - self.seconds);
            assert_eq!(self.sample(), answer, "second {second}");
        }
    }

    /// In which seconds the passes were.
    fn tries(&self) -> Vec<u64> {
        self.passes.iter().map(|pass| pass.0).collect()
    }
}

/// Plays one case several times, each time with other delays.
fn play(case: impl Fn(Run)) {
    (0..50).map(Run::new).for_each(case);
}

#[test]
fn a_new_list_comes_every_five_seconds() {
    play(|mut run| {
        run.expect(9..=10, Ok((1, 6)));
        for pass in (11..=996).step_by(5) {
            run.expect(pass..=pass + 4, Ok((pass - 5, pass)));
        }
        assert!(
            run.tries()
                .into_iter()
                .eq([0].into_iter().chain((1..=996).step_by(5)))
        );
    });
}

#[test]
fn up_to_three_failed_passes_only_make_the_window_longer() {
    for failed in 1..=3 {
        play(|mut run| {
            run.expect(9..=10, Ok((1, 6)));
            run.works = false;
            run.expect(11..=10 + failed, Ok((1, 6)));
            run.works = true;
            let good = 11 + failed;
            run.expect(good..=good + 4, Ok((6, good)));
            run.expect(good + 5..=good + 9, Ok((good, good + 5)));
            // It begins to count again.
            run.works = false;
            run.expect(good + 10..=good + 9 + failed, Ok((good, good + 5)));
            run.works = true;
            let last = good + 10 + failed;
            run.expect(last..=last, Ok((good + 5, last)));
        });
    }
}

#[test]
fn a_source_that_goes_on_failing_is_tried_every_five_seconds() {
    play(|mut run| {
        run.expect(9..=10, Ok((1, 6)));
        run.works = false;
        run.expect(11..=15, Ok((1, 6)));
        // At this second the list is 10 s old, a little more or a little less.
        run.wait(1);
        let _ = run.sample();
        run.expect(17..=60, Err(Reason::READ_FAILED));
        let tries = [0, 1, 6, 11, 12, 13, 14, 19, 24, 29, 34, 39, 44, 49, 54, 59];
        assert_eq!(run.tries(), tries);
        run.works = true;
        run.expect(61..=63, Err(Reason::READ_FAILED));
        run.expect(64..=64, Err(Reason::NO_WINDOW));
        run.expect(65..=69, Ok((64, 65)));
        run.expect(70..=70, Ok((65, 70)));
        // The failures from before do not count any more.
        run.works = false;
        run.expect(71..=77, Ok((65, 70)));
        run.works = true;
        run.expect(78..=78, Ok((70, 78)));
    });
}

/// A source that fails from the start, and one that fails after a pass without a window.
#[test]
fn a_failure_before_the_first_list_is_also_tried_again_soon() {
    let mut list = new_list();
    let mut tries = Vec::new();
    let mut sample = |second: u64, works| {
        let programs = list.sample(at(second * 1_000), true, || {
            tries.push(second);
            pass(Vec::new()).filter(|_| works)
        });
        lists(programs).map(|_| ())
    };
    let failed = Err(Reason::READ_FAILED);
    for second in 0..=7 {
        assert_eq!(sample(second, false), failed);
    }
    assert_eq!(sample(8, true), Err(Reason::NO_WINDOW));
    for second in 9..=16 {
        assert_eq!(sample(second, false), failed);
    }
    assert_eq!(sample(17, true), Ok(()));
    assert_eq!(tries, [0, 1, 2, 3, 8, 9, 10, 11, 12, 17]);
}

#[test]
fn after_a_long_gap_the_first_sample_has_no_list() {
    let gaps: [fn(&mut Run); 2] = [
        // The computer slept.
        |run| run.pass_time(HOUR as u64, false),
        // A long pause.
        |run| run.pass_time(60_000, true),
    ];
    for gap in gaps {
        play(|mut run| {
            gap(&mut run);
            run.expect(9..=9, Err(Reason::NO_WINDOW));
            run.expect(10..=14, Ok((9, 10)));
            run.expect(15..=15, Ok((10, 15)));
        });
    }
}

/// The old list is not too old yet, but no window goes over a sleep.
#[test]
fn a_short_sleep_costs_a_window_and_not_the_list() {
    play(|mut run| {
        run.pass_time(4_000, false);
        run.expect(9..=9, Ok((1, 6)));
        run.expect(10..=14, Ok((9, 10)));
        run.expect(15..=15, Ok((10, 15)));
    });
}

#[test]
fn a_pause_of_eight_seconds_can_end_both_ways() {
    play(|mut run| {
        run.expect(9..=10, Ok((1, 6)));
        run.expect(11..=11, Ok((6, 11)));
        run.expect(19..=23, Ok((11, 19)));
        run.expect(24..=27, Ok((19, 24)));
        // The last pass was 4 s before this pause.
        run.expect(28..=28, Ok((19, 24)));
        run.expect(36..=36, Err(Reason::NO_WINDOW));
        run.expect(37..=41, Ok((36, 37)));
    });
}

#[test]
fn nobody_can_change_the_age_of_a_list_with_the_wall_clock() {
    for step in [HOUR, -HOUR] {
        play(|mut run| {
            run.now.unix_ms = run.now.unix_ms.checked_add_signed(step).unwrap();
            run.expect(9..=10, Ok((1, 6)));
            // This pass has no window.
            run.expect(11..=11, Ok((1, 6)));
            run.expect(12..=16, Ok((11, 12)));
            run.expect(17..=17, Ok((12, 17)));
        });
    }
}

#[test]
fn a_list_is_at_most_ten_seconds_old() {
    let after = |ms: u64| {
        let mut list = new_list();
        list.sample(at(0), true, || pass(Vec::new()));
        list.sample(at(1_000), true, || pass(Vec::new()));
        list.sample(at(6_000), true, || None);
        list.sample(at(1_000 + ms), true, || None)
    };
    let expected = Programs::Measured {
        source: Source::MACOS_LIBPROC,
        scope: Scope::ACCOUNT,
        window_start_unix_ms: at(0).unix_ms,
        observed_at_unix_ms: at(1_000).unix_ms,
        by_cpu: Vec::new(),
        by_memory: Vec::new(),
    };
    assert_eq!(after(10_000), expected);
    let expected = Programs::Unavailable {
        source: Source::MACOS_LIBPROC,
        attempted_at_unix_ms: at(11_001).unix_ms,
        reason: Reason::READ_FAILED,
    };
    assert_eq!(after(10_001), expected);
}

#[test]
fn a_pass_that_took_too_long_has_failed() {
    let after = |took| {
        let mut list = new_list();
        list.sample(at(0), true, || pass(Vec::new()));
        let slow = |pass| Pass {
            took: Duration::from_millis(took),
            ..pass
        };
        let programs = list.sample(at(1_000), true, || pass(Vec::new()).map(slow));
        lists(programs).map(|_| ())
    };
    assert_eq!(after(100), Ok(()));
    assert_eq!(after(101), Err(Reason::READ_FAILED));
}

#[test]
fn a_list_that_nobody_wants_is_forgotten_and_nothing_is_read() {
    let mut run = Run::new(1);
    for second in 9..20 {
        run.wait(1);
        let now = run.now;
        let programs = run
            .list
            .sample(now, false, || panic!("nobody asked for it"));
        let expected = Programs::Unavailable {
            source: Source::MACOS_LIBPROC,
            attempted_at_unix_ms: now.unix_ms,
            reason: Reason::SWITCHED_OFF,
        };
        assert_eq!(programs, expected, "{second}");
    }
    run.expect(20..=20, Err(Reason::NO_WINDOW));
    run.expect(21..=25, Ok((20, 21)));
}

/// The lines of an old list say nothing about the machine after a gap.
#[test]
fn after_a_gap_the_list_is_in_plain_order() {
    let list_after = |gap: &dyn Fn(&mut Machine)| {
        let mut machine = Machine::new();
        assert_eq!(machine.by_cpu(&[("a", 200), ("b", 100)]), "a b");
        gap(&mut machine);
        machine.by_cpu(&[("a", 100), ("b", 150)])
    };
    assert_eq!(list_after(&|_| ()), "a b");
    let long_pause = |machine: &mut Machine| {
        machine.steps += 10;
        let none = machine.try_step(&[("a", 0, 1), ("b", 0, 1)]);
        assert_eq!(none, Err(Reason::NO_WINDOW));
    };
    assert_eq!(list_after(&long_pause), "b a");
    let switched_off = |machine: &mut Machine| {
        let now = at(machine.steps * 5_000);
        machine.list.sample(now, false, || None);
        let none = machine.try_step(&[("a", 0, 1), ("b", 0, 1)]);
        assert_eq!(none, Err(Reason::NO_WINDOW));
    };
    assert_eq!(list_after(&switched_off), "b a");
    // A failed pass is no gap.
    let failed = |machine: &mut Machine| {
        let now = at(machine.steps * 5_000 - 4_000);
        assert!(lists(machine.list.sample(now, true, || None)).is_ok());
    };
    assert_eq!(list_after(&failed), "a b");
}

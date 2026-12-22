use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;
use std::time::{Duration, Instant};
use t3th3r_proto::v2::{Collected, Collector, SAMPLE_INTERVAL, Snapshot, VERSION, schema, unix_ms};

const MAX_SAMPLES: u16 = 3600;
const USAGE: &str = "Usage: t3th3r agent --once --json
       t3th3r agent --count N --json  (1 to 3600 samples)
       t3th3r schema";
#[cfg(windows)]
const MARK_USAGE: &str =
    "       t3th3r agent --once --json --on-mark  (Windows observer pipes only)";
const NO_OUTPUT: &str = "Could not write output.";

#[cfg(target_os = "linux")]
use t3th3r_collect_linux::LinuxCollector as NativeCollector;
#[cfg(target_os = "macos")]
use t3th3r_collect_macos::MacosCollector as NativeCollector;
#[cfg(target_os = "windows")]
use t3th3r_collect_windows::WindowsCollector as NativeCollector;

fn sample_count(options: &[OsString]) -> Option<u16> {
    let raw = match options {
        [a, b] if (a == "--once" && b == "--json") || (a == "--json" && b == "--once") => {
            return Some(1);
        }
        [flag, n, format] | [format, flag, n] if flag == "--count" && format == "--json" => n,
        _ => return None,
    };
    let digits = raw.to_str()?;
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits
        .parse()
        .ok()
        .filter(|n| (1..=MAX_SAMPLES).contains(n))
}

fn write_json(mut out: impl Write, value: &impl serde::Serialize) -> Result<(), &'static str> {
    serde_json::to_writer(&mut out, value)
        .map_err(io::Error::from)
        .and_then(|()| out.write_all(b"\n"))
        .and_then(|()| out.flush())
        .map_err(|_| NO_OUTPUT)
}

/// One start of the agent.
struct Run {
    id: String,
    samples: u64,
}

impl Run {
    fn start() -> Result<Self, &'static str> {
        let mut id = [0; 16];
        getrandom::fill(&mut id).map_err(|_| "Could not get random numbers from the system.")?;
        Ok(Self {
            id: id.map(|byte| format!("{byte:02x}")).concat(),
            samples: 0,
        })
    }

    /// Adds to a sample what does not depend on the system.
    fn snapshot<C: Collector>(
        &mut self,
        collector: &C,
        sample: Collected,
    ) -> Result<Snapshot, &'static str> {
        let clocks = collector
            .clocks()
            .ok_or("Could not read the system clocks.")?;
        self.samples += 1;
        Ok(Snapshot {
            version: VERSION,
            agent_version: env!("CARGO_PKG_VERSION").into(),
            platform: C::PLATFORM,
            run_id: self.id.clone(),
            seq: self.samples,
            taken_at_unix_ms: unix_ms(),
            boot_ms: clocks.boot_ms,
            awake_ms: clocks.awake_ms,
            device: sample.device,
            metrics: sample.metrics,
            gpus: sample.gpus,
        })
    }
}

fn sample_delay(elapsed: Duration) -> Duration {
    // Rate collectors already wait for their window. A platform without
    // collectors returns immediately and still needs pacing.
    SAMPLE_INTERVAL.saturating_sub(elapsed)
}

fn wait_for_next_sample(start: Instant) {
    let delay = sample_delay(start.elapsed());
    if !delay.is_zero() {
        std::thread::sleep(delay);
    }
}

fn write_samples(
    mut out: impl Write,
    count: u16,
    collector: &impl Collector,
    mut pace: impl FnMut(Instant),
) -> Result<(), &'static str> {
    let mut run = Run::start()?;
    for index in 0..count {
        let start = Instant::now();
        let sample = collector.collect();
        write_json(&mut out, &run.snapshot(collector, sample)?)?;
        if index + 1 < count {
            pace(start);
        }
    }
    Ok(())
}

fn usage_error() -> ExitCode {
    eprintln!("{USAGE}");
    #[cfg(windows)]
    eprintln!("{MARK_USAGE}");
    ExitCode::from(2)
}

// Only the observer mode reads stdin. Its one worker may be blocked in an OS
// pipe read at expiry. The one-shot process then exits without taking a sample.
#[cfg(any(windows, test))]
fn wait_for_mark(
    input: impl io::Read + Send + 'static,
    mut ready: impl Write,
    timeout: Duration,
) -> io::Result<()> {
    use std::io::Read;
    use std::sync::mpsc;

    let (send, receive) = mpsc::channel();
    std::thread::Builder::new().spawn(move || {
        let mut command = Vec::new();
        // Require exactly one trigger followed by EOF. Never parse a supplied
        // time, a duration or any of the observer's terminal input.
        if input.take(2).read_to_end(&mut command).is_ok() && command == b"G" {
            let _ = send.send(());
        }
    })?;
    ready.write_all(b"ready\n")?;
    ready.flush()?;
    let started = Instant::now();
    if receive.recv_timeout(timeout).is_err() || started.elapsed() >= timeout {
        return Err(io::Error::other("missing, invalid or expired mark"));
    }
    Ok(())
}

fn main() -> ExitCode {
    // Four arguments are supported. Keep one extra to reject trailing input
    // without echoing arbitrary arguments or interpreting them as paths.
    let args: Vec<_> = std::env::args_os().skip(1).take(5).collect();
    let result = match args.as_slice() {
        #[cfg(windows)]
        [mode, once, json, mark]
            if mode == "agent" && once == "--once" && json == "--json" && mark == "--on-mark" =>
        {
            use std::io::IsTerminal;
            if io::stdin().is_terminal() || io::stderr().is_terminal() || io::stdout().is_terminal()
            {
                return usage_error();
            }
            let collector = NativeCollector::default();
            let Ok(sample) = collector.collect_after(|| {
                wait_for_mark(io::stdin(), io::stderr(), Duration::from_secs(60))
            }) else {
                return ExitCode::FAILURE;
            };
            Run::start().and_then(|mut run| {
                write_json(io::stdout().lock(), &run.snapshot(&collector, sample)?)
            })
        }
        [mode, options @ ..] if mode == "agent" => {
            let Some(count) = sample_count(options) else {
                return usage_error();
            };
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            {
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                let collector = NativeCollector::default();
                #[cfg(not(any(target_os = "macos", target_os = "windows")))]
                let collector = NativeCollector;
                write_samples(io::stdout().lock(), count, &collector, wait_for_next_sample)
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
            {
                eprintln!("Agent mode is unavailable on this platform.");
                return ExitCode::FAILURE;
            }
        }
        [mode] if mode == "schema" => write_json(io::stdout().lock(), &schema()),
        [flag] if flag == "--help" || flag == "-h" => {
            #[cfg(windows)]
            let usage = format!("{USAGE}\n{MARK_USAGE}");
            #[cfg(not(windows))]
            let usage = USAGE;
            writeln!(io::stdout().lock(), "{usage}").map_err(|_| NO_OUTPUT)
        }
        [mode] if mode == "hub" => {
            eprintln!("Hub mode is planned for M2.");
            return ExitCode::from(2);
        }
        _ => return usage_error(),
    };
    if let Err(problem) = result {
        eprintln!("{problem}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use t3th3r_proto::v2::{Clocks, Platform, violations};

    #[test]
    fn observer_requires_only_one_trigger_and_eof() {
        for input in [b"G".as_slice(), b"", b"g", b"GG", b"G\n", b"1234"] {
            let mut ready = Vec::new();
            let result = wait_for_mark(input, &mut ready, Duration::from_secs(2));
            assert_eq!(ready, b"ready\n");
            assert_eq!(result.is_ok(), input == b"G");
        }
        assert!(
            wait_for_mark(
                b"G".as_slice(),
                &mut [] as &mut [u8],
                Duration::from_secs(2)
            )
            .is_err()
        );
    }

    #[test]
    fn observer_times_out_even_if_a_writer_keeps_the_pipe_open() {
        struct Stalled(std::sync::mpsc::Receiver<()>);
        impl io::Read for Stalled {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                let _ = self.0.recv_timeout(Duration::from_secs(2));
                Ok(0)
            }
        }
        let (release, blocked) = std::sync::mpsc::channel();
        let started = Instant::now();
        assert!(wait_for_mark(Stalled(blocked), io::sink(), Duration::from_millis(10)).is_err());
        drop(release);
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn counts_are_bounded_unsigned_decimal_and_flags_are_exclusive() {
        let parse = |n: &str| sample_count(&["--count".into(), n.into(), "--json".into()]);
        assert_eq!(parse("1"), Some(1));
        assert_eq!(parse("3600"), Some(MAX_SAMPLES));
        for invalid in [
            "", "0", "3601", "65536", "-1", "+1", " 1", "1.0", "1e2", "0xA",
        ] {
            assert_eq!(parse(invalid), None);
        }
        assert_eq!(
            sample_count(&["--json".into(), "--count".into(), "2".into()]),
            Some(2)
        );
        assert_eq!(
            sample_count(&["--once".into(), "--count".into(), "2".into()]),
            None
        );
    }

    #[test]
    fn only_the_unspent_part_of_each_interval_is_waited() {
        assert_eq!(sample_delay(Duration::ZERO), Duration::from_secs(1));
        assert_eq!(
            sample_delay(Duration::from_millis(800)),
            Duration::from_millis(200)
        );
        assert_eq!(sample_delay(Duration::from_secs(1)), Duration::ZERO);
        assert_eq!(sample_delay(Duration::from_secs(2)), Duration::ZERO);
    }

    #[derive(Default)]
    struct Probe {
        clocks: Option<Clocks>,
        reads: Cell<usize>,
        flushes: Cell<usize>,
        written: RefCell<Vec<u8>>,
    }

    impl Probe {
        fn new() -> Self {
            let clocks = Clocks {
                boot_ms: 5_000,
                awake_ms: 3_000,
            };
            Self {
                clocks: Some(clocks),
                ..Self::default()
            }
        }
    }

    impl Collector for Probe {
        const PLATFORM: Platform = Platform::Linux;

        fn clocks(&self) -> Option<Clocks> {
            // Between the end of the sample and its output.
            assert_eq!(self.reads.get(), self.flushes.get() + 1);
            self.clocks
        }

        fn collect(&self) -> Collected {
            assert_eq!(self.reads.get(), self.flushes.get());
            self.reads.set(self.reads.get() + 1);
            Collected::default()
        }
    }

    impl Write for &Probe {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.written.borrow_mut().write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.flushes.set(self.flushes.get() + 1);
            Ok(())
        }
    }

    #[test]
    fn flushes_each_fresh_sample_and_never_waits_after_the_last() {
        let probe = Probe::new();
        let mut waits = 0;
        write_samples(&probe, 3, &probe, |_| {
            waits += 1;
            assert_eq!(waits, probe.flushes.get());
        })
        .unwrap();
        assert_eq!(probe.reads.get(), 3);
        assert_eq!(probe.flushes.get(), 3);
        assert_eq!(waits, 2);
    }

    #[test]
    fn samples_of_one_run_share_an_id_and_count_from_one() {
        let ids = [3, 1].map(|count| {
            let probe = Probe::new();
            let start = unix_ms();
            write_samples(&probe, count, &probe, |_| ()).unwrap();
            let written = probe.written.borrow();
            let lines = written.split_inclusive(|&byte| byte == b'\n');
            let snapshots: Vec<_> = lines.map(|line| Snapshot::read(line).unwrap()).collect();
            assert_eq!(snapshots.len(), usize::from(count));
            for (seq, snapshot) in (1..).zip(&snapshots) {
                assert_eq!(violations(snapshot), [""; 0]);
                assert_eq!(snapshot.seq, seq);
                assert_eq!(snapshot.run_id, snapshots[0].run_id);
                assert_eq!(snapshot.platform, Platform::Linux);
                assert_eq!((snapshot.boot_ms, snapshot.awake_ms), (5_000, 3_000));
                assert!((start..=unix_ms()).contains(&snapshot.taken_at_unix_ms));
            }
            snapshots[0].run_id.clone()
        });
        for id in &ids {
            assert_eq!(id.len(), 32);
            assert!(id.bytes().all(|digit| b"0123456789abcdef".contains(&digit)));
        }
        assert_ne!(ids[0], ids[1]);
    }

    #[test]
    fn a_failed_clock_prints_no_snapshot() {
        let probe = Probe::default();
        let result = write_samples(&probe, 2, &probe, |_| panic!("unexpected wait"));
        assert_eq!(result, Err("Could not read the system clocks."));
        assert_eq!(probe.reads.get(), 1);
        assert!(probe.written.borrow().is_empty());
    }

    #[test]
    fn stops_on_a_closed_output_without_another_sample_or_wait() {
        let probe = Probe::new();
        let sink: &mut [u8] = &mut [];
        let result = write_samples(sink, MAX_SAMPLES, &probe, |_| panic!("unexpected wait"));
        assert_eq!(result, Err("Could not write output."));
        assert_eq!(probe.reads.get(), 1);
    }
}

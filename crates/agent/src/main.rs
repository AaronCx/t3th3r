use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;
use std::time::{Duration, Instant};
use t3th3r_proto::v1;

#[cfg(any(all(windows, target_arch = "x86_64"), test))]
mod nvidia;

const MAX_SAMPLES: u16 = 3600;
const USAGE: &str = "Usage: t3th3r agent --once --json
       t3th3r agent --count N --json  (1 to 3600 samples)
       t3th3r schema
       t3th3r schema --nvidia";
#[cfg(windows)]
const MARK_USAGE: &str =
    "       t3th3r agent --once --json --on-mark  (Windows observer pipes only)";
#[cfg(all(windows, target_arch = "x86_64"))]
const NVIDIA_USAGE: &str =
    "       t3th3r agent --nvidia --once --json  (separate report, may wake a GPU)";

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

fn write_json(mut out: impl Write, value: &impl serde::Serialize) -> io::Result<()> {
    serde_json::to_writer(&mut out, value)?;
    out.write_all(b"\n")?;
    out.flush()
}

fn sample_delay(elapsed: Duration) -> Duration {
    // Rate collectors already wait for their window. A missing counter or
    // unsupported platform can return immediately and still needs pacing.
    v1::SAMPLE_INTERVAL.saturating_sub(elapsed)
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
    collector: &impl v1::Collector,
    mut pace: impl FnMut(Instant),
) -> io::Result<()> {
    for index in 0..count {
        let start = Instant::now();
        write_json(&mut out, &collector.collect())?;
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
    #[cfg(all(windows, target_arch = "x86_64"))]
    eprintln!("{NVIDIA_USAGE}");
    ExitCode::from(2)
}

// The observer's one worker may be blocked in an OS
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
        #[cfg(all(windows, target_arch = "x86_64"))]
        [flag] if flag == "--nvidia-worker" => return nvidia::worker(),
        #[cfg(all(windows, target_arch = "x86_64"))]
        [mode, vendor, once, json]
            if mode == "agent" && vendor == "--nvidia" && once == "--once" && json == "--json" =>
        {
            let Some(report) = nvidia::once() else {
                return ExitCode::FAILURE;
            };
            write_json(io::stdout().lock(), &report)
        }
        #[cfg(windows)]
        [mode, once, json, mark]
            if mode == "agent" && once == "--once" && json == "--json" && mark == "--on-mark" =>
        {
            use std::io::IsTerminal;
            if io::stdin().is_terminal() || io::stderr().is_terminal() || io::stdout().is_terminal()
            {
                return usage_error();
            }
            let Ok(snapshot) = NativeCollector.collect_after(|| {
                wait_for_mark(io::stdin(), io::stderr(), Duration::from_secs(60))
            }) else {
                return ExitCode::FAILURE;
            };
            write_json(io::stdout().lock(), &snapshot)
        }
        [mode, options @ ..] if mode == "agent" => {
            let Some(count) = sample_count(options) else {
                return usage_error();
            };
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            {
                #[cfg(target_os = "macos")]
                let collector = NativeCollector::default();
                #[cfg(not(target_os = "macos"))]
                let collector = NativeCollector;
                write_samples(io::stdout().lock(), count, &collector, wait_for_next_sample)
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
            {
                eprintln!("Agent mode is unavailable on this platform.");
                return ExitCode::FAILURE;
            }
        }
        [mode] if mode == "schema" => write_json(io::stdout().lock(), &v1::schema()),
        [mode, vendor] if mode == "schema" && vendor == "--nvidia" => {
            write_json(io::stdout().lock(), &t3th3r_proto::nvidia::schema())
        }
        [flag] if flag == "--help" || flag == "-h" => {
            #[cfg(windows)]
            let usage = format!("{USAGE}\n{MARK_USAGE}");
            #[cfg(all(windows, target_arch = "x86_64"))]
            let usage = format!("{usage}\n{NVIDIA_USAGE}");
            #[cfg(not(windows))]
            let usage = USAGE;
            writeln!(io::stdout().lock(), "{usage}")
        }
        [mode] if mode == "hub" => {
            eprintln!("Hub mode is planned for M2.");
            return ExitCode::from(2);
        }
        _ => return usage_error(),
    };
    if result.is_err() {
        eprintln!("Could not write output.");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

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
        reads: Cell<usize>,
        flushes: Cell<usize>,
    }

    impl v1::Collector for Probe {
        fn collect(&self) -> v1::Snapshot {
            assert_eq!(self.reads.get(), self.flushes.get());
            self.reads.set(self.reads.get() + 1);
            v1::Snapshot::new(v1::Platform::Linux)
        }
    }

    impl Write for &Probe {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            self.flushes.set(self.flushes.get() + 1);
            Ok(())
        }
    }

    #[test]
    fn flushes_each_fresh_sample_and_never_waits_after_the_last() {
        let probe = Probe::default();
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
    fn stops_on_a_closed_output_without_another_sample_or_wait() {
        let probe = Probe::default();
        let sink: &mut [u8] = &mut [];
        let result = write_samples(sink, MAX_SAMPLES, &probe, |_| panic!("unexpected wait"));
        assert!(result.is_err());
        assert_eq!(probe.reads.get(), 1);
    }
}

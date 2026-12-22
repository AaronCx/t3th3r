use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;
use std::time::Instant;
use t3th3r_proto::v2::{Collector, schema};

#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
mod background;
mod sampling;

const MAX_SAMPLES: u16 = 3600;
const USAGE: &str = "Usage: t3th3r agent --once --json
       t3th3r agent --count N --json  (1 to 3600 samples)
       t3th3r agent run
       t3th3r agent install
       t3th3r agent uninstall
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

/// Writes one line for each sample.
fn print_samples(
    collector: &mut impl Collector,
    count: u16,
    ready: impl FnOnce(),
) -> Result<(), &'static str> {
    let mut out = io::stdout().lock();
    let print = |event: sampling::Event| match event {
        sampling::Event::Sample(snapshot) => write_json(&mut out, &snapshot),
        _ => Ok(()),
    };
    let numbers = 1..=count.into();
    let wait = std::thread::sleep;
    sampling::run(
        collector,
        numbers,
        ready,
        Instant::now,
        wait,
        || false,
        print,
    )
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
    timeout: std::time::Duration,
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
            let mut collector = NativeCollector::default();
            print_samples(&mut collector, 1, || {
                let timeout = std::time::Duration::from_secs(60);
                if wait_for_mark(io::stdin(), io::stderr(), timeout).is_err() {
                    std::process::exit(1);
                }
            })
        }
        [mode, command]
            if mode == "agent"
                && ["run", "install", "uninstall"]
                    .iter()
                    .any(|name| command == name) =>
        {
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            if command == "run" {
                background::run(background::AGENT, &mut NativeCollector::default())
            } else {
                let done = if command == "install" {
                    background::install::install(background::AGENT)
                } else {
                    background::install::uninstall(background::AGENT)
                };
                match done {
                    Ok(text) => writeln!(io::stdout().lock(), "{text}").map_err(|_| NO_OUTPUT),
                    Err(problem) => {
                        eprintln!("{problem}");
                        return ExitCode::FAILURE;
                    }
                }
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                eprintln!("This command works only on macOS and Windows so far.");
                return ExitCode::from(2);
            }
        }
        [mode, options @ ..] if mode == "agent" => {
            let Some(count) = sample_count(options) else {
                return usage_error();
            };
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            {
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                let mut collector = NativeCollector::default();
                #[cfg(not(any(target_os = "macos", target_os = "windows")))]
                let mut collector = NativeCollector;
                print_samples(&mut collector, count, || ())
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
    use std::time::Duration;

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
    fn every_line_is_flushed_and_a_closed_output_is_an_error() {
        #[derive(Default)]
        struct Output(Vec<u8>, usize);
        impl Write for Output {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                self.0.write(buf)
            }

            fn flush(&mut self) -> io::Result<()> {
                assert!(self.0.ends_with(b"\n"));
                self.1 += 1;
                Ok(())
            }
        }
        let mut out = Output::default();
        for flushed in 1..=2 {
            write_json(&mut out, &[flushed]).unwrap();
            assert_eq!(out.1, flushed);
        }
        assert_eq!(out.0, b"[1]\n[2]\n");
        let closed: &mut [u8] = &mut [];
        assert_eq!(write_json(closed, &1), Err("Could not write output."));
    }
}

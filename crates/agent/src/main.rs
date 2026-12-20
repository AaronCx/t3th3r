use std::io::{self, Write};
use std::process::ExitCode;
use t3th3r_proto::v1;

const USAGE: &str = "Usage: t3th3r agent --once --json\n       t3th3r schema";

#[cfg(target_os = "linux")]
use t3th3r_collect_linux::LinuxCollector as NativeCollector;
#[cfg(target_os = "macos")]
use t3th3r_collect_macos::MacosCollector as NativeCollector;
#[cfg(target_os = "windows")]
use t3th3r_collect_windows::WindowsCollector as NativeCollector;

fn write_json(value: &impl serde::Serialize) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    serde_json::to_writer(&mut stdout, value)?;
    stdout.write_all(b"\n")?;
    stdout.flush()
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    let second = args.next();
    let third = args.next();
    let fourth = args.next();
    // Match without interpreting arbitrary arguments as paths or printing them.
    let result = match (
        first.as_deref(),
        second.as_deref(),
        third.as_deref(),
        fourth,
    ) {
        (Some(mode), Some(a), Some(b), None)
            if mode == "agent"
                && ((a == "--once" && b == "--json") || (a == "--json" && b == "--once")) =>
        {
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            {
                use v1::Collector;
                write_json(&NativeCollector.collect())
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
            {
                eprintln!("Agent mode is unavailable on this platform.");
                return ExitCode::FAILURE;
            }
        }
        (Some(mode), None, None, None) if mode == "schema" => write_json(&v1::schema()),
        (Some(flag), None, None, None) if flag == "--help" || flag == "-h" => {
            writeln!(io::stdout().lock(), "{USAGE}")
        }
        (Some(mode), None, None, None) if mode == "hub" => {
            eprintln!("Hub mode is planned for M2.");
            return ExitCode::from(2);
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    if result.is_err() {
        eprintln!("Could not write output.");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

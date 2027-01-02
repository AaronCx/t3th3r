use std::ffi::OsString;
use std::io::{self, Write};
use std::net::SocketAddrV4;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;
use t3th3r_proto::v2::{Collector, Servers, UsageSource, schema};

#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
mod background;
#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
mod net;
mod sampling;
mod servers;
#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
mod usage;
#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
mod view;
mod visit;

const MAX_SAMPLES: u16 = 3600;
const USAGE: &str = "Usage: t3th3r agent --once --json [--programs] [--servers]
       t3th3r agent --count N --json [--programs]  (1 to 3600 samples)
       t3th3r agent run
       t3th3r agent install
       t3th3r agent uninstall
       t3th3r agent pair URL CODE
       t3th3r agent servers [PORT]
       t3th3r agent servers add PORT
       t3th3r agent servers remove PORT
       t3th3r hub run [--listen IP:PORT]...  (at most 3)
       t3th3r hub install
       t3th3r hub uninstall
       t3th3r hub pair [--may-sleep]
       t3th3r hub pair --viewer [NAME]
       t3th3r hub revoke NAME
       t3th3r hub price [DOLLARS [--from YYYY-MM-DD]]
       t3th3r hub usage forget claude-code [NAME]
       t3th3r hub usage forget codex
       t3th3r status --line [2] [--machine NAME] [--width N] [--tmux]
       t3th3r watch [--scheme NAME]
       t3th3r schema";
#[cfg(windows)]
const MARK_USAGE: &str =
    "       t3th3r agent --once --json --on-mark  (Windows observer pipes only)";
const NO_OUTPUT: &str = "Could not write output.";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const NOT_HERE: &str = "This command works only on macOS and Windows so far.";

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
    digits(raw.to_str()?).filter(|n| (1..=MAX_SAMPLES).contains(n))
}

/// A number without a sign.
fn digits(word: &str) -> Option<u16> {
    if !word.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    word.parse().ok()
}

/// What can follow `agent` for samples in the foreground.
#[derive(Debug, PartialEq)]
struct SampleOptions {
    count: u16,
    programs: bool,
    servers: bool,
}

fn sample_options(options: &[OsString]) -> Option<SampleOptions> {
    let mut options = options.to_vec();
    let programs = take_flag(&mut options, "--programs");
    let servers = take_flag(&mut options, "--servers");
    let count = sample_count(&options)?;
    // Nobody asks the servers again during a series.
    if servers && !options.iter().any(|option| option == "--once") {
        return None;
    }
    Some(SampleOptions {
        count,
        programs,
        servers,
    })
}

/// Takes this option out and says whether it was there. A second one stays, and then it is an unknown option.
fn take_flag(options: &mut Vec<OsString>, flag: &str) -> bool {
    let place = options.iter().position(|option| option == flag);
    place.map(|place| options.remove(place)).is_some()
}

/// A port that a server can have.
fn port(word: &str) -> Option<u16> {
    digits(word).filter(|port| *port > 0)
}

/// What can follow `agent servers`.
#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
#[derive(Debug, PartialEq)]
enum ServersCommand {
    /// At this port, or at the usual ones and those on the list.
    Look(Option<u16>),
    Add(u16),
    Remove(u16),
}

fn servers_command(words: &[OsString]) -> Option<ServersCommand> {
    match words {
        [] => Some(ServersCommand::Look(None)),
        [word] => Some(ServersCommand::Look(Some(port(word.to_str()?)?))),
        [verb, word] if verb == "add" => Some(ServersCommand::Add(port(word.to_str()?)?)),
        [verb, word] if verb == "remove" => Some(ServersCommand::Remove(port(word.to_str()?)?)),
        _ => None,
    }
}

/// What can follow `agent usage`: a file, and how many days Claude Code keeps its sessions. The help says nothing
/// about it, because it is only for readings that somebody saved before the agent could read by itself.
fn usage_command(words: &[OsString]) -> Option<(PathBuf, Option<u16>)> {
    let days = |word: &OsString| digits(word.to_str()?).filter(|days| *days > 0);
    match words {
        [source, verb, file, rest @ ..] if source == "claude-code" && verb == "add" => match rest {
            [] => Some((file.into(), None)),
            [flag, word] if flag == "--keep-days" => Some((file.into(), Some(days(word)?))),
            _ => None,
        },
        _ => None,
    }
}

/// What can follow `hub`.
#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
#[derive(Debug, PartialEq)]
enum HubCommand {
    /// With the addresses to listen on, or none for the normal ones.
    Run(Vec<SocketAddrV4>),
    Install,
    Uninstall,
    Pair {
        /// Whether it is no alert when this machine is silent.
        may_sleep: bool,
    },
    /// With the name that the browser gets.
    PairViewer(Option<String>),
    /// With the name of a machine or a browser.
    Revoke(String),
    ShowPrices,
    SetPrice {
        dollars: String,
        /// The date from which it counts, or none for today.
        from: Option<String>,
    },
    ForgetUsage {
        source: UsageSource,
        /// With the name of a machine, or none for all of them.
        machine: Option<String>,
    },
}

/// A word that is no option. With a - it is rather a wrong one.
fn text(word: &OsString) -> Option<String> {
    let word = word.to_str().filter(|word| !word.starts_with('-'));
    word.map(String::from)
}

fn hub_command(words: &[OsString]) -> Option<HubCommand> {
    let (command, options) = words.split_first()?;
    match (command.to_str()?, options) {
        // At most three addresses, each after its flag.
        ("run", options) if options.len() <= 6 => {
            let address = |option: &[OsString]| match option {
                [flag, address] if flag == "--listen" => address.to_str()?.parse().ok(),
                _ => None,
            };
            let addresses: Option<_> = options.chunks(2).map(address).collect();
            addresses.map(HubCommand::Run)
        }
        ("install", []) => Some(HubCommand::Install),
        ("uninstall", []) => Some(HubCommand::Uninstall),
        ("pair", []) => Some(HubCommand::Pair { may_sleep: false }),
        ("pair", [flag]) if flag == "--may-sleep" => Some(HubCommand::Pair { may_sleep: true }),
        ("pair", [flag]) if flag == "--viewer" => Some(HubCommand::PairViewer(None)),
        ("pair", [flag, name]) if flag == "--viewer" => {
            Some(HubCommand::PairViewer(Some(text(name)?)))
        }
        ("revoke", [name]) => Some(HubCommand::Revoke(name.to_str()?.into())),
        ("price", []) => Some(HubCommand::ShowPrices),
        ("price", [dollars]) => Some(HubCommand::SetPrice {
            dollars: text(dollars)?,
            from: None,
        }),
        ("price", [dollars, flag, date]) if flag == "--from" => Some(HubCommand::SetPrice {
            dollars: text(dollars)?,
            from: Some(text(date)?),
        }),
        ("usage", [verb, source, rest @ ..]) if verb == "forget" => {
            let (source, machine) = match (source.to_str()?, rest) {
                ("claude-code", []) => (UsageSource::ClaudeCode, None),
                ("claude-code", [name]) => (UsageSource::ClaudeCode, Some(name.to_str()?.into())),
                // Its days belong to an account and to no machine.
                ("codex", []) => (UsageSource::Codex, None),
                _ => return None,
            };
            Some(HubCommand::ForgetUsage { source, machine })
        }
        _ => None,
    }
}

/// What can follow `status`, in any order.
fn status_options(words: &[OsString]) -> Option<view::Options> {
    let (mut has_two, mut machine, mut width, mut is_tmux) = (None, None, None, false);
    let mut words = words.iter().peekable();
    while let Some(word) = words.next() {
        match word.to_str()? {
            "--line" if has_two.is_none() => {
                has_two = Some(words.next_if(|word| *word == "2").is_some());
            }
            "--machine" if machine.is_none() => {
                machine = Some(text(words.next()?).filter(|name| !name.is_empty())?);
            }
            "--width" if width.is_none() => width = Some(words.next()?.to_str()?.parse().ok()?),
            "--tmux" if !is_tmux => is_tmux = true,
            _ => return None,
        }
    }
    Some(view::Options {
        has_two: has_two?,
        machine,
        width,
        is_tmux,
    })
}

/// What can follow `watch`: nothing, or a color theme.
fn watch_scheme(words: &[OsString]) -> Option<Option<String>> {
    match words {
        [] => Some(None),
        [flag, name] if flag == "--scheme" => Some(Some(text(name)?)),
        _ => None,
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn run_hub(command: HubCommand) -> ExitCode {
    use background::{HUB, hub, install};
    report(match command {
        HubCommand::Run(listen) => hub::run(listen).map(|never| match never {}),
        HubCommand::Install if cfg!(windows) => {
            eprintln!("The hub runs in the background only on a Mac so far. Use: t3th3r hub run");
            return ExitCode::from(2);
        }
        HubCommand::Install => install::install(HUB),
        HubCommand::Uninstall => install::uninstall(HUB),
        HubCommand::Pair { may_sleep } => hub::pair(may_sleep),
        HubCommand::PairViewer(name) => hub::pair_viewer(name.as_deref().unwrap_or("Browser")),
        HubCommand::Revoke(name) => hub::revoke(&name),
        HubCommand::ShowPrices => hub::prices(),
        HubCommand::SetPrice { dollars, from } => hub::set_price(&dollars, from.as_deref()),
        HubCommand::ForgetUsage { source, machine } => {
            hub::forget_usage(source, machine.as_deref())
        }
    })
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn pair_agent(url: Option<&str>, code: &str) -> ExitCode {
    use background::pair;
    let Some(hub) = url.and_then(pair::hub_address) else {
        eprintln!("Use the address that \"t3th3r hub pair\" prints.");
        return ExitCode::from(2);
    };
    report(pair::pair(hub, code))
}

/// Prints what a command says, or its problem.
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn report(done: Result<String, String>) -> ExitCode {
    let print = |text| writeln!(io::stdout().lock(), "{text}").map_err(|_| NO_OUTPUT.into());
    match done.and_then(print) {
        Ok(()) => ExitCode::SUCCESS,
        Err(problem) => {
            // Both outputs can be closed.
            let _ = writeln!(io::stderr(), "{problem}");
            ExitCode::FAILURE
        }
    }
}

fn write_json(mut out: impl Write, value: &impl serde::Serialize) -> Result<(), &'static str> {
    serde_json::to_writer(&mut out, value)
        .map_err(io::Error::from)
        .and_then(|()| out.write_all(b"\n"))
        .and_then(|()| out.flush())
        .map_err(|_| NO_OUTPUT)
}

/// Writes one line for each sample. `programs` says whether each one gets the list of the programs. `seen` is what
/// the model servers have said, or None if nobody asked them.
fn print_samples(
    mut out: impl Write,
    collector: &mut impl Collector,
    count: u16,
    programs: bool,
    seen: Option<Vec<visit::Seen>>,
    ready: impl FnOnce(),
) -> Result<(), &'static str> {
    let print = |event: sampling::Event| match event {
        sampling::Event::Sample(mut snapshot) => {
            if let Some(seen) = &seen {
                let now = (snapshot.taken_at_unix_ms, snapshot.boot_ms);
                snapshot.servers = Some(Servers::of(seen.iter().map(|one| one.at(now.0, now.1))));
            }
            write_json(&mut out, &snapshot)
        }
        _ => Ok(()),
    };
    let numbers = 1..=count.into();
    let wait = std::thread::sleep;
    sampling::run(
        collector,
        numbers,
        ready,
        (Instant::now, wait),
        || false,
        || programs.then_some(true),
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
    // Eight arguments are supported. Keep one extra to reject trailing input
    // without echoing arbitrary arguments or interpreting them as paths.
    let args: Vec<_> = std::env::args_os().skip(1).take(9).collect();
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
            print_samples(io::stdout().lock(), &mut collector, 1, false, None, || {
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
                background::run()
            } else {
                return report(if command == "install" {
                    background::install::install(background::AGENT)
                } else {
                    background::install::uninstall(background::AGENT)
                });
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                eprintln!("{NOT_HERE}");
                return ExitCode::from(2);
            }
        }
        [mode, command, url, code] if mode == "agent" && command == "pair" => {
            let Some(code) = code.to_str() else {
                return usage_error();
            };
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            return pair_agent(url.to_str(), code);
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                let _ = (url, code);
                eprintln!("{NOT_HERE}");
                return ExitCode::from(2);
            }
        }
        [mode, command, words @ ..] if mode == "agent" && command == "servers" => {
            let Some(command) = servers_command(words) else {
                return usage_error();
            };
            let port = match command {
                ServersCommand::Look(port) => port,
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                ServersCommand::Add(port) => return report(background::ports::add(port)),
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                ServersCommand::Remove(port) => return report(background::ports::remove(port)),
                #[cfg(not(any(target_os = "macos", target_os = "windows")))]
                ServersCommand::Add(_) | ServersCommand::Remove(_) => {
                    eprintln!("{NOT_HERE}");
                    return ExitCode::from(2);
                }
            };
            let (text, is_complete) = servers::look(port);
            let written = writeln!(io::stdout().lock(), "{text}").map_err(|_| NO_OUTPUT);
            if written.is_ok() && !is_complete {
                return ExitCode::FAILURE;
            }
            written
        }
        [mode, command, words @ ..] if mode == "agent" && command == "usage" => {
            let Some((file, keep_days)) = usage_command(words) else {
                return usage_error();
            };
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            return report(background::usage::add(&file, keep_days));
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                let _ = (file, keep_days);
                eprintln!("{NOT_HERE}");
                return ExitCode::from(2);
            }
        }
        [mode, options @ ..] if mode == "agent" => {
            let Some(SampleOptions {
                count,
                programs,
                servers,
            }) = sample_options(options)
            else {
                return usage_error();
            };
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            {
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                let mut collector = NativeCollector::default();
                #[cfg(not(any(target_os = "macos", target_os = "windows")))]
                let mut collector = NativeCollector;
                // First, so that a server that hangs holds up no reading.
                let seen = servers.then(|| {
                    let usual = visit::usual(std::env::home_dir().as_deref());
                    let ports = visit::ports(&usual, &background::ports::added());
                    visit::once(&visit::Native(&collector), ports)
                });
                let out = io::stdout().lock();
                print_samples(out, &mut collector, count, programs, seen, || ())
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
        [mode, words @ ..] if mode == "hub" => {
            let Some(command) = hub_command(words) else {
                return usage_error();
            };
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            return run_hub(command);
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                drop(command);
                eprintln!("{NOT_HERE}");
                return ExitCode::from(2);
            }
        }
        [mode, words @ ..] if mode == "status" => {
            let Some(options) = status_options(words) else {
                return usage_error();
            };
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            return report(view::status_line(&options));
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                drop(options);
                eprintln!("{NOT_HERE}");
                return ExitCode::from(2);
            }
        }
        [mode, words @ ..] if mode == "watch" => {
            let Some(scheme) = watch_scheme(words) else {
                return usage_error();
            };
            #[cfg(target_os = "macos")]
            return view::watch::run(scheme.as_deref());
            #[cfg(not(target_os = "macos"))]
            {
                drop(scheme);
                eprintln!("This command works only on a Mac so far.");
                return ExitCode::from(2);
            }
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
    fn watch_takes_only_the_name_of_a_theme() {
        let of = |words: &[&str]| {
            let words: Vec<_> = words.iter().map(OsString::from).collect();
            watch_scheme(&words)
        };
        assert_eq!(of(&[]), Some(None));
        // Whether there is such a theme is a question for the view.
        assert_eq!(of(&["--scheme", "soft"]), Some(Some("soft".into())));
        for words in [
            &["--scheme"][..],
            &["soft"],
            &["--theme", "soft"],
            &["--scheme", "soft", "lime"],
            &["--scheme", "soft", "--scheme", "lime"],
        ] {
            assert_eq!(of(words), None, "{words:?}");
        }
    }

    #[test]
    fn the_model_servers_have_one_port_or_a_list_that_can_change() {
        use ServersCommand::{Add, Look, Remove};
        let of = |words: &[&str]| {
            let words: Vec<_> = words.iter().map(OsString::from).collect();
            servers_command(&words)
        };
        assert_eq!(of(&[]), Some(Look(None)));
        for (word, port) in [("1", 1), ("11500", 11_500), ("65535", 65_535)] {
            assert_eq!(of(&[word]), Some(Look(Some(port))));
            assert_eq!(of(&["add", word]), Some(Add(port)));
            assert_eq!(of(&["remove", word]), Some(Remove(port)));
        }
        for words in [
            &[""][..],
            &["0"],
            &["65536"],
            &["+1"],
            &["-1"],
            &["1.5"],
            &[" 1"],
            &["localhost:1"],
            &["1", "2"],
            &["1", ""],
            &["add"],
            &["add", "0"],
            &["add", "port"],
            &["add", "1", "2"],
            &["1", "add"],
            &["remove"],
            &["remove", "65536"],
            &["remove", "-1"],
            &["remove", "add", "1"],
            &["Add", "1"],
        ] {
            assert_eq!(of(words), None, "{words:?}");
        }
    }

    #[test]
    fn a_saved_reading_has_a_file_and_a_number_of_days() {
        let of = |words: &[&str]| {
            let words: Vec<_> = words.iter().map(OsString::from).collect();
            usage_command(&words)
        };
        let add = |rest: &[&str]| of(&[&["claude-code", "add", "a b.json"], rest].concat());
        let file = PathBuf::from("a b.json");
        // Without the number no day counts. It is never 30 by itself.
        assert_eq!(add(&[]), Some((file.clone(), None)));
        for (word, days) in [("1", 1), ("30", 30), ("365", 365)] {
            assert_eq!(
                add(&["--keep-days", word]),
                Some((file.clone(), Some(days)))
            );
        }
        for rest in [
            &["--keep-days"][..],
            &["--keep-days", "0"],
            &["--keep-days", "-1"],
            &["--keep-days", "+7"],
            &["--keep-days", "7.5"],
            &["--keep-days", "65536"],
            &["--keep-days", "7", "7"],
            &["--days", "7"],
            &["7"],
            &["other.json", "7"],
        ] {
            assert_eq!(add(rest), None, "{rest:?}");
        }
        for words in [
            &[][..],
            &["claude-code"],
            &["claude-code", "add"],
            &["claude-code", "again", "a.json"],
            &["codex", "add", "a.json"],
            &["add", "a.json"],
        ] {
            assert_eq!(of(words), None, "{words:?}");
        }
    }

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
    fn the_programs_and_the_servers_can_stand_once_at_any_place() {
        let parse = |words: &str| {
            let words: Vec<_> = words.split(' ').map(OsString::from).collect();
            sample_options(&words)
        };
        let of = |count, programs, servers| {
            Some(SampleOptions {
                count,
                programs,
                servers,
            })
        };
        assert_eq!(parse("--once --json"), of(1, false, false));
        for (words, count) in [
            ("--programs --once --json", 1),
            ("--json --programs --once", 1),
            ("--once --json --programs", 1),
            ("--programs --count 7 --json", 7),
            ("--count --programs 7 --json", 7),
            ("--json --count 7 --programs", 7),
        ] {
            assert_eq!(parse(words), of(count, true, false), "{words}");
        }
        for words in [
            "--servers --once --json",
            "--once --servers --json",
            "--json --once --servers",
        ] {
            assert_eq!(parse(words), of(1, false, true), "{words}");
            let both = words.replace("--servers", "--servers --programs");
            assert_eq!(parse(&both), of(1, true, true), "{both}");
            let both = format!("--programs {words}");
            assert_eq!(parse(&both), of(1, true, true), "{both}");
        }
        for invalid in [
            "--servers",
            "--servers --json",
            "--servers --once",
            "--servers --once --json --servers",
            "--servers --programs --once --json --servers",
            "--server --once --json",
            // It would ask the servers only once for all samples.
            "--servers --count 1 --json",
            "--count 1 --json --servers",
            "--count --servers 7 --json",
            "--programs --count 7 --servers --json",
            "--once --count 1 --json --servers",
            "run --servers",
            "--programs",
            "--programs --json",
            "--programs --once",
            "--programs --once --json --programs",
            "--count --programs --json",
            "--program --once --json",
            "run --programs",
        ] {
            assert_eq!(parse(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn the_hub_takes_only_its_own_words() {
        let parse = |words: &str| {
            let words: Vec<_> = words.split_whitespace().map(OsString::from).collect();
            hub_command(&words)
        };
        let run = |addresses: &[&str]| {
            let addresses = addresses.iter().map(|text| text.parse().unwrap());
            Some(HubCommand::Run(addresses.collect()))
        };
        let (one, two, three) = ("127.0.0.1:0", "192.0.2.1:7433", "0.0.0.0:65535");
        assert_eq!(parse("run"), run(&[]));
        assert_eq!(parse(&format!("run --listen {one}")), run(&[one]));
        assert_eq!(
            parse(&format!(
                "run --listen {one} --listen {two} --listen {three}"
            )),
            run(&[one, two, three])
        );
        assert_eq!(parse("install"), Some(HubCommand::Install));
        assert_eq!(parse("uninstall"), Some(HubCommand::Uninstall));
        for (words, may_sleep) in [("pair", false), ("pair --may-sleep", true)] {
            assert_eq!(parse(words), Some(HubCommand::Pair { may_sleep }));
        }
        assert_eq!(parse("pair --viewer"), Some(HubCommand::PairViewer(None)));
        let named = ["pair".into(), "--viewer".into(), "A phone".into()];
        assert_eq!(
            hub_command(&named),
            Some(HubCommand::PairViewer(Some("A phone".into())))
        );
        let name = ["revoke".into(), "A Mac (2)".into()];
        assert_eq!(
            hub_command(&name),
            Some(HubCommand::Revoke("A Mac (2)".into()))
        );
        assert_eq!(parse("price"), Some(HubCommand::ShowPrices));
        for (words, from) in [
            ("price 0.20", None),
            ("price 0.20 --from 2026-01-31", Some("2026-01-31".into())),
        ] {
            let dollars = "0.20".into();
            assert_eq!(parse(words), Some(HubCommand::SetPrice { dollars, from }));
        }
        let forget = |source, machine: Option<&str>| {
            let machine = machine.map(String::from);
            Some(HubCommand::ForgetUsage { source, machine })
        };
        assert_eq!(
            parse("usage forget claude-code"),
            forget(UsageSource::ClaudeCode, None)
        );
        let words = ["usage", "forget", "claude-code", "A Mac (2)"].map(OsString::from);
        assert_eq!(
            hub_command(&words),
            forget(UsageSource::ClaudeCode, Some("A Mac (2)"))
        );
        assert_eq!(
            parse("usage forget codex"),
            forget(UsageSource::Codex, None)
        );
        for invalid in [
            "",
            "synthetic",
            "run --listen",
            "run 127.0.0.1:0",
            "run --listen 127.0.0.1",
            "run --listen 127.0.0.1:65536",
            "run --listen localhost:7433",
            "run --listen [::1]:7433",
            "run --listen 127.0.0.1:0 --listen",
            "run --port 127.0.0.1:0",
            &format!("run {}", "--listen 127.0.0.1:0 ".repeat(4)),
            "install --listen 127.0.0.1:0",
            "uninstall uninstall",
            "pair synthetic",
            "pair synthetic --viewer",
            "pair --viewer --synthetic",
            "pair --viewer A phone",
            "pair --viewer --may-sleep",
            "pair --may-sleep --viewer",
            "pair --may-sleep synthetic",
            "pair --may-sleep --may-sleep",
            "revoke",
            "revoke A Mac",
            "price --from",
            "price --from 2026-01-31",
            "price --from 2026-01-31 0.20",
            "price 0.20 2026-01-31",
            "price 0.20 --from",
            "price 0.20 --from --synthetic",
            "price 0.20 --until 2026-01-31",
            "price 0.20 --from 2026-01-31 0.25",
            "price -0.2",
            "usage",
            "usage claude-code",
            "usage forget",
            "usage forget synthetic",
            "usage forget claude_code",
            "usage forget claude-code A Mac",
            "usage forget codex synthetic",
            "usage forget own-models",
        ] {
            assert_eq!(parse(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn the_options_of_a_line_stand_in_any_order_and_each_once() {
        let parse = |words: &[&str]| {
            let words: Vec<_> = words.iter().map(OsString::from).collect();
            status_options(&words)
        };
        let line = || view::Options::default();
        assert_eq!(parse(&["--line"]), Some(line()));
        let all = view::Options {
            has_two: true,
            machine: Some("Desk (2)".into()),
            width: Some(80),
            is_tmux: true,
        };
        for words in [
            [
                "--line",
                "2",
                "--machine",
                "Desk (2)",
                "--width",
                "80",
                "--tmux",
            ],
            [
                "--tmux",
                "--width",
                "80",
                "--machine",
                "Desk (2)",
                "--line",
                "2",
            ],
            [
                "--machine",
                "Desk (2)",
                "--tmux",
                "--line",
                "2",
                "--width",
                "80",
            ],
        ] {
            assert_eq!(parse(&words).as_ref(), Some(&all), "{words:?}");
        }
        // tmux takes away a part of its width, so this can become less than nothing.
        for (word, number) in [("0", 0), ("-20", -20)] {
            let width = Some(number);
            let expected = view::Options { width, ..line() };
            assert_eq!(parse(&["--width", word, "--line"]), Some(expected));
        }
        let two = view::Options {
            machine: Some("2".into()),
            ..line()
        };
        assert_eq!(parse(&["--machine", "2", "--line"]), Some(two));
        for invalid in [
            &[][..],
            &["line"],
            &["--tmux"],
            &["--line", "1"],
            &["--line", "3"],
            &["--line", "2", "2"],
            &["2", "--line"],
            &["--line", "--line", "2"],
            &["--line", "--tmux", "2"],
            &["--line", "--tmux", "--tmux"],
            &["--line", "--machine"],
            &["--line", "--machine", ""],
            &["--line", "--machine", "--tmux"],
            &["--line", "--machine", "Desk", "Studio"],
            &["--line", "--machine", "Desk", "--machine", "Studio"],
            &["--line", "--width"],
            &["--line", "--width", ""],
            &["--line", "--width", "80%"],
            &["--line", "--width", "1.5"],
            &["--line", "--width", "99999999999999999999"],
            &["--line", "--width", "80", "--width", "80"],
            &["--line", "--color"],
        ] {
            assert_eq!(parse(invalid), None, "{invalid:?}");
        }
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

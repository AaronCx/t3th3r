//! The commands of the hub and of an agent that pairs with it, each time in a home folder of its own.
//! Every hub here listens only on 127.0.0.1, with a port that the system chooses.
#![cfg(any(target_os = "macos", target_os = "windows"))]

#[allow(dead_code)]
#[path = "../../adapters/tests/fake/mod.rs"]
mod fake;
#[cfg(target_os = "macos")]
#[allow(dead_code)]
#[path = "terminal/pty.rs"]
mod pty;
#[cfg(target_os = "macos")]
#[allow(dead_code)]
#[path = "terminal/screen.rs"]
mod screen;

use fake::{FakeServer, answer};
use serde_json::{Value, json};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle, sleep};
use std::time::{Duration, Instant};
use t3th3r_hub::database::{Connection, open, open_and_migrate};
use t3th3r_hub::history::energy::{Day, date_at};
use t3th3r_proto::date::Date;
use t3th3r_proto::v2::unix_ms;

/// Six buckets of one run.
const EXAMPLE: &str = include_str!("../../proto/tests/fixtures/ingest-v2.json");
const LOCAL: &str = "127.0.0.1:0";
const NOT_YET: &str = "The hub has not run yet. Start it first.";
/// Whether the agent of this system lists programs.
const LISTS_PROGRAMS: bool = cfg!(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(windows, target_pointer_width = "64")
));

/// Goes away at the end, also after a failure.
struct Home(PathBuf);

/// The exit code, stdout and stderr of a command.
type Said = (i32, String, String);

fn failed(problem: &str) -> Said {
    (1, String::new(), format!("{problem}\n"))
}

fn said(command: &mut Command) -> Said {
    let output = command.output().unwrap();
    let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
    let code = output.status.code().unwrap();
    (code, text(output.stdout), text(output.stderr))
}

impl Home {
    fn new(test: &str) -> Self {
        let name = format!("t3th3r hub {test} {}", std::process::id());
        let home = Self(std::env::temp_dir().join(name));
        fs::create_dir_all(&home.0).unwrap();
        home
    }

    /// A file in the data folder.
    fn data(&self, file: &str) -> PathBuf {
        let folder = if cfg!(windows) {
            "T3TH3R"
        } else {
            "Library/Application Support/T3TH3R"
        };
        self.0.join(folder).join(file)
    }

    fn command(&self, words: &[&str]) -> Command {
        self.command_of("hub", words)
    }

    fn command_of(&self, role: &str, words: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_t3th3r"));
        command.arg(role).args(words).stdin(Stdio::null());
        command.env("HOME", &self.0).env("LOCALAPPDATA", &self.0);
        // There an agent looks for LM Studio on Windows.
        command.env("USERPROFILE", &self.0);
        command
    }

    fn say(&self, words: &[&str]) -> Said {
        said(&mut self.command(words))
    }

    /// The same without the full path of a home folder. So no command can change anything.
    fn say_without_home(&self, words: &[&str]) -> Said {
        let mut command = self.command(words);
        said(
            command
                .env("HOME", "relative")
                .env("LOCALAPPDATA", "relative"),
        )
    }

    fn start(&self, output: &str, address: &str) -> Running {
        self.spawn(output, self.command(&["run", "--listen", address]))
    }

    /// Starts the paired agent of this home. It asks no model server, because otherwise it would ask the real ones
    /// of this computer.
    fn start_agent(&self, output: &str) -> Running {
        fs::write(self.data("agent.no-servers"), "").unwrap();
        self.spawn(output, self.command_of("agent", &["run"]))
    }

    /// The output goes into a file, because nobody can read a pipe with a time limit.
    fn spawn(&self, output: &str, mut command: Command) -> Running {
        let output = self.0.join(output);
        let file = File::create(&output).unwrap();
        command.stdout(file.try_clone().unwrap()).stderr(file);
        let process = command.spawn().unwrap();
        Running { process, output }
    }

    fn log(&self) -> Vec<String> {
        self.log_of("hub")
    }

    fn log_file(&self, role: &str) -> PathBuf {
        let folder = if cfg!(windows) {
            "T3TH3R/logs"
        } else {
            "Library/Logs/T3TH3R"
        };
        self.0.join(folder).join(format!("{role}.log"))
    }

    /// What the log says, without the times.
    fn log_of(&self, role: &str) -> Vec<String> {
        let text = fs::read_to_string(self.log_file(role)).unwrap_or_default();
        let lines = text.lines().map(|line| line.split_once(' ').unwrap().1);
        lines.map(String::from).collect()
    }

    /// The port of the hub that started last, after so many starts.
    fn port(&self, starts: usize) -> u16 {
        eventually(|| {
            let log = self.log();
            let mut ports = log.iter().filter_map(|line| {
                let port = line.strip_prefix("listening port=")?;
                port.strip_suffix(" tailscale=no")?.parse().ok()
            });
            ports.nth(starts - 1)
        })
    }

    /// Runs `hub pair`, checks all of its text and gives the code.
    fn code(&self, port: u16, is_running: bool) -> String {
        self.code_for(&["pair"], "one machine", port, is_running)
    }

    fn code_for(&self, words: &[&str], whom: &str, port: u16, is_running: bool) -> String {
        let (exit, text, problem) = self.say(words);
        assert_eq!((exit, &*problem), (0, ""));
        let lines: Vec<_> = text.lines().collect();
        let code = lines[0].strip_prefix("Code: ").unwrap();
        let code = code.strip_suffix(&format!(" (for {whom}, valid for 10 minutes)"));
        let code = code.unwrap().to_string();
        assert!(code.len() == 9 && code.as_bytes()[4] == b'-', "{code}");
        let here = "On this machine:     t3th3r agent pair";
        assert_eq!(lines[1], format!("{here} http://127.0.0.1:{port} {code}"));
        // This computer can have Tailscale. Then nobody should see its address in a message.
        let there = "On another machine:  t3th3r agent pair http://100.";
        let end = format!(":{port} {code}");
        let nowhere = "Tailscale was not found, so other machines cannot reach the hub.";
        assert!(lines[2] == nowhere || lines[2].starts_with(there) && lines[2].ends_with(&end));
        let off = ["The hub is not running now."];
        assert_eq!(lines[3..], off[usize::from(is_running)..]);
        code
    }

    /// Pairs an invented machine and gives its token.
    fn token(&self, port: u16, machine: u32, name: &str) -> String {
        self.token_for(&self.code(port, true), port, machine, name)
    }

    fn token_for(&self, code: &str, port: u16, machine: u32, name: &str) -> String {
        let request = json!({"code": code, "node_id": format!("{machine:032x}"), "name": name});
        let (status, body) = ask(port, "POST /v1/pair", "", &request.to_string());
        assert_eq!(status, 200, "{body}");
        let body: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body["name"], name);
        body["token"].as_str().unwrap().into()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A hub or an agent.
struct Running {
    process: Child,
    output: PathBuf,
}

impl Running {
    fn output(&self) -> String {
        fs::read_to_string(&self.output).unwrap()
    }

    /// Waits until it ends by itself, and gives its exit code and its output.
    fn end(mut self) -> (i32, String) {
        let status = eventually(|| self.process.try_wait().unwrap());
        (status.code().unwrap(), self.output())
    }

    fn kill(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.kill();
    }
}

fn eventually<T>(mut look: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(start.elapsed() < Duration::from_secs(60), "it never came");
        sleep(Duration::from_millis(20));
    }
}

/// One request on a connection of its own. Gives the status and the body of the answer.
fn ask(port: u16, line: &str, token: &str, body: &str) -> (u16, String) {
    let (head, body) = ask_for_all(port, &format!("{line} HTTP/1.1"), token, body);
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, body)
}

/// The same with the whole head of the answer. More headers can follow the first line.
fn ask_for_all(port: u16, first: &str, token: &str, body: &str) -> (String, String) {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    let limit = Some(Duration::from_secs(30));
    stream.set_read_timeout(limit).unwrap();
    let length = body.len();
    let request = format!(
        "{first}\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\
         Content-Type: application/json\r\nAuthorization: Bearer {token}\r\n\
         Content-Length: {length}\r\n\r\n{body}"
    );
    stream.write_all(request.as_bytes()).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    (head.into(), body.into())
}

/// Sends the example as another run, so that its six buckets are new.
fn ingest(port: u16, token: &str, run: u32) -> (u16, String) {
    ingest_later(port, token, run, Duration::ZERO)
}

/// The same from a machine whose clock has gone on. With an old clock its newest sample would be old.
fn ingest_later(port: u16, token: &str, run: u32, by: Duration) -> (u16, String) {
    let body = EXAMPLE.replace(&format!("{:032}", 1), &format!("{run:032}"));
    let mut body: Value = serde_json::from_str(&body).unwrap();
    for clock in ["/sent_boot_ms", "/live/boot_ms"] {
        let clock = body.pointer_mut(clock).unwrap();
        *clock = json!(clock.as_u64().unwrap() + by.as_millis() as u64);
    }
    ask(port, "POST /v1/ingest", token, &body.to_string())
}

fn stored() -> (u16, String) {
    (200, r#"{"rejected":0}"#.into())
}

#[test]
fn a_command_before_the_first_start_fails_and_creates_nothing() {
    let home = Home::new("before");
    let both_fail = || {
        for words in [
            &["pair"][..],
            &["pair", "--viewer"],
            &["revoke", "A Mac"],
            &["price"],
            &["price", "0.20"],
            &["usage", "forget", "codex"],
        ] {
            assert_eq!(home.say(words), failed(NOT_YET));
        }
    };
    both_fail();
    assert_eq!(fs::read_dir(&home.0).unwrap().count(), 0);

    // A first start can end when the file is new, or when nothing else than its tables is there.
    let file = home.data("hub.db");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    File::create(&file).unwrap();
    both_fail();
    assert_eq!(fs::metadata(&file).unwrap().len(), 0);
    open_and_migrate(&file).unwrap();
    both_fail();
    assert_eq!(home.log(), [""; 0]);
}

#[test]
fn a_database_that_is_not_usable_ends_every_command() {
    let home = Home::new("database");
    let file = home.data("hub.db");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    File::create(&file).unwrap();
    let db = open_and_migrate(&file).unwrap();
    db.execute_batch("PRAGMA user_version = 1000").unwrap();
    drop(db);
    let newer = "The database belongs to a newer version.";
    let hub = home.start("newer", LOCAL);
    assert_eq!(hub.end(), (1, format!("{newer}\n")));
    let other = failed("The hub has another version. Install it again first.");
    assert_eq!(home.say(&["pair"]), other);
    assert_eq!(home.say(&["pair", "--viewer"]), other);
    assert_eq!(home.say(&["revoke", "A Mac"]), other);
    assert_eq!(home.say(&["price"]), other);
    assert_eq!(home.say(&["usage", "forget", "codex"]), other);
    assert_eq!(home.say(&["price", "0.20"]), other);

    fs::write(&file, "This is not a database. ".repeat(100)).unwrap();
    let broken = "Could not open the database.";
    let hub = home.start("broken", LOCAL);
    assert_eq!(hub.end(), (1, format!("{broken}\n")));
    assert_eq!(home.say(&["pair"]), failed(broken));
    // The system starts an installed hub, so nobody sees its stderr.
    assert_eq!(
        home.log(),
        [format!("error {newer}"), format!("error {broken}")]
    );
}

#[test]
fn a_hub_without_its_address_ends_at_once() {
    let home = Home::new("address");
    let other = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = other.local_addr().unwrap();
    let in_use = format!("Port {} is in use.", address.port());
    let hub = home.start("in use", &address.to_string());
    assert_eq!(hub.end(), (1, format!("{in_use}\n")));

    // This address is only for examples, so no computer has it.
    let foreign = "Could not listen on port 50000. Check the address.";
    let hub = home.start("foreign", "192.0.2.1:50000");
    assert_eq!(hub.end(), (1, format!("{foreign}\n")));
    assert_eq!(
        home.log(),
        [format!("error {in_use}"), format!("error {foreign}")]
    );
    assert_eq!(home.say(&["pair"]), failed(NOT_YET));
}

#[test]
fn the_commands_work_while_the_hub_stores() {
    let home = Home::new("stores");
    let mut hub = home.start("first", LOCAL);
    let port = home.port(1);
    let version = env!("CARGO_PKG_VERSION");
    let started = format!("started version={version} pid={}", hub.process.id());
    let listening = format!("listening port={port} tailscale=no");
    assert_eq!(home.log(), [started, listening]);
    let (status, page) = ask(port, "GET /", "", "");
    assert_eq!(status, 200);
    assert!(page.contains("The hub is running."), "{page}");

    // Nobody has paired yet.
    let nobody = "No machine and no browser has this name.";
    assert_eq!(home.say(&["revoke", "A Mac"]), failed(nobody));

    let first = home.token(port, 1, "A Mac");
    let (is_done, requests) = (AtomicBool::new(false), AtomicU32::new(0));
    let second = thread::scope(|scope| {
        scope.spawn(|| {
            let start = Instant::now();
            // It also ends if a check below fails.
            while !is_done.load(SeqCst) && start.elapsed() < Duration::from_secs(60) {
                let run = requests.fetch_add(1, SeqCst) + 1;
                assert_eq!(ingest(port, &first, run), stored());
                // A real agent waits much longer.
                sleep(Duration::from_millis(5));
            }
        });
        for count in 1.. {
            home.code(port, true);
            if count >= 5 && requests.load(SeqCst) > 5 {
                break;
            }
        }
        let second = home.token(port, 2, "Böses \"PC\"");
        let known = format!("{nobody}\nMachines: A Mac, Böses \"PC\"");
        assert_eq!(home.say(&["revoke", "a mac"]), failed(&known));
        assert_eq!(ingest(port, &second, 1), stored());
        is_done.store(true, SeqCst);
        second
    });
    let requests = requests.into_inner();
    let buckets = || -> u32 {
        let db = open(&home.data("hub.db")).unwrap();
        let query = "SELECT count(*) FROM buckets";
        db.query_row(query, [], |row| row.get(0)).unwrap()
    };
    assert_eq!(buckets(), 6 * (requests + 1));

    // A revoked token stops at once, and the other machine goes on.
    let revoked = "\"Böses \"PC\"\" can no longer send. Its history stays.\n";
    for _ in 0..2 {
        let said = home.say(&["revoke", "Böses \"PC\""]);
        assert_eq!(said, (0, revoked.into(), String::new()));
    }
    // The hub does not read the body, and Windows can lose the answer if there is a long one.
    let refused = (401, r#"{"error":"unauthorized"}"#.into());
    assert_eq!(ask(port, "POST /v1/ingest", &second, "{}"), refused);
    assert_eq!(ingest(port, &first, requests + 1), stored());
    assert_eq!(buckets(), 6 * (requests + 2));

    // A code from the time without a hub works later, and a token survives a kill.
    hub.kill();
    assert_eq!(hub.output(), "");
    let code = home.code(port, false);
    let hub = home.start("second", LOCAL);
    let port = home.port(2);
    assert_eq!(ingest(port, &first, requests + 2), stored());
    let request = json!({"code": code, "node_id": format!("{:032x}", 3), "name": "A Mac"});
    let (status, body) = ask(port, "POST /v1/pair", "", &request.to_string());
    assert_eq!(status, 200);
    let body: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["name"], "A Mac (2)");

    let log = home.log().join("\n");
    assert!(log.ends_with("\npaired"), "{log}");
    let own = fs::read_to_string(home.data("hub.viewer")).unwrap();
    let own = own.lines().nth(2).unwrap();
    for secret in [
        &first,
        &second,
        own,
        &code,
        "Mac",
        "PC",
        "127.0.0.1",
        "http",
    ] {
        assert!(!log.contains(secret), "{secret}");
    }
    assert_eq!(fs::metadata(home.data("hub.lock")).unwrap().len(), 0);
    #[cfg(unix)]
    for file in [
        "hub.db",
        "hub.db-wal",
        "hub.db-shm",
        "hub.lock",
        "hub.viewer",
    ] {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(home.data(file)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{file}");
    }
    drop(hub);
}

#[test]
fn a_terminal_shows_the_fleet_in_one_line() {
    let home = Home::new("line");
    let status = || {
        let mut command = home.command_of("status", &["--line"]);
        command.env_remove("COLUMNS").env_remove("NO_COLOR");
        command
    };
    // Without the codes for the colors.
    let line = || {
        let (code, text, problem) = said(&mut status());
        assert_eq!((code, &*problem), (0, ""));
        let parts = text.split('\u{1b}');
        let parts = parts.map(|part| part.split_once('m').map_or(part, |(_, text)| text));
        parts.collect::<String>()
    };
    // The command waits for less than a second, and a slow computer can need longer for an answer.
    let shows = |expected: &str| eventually(|| (line() == format!("{expected}\n")).then_some(()));
    assert_eq!(line(), "No hub on this computer\n");
    assert_eq!(fs::read_dir(&home.0).unwrap().count(), 0);

    let mut hub = home.start("first", LOCAL);
    let port = home.port(1);
    shows("No machine yet");
    let token = home.token(port, 1, "Desk\u{202e} (2)");
    shows("○ 0 of 1 online │ Desk (2) waiting");
    // On a phone and without colors.
    for (words, expected) in [
        (&[][..], "\u{1b}[0m◐ \u{1b}[0;1mDesk (2) waiting\u{1b}[0m\n"),
        (
            &["2"],
            "\u{1b}[0m◐ \u{1b}[0;1mDesk (2) waiting\u{1b}[0m\n\u{1b}[0;1mDesk (2)\u{1b}[0m \u{1b}[0mwaiting\u{1b}[0m\n",
        ),
        (
            &["--tmux", "--machine", "Desk (2)", "--width", "40"],
            "#[default]◐ #[default,bold]Desk (2)#[default] #[default]waiting, never seen#[default]\n",
        ),
    ] {
        eventually(|| {
            let mut command = status();
            command
                .args(words)
                .env("COLUMNS", "24")
                .env("NO_COLOR", "1");
            (said(&mut command) == (0, expected.into(), String::new())).then_some(())
        });
    }
    let (mut run, start) = (0, Instant::now());
    eventually(|| {
        run += 1;
        assert_eq!(ingest_later(port, &token, run, start.elapsed()), stored());
        (line() == "● 1 of 1 online │ Desk (2) CPU —\n").then_some(())
    });
    // An empty variable is as good as none.
    let (_, text, _) = said(status().env("NO_COLOR", ""));
    assert!(text.contains("\u{1b}[0;38;5;"), "{text}");

    // Nobody reads the text.
    for with_problem in [false, true] {
        let (reader, writer) = std::io::pipe().unwrap();
        let mut command = status();
        if with_problem {
            command.stderr(writer.try_clone().unwrap());
        }
        command.stdout(writer);
        drop(reader);
        let (code, _, problem) = said(&mut command);
        let expected = if with_problem {
            ""
        } else {
            "Could not write output.\n"
        };
        assert_eq!((code, &*problem), (1, expected));
    }

    hub.kill();
    // Windows can need a moment to give back the lock.
    shows("▲ Hub not running");
    // Its file is still the old one, until the new hub has written its own.
    let _hub = home.start("second", LOCAL);
    home.port(2);
    shows("○ 0 of 1 online │ Desk (2) waiting");
    assert_eq!(home.log().len(), 5);
}

/// It goes on by itself, whatever the hub does.
#[cfg(target_os = "macos")]
#[test]
fn the_live_view_follows_the_hub() {
    let home = Home::new("watch");
    let mut command = home.command_of("watch", &[]);
    command.env("TERM", "xterm-256color").env_remove("NO_COLOR");
    let mut view = pty::Pty::start(command, (80, 24));
    let has = |text: &'static str| move |screen: &screen::Screen| screen.text().contains(text);
    view.until("without a hub", has("▲ Hub not running"));
    assert_eq!(fs::read_dir(&home.0).unwrap().count(), 0);

    let mut hub = home.start("first", LOCAL);
    let port = home.port(1);
    view.until("without a machine", has("No machine yet"));
    assert!(has("● Live")(&view.screen));
    home.token(port, 1, "Desk\u{202e} (2)");
    view.until("with a machine", has("Desk (2)"));
    hub.kill();
    view.until("old", has("◐ Reconnecting"));
    assert!(has("Desk (2)")(&view.screen));
    // It finds the new address and the new token.
    let _hub = home.start("second", LOCAL);
    view.until("live again", has("● Live"));
    view.press("q");
    assert_eq!((view.end(), view.rest()), (0, String::new()));
}

/// What the hub knew before somebody opened the view.
#[cfg(target_os = "macos")]
#[test]
fn the_live_view_begins_with_the_history_of_the_hub() {
    let home = Home::new("watch history");
    let _hub = home.start("first", LOCAL);
    let port = home.port(1);
    let token = home.token(port, 1, "Desk (2)");
    // Ten readings each until 8 s ago, and a pause of 30 s in the middle. The next reading is one second later.
    let mut body: Value = serde_json::from_str(EXAMPLE).unwrap();
    let boot = body["live"]["boot_ms"].as_u64().unwrap();
    let awake = body["live"]["awake_ms"].as_u64().unwrap();
    let bucket = |index: u64| {
        let ago = 8 + (27 - index) * 10 + if index < 14 { 30 } else { 0 };
        let cpu = json!({"metric": "cpu_usage", "source": "mach_cpu", "unit": "percent",
            "status": "measured", "n": 10, "sum": 900.0, "min": 90.0, "max": 90.0});
        json!({
            "first_seq": index * 10 + 1, "last_seq": index * 10 + 10, "n": 10,
            "first_boot_ms": boot - (ago + 9) * 1_000, "last_boot_ms": boot - ago * 1_000,
            "first_awake_ms": awake - (ago + 9) * 1_000, "last_awake_ms": awake - ago * 1_000,
            "max_step_ms": 1_000, "max_wake_step_ms": 0,
            "paused_ms": if index == 14 { 30_000 } else { 0 }, "series": [cpu],
        })
    };
    body["buckets"] = (0..28).map(bucket).collect();
    body["live"]["seq"] = json!(300);
    // An old clock would have a sentence of its own there.
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    body["sent_at_unix_ms"] = json!(now.unwrap().as_millis() as u64);
    let sent = ask(port, "POST /v1/ingest", &token, &body.to_string());
    assert_eq!(sent, stored());

    let mut command = home.command_of("watch", &[]);
    command.env("TERM", "xterm-256color").env_remove("NO_COLOR");
    let mut view = pty::Pty::start(command, (80, 24));
    view.until("with its graph", |screen| {
        let text = screen.text();
        let is_graph = |line: &str| line.contains("CPU     ") && line.contains("██████");
        text.lines().any(is_graph) && text.contains(": paused, no data for 31 s. ─ ")
    });
    view.press("q");
    assert_eq!((view.end(), view.rest()), (0, String::new()));
}

/// A machine sends its programs, and the view shows them until somebody hides their names.
#[cfg(target_os = "macos")]
#[test]
fn the_live_view_shows_the_programs_of_a_machine() {
    let home = Home::new("watch programs");
    let _hub = home.start("first", LOCAL);
    let port = home.port(1);
    let token = home.token(port, 1, "Desk (2)");
    let row = |name: &str, cpu: f64, gb: u64| json!({"name": name, "cpu_percent": cpu, "memory_bytes": gb << 30});
    let (large, small) = (
        row("model-server", 21.4, 24),
        row("Example\u{202e} Editor", 0.2, 2),
    );
    let mut body: Value = serde_json::from_str(EXAMPLE).unwrap();
    body["live"]["programs"] = json!({
        "status": "measured", "source": "macos_libproc", "scope": "account",
        "window_start_unix_ms": 1, "observed_at_unix_ms": 5_001,
        "by_cpu": [large, small], "by_memory": [large, small],
    });
    // With a reading it is only stale after 5 seconds, and its list stays for a minute.
    body["live"]["metrics"]["cpu_usage"] = json!({"status": "measured", "unit": "percent",
        "source": "mach_cpu", "value": 40.0, "observed_at_unix_ms": 1_700_050_270_000_u64});
    let sent = ask(port, "POST /v1/ingest", &token, &body.to_string());
    assert_eq!(sent, stored());

    let mut command = home.command_of("watch", &[]);
    command.env("TERM", "xterm-256color").env_remove("NO_COLOR");
    let mut view = pty::Pty::start(command, (120, 40));
    // The hub has taken the letter for the other direction out of the name.
    let shown = [
        "│ ▶ model-server ",
        " 21% ",
        " 24.0 GB ",
        "│ Example Editor ",
        " <1% ",
    ];
    view.until("with its programs", |screen| {
        shown.iter().all(|text| screen.text().contains(text))
    });
    view.press("h");
    view.until("without a name", |screen| {
        let text = screen.text();
        text.contains("│ ▶ hidden ") && !text.contains("model-server") && !text.contains("Editor")
    });
    view.press("q");
    assert_eq!((view.end(), view.rest()), (0, String::new()));
}

/// Uses the code of a browser. Gives its name and its token.
fn show(port: u16, code: &str) -> (String, String) {
    let origin = format!("POST /t3th3r/v1/pair/viewer HTTP/1.1\r\nOrigin: http://127.0.0.1:{port}");
    let request = json!({ "code": code }).to_string();
    let (head, body) = ask_for_all(port, &origin, "", &request);
    assert!(head.starts_with("HTTP/1.1 200 "), "{body}");
    let body: Value = serde_json::from_str(&body).unwrap();
    let mut cookies = head
        .lines()
        .filter_map(|line| line.strip_prefix("set-cookie: t3th3r="));
    let token = cookies.next().unwrap().split(';').next().unwrap();
    (
        body["name"].as_str().unwrap().to_string(),
        token.to_string(),
    )
}

/// Everything that the hub says about its machines now.
fn devices(port: u16, token: &str) -> Value {
    let (status, devices) = ask(port, "GET /v1/devices", token, "");
    assert_eq!(status, 200, "{devices}");
    serde_json::from_str(&devices).unwrap()
}

/// Whether the word is there, also in UTF-16, which is what Windows gives.
fn has(bytes: &[u8], word: &str) -> bool {
    let wide: Vec<u8> = word.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut texts = [word.as_bytes(), &wide].into_iter();
    texts.any(|text| bytes.windows(text.len()).any(|part| part == text))
}

/// Searches all that a hub and an agent have left behind.
fn assert_in_no_file(home: &Home, words: &[&str]) {
    let mut folders = vec![home.0.clone()];
    let mut found = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                folders.push(entry.path());
                continue;
            }
            let (name, bytes) = (entry.file_name(), fs::read(entry.path()).unwrap());
            assert!(!words.iter().any(|word| has(&bytes, word)), "{name:?}");
            if has(&bytes, "memory_used") || has(&bytes, "started version=") {
                found.push(name);
            }
        }
    }
    // The search finds what is really there.
    for file in ["hub.log", "agent.log"] {
        assert!(found.iter().any(|name| name == file), "{file}");
    }
    assert!(
        found
            .iter()
            .any(|name| name == "hub.db" || name == "hub.db-wal")
    );
}

/// The names of programs and models are private. They are only in the memory of the hub and in the answers for
/// browsers that are paired.
#[test]
fn the_names_of_programs_and_models_are_in_no_file() {
    // No other text of this test has this word.
    const WORD: &str = "Markerword";
    let home = Home::new("programs");
    let mut hub = home.start("first", LOCAL);
    let port = home.port(1);
    let (first, second) = (home.token(port, 1, "One"), home.token(port, 2, "Two"));
    let (_, text, _) = home.say(&["pair", "--viewer"]);
    let (_, viewer) = show(port, text.split(' ').nth(1).unwrap());

    let row = json!({"name": WORD, "cpu_percent": 1.5, "memory_bytes": 1024});
    let list = json!({"status": "measured", "source": "macos_libproc", "scope": "account",
        "window_start_unix_ms": 1, "observed_at_unix_ms": 2, "by_cpu": [row], "by_memory": [row]});
    let server = json!({"kind": "ollama", "port": 11434, "state": "up", "observed_at_unix_ms": 2,
        "models": [{"name": WORD}]});
    let servers = json!({"status": "measured", "list": [server]});
    let send = |port, token: &str, run: u32, lists: Option<[&Value; 2]>| {
        let mut body: Value = serde_json::from_str(EXAMPLE).unwrap();
        let live = &mut body["live"];
        live["run_id"] = json!(format!("{run:032x}"));
        live["device"]["cpu_name"] = json!({"value": "Example CPU", "source": "macos_sysctl"});
        if let Some([programs, servers]) = lists {
            live["programs"] = programs.clone();
            live["servers"] = servers.clone();
        }
        ask(port, "POST /v1/ingest", token, &body.to_string())
    };
    let count = |port| {
        let (status, answer) = ask(port, "GET /v1/devices", &viewer, "");
        assert_eq!(status, 200);
        answer.matches(WORD).count()
    };
    // Twice as a program and once as a model.
    const ALL: usize = 3;
    // One machine has the lists and the other one has none.
    let both = Some([&list, &servers]);
    assert_eq!(send(port, &first, 1, both), stored());
    assert_eq!(send(port, &second, 1, None), stored());
    assert_eq!(count(port), ALL);
    // The name stands where it does not belong, and the last one of these is no whole snapshot.
    let mut wrong = list.clone();
    wrong["by_cpu"][0]["cpu_percent"] = json!(WORD);
    wrong["by_memory"] = json!(WORD);
    let mut wrong_servers = servers.clone();
    wrong_servers["list"][0]["port"] = json!(WORD);
    let word = json!(WORD);
    for (run, wrong) in [(2, [&wrong, &wrong_servers]), (3, [&word, &word])] {
        assert_eq!(send(port, &first, run, Some(wrong)), stored());
        assert_eq!(count(port), 0);
    }
    let live = json!({"version": 2, "programs": list, "servers": servers});
    let broken = json!({"live": live, "buckets": []}).to_string();
    let refused = (400, r#"{"error":"bad_request"}"#.into());
    assert_eq!(ask(port, "POST /v1/ingest", &first, &broken), refused);
    assert_eq!(send(port, &first, 4, both), stored());
    assert_eq!(count(port), ALL);

    // Every byte that the hub leaves behind, after a kill and after its next start.
    let search = |output: &str| {
        let folder = home.data("hub.db").parent().unwrap().to_path_buf();
        let log = home.log_file("hub");
        let files = ["hub.db", "hub.db-wal", "hub.db-shm"].map(|file| folder.join(file));
        let mut known = false;
        for file in files.into_iter().chain([log, home.0.join(output)]) {
            let bytes = fs::read(&file).unwrap();
            assert!(!has(&bytes, WORD), "{file:?}");
            known |= has(&bytes, "Example CPU");
        }
        // The search finds what is really there.
        assert!(known);
    };
    let facts = || -> Vec<String> {
        let db = open(&home.data("hub.db")).unwrap();
        let mut query = db.prepare("SELECT facts FROM nodes ORDER BY id").unwrap();
        let rows = query.query_map([], |row| row.get(0));
        rows.unwrap().map(Result::unwrap).collect()
    };
    hub.kill();
    search("first");
    let mut hub = home.start("second", LOCAL);
    let port = home.port(2);
    // The new hub knows the machine, but neither its programs nor its models.
    let machine = &devices(port, &viewer)["devices"][0];
    for list in ["programs", "servers"] {
        assert_eq!(machine.get(list), Some(&Value::Null));
    }
    assert_eq!(count(port), 0);
    assert_eq!(send(port, &first, 5, both), stored());
    assert_eq!(count(port), ALL);
    let [with, without] = &facts()[..] else {
        panic!("there are two machines");
    };
    assert!(with == without && with.contains("Example CPU"));
    hub.kill();
    search("second");
}

/// Set only for the program that the next test starts.
#[cfg(any(windows, target_arch = "aarch64"))]
const BUSY: &str = "T3TH3R_TEST_BUSY";

/// No test by itself. The next one starts a copy of this program with only this one. It keeps more than a
/// fifth of the processors busy until its input ends, so at most four other programs can use more.
#[cfg(any(windows, target_arch = "aarch64"))]
#[test]
fn busy_program() {
    if std::env::var_os(BUSY).is_none() {
        return;
    }
    for _ in 0..=thread::available_parallelism().unwrap().get() / 4 {
        thread::spawn(|| {
            loop {
                std::hint::black_box((0..100_000_u64).fold(0, |sum, n| sum ^ n));
            }
        });
    }
    let _ = std::io::stdin().read(&mut [0]);
}

/// The same with the real agent, which finds a real program. The messages here never show a name, because
/// the lists have programs of this computer.
#[cfg(any(windows, target_arch = "aarch64"))]
#[test]
#[cfg_attr(windows, ignore = "starts programs, so the Windows CI runs it alone")]
fn the_real_agent_leaves_no_name_of_a_program_in_a_file() {
    const WORD: &str = "Markerword";
    const FOLDER: &str = "Markerfolder";
    let home = Home::new("real programs");
    let mut hub = home.start("hub output", LOCAL);
    let port = home.port(1);
    let url = format!("http://127.0.0.1:{port}");
    let (exit, ..) = said(&mut home.command_of("agent", &["pair", &url, &home.code(port, true)]));
    assert_eq!(exit, 0);
    let (_, text, _) = home.say(&["pair", "--viewer"]);
    let (_, viewer) = show(port, text.split(' ').nth(1).unwrap());

    // It is not in the home folder, so it is no part of the search.
    let other = Home::new("marker");
    let file = format!("{WORD}{}", std::env::consts::EXE_SUFFIX);
    let program = other.0.join(FOLDER).join(file);
    fs::create_dir(program.parent().unwrap()).unwrap();
    fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    let mut command = Command::new(&program);
    command.args(["--exact", "busy_program"]).env(BUSY, "");
    command.stdin(Stdio::piped());
    let mut busy = other.spawn("output", command);
    let mut agent = home.start_agent("agent output");

    let answer = || {
        let (status, answer) = ask(port, "GET /v1/devices", &viewer, "");
        assert_eq!(status, 200);
        assert!(!has(answer.as_bytes(), FOLDER));
        let value: Value = serde_json::from_str(&answer).unwrap();
        (value["devices"][0].clone(), has(answer.as_bytes(), WORD))
    };
    let shows_it = || {
        let (machine, has_word) = answer();
        let mut rows = machine["programs"]["by_cpu"]
            .as_array()
            .into_iter()
            .flatten();
        (rows.any(|row| row["name"] == WORD) && has_word).then_some(())
    };
    let shows_none = |is_there: &dyn Fn(&Value) -> bool| {
        eventually(|| {
            let (machine, has_word) = answer();
            is_there(&machine).then(|| assert!(!has_word))
        })
    };
    let (switch, pause) = (home.data("agent.no-programs"), home.data("agent.pause"));
    eventually(shows_it);
    fs::write(&switch, "").unwrap();
    shows_none(&|machine| machine["programs"]["reason"] == "switched_off");
    fs::remove_file(&switch).unwrap();
    eventually(shows_it);
    fs::write(&pause, "").unwrap();
    shows_none(&|machine| machine["state"] == "paused" && machine["programs"].is_null());
    fs::remove_file(&pause).unwrap();
    eventually(shows_it);

    // The pause has closed a bucket, so the database has readings of this agent too.
    agent.kill();
    hub.kill();
    busy.kill();
    assert_in_no_file(&home, &[WORD, FOLDER]);
}

/// The agent and its commands with an invented server. They also ask the usual ports.
#[test]
#[ignore = "asks the usual ports, so only the CI runs it"]
fn the_real_agent_asks_an_added_port_and_leaves_no_name_of_a_model_in_a_file() {
    assert_eq!(std::env::var("CI").as_deref(), Ok("true"), "only in CI");
    const MODEL: &str = "Markermodel";
    let server = FakeServer::start("127.0.0.1", |request| {
        let models = format!(r#"{{"models":[{{"name":"{MODEL}"}}]}}"#);
        let body = match request.lines().next().unwrap_or_default() {
            "GET / HTTP/1.1" => "Ollama is running",
            "GET /api/version HTTP/1.1" => r#"{"version":"0.41.0"}"#,
            "GET /api/ps HTTP/1.1" | "GET /api/tags HTTP/1.1" => &models,
            _ => return answer(404, "404 page not found"),
        };
        answer(200, body)
    });
    let port = server.place.port();
    let home = Home::new("real servers");
    let mut hub = home.start("hub output", LOCAL);
    let hub_port = home.port(1);
    let url = format!("http://127.0.0.1:{hub_port}");
    let code = home.code(hub_port, true);
    let (exit, ..) = said(&mut home.command_of("agent", &["pair", &url, &code]));
    assert_eq!(exit, 0);
    let change = |verb: &str| {
        let words = ["servers", verb, &port.to_string()];
        let (exit, text, problem) = said(&mut home.command_of("agent", &words));
        assert_eq!((exit, &*problem), (0, ""), "{text}");
    };
    change("add");

    // It starts with the switch on.
    let mut agent = home.start_agent("agent output");
    let switch = home.data("agent.no-servers");
    let is_connected = |line: &String| line.starts_with("hub connected ");
    eventually(|| home.log_of("agent").iter().any(is_connected).then_some(()));
    // Without the switch a question comes every 10 seconds.
    let is_quiet = || {
        let before = server.requests().len();
        sleep(Duration::from_secs(12));
        (server.requests().len() == before).then_some(())
    };
    eventually(is_quiet);
    assert_eq!(server.requests(), [""; 0]);

    let lists = || {
        let requests = server.requests();
        let lists = requests
            .iter()
            .filter(|one| one.starts_with("GET /api/ps "));
        lists.count()
    };
    let wait_for_a_list = || {
        let before = lists();
        eventually(|| (lists() > before).then_some(()));
    };
    fs::remove_file(&switch).unwrap();
    wait_for_a_list();
    wait_for_a_list();

    // The commands know the added port too. A busy computer can need more than their time limits.
    let begin = format!("Ollama 0.41.0, port {port}\n");
    eventually(|| {
        let (exit, text, _) = said(&mut home.command_of("agent", &["servers"]));
        (exit == 0 && text.starts_with(&begin) && text.contains(MODEL)).then_some(())
    });
    eventually(|| {
        let words = ["--once", "--json", "--servers"];
        let (_, text, _) = said(&mut home.command_of("agent", &words));
        let snapshot: Value = serde_json::from_str(&text).unwrap();
        let list = snapshot["servers"]["list"].as_array().unwrap();
        let is_it = |one: &Value| {
            one["port"] == port
                && one["is_added"] == json!(true)
                && one["models"][0]["name"] == MODEL
        };
        (list.len() == 1 && is_it(&list[0])).then_some(())
    });

    // Only a question that is already on its way can still come.
    fs::write(&switch, "").unwrap();
    eventually(is_quiet);
    fs::remove_file(&switch).unwrap();
    wait_for_a_list();
    change("remove");
    eventually(is_quiet);

    assert!(agent.process.try_wait().unwrap().is_none());
    agent.kill();
    hub.kill();
    assert_in_no_file(&home, &[MODEL]);
}

/// The code says it and not the machine, so each pairing decides anew.
#[test]
fn a_machine_may_sleep_if_its_last_code_says_so() {
    let home = Home::new("may sleep");
    let hub = home.start("hub", LOCAL);
    let port = home.port(1);
    let nodes = || -> Vec<(i64, String, bool, i64)> {
        let db = open(&home.data("hub.db")).unwrap();
        let text = "SELECT id, name, may_sleep, (SELECT count(*) FROM buckets WHERE node = id)
                    FROM nodes ORDER BY id";
        let mut query = db.prepare(text).unwrap();
        let rows = query.query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        });
        rows.unwrap().map(Result::unwrap).collect()
    };
    let sleeper = || {
        let words = ["pair", "--may-sleep"];
        home.code_for(&words, "one machine that may sleep", port, true)
    };
    let first = home.token(port, 1, "A PC");
    assert_eq!(ingest(port, &first, 1), stored());
    home.token(port, 2, "A Mac");
    let mac = (2, "A Mac".to_string(), false, 0);
    assert_eq!(nodes(), [(1, "A PC".into(), false, 6), mac.clone()]);

    let second = home.token_for(&sleeper(), port, 1, "The PC");
    assert_eq!(nodes(), [(1, "The PC".into(), true, 6), mac.clone()]);
    // Its history goes on with the new token, and the old one has stopped.
    let refused = (401, r#"{"error":"unauthorized"}"#.into());
    assert_eq!(ask(port, "POST /v1/ingest", &first, "{}"), refused);
    assert_eq!(ingest(port, &second, 2), stored());
    let third = home.token(port, 1, "The PC");
    assert_eq!(nodes(), [(1, "The PC".into(), false, 12), mac]);
    assert_eq!(ingest(port, &third, 2), stored());
    assert_eq!(nodes()[0].3, 12);
    drop(hub);
}

#[test]
fn a_browser_gets_a_link_and_reads_until_it_is_revoked() {
    let home = Home::new("browser");
    let hub = home.start("hub", LOCAL);
    let port = home.port(1);
    let machine = home.token(port, 1, "A phone");
    let pair = |words: &[&str]| {
        let (exit, text, problem) = home.say(&[&["pair", "--viewer"], words].concat());
        assert_eq!((exit, &*problem), (0, ""));
        let lines: Vec<_> = text.lines().collect();
        let code = lines[0].strip_prefix("Code: ").unwrap();
        let code = code.strip_suffix(" (for one browser, valid for 10 minutes)");
        let letters = code.unwrap().replace('-', "");
        let here = format!("On this computer:   http://127.0.0.1:{port}/#{letters}");
        assert_eq!(lines[1], here);
        // This computer can have Tailscale. Then nobody should see its address in a message.
        let end = format!(":{port}/#{letters}");
        let is_there = lines[2].starts_with("On another device:  http://100.")
            && lines[2].ends_with(&end)
            && lines[3..]
                == ["A browser counts for one of the two addresses only. \
                     Use the one that you want to keep."];
        let nowhere = "Tailscale was not found, so other devices cannot reach the hub.";
        assert!(is_there || lines[2..] == [nowhere]);
        letters
    };
    let (first, second) = (pair(&[]), pair(&["A phone"]));
    let (first, second) = (show(port, &first), show(port, &second));
    assert_eq!([&*first.0, &*second.0], ["Browser", "A phone (2)"]);
    for (_, token) in [&first, &second] {
        assert_eq!(devices(port, token)["devices"][0]["name"], "A phone");
    }

    for name in ["", "two\nlines", &"ü".repeat(65)] {
        let wrong = failed("Use a name with 1 to 64 printable characters.");
        assert_eq!(home.say(&["pair", "--viewer", name]), wrong);
    }
    let known = "No machine and no browser has this name.\nMachines: A phone\n\
                 Browsers: A phone (2), Browser";
    assert_eq!(home.say(&["revoke", "browser"]), failed(known));
    let revoked = "\"A phone (2)\" can no longer read.\n";
    let said = home.say(&["revoke", "A phone (2)"]);
    assert_eq!(said, (0, revoked.into(), String::new()));
    let refused = (401, r#"{"error":"unauthorized"}"#.into());
    assert_eq!(ask(port, "GET /v1/devices", &second.1, ""), refused);
    assert_eq!(ask(port, "GET /v1/devices", &first.1, "").0, 200);
    assert_eq!(ingest(port, &machine, 1), stored());

    let log = home.log().join("\n");
    assert!(log.contains("\nviewer_paired"), "{log}");
    for private in [&*first.1, &second.1, "phone", "Browser", "127.0.0.1"] {
        assert!(!log.contains(private), "{private}");
    }
    drop(hub);
}

#[test]
fn a_price_is_set_beside_the_hub_and_is_in_no_log() {
    let home = Home::new("price");
    let mut hub = home.start("first", LOCAL);
    let port = home.port(1);
    let (_, text, _) = home.say(&["pair", "--viewer"]);
    let (_, viewer) = show(port, text.split(' ').nth(1).unwrap());
    let good = |text: &str| (0, format!("{text}\n"), String::new());
    let empty = "No price yet. Set one with: t3th3r hub price 0.20";
    assert_eq!(home.say(&["price"]), good(empty));

    // What is wrong changes nothing.
    let in_dollars = "Give the price in dollars, from 0.01 to 2, for example 0.20 for 20 cents.";
    for dollars in ["20", "0,20", "NaN"] {
        assert_eq!(home.say(&["price", dollars]), failed(in_dollars));
    }
    let as_date = "Give the date like 2026-01-31.";
    for date in ["2026-02-30", "now", "synthetic"] {
        let said = home.say(&["price", "0.2371", "--from", date]);
        assert_eq!(said, failed(as_date));
    }
    assert_eq!(home.say(&["price"]), good(empty));

    let used = "The hub uses it within a minute. Every paired browser can read it.";
    let later = "From 2999-01-01: 25 cents per kWh";
    let said = home.say(&["price", "0.25", "--from", "2999-01-01"]);
    assert_eq!(
        said,
        good(&format!("{later}\nNo price counts today.\n{used}"))
    );
    // Without a date it counts from today on.
    let (exit, text, problem) = home.say(&["price", "0.2371"]);
    assert_eq!((exit, &*problem), (0, ""));
    let from = text.get(5..15).unwrap().to_string();
    let both = format!("From {from}: 23.71 cents per kWh (counts today)\n{later}");
    assert_eq!(text, format!("{both}\n{used}\n"));
    assert_eq!(home.say(&["price"]), good(&both));

    hub.kill();
    assert_eq!(home.say(&["price"]), good(&both));
    let mut hub = home.start("second", LOCAL);
    let port = home.port(2);
    let price = eventually(|| {
        let price = devices(port, &viewer)["price"].take();
        (!price.is_null()).then_some(price)
    });
    assert_eq!(price, json!({"cents_per_kwh": 23.71, "from": from}));

    hub.kill();
    for file in [home.log_file("hub"), hub.output.clone()] {
        let text = fs::read_to_string(&file).unwrap();
        for private in ["0.2371", "23.71", "price"] {
            assert!(!text.contains(private), "{private} in {file:?}");
        }
    }
}

/// The hub goes on, and its next answer does not have them any more.
#[test]
fn somebody_forgets_the_tokens_of_a_machine_and_of_codex() {
    let home = Home::new("forget");
    let _hub = home.start("hub", LOCAL);
    let port = home.port(1);
    let (_, text, _) = home.say(&["pair", "--viewer"]);
    let (_, viewer) = show(port, text.split(' ').nth(1).unwrap());
    let days = || {
        let (status, year) = ask(port, "GET /v1/usage/days", &viewer, "");
        assert_eq!(status, 200);
        let year: Value = serde_json::from_str(&year).unwrap();
        let count = |source: &str| {
            let days = year["days"].as_array().unwrap().iter();
            days.filter(|day| day.get(source).is_some()).count()
        };
        (count("claude_code"), count("codex"))
    };
    let good = |text: &str| (0, format!("{text}\n"), String::new());
    let forget = |rest: &[&str]| home.say(&[&["usage", "forget"], rest].concat());
    let comes_back = "What a machine still has comes back with its next report.";
    let none =
        format!("The hub has forgotten 0 days of Claude Code from all machines.\n{comes_back}");
    assert_eq!(forget(&["claude-code"]), good(&none));
    let nobody = failed("No machine has this name.");
    assert_eq!(forget(&["claude-code", "Desk"]), nobody);

    let day = |days: u64| Date((unix_ms() / 86_400_000 - days) as i64).to_string();
    let send = |token: &str, body: Value| {
        assert_eq!(
            ask(port, "POST /v1/ingest/usage", token, &body.to_string()).0,
            200
        );
    };
    for (number, name, ago) in [(1, "Desk", vec![5, 6]), (2, "Old laptop", vec![8])] {
        let token = home.token(port, number, name);
        let rows: Vec<_> = (ago.iter())
            .map(|days| json!({"day": day(*days), "model": "example-model-1", "tokens": 778_899}))
            .collect();
        send(
            &token,
            json!({"version": 1, "source": "claude_code", "is_on": true,
            "first": day(8), "days": rows}),
        );
        if number == 1 {
            send(
                &token,
                json!({"version": 1, "source": "codex", "is_on": true, "total": 9,
                "days": [{"day": day(5), "tokens": 9}]}),
            );
        }
    }
    assert_eq!(days(), (3, 1));

    let unknown = "No machine has this name.\nMachines: Desk, Old laptop";
    for name in ["desk", "-", "*"] {
        assert_eq!(forget(&["claude-code", name]), failed(unknown));
    }
    assert_eq!(days(), (3, 1));
    // Also one that is gone.
    assert_eq!(home.say(&["revoke", "Old laptop"]).0, 0);
    let one =
        format!("The hub has forgotten 1 day of Claude Code from \"Old laptop\".\n{comes_back}");
    assert_eq!(forget(&["claude-code", "Old laptop"]), good(&one));
    assert_eq!(days(), (2, 1));
    let codex = "The hub has forgotten 1 day of Codex.\n\
                 Its next answer fills them again, also from another account.";
    assert_eq!(forget(&["codex"]), good(codex));
    assert_eq!(days(), (2, 0));
    assert_eq!(
        forget(&["claude-code"]),
        good(&none.replace("0 days", "2 days"))
    );
    assert_eq!(days(), (0, 0));
    let log = fs::read_to_string(home.log_file("hub")).unwrap();
    for private in ["778899", "example-model-1", "Old laptop", &day(5)] {
        assert!(!log.contains(private), "{private}");
    }
}

/// The real way of a saved reading, with an invented name of a user in it.
#[test]
fn a_saved_reading_of_claude_code_goes_to_the_paired_hub() {
    let home = Home::new("saved");
    let calendar = Connection::open_in_memory().unwrap();
    let midnight = Day::of(&calendar, unix_ms()).unwrap().from_ms;
    // Noon of yesterday. So the clock of this computer plays no part.
    let read_ms = midnight - 12 * 3_600_000;
    let today = date_at(&calendar, read_ms).unwrap();
    let ago = |days: i64| Date(today.0 - days).to_string();
    let day = |days: i64, model: &str, tokens: u64| {
        let parts = json!({"inputTokens": tokens, "outputTokens": 1, "cacheReadInputTokens": 0,
            "cacheCreationInputTokens": 0});
        json!({"date": ago(days), "usageByModel": {model: parts}})
    };
    let path = "/home/some-user/synthetic.gguf";
    let days = [
        day(20, "example-model-1", 5),
        day(6, path, 778_899),
        day(3, "example-model-1", 7),
        day(0, "example-model-1", 9),
    ];
    let reading =
        json!({"source": "claude_code", "read_ms": read_ms, "from": ago(29), "days": days});
    let file = home.0.join("some reading.json");
    fs::write(&file, reading.to_string()).unwrap();
    let add = |file: &PathBuf, rest: &[&str]| {
        let words = ["usage", "claude-code", "add", file.to_str().unwrap()];
        said(&mut home.command_of("agent", &[&words, rest].concat()))
    };
    let week = ["--keep-days", "7"];
    let not_paired = failed(
        "This machine is not paired with a hub, or\nthe hub does not know its token any more.",
    );
    assert_eq!(add(&file, &week), not_paired);

    let _hub = home.start("hub", LOCAL);
    let port = home.port(1);
    let code = home.code(port, true);
    let pair = ["pair", &format!("http://127.0.0.1:{port}"), &code];
    assert_eq!(said(&mut home.command_of("agent", &pair)).0, 0);
    let rows = || -> Vec<String> {
        let db = open(&home.data("hub.db")).unwrap();
        let query = "SELECT day || ' ' || tokens || ' ' || model FROM token_days ORDER BY day";
        let mut query = db.prepare(query).unwrap();
        let rows = query.query_map([], |row| row.get(0)).unwrap();
        rows.collect::<Result<_, _>>().unwrap()
    };
    // Without the number nobody knows which days are whole. A reading that left something out is never good.
    let (exit, _, problem) = add(&file, &[]);
    assert!(
        exit == 1 && problem.starts_with("Nothing was taken."),
        "{problem}"
    );
    let doubtful = home.0.join("some reading.json.doubtful");
    fs::copy(&file, &doubtful).unwrap();
    let (exit, _, problem) = add(&doubtful, &week);
    assert!(
        exit == 1 && problem.starts_with("Only a complete reading"),
        "{problem}"
    );
    assert_eq!(rows(), [""; 0]);

    let not_taken = format!(
        "\n\nNot taken:\n- {} was not over yet.\n- 23 days at the beginning. Claude Code\n  \
         keeps sessions for 7 days here, so some\n  of them can be gone.\n",
        ago(0)
    );
    let good = |text: &str| (0, format!("{text}{not_taken}"), String::new());
    assert_eq!(
        add(&file, &week),
        good("The hub took 6 days of Claude Code.")
    );
    let stored = [
        format!("{} 778900 synthetic.gguf", ago(6)),
        format!("{} 0 ", ago(5)),
        format!("{} 0 ", ago(4)),
        format!("{} 8 example-model-1", ago(3)),
        format!("{} 0 ", ago(2)),
        format!("{} 0 ", ago(1)),
    ];
    assert_eq!(rows(), stored);
    let again = "The hub took 0 days of Claude Code.\nIt had 6 days already. They stay the same.";
    assert_eq!(add(&file, &week), good(again));
    assert_eq!(rows(), stored);
    assert_eq!(home.log_of("hub")[2..], ["paired"]);
    assert!(!home.log_file("agent").exists());

    let db = open(&home.data("hub.db")).unwrap();
    db.execute_batch("DELETE FROM credentials").unwrap();
    assert_eq!(add(&file, &week), not_paired);
}

#[test]
fn a_second_hub_waits_until_the_first_is_killed() {
    let home = Home::new("second");
    let mut first = home.start("first", LOCAL);
    home.port(1);
    let mut second = home.start("second", LOCAL);
    let waiting = "Another hub is running. Waiting for it to end.\n";
    eventually(|| (second.output() == waiting).then_some(()));
    assert!(second.process.try_wait().unwrap().is_none());
    assert_eq!(home.log().len(), 2);
    first.kill();
    let port = home.port(2);
    assert_eq!(ask(port, "GET /", "", "").0, 200);
    assert_eq!(second.output(), waiting);
}

#[test]
fn wrong_words_give_only_the_usage() {
    let home = Home::new("usage");
    let (_, usage, _) = said(Command::new(env!("CARGO_BIN_EXE_t3th3r")).arg("--help"));
    let typed = "synthetic-sensitive-input";
    let four = ["--listen", LOCAL].repeat(4);
    for words in [
        &[][..],
        &[typed],
        &["run", typed],
        &["run", "--listen", typed],
        // One address too many.
        &[&["run"], &four[..]].concat(),
        &["install", "--force"],
        &["uninstall", "uninstall"],
        &["pair", typed],
        &["pair", "--viewer", typed, typed],
        &["pair", "--viewer", "--synthetic-sensitive-input"],
        &["pair", "--may-sleep", typed],
        &["pair", "--may-sleep", "--viewer"],
        &["revoke"],
        &["revoke", typed, typed],
        &["price", "--from", typed],
        &["price", "-0.2"],
        &["price", "0.20", typed],
        &["price", "0.20", "--from", "--synthetic-sensitive-input"],
        &["usage", "forget", typed],
        &["usage", "forget", "claude-code", typed, typed],
        &["usage", "forget", "codex", typed],
    ] {
        let expected = (2, String::new(), usage.clone());
        assert_eq!(home.say_without_home(words), expected, "{words:?}");
    }
}

#[test]
fn a_hub_needs_the_full_path_of_a_home_folder() {
    let home = Home::new("relative");
    for words in [
        &["run", "--listen", LOCAL][..],
        #[cfg(target_os = "macos")]
        &["install"],
        &["uninstall"],
        &["pair"],
        &["pair", "--viewer"],
        &["revoke", "A Mac"],
        &["price"],
        &["price", "0.20"],
        &["usage", "forget", "claude-code"],
    ] {
        let expected = failed("Could not find your home folder.");
        assert_eq!(home.say_without_home(words), expected, "{words:?}");
    }
}

#[cfg(windows)]
#[test]
fn windows_does_not_install_a_hub() {
    let home = Home::new("windows");
    let only = "The hub runs in the background only on a Mac so far. Use: t3th3r hub run\n";
    assert_eq!(home.say(&["install"]), (2, String::new(), only.into()));
    assert_eq!(fs::read_dir(&home.0).unwrap().count(), 0);
}

#[test]
fn agent_pair_says_what_is_wrong() {
    let home = Home::new("agent pair");
    let pair = |url: &str, code: &str| {
        let (exit, text, problem) = said(&mut home.command_of("agent", &["pair", url, code]));
        // Never show the text, because it has the name of this computer.
        assert!(text.is_empty(), "it paired");
        (exit, problem.trim_end().to_string())
    };
    let wrong = "Use the address that \"t3th3r hub pair\" prints.";
    for url in [
        "synthetic-sensitive-input",
        "127.0.0.1:1",
        "http://localhost:1",
        "https://127.0.0.1:1",
        "http://192.0.2.1:7433",
    ] {
        assert_eq!(pair(url, "WDJB-MJHT"), (2, wrong.into()), "{url}");
    }
    // Nobody uses this port.
    let nobody = "Could not reach the hub. Check that it runs, that Tailscale is on, and that no \
                  firewall blocks it.";
    assert_eq!(pair("http://127.0.0.1:1", "WDJB-MJHT"), (1, nobody.into()));
    assert_eq!(fs::read_dir(&home.0).unwrap().count(), 0);

    let _hub = home.start("hub", LOCAL);
    let url = format!("http://127.0.0.1:{}", home.port(1));
    let refused = "The hub did not accept this code. Make a new one with \"t3th3r hub pair\".";
    for code in ["WDJB-MJHT", ""] {
        assert_eq!(pair(&url, code), (1, refused.into()));
    }

    // Another command holds this file as long as it runs.
    let first = File::open(home.data("agent.node")).unwrap();
    first.lock().unwrap();
    let command = home.command_of("agent", &["pair", &url, "WDJB-MJHT"]);
    let mut second = home.spawn("second", command);
    let waiting = "Another \"agent pair\" is running. Waiting for it to end.\n";
    eventually(|| (second.output() == waiting).then_some(()));
    assert!(second.process.try_wait().unwrap().is_none());
    first.unlock().unwrap();
    assert_eq!(second.end(), (1, format!("{waiting}{refused}\n")));
    assert!(!home.data("agent.token").exists());
}

/// Sits between the agent and the hub, because no network breaks at the right moment by itself.
struct Proxy {
    port: u16,
    state: Arc<Mutex<Between>>,
    /// Takes the connections.
    thread: Option<JoinHandle<()>>,
}

/// Only one request at a time gets this.
struct Between {
    home: Arc<Home>,
    hub: Running,
    /// How many hubs have run.
    starts: usize,
    hub_port: u16,
    /// The first sample of each bucket, for each request that had buckets.
    seen: Vec<Vec<u64>>,
    /// The `Authorization` of the last request with buckets that was passed on with its answer.
    delivered: String,
    is_over: bool,
}

/// The first line with the headers, and the body.
type Message = (String, Vec<u8>);

impl Proxy {
    /// Also starts the hub.
    fn start(home: &Arc<Home>) -> Self {
        let state = Arc::new(Mutex::new(Between {
            hub: home.start("hub 1", LOCAL),
            hub_port: home.port(1),
            home: home.clone(),
            starts: 1,
            seen: Vec::new(),
            delivered: String::new(),
            is_over: false,
        }));
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let own = state.clone();
        let thread = thread::spawn(move || {
            thread::scope(|scope| {
                for agent in listener.incoming() {
                    if own.lock().unwrap().is_over {
                        break;
                    }
                    scope.spawn(|| pass_on(agent.unwrap(), &own));
                }
            });
        });
        Self {
            port,
            state,
            thread: Some(thread),
        }
    }

    fn state(&self) -> MutexGuard<'_, Between> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends the hub and all threads. The agent must have ended before.
    fn end(&mut self) -> thread::Result<()> {
        let mut state = self.state();
        state.hub.kill();
        state.is_over = true;
        drop(state);
        // This wakes the thread.
        let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port));
        self.thread.take().map_or(Ok(()), JoinHandle::join)
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        let _ = self.end();
    }
}

impl Between {
    fn restart_hub(&mut self) {
        self.hub.kill();
        self.starts += 1;
        self.hub = self.home.start(&format!("hub {}", self.starts), LOCAL);
        self.hub_port = self.home.port(self.starts);
    }
}

/// Passes on the requests of one connection. The first three with buckets end it in different ways, and
/// another hub ends it too.
fn pass_on(mut agent: TcpStream, state: &Mutex<Between>) {
    let mut open = None;
    while let Some((head, body)) = read_message(&mut agent) {
        let mut state = state.lock().unwrap();
        let (hub, start) = open.get_or_insert_with(|| {
            let hub = TcpStream::connect((Ipv4Addr::LOCALHOST, state.hub_port)).unwrap();
            (hub, state.starts)
        });
        if *start != state.starts {
            return;
        }
        // The hub wants to see its own address.
        let host = |port| format!("\r\nHost: 127.0.0.1:{port}\r\n");
        let own = host(agent.local_addr().unwrap().port());
        assert!(head.contains(&own));
        let head = head.replace(&own, &host(state.hub_port));
        let request = [head.as_bytes(), &body].concat();

        let ingest: Value = serde_json::from_slice(&body).unwrap();
        let buckets = ingest["buckets"].as_array().into_iter().flatten();
        let buckets: Vec<_> = buckets
            .map(|one| one["first_seq"].as_u64().unwrap())
            .collect();
        let has_buckets = !buckets.is_empty();
        if has_buckets {
            state.seen.push(buckets);
        }
        let case = if has_buckets { state.seen.len() } else { 0 };
        if case == 2 {
            // The hub dies in the middle of the request.
            hub.write_all(&request[..head.len() + body.len() / 2])
                .unwrap();
            return state.restart_hub();
        }
        hub.write_all(&request).unwrap();
        let (answer, stored) = read_message(hub).expect("the hub answers");
        if (1..=3).contains(&case) {
            // The hub has it, but the agent never hears of that.
            assert!(answer.starts_with("HTTP/1.1 200 ") && stored == br#"{"rejected":0}"#);
            if case == 3 {
                state.restart_hub();
            }
            return;
        }
        // The agent can have given up.
        let _ = agent.write_all(&[answer.as_bytes(), &stored].concat());
        if has_buckets && answer.starts_with("HTTP/1.1 200 ") {
            let line = head.lines().find(|line| line.starts_with("Authorization"));
            state.delivered = line.unwrap().into();
        }
    }
}

/// None if the connection ends.
fn read_message(stream: &mut TcpStream) -> Option<Message> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte).ok()?;
        head.push(byte[0]);
    }
    let head = String::from_utf8(head).unwrap();
    let mut lengths = head.lines().filter_map(|line| {
        let (name, length) = line.split_once(": ")?;
        let is_length = name.eq_ignore_ascii_case("content-length");
        is_length.then(|| length.parse().unwrap())
    });
    let mut body = vec![0; lengths.next().unwrap()];
    stream.read_exact(&mut body).ok()?;
    Some((head, body))
}

/// The messages here never show the name of this computer or a token.
#[test]
fn an_agent_and_a_hub_that_is_killed_lose_nothing_and_store_nothing_twice() {
    let home = Arc::new(Home::new("two processes"));
    let mut proxy = Proxy::start(&home);
    let url = format!("http://127.0.0.1:{}", proxy.port);
    let read = |file: &str| fs::read_to_string(home.data(file)).unwrap();
    // Pairs, and gives the code, the text and the token.
    let pair = || {
        let code = home.code(proxy.state().hub_port, true);
        let said = said(&mut home.command_of("agent", &["pair", &url, &code]));
        assert!(said.0 == 0 && said.2.is_empty(), "{}", said.2);
        let file = read("agent.token");
        let lines: Vec<_> = file.lines().collect();
        assert_eq!(lines[..2], [&url["http://".len()..], "127.0.0.1"]);
        (code, said.1, lines[2].to_string())
    };
    let (first_code, text, first_token) = pair();
    let name: String = {
        let db = open(&home.data("hub.db")).unwrap();
        let query = "SELECT name FROM nodes";
        db.query_row(query, [], |row| row.get(0)).unwrap()
    };
    let paired = format!("Paired. The hub calls this machine \"{name}\".\n");
    assert!(text == format!("{paired}Now run: t3th3r agent install\n"));
    let node = read("agent.node");

    let mut agent = home.start_agent("agent");
    // The first bucket needs up to 10 seconds.
    eventually(|| (proxy.state().starts == 3).then_some(()));
    // The agent runs now, and it sees the new token by itself.
    let (second_code, text, second_token) = pair();
    assert!(text == paired);
    assert!(read("agent.node") == node && second_token != first_token);
    let new = format!("Authorization: Bearer {second_token}");
    eventually(|| (proxy.state().delivered == new).then_some(()));

    // A pause is not the end of the machine, also for a hub that starts in the middle of it.
    let port = proxy.state().hub_port;
    let (_, text, _) = home.say(&["pair", "--viewer"]);
    let code = text.split(' ').nth(1).unwrap();
    let (_, viewer) = show(port, code);
    let state = |answer: &Value| answer["devices"][0]["state"].as_str().unwrap().to_string();
    let wait_for = |port, wanted: &str| {
        eventually(|| {
            let answer = devices(port, &viewer);
            (state(&answer) == wanted).then_some(answer)
        })
    };
    let has_no_values = |answer: &Value| {
        let machine = &answer["devices"][0];
        let metrics = machine["metrics"].as_object().unwrap();
        assert!(metrics.contains_key("memory_total") && !metrics.contains_key("memory_used"));
        assert!(machine["power"].is_null() && machine["programs"].is_null());
        let seen = machine["last_seen_ms"].as_u64().unwrap();
        assert!(seen <= answer["now_ms"].as_u64().unwrap());
        assert_eq!(answer["alerts"], json!([]));
        assert_eq!(answer["machines"]["offline"], 0);
    };
    let online = wait_for(port, "online");
    assert!(online["devices"][0]["programs"].is_object() == LISTS_PROGRAMS);
    fs::write(home.data("agent.pause"), "").unwrap();
    let paused = wait_for(port, "paused");
    has_no_values(&paused);
    assert_eq!(paused["machines"]["paused"], 1);
    assert_eq!(paused["devices"][0]["facts"], online["devices"][0]["facts"]);
    let port = {
        let mut state = proxy.state();
        state.restart_hub();
        state.hub_port
    };
    let first = devices(port, &viewer);
    assert!(
        ["stale", "paused"].contains(&&*state(&first)),
        "{}",
        state(&first)
    );
    has_no_values(&first);
    assert_eq!(first["devices"][0]["facts"], online["devices"][0]["facts"]);
    has_no_values(&wait_for(port, "paused"));
    fs::remove_file(home.data("agent.pause")).unwrap();
    let back = wait_for(port, "online");
    assert!(back["devices"][0]["metrics"]["memory_used"].is_object());
    let last_seen = |answer: &Value| answer["devices"][0]["last_seen_ms"].as_u64().unwrap();
    assert!(last_seen(&back) > last_seen(&paused));

    assert!(agent.process.try_wait().unwrap().is_none());
    agent.kill();
    assert_eq!(agent.output(), "");
    proxy.end().expect("every request was as expected");

    let seen = &proxy.state().seen;
    for case in [1, 3] {
        // Without this the hub had no chance to store something twice.
        let mut later = seen[case..].iter().flatten();
        let first = seen[case - 1][0];
        assert!(later.any(|again| *again == first), "{case}: {seen:?}");
    }

    let db = open(&home.data("hub.db")).unwrap();
    let rows = |query: &str| -> Vec<(i64, i64)> {
        let mut query = db.prepare(query).unwrap();
        let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)));
        rows.unwrap().map(Result::unwrap).collect()
    };
    let log = home.log_of("agent");
    let run_id: String = {
        let query = "SELECT group_concat(DISTINCT run_id) FROM buckets";
        db.query_row(query, [], |row| row.get(0)).unwrap()
    };
    assert!(log[0].contains(&format!(" run_id={run_id} ")), "{log:?}");
    let buckets = rows("SELECT first_seq, last_seq FROM buckets ORDER BY first_seq");
    for pair in buckets.windows(2) {
        assert_eq!(pair[1].0, pair[0].1 + 1, "{buckets:?}");
    }
    let samples = buckets.last().unwrap().1 - buckets[0].0 + 1;
    let sum = "SELECT count(DISTINCT node), sum(n) FROM buckets";
    assert_eq!(rows(sum), [(1, samples)]);
    let of = |table: &str, rest: &str| {
        let from = format!("FROM {table} JOIN series ON id = series");
        rows(&format!("SELECT series, sum(n) {from} {rest}"))
    };
    let memory = "WHERE metric = 'memory_used'";
    let each = "GROUP BY series ORDER BY series";
    let all = of("p10", each);
    assert_eq!(all, of("p300", each));
    assert!(all.len() > 1 && all.iter().all(|(_, n)| *n <= samples));
    for table in ["p10", "p300"] {
        // A bucket that was stored twice would show here.
        assert_eq!(of(table, memory)[0].1, samples);
    }

    let connected = |line: &String| line.starts_with("hub connected waiting=");
    assert!(log.iter().any(connected), "{log:?}");
    // On a slow computer the failures can take long enough for the log, and the test itself too.
    let is_known = |line: &String| {
        let starts = ["hub failed reason=", "timing ", "paused", "resumed"];
        connected(line) || starts.iter().any(|start| line.starts_with(start))
    };
    assert!(log[1..].iter().all(is_known), "{log:?}");
    let pauses = log
        .iter()
        .filter(|line| ["paused", "resumed"].contains(&&***line));
    assert!(pauses.eq(["paused", "resumed"]), "{log:?}");
    let logs = [log, home.log()].concat().join("\n");
    for private in [
        &first_token,
        &second_token,
        &first_code,
        &second_code,
        &name,
    ] {
        assert!(!logs.contains(private.as_str()));
    }
    assert!(!logs.contains("127.0.0.1") && !logs.contains("http"));
    #[cfg(unix)]
    for file in ["agent.node", "agent.token"] {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(home.data(file)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{file}");
    }
}

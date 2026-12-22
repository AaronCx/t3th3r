//! The commands of the hub, each time in a home folder of its own. Every hub here listens only on
//! 127.0.0.1, with a port that the system chooses.
#![cfg(any(target_os = "macos", target_os = "windows"))]

use serde_json::{Value, json};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::thread::{self, sleep};
use std::time::{Duration, Instant};
use t3th3r_hub::database::{open, open_and_migrate};

/// Six buckets of one run.
const EXAMPLE: &str = include_str!("../../proto/tests/fixtures/ingest-v2.json");
const LOCAL: &str = "127.0.0.1:0";
const NOT_YET: &str = "The hub has not run yet. Start it first.";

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
        let mut command = Command::new(env!("CARGO_BIN_EXE_t3th3r"));
        command.arg("hub").args(words).stdin(Stdio::null());
        command.env("HOME", &self.0).env("LOCALAPPDATA", &self.0);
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

    /// Starts a hub. Its output goes into a file, because nobody can read a pipe with a time limit.
    fn start(&self, output: &str, address: &str) -> Hub {
        let output = self.0.join(output);
        let file = File::create(&output).unwrap();
        let mut command = self.command(&["run", "--listen", address]);
        command.stdout(file.try_clone().unwrap()).stderr(file);
        let process = command.spawn().unwrap();
        Hub { process, output }
    }

    /// What the log says, without the times.
    fn log(&self) -> Vec<String> {
        let folder = if cfg!(windows) {
            "T3TH3R/logs"
        } else {
            "Library/Logs/T3TH3R"
        };
        let text = fs::read_to_string(self.0.join(folder).join("hub.log")).unwrap_or_default();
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
        let (exit, text, problem) = self.say(&["pair"]);
        assert_eq!((exit, &*problem), (0, ""));
        let lines: Vec<_> = text.lines().collect();
        let code = lines[0].strip_prefix("Code: ").unwrap();
        let code = code.strip_suffix(" (for one machine, valid for 10 minutes)");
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
        let code = self.code(port, true);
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

struct Hub {
    process: Child,
    output: PathBuf,
}

impl Hub {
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

impl Drop for Hub {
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
        assert!(start.elapsed() < Duration::from_secs(30), "it never came");
        sleep(Duration::from_millis(20));
    }
}

/// One request on a connection of its own. Gives the status and the body of the answer.
fn ask(port: u16, line: &str, token: &str, body: &str) -> (u16, String) {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    let limit = Some(Duration::from_secs(30));
    stream.set_read_timeout(limit).unwrap();
    let length = body.len();
    let request = format!(
        "{line} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\
         Content-Type: application/json\r\nAuthorization: Bearer {token}\r\n\
         Content-Length: {length}\r\n\r\n{body}"
    );
    stream.write_all(request.as_bytes()).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, body.into())
}

/// Sends the example as another run, so that its six buckets are new.
fn ingest(port: u16, token: &str, run: u32) -> (u16, String) {
    let body = EXAMPLE.replace(&format!("{:032}", 1), &format!("{run:032}"));
    ask(port, "POST /v1/ingest", token, &body)
}

fn stored() -> (u16, String) {
    (200, r#"{"rejected":0}"#.into())
}

#[test]
fn a_command_before_the_first_start_fails_and_creates_nothing() {
    let home = Home::new("before");
    let both_fail = || {
        for words in [&["pair"][..], &["revoke", "A Mac"]] {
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
    assert_eq!(home.say(&["revoke", "A Mac"]), other);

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
    let nobody = "No machine has this name.";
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
        let known = format!("{nobody} Known: A Mac, Böses \"PC\"");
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
    for secret in [&first, &second, &code, "Mac", "PC", "127.0.0.1", "http"] {
        assert!(!log.contains(secret), "{secret}");
    }
    assert_eq!(fs::metadata(home.data("hub.lock")).unwrap().len(), 0);
    #[cfg(unix)]
    for file in ["hub.db", "hub.db-wal", "hub.db-shm", "hub.lock"] {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(home.data(file)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{file}");
    }
    drop(hub);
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
        &["revoke"],
        &["revoke", typed, typed],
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
        &["revoke", "A Mac"],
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

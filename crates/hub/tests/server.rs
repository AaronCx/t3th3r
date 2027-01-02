//! The hub over real connections. Every hub here listens only on this computer.

use flate2::write::GzDecoder;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::mem;
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::channel;
use std::sync::{Arc, Barrier, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use t3th3r_hub::database::{self, open, open_and_migrate};
use t3th3r_hub::pairing::{Role, names, new_code, new_viewer_code, revoke};
use t3th3r_hub::server::{Listen, StartError, run, serve};
use t3th3r_proto::api::History;
use t3th3r_proto::date::Date;
use t3th3r_proto::v2::unix_ms;
use tokio::sync::oneshot;

/// Six buckets of one run.
const EXAMPLE: &str = include_str!("../../proto/tests/fixtures/ingest-v2.json");
const FIRST: &str = "00000000000000000123456789abcdef";
const SECOND: &str = "fedcba98765432100000000000000000";
const WRONG: &str = "BBBB-BBBB";
const PAIR: &str = "POST /v1/pair\nHost: HOST\nContent-Type: application/json";
const INGEST: &str = "POST /v1/ingest\nHost: HOST\nContent-Type: application/json";
const USAGE: &str = "POST /v1/ingest/usage\nHost: HOST\nContent-Type: application/json";
/// A browser sends this, as the page tells it.
const PAIR_VIEWER: &str = "POST /t3th3r/v1/pair/viewer\nHost: HOST\nOrigin: http://HOST\n\
                           Content-Type: application/json";
/// Every path for browsers and tools is below both of these.
const BOTH: [&str; 2] = ["/v1", "/t3th3r/v1"];

/// The folder of one test with an empty database. It goes away at the end.
struct Folder(PathBuf);

impl Folder {
    fn new(test: &str) -> Self {
        let name = format!("t3th3r server & {test} {}", std::process::id());
        let folder = Self(std::env::temp_dir().join(name));
        fs::create_dir_all(&folder.0).unwrap();
        File::create(folder.0.join("hub.db")).unwrap();
        open_and_migrate(&folder.0.join("hub.db")).unwrap();
        folder
    }

    /// Another connection, as a command has one.
    fn db(&self) -> Connection {
        open(&self.0.join("hub.db")).unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Hub {
    port: u16,
    lines: Arc<Mutex<Vec<String>>>,
    stop: Option<(oneshot::Sender<()>, JoinHandle<()>)>,
    folder: Folder,
    /// The first address and the token for this computer.
    own: (SocketAddrV4, String),
}

impl Hub {
    fn start(test: &str) -> Self {
        let local = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0);
        Self::serve(Folder::new(test), Listen::Only(vec![local]))
    }

    fn serve(folder: Folder, listen: Listen) -> Self {
        let db = open_and_migrate(&folder.0.join("hub.db")).unwrap();
        let lines = Arc::new(Mutex::new(Vec::new()));
        let log = {
            let lines = lines.clone();
            move |line: &str| lines.lock().unwrap().push(line.to_string())
        };
        let (give, own) = channel();
        let viewer = {
            let lines = lines.clone();
            move |address, token: &str| {
                // The first line of the log comes before the first answer, so nobody has one yet.
                assert_eq!(*lines.lock().unwrap(), [""; 0]);
                give.send((address, token.to_string())).unwrap();
            }
        };
        let (stop, stopped) = oneshot::channel();
        let start = Instant::now();
        let boot_ms = move || start.elapsed().as_millis() as u64;
        let thread = thread::spawn(move || {
            let mut runtime = tokio::runtime::Builder::new_current_thread();
            let runtime = runtime.enable_all().build().unwrap();
            runtime.spawn(serve(db, listen, boot_ms, log, viewer));
            let _ = runtime.block_on(stopped);
        });
        let mut hub = Self {
            port: 0,
            lines,
            stop: Some((stop, thread)),
            folder,
            own: own.recv().unwrap(),
        };
        hub.port = eventually(|| {
            let lines = hub.lines();
            let mut ports = lines.iter().filter_map(|line| {
                let port = line.strip_prefix("listening port=")?;
                port.split(' ').next().unwrap().parse().ok()
            });
            ports.next()
        });
        hub
    }

    fn lines(&self) -> Vec<String> {
        self.lines.lock().unwrap().clone()
    }

    /// The first column of a query in the database, as text.
    fn rows(&self, query: &str) -> Vec<String> {
        let db = self.folder.db();
        let mut query = db.prepare(query).unwrap();
        let rows = query.query_map([], |row| {
            use rusqlite::types::Value;
            Ok(match row.get(0)? {
                Value::Integer(number) => number.to_string(),
                Value::Text(text) => text,
                other => format!("{other:?}"),
            })
        });
        rows.unwrap().collect::<Result<_, _>>().unwrap()
    }

    fn execute(&self, change: &str) {
        self.folder.db().execute_batch(change).unwrap();
    }

    fn code(&self) -> String {
        new_code(&mut self.folder.db(), false, unix_ms()).unwrap()
    }

    fn connect(&self) -> Client {
        Client::connect(Ipv4Addr::LOCALHOST, self.port)
    }

    /// One request on a connection of its own.
    fn ask(&self, head: &str, body: &[u8]) -> Reply {
        let mut client = self.connect();
        client.send(head, body);
        client.reply().expect("the hub answers")
    }

    fn pair(&self, code: &str, node_id: &str, name: &str) -> Reply {
        self.ask(PAIR, &pair_request(code, node_id, name))
    }

    /// The whole answer as the network brings it: the head without its date, and the body.
    fn bytes(&self, head: &str) -> (Vec<String>, Vec<u8>) {
        let mut client = self.connect();
        client.raw(&format!("{head}\nConnection: close")).unwrap();
        let mut head = Vec::new();
        client.stream.read_to_end(&mut head).unwrap();
        let end = head.windows(4).position(|four| four == b"\r\n\r\n");
        let body = head.split_off(end.unwrap() + 4);
        let head = String::from_utf8(head).unwrap();
        let lines = head.lines().filter(|line| !line.starts_with("date:"));
        (lines.map(Into::into).collect(), body)
    }

    /// Pairs with a new code and gives the token.
    fn token(&self, node_id: &str, name: &str) -> String {
        let reply = self.pair(&self.code(), node_id, name);
        assert_eq!(reply.status, 200, "{}", reply.body);
        reply.text("token")
    }

    fn ingest(&self, token: &str, body: &str) -> Reply {
        self.ask(&with_token(token), body.as_bytes())
    }

    fn viewer_code(&self, name: &str) -> String {
        new_viewer_code(&mut self.folder.db(), name, unix_ms()).unwrap()
    }

    fn pair_viewer(&self, code: &str) -> Reply {
        let request = json!({ "code": code }).to_string();
        self.ask(PAIR_VIEWER, request.as_bytes())
    }

    /// Pairs a browser with a new code and gives its token.
    fn viewer(&self, name: &str) -> String {
        let reply = self.pair_viewer(&self.viewer_code(name));
        assert_eq!(reply.status, 200, "{}", reply.body);
        reply.cookie().0
    }

    fn devices(&self, headers: &str) -> Reply {
        self.ask(&format!("GET /v1/devices\nHost: HOST\n{headers}"), b"")
    }

    /// Opens a stream and leaves its events for later.
    fn stream(&self, headers: &str) -> Client {
        let mut client = self.connect();
        client.send(&format!("GET /v1/stream\nHost: HOST\n{headers}"), b"");
        assert_eq!(client.reply().unwrap().status, 200);
        client
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        // Windows cannot delete a file that is still open.
        if let Some((stop, thread)) = self.stop.take() {
            let _ = stop.send(());
            let _ = thread.join();
        }
    }
}

fn pair_request(code: &str, node_id: &str, name: &str) -> Vec<u8> {
    let request = json!({"code": code, "node_id": node_id, "name": name});
    request.to_string().into_bytes()
}

fn with_token(token: &str) -> String {
    format!("{INGEST}\n{}", bearer(token))
}

fn bearer(token: &str) -> String {
    format!("Authorization: Bearer {token}")
}

fn cookie(token: &str) -> String {
    format!("Cookie: t3th3r={token}")
}

/// The example as another run, so that its buckets are new.
fn run_number(run: u32) -> String {
    EXAMPLE.replace(&format!("{:032}", 1), &format!("{run:032}"))
}

fn eventually<T>(mut look: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "it never came");
        thread::sleep(Duration::from_millis(10));
    }
}

/// A client that can also send broken requests.
struct Client {
    stream: TcpStream,
    host: String,
    /// What came of a stream after the last event.
    rest: String,
    /// For a stream with gzip.
    gzip: Option<GzDecoder<Vec<u8>>>,
}

/// How a stream ended.
#[derive(Debug, PartialEq)]
enum End {
    /// The answer was complete.
    Whole,
    /// The connection broke.
    Broken,
}

struct Reply {
    status: u16,
    /// The header lines without the date.
    head: Vec<String>,
    body: String,
}

impl Client {
    fn connect(address: Ipv4Addr, port: u16) -> Self {
        let stream = TcpStream::connect((address, port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(40)))
            .unwrap();
        let host = format!("{address}:{port}");
        let rest = String::new();
        Self {
            stream,
            host,
            rest,
            gzip: None,
        }
    }

    /// Sends a head and a body. The hub may close the connection before it has read everything.
    fn send(&mut self, head: &str, body: &[u8]) {
        let head = self.head(&format!("{head}\nContent-Length: {}", body.len()));
        // In one piece, because Windows can lose the answer if the body comes after it.
        let _ = self.stream.write_all(&[head.as_bytes(), body].concat());
    }

    /// Sends only a head.
    fn raw(&mut self, head: &str) -> io::Result<()> {
        self.stream.write_all(self.head(head).as_bytes())
    }

    /// The head as a request has it, with the right address in place of HOST.
    fn head(&self, head: &str) -> String {
        let port = self.host.split(':').nth(1).unwrap();
        let head = head.replace("HOST", &self.host).replace("PORT", port);
        let (line, headers) = head.split_once('\n').unwrap_or((&head, ""));
        let version = if line.contains(" HTTP/") {
            ""
        } else {
            " HTTP/1.1"
        };
        format!("{line}{version}\n{headers}\n\n").replace('\n', "\r\n")
    }

    /// None if the hub closed the connection.
    fn reply(&mut self) -> Option<Reply> {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            match self.stream.read(&mut byte) {
                Ok(1) => head.push(byte[0]),
                Ok(_) => return None,
                Err(error) if error.kind() == io::ErrorKind::ConnectionReset => return None,
                Err(error) if error.kind() == io::ErrorKind::ConnectionAborted => return None,
                Err(error) => panic!("no answer: {error}"),
            }
        }
        let head = String::from_utf8(head).unwrap();
        let mut head = head.trim_end().split("\r\n").map(String::from);
        let status = head.next().unwrap();
        let status = status.split(' ').nth(1).unwrap().parse().unwrap();
        let head: Vec<_> = head.filter(|line| !line.starts_with("date:")).collect();
        let is_gzip = head.iter().any(|line| line == "content-encoding: gzip");
        self.gzip = is_gzip.then(|| GzDecoder::new(Vec::new()));
        let mut lengths = head
            .iter()
            .filter_map(|line| line.strip_prefix("content-length: "));
        let length = lengths.next().map_or(0, |length| length.parse().unwrap());
        let mut body = vec![0; length];
        self.stream.read_exact(&mut body).unwrap();
        let body = if head.iter().any(|line| line == "content-type: image/png") {
            String::from_utf8_lossy(&body).into_owned()
        } else {
            String::from_utf8(body).unwrap()
        };
        Some(Reply { status, head, body })
    }

    /// The next event of a stream without its empty line.
    fn event(&mut self) -> Result<String, End> {
        loop {
            if let Some((event, rest)) = self.rest.split_once("\n\n") {
                let event = event.to_string();
                self.rest = rest.into();
                return Ok(event);
            }
            let broken = |_| End::Broken;
            let mut size = Vec::new();
            while !size.ends_with(b"\r\n") {
                let mut byte = [0];
                self.stream.read_exact(&mut byte).map_err(broken)?;
                size.push(byte[0]);
            }
            let size = str::from_utf8(&size).unwrap().trim_end();
            let size = usize::from_str_radix(size, 16).unwrap();
            let mut piece = vec![0; size + 2];
            self.stream.read_exact(&mut piece).map_err(broken)?;
            piece.truncate(size);
            if size == 0 {
                assert_eq!(self.rest, "", "the last event is not complete");
                if let Some(gzip) = &mut self.gzip {
                    gzip.try_finish().expect("the data has its end");
                }
                return Err(End::Whole);
            }
            if let Some(gzip) = &mut self.gzip {
                gzip.write_all(&piece).unwrap();
                gzip.flush().unwrap();
                piece = mem::take(gzip.get_mut());
            }
            self.rest += str::from_utf8(&piece).unwrap();
        }
    }

    /// The next event that has the whole state.
    fn state(&mut self) -> Result<Value, End> {
        let event = self.event()?;
        // This comes before the first one.
        if event == "retry: 1000" {
            return self.state();
        }
        let json = event
            .strip_prefix("data: ")
            .unwrap_or_else(|| panic!("{event}"));
        assert!(!json.contains(['\n', '\r']));
        Ok(serde_json::from_str(json).unwrap())
    }
}

impl Reply {
    fn text(&self, field: &str) -> String {
        self.json()[field].as_str().unwrap().to_string()
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }

    /// The token in the cookie, and its rules.
    fn cookie(&self) -> (String, String) {
        let mut cookies = self
            .head
            .iter()
            .filter_map(|line| line.strip_prefix("set-cookie: t3th3r="));
        let (token, rules) = cookies.next().unwrap().split_once("; ").unwrap();
        assert!(cookies.next().is_none());
        (token.into(), rules.into())
    }

    /// The status and the error of a refusal.
    fn error(&self) -> String {
        assert!(self.has("content-type: application/json"));
        format!("{} {}", self.status, self.text("error"))
    }

    fn has(&self, header: &str) -> bool {
        self.head.iter().any(|line| line == header)
    }
}

#[test]
fn a_code_gives_a_token_and_the_token_stores_buckets() {
    let hub = Hub::start("token");
    let code = hub.code();
    // People write a code as they like.
    let written = code.to_lowercase().replace('-', " ");
    let reply = hub.pair(&written, FIRST, "First");
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(reply.text("name"), "First");
    let token = reply.text("token");
    assert_eq!(token.len(), 64);
    assert!(token.bytes().all(|digit| digit.is_ascii_hexdigit()));

    let before = unix_ms();
    let reply = hub.ingest(&token, EXAMPLE);
    let after = unix_ms();
    assert_eq!((reply.status, &*reply.body), (200, r#"{"rejected":0}"#));
    // The last bucket began 7,020 ms before the request, by the boot clock.
    let first_ms = hub.rows("SELECT first_ms + 7020 FROM buckets WHERE first_seq = 27");
    let first_ms: u64 = first_ms[0].parse().unwrap();
    assert!((before..=after).contains(&first_ms));

    // The new token of the same machine replaces the old one, and its history stays the same.
    let again = hub.token(FIRST, "Renamed");
    assert_eq!(hub.ingest(&token, EXAMPLE).error(), "401 unauthorized");
    assert_eq!(hub.ingest(&again, EXAMPLE).status, 200);
    assert_eq!(hub.rows("SELECT name FROM nodes"), ["Renamed"]);
    assert_eq!(hub.rows("SELECT count(*) FROM buckets"), ["6"]);
    assert_eq!(hub.rows("SELECT count(*) FROM credentials"), ["1"]);

    // No file and no line holds a secret, and no line holds a name or an address.
    for file in fs::read_dir(&hub.folder.0).unwrap() {
        let bytes = fs::read(file.unwrap().path()).unwrap();
        let letters = code.replace('-', "");
        for secret in [&token, &again, &code, &letters] {
            let found = bytes.windows(secret.len()).any(|w| w == secret.as_bytes());
            assert!(!found);
        }
    }
    let version = env!("CARGO_PKG_VERSION");
    let port = hub.port;
    assert_eq!(
        hub.lines(),
        [
            format!("started version={version} pid={}", std::process::id()),
            format!("listening port={port} tailscale=no"),
            "paired".into(),
            "paired".into(),
            "refused reason=unauthorized count=1".into(),
        ]
    );
    // A command finds the port.
    assert_eq!(database::port(&hub.folder.db()), Ok(Some(port)));
}

#[test]
fn five_wrong_codes_cancel_a_code() {
    let hub = Hub::start("wrong codes");
    // Without any code nobody counts.
    assert_eq!(hub.pair(WRONG, FIRST, "First").error(), "403 wrong_code");
    let first = hub.code();
    for wrong in 1..=4 {
        assert_eq!(hub.pair(WRONG, FIRST, "First").error(), "403 wrong_code");
        let count = hub.rows("SELECT wrong FROM pair_codes");
        assert_eq!(count, [wrong.to_string()]);
    }
    let second = hub.code();
    let wrong = hub.pair(WRONG, FIRST, "First");
    assert!(hub.lines().contains(&"codes_cancelled".into()));
    let cancelled = hub.pair(&first, FIRST, "First");
    // The new code is still good, but only once.
    assert_eq!(hub.pair(&second, FIRST, "First").status, 200);
    let used = hub.pair(&second, FIRST, "First");
    // A code is valid for 10 minutes.
    let now = unix_ms();
    let mut db = hub.folder.db();
    let old = new_code(&mut db, false, now - 600_000).unwrap();
    let expired = hub.pair(&old, FIRST, "First");
    let still_good = new_code(&mut db, false, now - 580_000).unwrap();
    assert_eq!(hub.pair(&still_good, FIRST, "First").status, 200);

    // Nobody can see why a code is wrong.
    for reply in [&cancelled, &used, &expired] {
        assert_eq!(reply.error(), "403 wrong_code");
        assert_eq!((&reply.head, &reply.body), (&wrong.head, &wrong.body));
    }
    let cancelled = hub
        .lines()
        .iter()
        .filter(|l| *l == "codes_cancelled")
        .count();
    assert_eq!(cancelled, 1);
}

#[test]
fn one_code_is_good_for_one_of_two_machines_at_once() {
    let hub = Hub::start("at once");
    for _ in 0..10 {
        let code = hub.code();
        let start = Barrier::new(2);
        let mut results = thread::scope(|scope| {
            [FIRST, SECOND]
                .map(|node| {
                    let (hub, code, start) = (&hub, &code, &start);
                    scope.spawn(move || {
                        let mut client = hub.connect();
                        start.wait();
                        client.send(PAIR, &pair_request(code, node, "Name"));
                        client.reply().unwrap().status
                    })
                })
                .map(|thread| thread.join().unwrap())
        });
        results.sort();
        assert_eq!(results, [200, 403]);
    }
}

#[test]
fn machines_with_one_name_get_different_names() {
    let hub = Hub::start("names");
    let name = |node: u32, name: &str| {
        let reply = hub.pair(&hub.code(), &format!("{node:032x}"), name);
        assert_eq!(reply.status, 200, "{}", reply.body);
        reply.text("name")
    };
    assert_eq!(name(1, "Studio"), "Studio");
    assert_eq!(name(2, "Studio"), "Studio (2)");
    assert_eq!(name(3, "Studio"), "Studio (3)");
    // Pairing again changes nothing, unless a better name is free now.
    assert_eq!(name(2, "Studio"), "Studio (2)");
    assert_eq!(name(1, "Office"), "Office");
    assert_eq!(name(3, "Studio"), "Studio");
    // The longest name, with letters of more than one byte.
    let long = "é".repeat(64);
    assert_eq!(name(4, &long), long);
    assert_eq!(name(5, &long), "é".repeat(60) + " (2)");
    assert_eq!(name(6, &long), "é".repeat(60) + " (3)");
    let mut all = names(&hub.folder.db(), Role::Machine).unwrap();
    assert_eq!(all.len(), 6);
    all.dedup();
    assert_eq!(all.len(), 6);
}

#[test]
fn a_machine_and_a_browser_never_have_the_same_name() {
    let hub = Hub::start("one list");
    let machine = |node: &str, name: &str| {
        let reply = hub.pair(&hub.code(), node, name);
        assert_eq!(reply.status, 200, "{}", reply.body);
        (reply.text("name"), reply.text("token"))
    };
    let viewer = |name: &str| {
        let reply = hub.pair_viewer(&hub.viewer_code(name));
        assert_eq!(reply.status, 200, "{}", reply.body);
        (reply.text("name"), reply.cookie().0)
    };
    let (first, of_machine) = machine(FIRST, "Studio");
    let (second, of_viewer) = viewer("Studio");
    let (third, _) = machine(SECOND, "Studio");
    assert_eq!(
        [&first, &second, &third],
        ["Studio", "Studio (2)", "Studio (3)"]
    );
    // The machine keeps its own name, but it cannot take the one of a browser.
    assert_eq!(machine(FIRST, "Studio").0, "Studio");
    let (renamed, of_machine_now) = machine(FIRST, "Studio (2)");
    assert_eq!(renamed, "Studio (2) (2)");
    assert_eq!(hub.ingest(&of_machine, EXAMPLE).error(), "401 unauthorized");
    let long = "é".repeat(64);
    assert_eq!(viewer(&long).0, long);
    assert_eq!(viewer(&long).0, "é".repeat(60) + " (2)");

    let db = hub.folder.db();
    let machines = ["Studio (2) (2)", "Studio (3)"];
    let long_ones = ["é".repeat(60) + " (2)", long];
    let viewers = ["Studio (2)", &*long_ones[0], &*long_ones[1]];
    assert_eq!(names(&db, Role::Machine).unwrap(), machines);
    assert_eq!(names(&db, Role::Viewer).unwrap(), viewers);

    // Each name takes only its own token away.
    let can_read = || hub.devices(&bearer(&of_viewer)).status == 200;
    let can_send = || hub.ingest(&of_machine_now, EXAMPLE).status == 200;
    assert_eq!(revoke(&db, "Studio"), Ok(None));
    assert!(can_read() && can_send());
    assert_eq!(revoke(&db, "Studio (2)"), Ok(Some(Role::Viewer)));
    assert!(!can_read() && can_send());
    // Nothing of a browser stays.
    assert_eq!(revoke(&db, "Studio (2)"), Ok(None));
    assert_eq!(names(&db, Role::Viewer).unwrap(), long_ones);
    assert_eq!(revoke(&db, "Studio (2) (2)"), Ok(Some(Role::Machine)));
    assert!(!can_send());
    assert_eq!(names(&db, Role::Machine).unwrap(), machines);
    // The name of the browser is free again.
    assert_eq!(viewer("Studio (2)").0, "Studio (2)");
}

#[test]
fn a_request_with_mistakes_is_no_guess() {
    let hub = Hub::start("no guess");
    hub.code();
    let good = pair_request(WRONG, FIRST, "First");
    let check = |head: &str, body: &[u8], expected: &str| {
        assert_eq!(hub.ask(head, body).error(), expected, "{head}");
        assert_eq!(hub.rows("SELECT wrong FROM pair_codes"), ["0"], "{head}");
    };
    // Who the caller wants to reach.
    let json = "Content-Type: application/json";
    for (host, expected) in [
        ("X: y", "400 bad_request"),
        ("Host: HOST\nHost: HOST", "400 bad_request"),
        ("Host: HOST\nHost: hub.example:PORT", "400 bad_request"),
        ("Host: ", "421 wrong_host"),
        ("Host: hub.example:PORT", "421 wrong_host"),
        ("Host: hub.example", "421 wrong_host"),
        ("Host: 127.0.0.1", "421 wrong_host"),
        ("Host: 127.0.0.1:1", "421 wrong_host"),
        ("Host: localhost", "421 wrong_host"),
        ("Host: localhost:1", "421 wrong_host"),
        ("Host: 100.64.0.1:PORT", "421 wrong_host"),
        // Which page made a browser send it.
        ("Host: HOST\nOrigin: null", "403 wrong_origin"),
        (
            "Host: HOST\nOrigin: http://hub.example:PORT",
            "403 wrong_origin",
        ),
        ("Host: HOST\nOrigin: https://HOST", "403 wrong_origin"),
        ("Host: HOST\nOrigin: http://127.0.0.1", "403 wrong_origin"),
        (
            "Host: HOST\nOrigin: http://localhost:PORT",
            "403 wrong_origin",
        ),
        (
            "Host: HOST\nOrigin: http://HOST\nOrigin: null",
            "403 wrong_origin",
        ),
    ] {
        check(&format!("POST /v1/pair\n{host}\n{json}"), &good, expected);
        // All this comes before the path.
        check(&format!("GET /other\n{host}"), b"", expected);
    }
    check("POST /v1/pair HTTP/1.0\nX: y", &good, "400 bad_request");
    for (line, expected) in [
        ("GET /v1/pair", "405 wrong_method"),
        ("PUT /v1/pair", "405 wrong_method"),
        ("GET /v1/ingest", "405 wrong_method"),
        ("POST /", "405 wrong_method"),
        ("OPTIONS /v1/ingest", "405 wrong_method"),
        ("OPTIONS *", "404 not_found"),
        ("GET /favicon.ico", "404 not_found"),
        ("POST /v1/pair/", "404 not_found"),
        ("POST /V1/PAIR", "404 not_found"),
        ("POST //v1/pair", "404 not_found"),
        ("POST /v1/%70air", "404 not_found"),
    ] {
        check(&format!("{line}\nHost: HOST\n{json}"), &good, expected);
    }
    // A page can send these types to another address without a question. JSON it cannot.
    for kind in [
        "X: y",
        "Content-Type: text/plain",
        "Content-Type: multipart/form-data",
        "Content-Type: text/plain; a=application/json",
    ] {
        let head = format!("POST /v1/pair\nHost: HOST\n{kind}");
        check(&head, &good, "415 not_json");
        // This comes before the token.
        let head = format!("POST /v1/ingest\nHost: HOST\n{kind}");
        check(&head, b"{", "415 not_json");
    }
    for (code, node, name) in [
        (WRONG, "", "First"),
        (WRONG, &FIRST[1..], "First"),
        (WRONG, &format!("{FIRST}0"), "First"),
        (WRONG, &FIRST.replace('0', "g"), "First"),
        (WRONG, &FIRST.to_uppercase(), "First"),
        (WRONG, FIRST, ""),
        (WRONG, FIRST, "two\nlines"),
        (WRONG, FIRST, "\u{1b}[31mred"),
        (WRONG, FIRST, &"é".repeat(65)),
    ] {
        check(PAIR, &pair_request(code, node, name), "400 bad_request");
    }
    for body in ["", "{", "[]", r#"{"code": "BBBB-BBBB"}"#, "\u{0}"] {
        check(PAIR, body.as_bytes(), "400 bad_request");
    }

    // The same request without a mistake is a guess.
    for host in ["Host: HOST", "Host: localhost:PORT"] {
        for origin in ["X: y", "Origin: http://"] {
            let origin = origin.replace("//", &format!("//{}", &host[6..]));
            let head = format!("POST /v1/pair\n{host}\n{origin}\n{json}");
            assert_eq!(hub.ask(&head, &good).error(), "403 wrong_code", "{head}");
        }
    }
    assert_eq!(hub.rows("SELECT wrong FROM pair_codes"), ["4"]);
}

#[test]
fn every_bad_token_gets_the_same_answer() {
    let hub = Hub::start("tokens");
    let token = hub.token(FIRST, "First");
    let missing = hub.ask(INGEST, b"{");
    assert_eq!(missing.error(), "401 unauthorized");
    assert!(missing.has("www-authenticate: Bearer"));
    let check = |what: &str, authorization: &str| {
        // The body is broken, but the token comes first.
        let reply = hub.ask(&format!("{INGEST}\n{authorization}"), b"{");
        assert_eq!(reply.status, 401, "{what}");
        assert_eq!((&reply.head, &reply.body), (&missing.head, &missing.body));
    };
    let right = format!("Authorization: Bearer {token}");
    check("empty", "Authorization: Bearer ");
    check(
        "unknown",
        &format!("Authorization: Bearer {}", "0".repeat(64)),
    );
    check("other scheme", &format!("Authorization: Basic {token}"));
    check("too long", &format!("{right}0"));
    check("twice", &format!("{right}\n{right}"));
    check("other header", &format!("X-Token: {token}"));
    let reply = hub.ask(&format!("{INGEST}\n{right}"), b"{");
    assert_eq!(reply.error(), "400 bad_request");
    // The answer does not wait for the body, which never comes here.
    let mut client = hub.connect();
    let head = format!("{}\nContent-Length: 2097152", with_token(WRONG));
    client.raw(&head).unwrap();
    assert_eq!(client.reply().unwrap().error(), "401 unauthorized");

    hub.execute("UPDATE credentials SET address = '100.64.0.9'");
    check("from another address", &right);
    hub.execute("UPDATE credentials SET address = '127.0.0.1', role = 'viewer'");
    check("of a viewer", &right);
    hub.execute("UPDATE credentials SET role = 'machine'");

    // A revoked token stops at once, also on an open connection and in the middle of a body.
    let second = hub.token(SECOND, "Second");
    let mut client = hub.connect();
    client.send(&with_token(&token), run_number(2).as_bytes());
    assert_eq!(client.reply().unwrap().status, 200);
    // Reading a body can take longer than a command needs. So the hub reads it before it looks at
    // the token again, and a broken one gets the answer for that.
    let broken = run_number(4).replace("\"live\"", "\"life\"");
    let halves = [
        (run_number(4), "401 unauthorized"),
        (broken, "400 bad_request"),
    ];
    let halves = halves.map(|(body, expected)| {
        let mut half = hub.connect();
        let head = format!("{}\nContent-Length: {}", with_token(&token), body.len());
        half.raw(&head).unwrap();
        half.stream.write_all(&body.as_bytes()[..50]).unwrap();
        (half, body, expected)
    });
    // The hub has looked at the token by then.
    thread::sleep(Duration::from_millis(500));
    let db = hub.folder.db();
    assert_eq!(revoke(&db, "Third"), Ok(None));
    assert_eq!(names(&db, Role::Machine).unwrap(), ["First", "Second"]);
    assert_eq!(revoke(&db, "First"), Ok(Some(Role::Machine)));
    client.send(&with_token(&token), run_number(3).as_bytes());
    assert_eq!(client.reply().unwrap().error(), "401 unauthorized");
    for (mut half, body, expected) in halves {
        half.stream.write_all(&body.as_bytes()[50..]).unwrap();
        assert_eq!(half.reply().unwrap().error(), expected);
    }
    check("revoked", &right);
    // The history and the other machine stay.
    assert_eq!(hub.rows("SELECT count(*) FROM buckets"), ["6"]);
    assert_eq!(hub.ingest(&second, EXAMPLE).status, 200);
    assert_eq!(revoke(&db, "First"), Ok(Some(Role::Machine)));
}

#[test]
fn a_body_has_a_limit() {
    let hub = Hub::start("limits");
    let token = hub.token(FIRST, "First");
    // A connection that breaks is not a long body.
    let mut client = hub.connect();
    client.raw(&format!("{PAIR}\nContent-Length: 9")).unwrap();
    client.stream.write_all(b"{").unwrap();
    drop(client);
    eventually(|| hub.lines().get(3).cloned());
    assert_eq!(hub.lines()[3], "refused reason=bad_request count=1");

    hub.code();
    let mut request = pair_request(WRONG, FIRST, "First");
    request.resize(4 * 1024 + 1, b' ');
    assert_eq!(hub.ask(PAIR, &request).error(), "413 too_large");
    assert_eq!(hub.rows("SELECT wrong FROM pair_codes"), ["0"]);
    request.pop();
    assert_eq!(hub.ask(PAIR, &request).error(), "403 wrong_code");
    let mut request = json!({ "code": WRONG }).to_string().into_bytes();
    request.resize(4 * 1024 + 1, b' ');
    assert_eq!(hub.ask(PAIR_VIEWER, &request).error(), "413 too_large");
    assert_eq!(hub.rows("SELECT wrong FROM pair_codes"), ["1"]);

    let head = with_token(&token);
    let mut request = EXAMPLE.as_bytes().to_vec();
    request.resize(2 * 1024 * 1024 + 1, b' ');
    assert_eq!(hub.ask(&head, &request).error(), "413 too_large");
    assert_eq!(hub.rows("SELECT count(*) FROM buckets"), ["0"]);
    // Also if the caller does not say how long it is.
    let mut client = hub.connect();
    client
        .raw(&format!("{head}\nTransfer-Encoding: chunked"))
        .unwrap();
    let _ = write!(client.stream, "{:x}\r\n", request.len());
    let _ = client.stream.write_all(&request);
    assert_eq!(client.reply().unwrap().error(), "413 too_large");
    request.pop();
    assert_eq!(hub.ask(&head, &request).status, 200);
    assert_eq!(hub.rows("SELECT count(*) FROM buckets"), ["6"]);

    // A long header gets an answer without a body.
    let head = |length| format!("GET /\nHost: HOST\nX: {}", "y".repeat(length));
    assert_eq!(hub.ask(&head(47 * 1024), b"").status, 200);
    assert_eq!(hub.ask(&head(48 * 1024), b"").status, 431);
}

#[test]
fn the_answer_tells_what_was_wrong_with_the_buckets() {
    let hub = Hub::start("buckets");
    let token = hub.token(FIRST, "First");
    let other = EXAMPLE.replace("\"version\": 2", "\"version\": 3");
    let reply = hub.ingest(&token, &other);
    assert_eq!(reply.error(), "400 unsupported_version");
    let reply = hub.ingest(&token, r#"{"live": {"version": 1}}"#);
    assert_eq!(reply.error(), "400 unsupported_version");
    let reply = hub.ingest(&token, &EXAMPLE.replace("\"buckets\"", "\"bucket\""));
    assert_eq!(reply.error(), "400 bad_request");

    // One bucket that nobody can read, one that breaks a rule, and two unknown series.
    let text = EXAMPLE
        .replace("\"first_seq\": 4,", "\"first_seq\": \"4\",")
        .replace("\"first_seq\": 14,", "\"first_seq\": 13,")
        .replacen("\"memory_used\"", "\"future_metric\"", 1)
        .replacen("\"core_power\"", "\"future_power\"", 1);
    let reply = hub.ingest(&token, &text);
    assert_eq!((reply.status, &*reply.body), (200, r#"{"rejected":2}"#));
    assert_eq!(
        hub.rows("SELECT first_seq FROM buckets ORDER BY first_seq"),
        ["1", "16", "24", "27"]
    );
    // A second line of each kind comes a minute later at the earliest.
    let reply = hub.ingest(&token, &text);
    assert_eq!((reply.status, &*reply.body), (200, r#"{"rejected":2}"#));
    assert_eq!(
        hub.lines()[2..],
        [
            "paired",
            "refused reason=unsupported_version count=1",
            "refused reason=bad_request count=1",
            "rejected buckets=2",
            "dropped series=2",
        ]
    );
}

/// The report of a machine about its tokens, with the days given as JSON.
fn usage(source: &str, rest: &str, days: &str) -> String {
    format!(r#"{{"version":1,"source":"{source}","is_on":true,{rest}"days":[{days}]}}"#)
}

/// A day that is over everywhere.
fn day_before(days: i64) -> String {
    Date(unix_ms() as i64 / 86_400_000 - days).to_string()
}

/// The time of an answer with the days, and the rest of it. Midnight can come between two answers.
fn without_now(answer: &[u8]) -> (u64, Value) {
    let mut year: Value = serde_json::from_slice(answer).unwrap();
    let parts = year.as_object_mut().unwrap();
    let [now, _, _] = ["now_ms", "today", "from"].map(|name| parts.remove(name).unwrap());
    (now.as_u64().unwrap(), year)
}

#[test]
fn the_days_of_a_machine_go_in_with_its_token() {
    let hub = Hub::start("usage");
    let (first, second) = (hub.token(FIRST, "First"), hub.token(SECOND, "Second"));
    let send =
        |token: &str, body: &str| hub.ask(&format!("{USAGE}\n{}", bearer(token)), body.as_bytes());
    let (day, before) = (day_before(5), day_before(6));
    let row = |day: &str, tokens: u64| {
        format!(r#"{{"day":"{day}","model":"example-model-1","tokens":{tokens}}}"#)
    };
    let rest = format!(r#""first":"{day}","#);
    let days = [row(&day, 5), row(&before, 0), row("1970-01-01", 5)].join(",");
    let body = usage("claude_code", &rest, &days);
    let reply = send(&first, &body);
    let expected = r#"{"stored":1,"known":0,"before_first":1,"rejected":1}"#;
    assert_eq!((reply.status, &*reply.body), (200, expected));
    let reply = send(&first, &body);
    let expected = r#"{"stored":0,"known":1,"before_first":1,"rejected":1}"#;
    assert_eq!((reply.status, &*reply.body), (200, expected));
    let stored = "SELECT node || ' ' || source || ' ' || day || ' ' || tokens FROM token_days ORDER BY source";
    assert_eq!(hub.rows(stored), [format!("1 claude_code {day} 5")]);

    // Codex from one machine and for one account.
    let codex = |total: u64| {
        let day = format!(r#"{{"day":"{day}","tokens":7}}"#);
        usage("codex", &format!(r#""total":{total},"#), &day)
    };
    assert_eq!(send(&second, &codex(100)).status, 200);
    assert_eq!(send(&first, &codex(100)).error(), "409 other_machine");
    assert_eq!(send(&second, &codex(49)).error(), "409 other_account");
    assert_eq!(send(&second, &codex(100)).error(), "409 other_account");
    let both = [format!("1 claude_code {day} 5"), format!("0 codex {day} 7")];
    assert_eq!(hub.rows(stored), both);

    let other = body.replace("\"version\":1", "\"version\":2");
    assert_eq!(send(&first, &other).error(), "400 unsupported_version");
    for broken in [
        body.replace("\"days\"", "\"day\""),
        body.replace("\"tokens\":5", "\"tokens\":-5"),
    ] {
        assert_eq!(send(&first, &broken).error(), "400 bad_request");
    }
    // The log has no day, no model and no number of tokens.
    assert_eq!(
        hub.lines()[2..],
        [
            "paired",
            "paired",
            "rejected usage_days=1",
            "refused reason=other_machine count=1",
            "refused reason=other_account count=1",
            "refused reason=unsupported_version count=1",
            "refused reason=bad_request count=1",
        ]
    );
}

#[test]
fn only_a_machine_with_its_token_can_send_days() {
    let hub = Hub::start("usage token");
    let token = hub.token(FIRST, "First");
    let viewer = hub.viewer("Browser");
    let good = usage("claude_code", "", "");
    let right = bearer(&token);
    let own = bearer(&hub.own.1);
    // The body is broken, but the token comes first.
    for wrong in [
        "X: y",
        &bearer(WRONG),
        &bearer(&viewer),
        &cookie(&viewer),
        &own,
        &format!("{right}\n{right}"),
    ] {
        let reply = hub.ask(&format!("{USAGE}\n{wrong}"), b"{");
        assert_eq!(reply.error(), "401 unauthorized", "{wrong}");
    }
    // The answer does not wait for the body, which never comes here.
    let mut client = hub.connect();
    let head = format!("{USAGE}\n{}\nContent-Length: 2097152", bearer(WRONG));
    client.raw(&head).unwrap();
    assert_eq!(client.reply().unwrap().error(), "401 unauthorized");

    let head = format!("{USAGE}\n{right}");
    let plain = head.replace("application/json", "text/plain");
    assert_eq!(hub.ask(&plain, good.as_bytes()).error(), "415 not_json");
    let foreign = format!("{head}\nOrigin: http://example.com");
    assert_eq!(
        hub.ask(&foreign, good.as_bytes()).error(),
        "403 wrong_origin"
    );
    let get = head.replace("POST", "GET");
    assert_eq!(hub.ask(&get, b"").error(), "405 wrong_method");
    let page = head.replace("/v1", "/t3th3r/v1");
    assert_eq!(hub.ask(&page, good.as_bytes()).error(), "404 not_found");

    let mut long = good.clone().into_bytes();
    long.resize(2 * 1024 * 1024 + 1, b' ');
    assert_eq!(hub.ask(&head, &long).error(), "413 too_large");
    long.pop();
    assert_eq!(hub.ask(&head, &long).status, 200);

    // A revoked token stops at once, also in the middle of a body.
    let mut half = hub.connect();
    half.raw(&format!("{head}\nContent-Length: {}", good.len()))
        .unwrap();
    half.stream.write_all(&good.as_bytes()[..9]).unwrap();
    // The hub has looked at the token by then.
    thread::sleep(Duration::from_millis(500));
    hub.execute("DELETE FROM settings WHERE name GLOB 'usage *'");
    assert_eq!(revoke(&hub.folder.db(), "First"), Ok(Some(Role::Machine)));
    half.stream.write_all(&good.as_bytes()[9..]).unwrap();
    assert_eq!(half.reply().unwrap().error(), "401 unauthorized");
    assert_eq!(hub.ask(&head, good.as_bytes()).error(), "401 unauthorized");
    assert_eq!(
        hub.rows("SELECT count(*) FROM settings WHERE name GLOB 'usage *'"),
        ["0"]
    );
}

#[test]
fn a_paired_browser_reads_the_tokens_of_each_day() {
    let hub = Hub::start("usage days");
    let (first, second) = (hub.token(FIRST, "First"), hub.token(SECOND, "Second"));
    let viewer = hub.viewer("Browser");
    let ways = [cookie(&viewer), bearer(&viewer), bearer(&hub.own.1)];
    let read = || {
        let all = BOTH.iter().flat_map(|path| {
            let head = move |way| format!("GET {path}/usage/days\nHost: HOST\n{way}");
            ways.iter().map(head)
        });
        let mut answers = all.map(|head| {
            let reply = hub.ask(&head, b"");
            assert_eq!(reply.status, 200, "{head}");
            assert_eq!(reply.head[0], "content-type: application/json");
            assert!(!reply.head.iter().any(|line| line.starts_with("set-cookie")));
            let (now, year) = without_now(reply.body.as_bytes());
            assert!(unix_ms().abs_diff(now) < 60_000);
            year
        });
        let first = answers.next().unwrap();
        assert!(answers.all(|answer| answer == first));
        first
    };
    let empty = read();
    assert_eq!(empty["tokens"], Value::Null);
    assert_eq!(empty["days"], json!([]));
    assert_eq!(empty["sources"].as_array().unwrap().len(), 3);

    let [day, next] = [6, 5].map(day_before);
    let send = |token: &str, report: String| {
        let head = format!("{USAGE}\n{}", bearer(token));
        assert_eq!(hub.ask(&head, report.as_bytes()).status, 200);
    };
    let row = |day: &str, tokens: u64| {
        format!(r#"{{"day":"{day}","model":"example-model-1","tokens":{tokens}}}"#)
    };
    let first_day = format!(r#""first":"{day}","#);
    let days = [row(&day, 5), row(&next, 0)].join(",");
    send(&first, usage("claude_code", &first_day, &days));
    send(&second, usage("claude_code", &first_day, &row(&day, 10)));
    let year = read();
    assert_eq!(
        (&year["tokens"], &year["is_exact"]),
        (&json!(15), &json!(false))
    );
    // Nobody has switched Codex on, so it is not missing.
    assert_eq!(
        year["days"],
        json!([
            {"day": day, "tokens": 15, "level": 4,
                "claude_code": {"tokens": 15, "level": 4}},
            {"day": next, "tokens": 0, "missing": ["claude_code:1"],
                "claude_code": {"tokens": 0}},
        ])
    );
}

/// The snapshot and all buckets of the same request are more important than the list.
#[test]
fn a_bad_list_of_programs_costs_only_the_list() {
    let hub = Hub::start("programs");
    let token = hub.token(FIRST, "First");
    let viewer = hub.viewer("Browser");
    let good = r#"{"name": "good", "cpu_percent": 1.5, "memory_bytes": 1}"#;
    let list = |rows: &str| {
        format!(
            r#"{{"status": "measured", "source": "a", "scope": "b", "window_start_unix_ms": 1,
                "observed_at_unix_ms": 2, "by_cpu": [{rows}], "by_memory": [{good}]}}"#
        )
    };
    let numbers = ["-1", "1e300", "1e999", "101", "null", "\"NaN\"", "[]"];
    let row = |cpu: &str| format!(r#"{{"name": "bad", "cpu_percent": {cpu}, "memory_bytes": 1}}"#);
    let mut rows: Vec<_> = numbers.iter().map(|cpu| row(cpu)).collect();
    rows.extend([
        r#"["bad", 1.5, 1]"#.into(),
        r#"{"name": "bad", "cpu_percent": 1.5}"#.into(),
        good.replace("1.5", "2.5"),
        "7".into(),
    ]);
    let with_good = |bad: &String| (list(&format!("{good}, {bad}")), true);
    let mut lists: Vec<_> = rows.iter().map(with_good).collect();
    let eleven: Vec<_> = (0..11)
        .map(|n| row("1").replace("bad", &n.to_string()))
        .collect();
    lists.push((list(&eleven.join(",")), true));
    let parts = [
        "null",
        "7",
        "true",
        "\"text\"",
        "[]",
        "[1, 2]",
        "{}",
        r#"{"status": 1}"#,
    ];
    lists.extend(parts.map(|part| (part.into(), false)));
    lists.push((list(good).replace("measured", "future"), false));
    lists.push((list(good).replace("\"scope\"", "\"other\""), false));
    lists.push((list(good).replace(": 2,", ": 9007199254740992,"), false));

    let (send, read) = (
        with_token(&token),
        format!("GET /v1/devices\nHost: HOST\n{}", bearer(&viewer)),
    );
    // One connection for everything.
    let mut client = hub.connect();
    let mut stored = 0;
    for (run, (list, is_there)) in (2..).zip(&lists) {
        // In each request the clock of the machine is 100 s further. So none is late, however slow this
        // computer is, and the list never goes away because of that.
        let version = format!("0.{run}.0");
        let body = run_number(run)
            .replace("5663", &(5_663 + run * 100).to_string())
            .replace("0.1.0", &version)
            .replace(
                "\"gpus\": []",
                &format!("\"gpus\": [], \"programs\": {list}"),
            );
        assert!(body.contains(list));
        client.send(&send, body.as_bytes());
        let reply = client.reply().unwrap();
        assert_eq!(
            (reply.status, &*reply.body),
            (200, r#"{"rejected":0}"#),
            "{list}"
        );
        stored += 6;
        let count = hub.rows("SELECT count(*) FROM buckets");
        assert_eq!(count, [stored.to_string()], "{list}");
        client.send(&read, b"");
        let answer = client.reply().unwrap().json();
        let device = &answer["devices"][0];
        assert_eq!(device["agent_version"], version, "{list}");
        let programs = &device["programs"];
        assert_eq!(programs.is_object(), *is_there, "{list}");
        if *is_there {
            let names = |list: &str| -> Vec<_> {
                let rows = programs[list].as_array().unwrap().iter();
                rows.map(|row| row["name"].as_str().unwrap()).collect()
            };
            let by_cpu = names("by_cpu");
            assert!(
                by_cpu == ["good"] || by_cpu == ["0", "1", "2", "3", "4"],
                "{list}"
            );
            assert_eq!(names("by_memory"), ["good"]);
        }
    }
    // Nothing of it is worth a line.
    let lines = hub.lines();
    assert_eq!(lines[2..], ["paired", "viewer_paired"]);
}

#[test]
fn an_error_of_the_database_stores_nothing() {
    let hub = Hub::start("error");
    let token = hub.token(FIRST, "First");
    hub.execute("CREATE TRIGGER fail BEFORE INSERT ON p300 BEGIN SELECT RAISE(ABORT, 'full'); END");
    for _ in 0..2 {
        assert_eq!(hub.ingest(&token, EXAMPLE).error(), "500 failed");
    }
    assert_eq!(hub.rows("SELECT count(*) FROM buckets"), ["0"]);
    hub.execute("DROP TRIGGER fail");
    assert_eq!(hub.ingest(&token, EXAMPLE).status, 200);
    assert_eq!(hub.rows("SELECT count(*) FROM buckets"), ["6"]);
    let error = "error Could not write to the database.";
    assert_eq!(hub.lines()[2..], ["paired", error]);
}

#[test]
fn a_busy_database_stops_nobody_else() {
    let hub = Hub::start("busy");
    let token = hub.token(FIRST, "First");
    let db = hub.folder.db();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    let mut agent = hub.connect();
    agent.send(&with_token(&token), EXAMPLE.as_bytes());
    for _ in 0..10 {
        assert_eq!(hub.ask("GET /\nHost: HOST", b"").status, 200);
        thread::sleep(Duration::from_millis(20));
    }
    // A terminal on this computer asks with the token of the hub.
    assert_eq!(hub.devices(&bearer(&hub.own.1)).status, 200);
    // The hub waits 5 seconds for the database, so the answers above came during that time.
    db.execute_batch("ROLLBACK").unwrap();
    assert_eq!(agent.reply().unwrap().status, 200);
}

#[test]
fn a_command_works_while_the_hub_stores() {
    let hub = Hub::start("command");
    let token = hub.token(FIRST, "First");
    thread::scope(|scope| {
        let agent = scope.spawn(|| {
            let mut client = hub.connect();
            for run in 1..=40 {
                client.send(&with_token(&token), run_number(run).as_bytes());
                assert_eq!(client.reply().unwrap().status, 200);
            }
        });
        for node in 2..12 {
            hub.token(&format!("{node:032x}"), "Name");
        }
        agent.join().unwrap();
    });
    assert_eq!(hub.rows("SELECT count(*) FROM buckets"), ["240"]);
    assert_eq!(hub.rows("SELECT count(*) FROM nodes"), ["11"]);
}

#[test]
fn the_page_holds_no_data_and_loads_only_from_the_hub() {
    let hub = Hub::start("page");
    hub.token(FIRST, "First");
    for host in ["HOST", "localhost:PORT"] {
        for (path, kind) in [
            ("/", "text/html; charset=utf-8"),
            ("/page.js", "text/javascript; charset=utf-8"),
            ("/page.css", "text/css; charset=utf-8"),
            ("/scheme.js", "text/javascript; charset=utf-8"),
            ("/icon.png", "image/png"),
        ] {
            let reply = hub.ask(&format!("GET {path}\nHost: {host}"), b"");
            assert_eq!(reply.status, 200);
            for header in [
                &*format!("content-type: {kind}"),
                "content-security-policy: default-src 'none'; script-src 'self'; \
                 style-src 'self'; img-src 'self'; connect-src 'self'; base-uri 'none'; \
                 form-action 'none'; frame-ancestors 'none'; require-trusted-types-for 'script'; \
                 trusted-types svelte-trusted-html",
                "x-content-type-options: nosniff",
                "cross-origin-resource-policy: same-origin",
                "referrer-policy: no-referrer",
                "cache-control: no-store",
            ] {
                assert!(reply.has(header), "{header} is not in {:?}", reply.head);
            }
            assert_eq!(reply.head.len(), 7);
            assert!(!reply.body.contains("First"));
        }
    }
    let page = hub.ask("GET /\nHost: HOST", b"").body;
    assert!(page.starts_with("<!doctype html>"));
    // The policy allows nothing inside of the page itself.
    for inline in ["<style", "style=", "<script>"] {
        assert!(!page.contains(inline), "{inline}");
    }
    assert!(page.contains("\"/icon.png\""));
    let icon = hub.ask("GET /icon.png\nHost: HOST", b"").body;
    assert!(icon.starts_with("\u{fffd}PNG"));
    // The number changes with the files, so an open page can notice a new hub.
    for file in ["/scheme.js", "/page.js", "/page.css"] {
        let (_, rest) = page.split_once(&format!("\"{file}?v=")).expect(file);
        let (number, _) = rest.split_once('"').unwrap();
        assert_eq!(number.len(), 12);
        let reply = hub.ask(&format!("GET {file}?v={number}\nHost: HOST"), b"");
        assert_eq!(reply.status, 200);
    }
}

#[test]
fn a_code_gives_a_browser_a_cookie_for_reading() {
    let hub = Hub::start("cookie");
    hub.token(FIRST, "First");
    let mut tokens = Vec::new();
    for (path, name) in BOTH.into_iter().zip(["Browser", "Browser (2)"]) {
        let code = hub.viewer_code("Browser");
        let letters = code.replace('-', "");
        let request = json!({ "code": letters }).to_string();
        let head = PAIR_VIEWER.replace("/t3th3r/v1", path);
        let reply = hub.ask(&head, request.as_bytes());
        assert_eq!(reply.status, 200, "{}", reply.body);
        assert_eq!(reply.json(), json!({ "name": name }));
        let (token, rules) = reply.cookie();
        assert_eq!(
            rules,
            "Path=/t3th3r; HttpOnly; SameSite=Strict; Max-Age=34560000"
        );
        assert_eq!(token.len(), 64);
        assert!(token.bytes().all(|digit| digit.is_ascii_hexdigit()));
        assert_eq!(hub.pair_viewer(&code).error(), "403 wrong_code");
        tokens.extend([token, code, letters]);
    }

    let token = &tokens[0];
    // Other programs on this computer have cookies too, with any bytes.
    let among = format!("Cookie: a=b; xt3th3r=1; ü=\"ü\"; t3th3r={token}; t3th3r=2");
    let two = format!("Cookie: a=b\n{}", cookie(token));
    let both = format!("{}\n{}", cookie(&tokens[3]), bearer(token));
    let wins = format!("{}\n{}", cookie(WRONG), bearer(token));
    let ways = [cookie(token), bearer(token), among, two, both, wins];
    let whole = hub.devices(&cookie(token)).json();
    let device = &whole["devices"][0];
    assert_eq!(device["name"], "First");
    let one = json!({ "device": device });
    for path in BOTH {
        for way in &ways {
            for (rest, expected) in [("", &whole), (&*format!("/{FIRST}"), &one)] {
                let reply = hub.ask(&format!("GET {path}/devices{rest}\nHost: HOST\n{way}"), b"");
                assert_eq!(reply.status, 200, "{path} {rest} {}", reply.body);
                let mut expected = expected.clone();
                expected["now_ms"] = reply.json()["now_ms"].clone();
                assert!(expected["now_ms"].as_u64().unwrap().abs_diff(unix_ms()) < 60_000);
                assert_eq!(reply.json(), expected);
                for header in [
                    "content-type: application/json",
                    "cache-control: no-store",
                    "x-content-type-options: nosniff",
                    "cross-origin-resource-policy: same-origin",
                    "content-security-policy: frame-ancestors 'none'",
                ] {
                    assert!(reply.has(header), "{header} is not in {:?}", reply.head);
                }
                // Only a pairing sets the cookie.
                assert_eq!(reply.head.len(), 6);
            }
        }
        for id in [SECOND, "First", "%FF", "%00", &FIRST.to_uppercase()] {
            let head = format!("GET {path}/devices/{id}\nHost: HOST");
            let reply = hub.ask(&format!("{head}\n{}", bearer(token)), b"");
            assert_eq!(reply.error(), "404 not_found", "{id}");
            assert_eq!(hub.ask(&head, b"").error(), "401 unauthorized", "{id}");
        }
    }

    // No file and no line holds a secret or the name of a browser.
    for file in fs::read_dir(&hub.folder.0).unwrap() {
        let bytes = fs::read(file.unwrap().path()).unwrap();
        for private in &tokens {
            let found = bytes
                .windows(private.len())
                .any(|w| w == private.as_bytes());
            assert!(!found);
        }
    }
    let of_pairing = |line: &String| line.contains("paired");
    let lines: Vec<_> = hub.lines().into_iter().filter(of_pairing).collect();
    assert_eq!(lines, ["paired", "viewer_paired", "viewer_paired"]);
}

#[test]
fn only_a_browser_that_is_paired_can_read() {
    let hub = Hub::start("readers");
    let of_machine = hub.token(FIRST, "First");
    let token = hub.viewer("Browser");
    let missing = hub.devices("X: y");
    assert_eq!(missing.error(), "401 unauthorized");
    let length = missing.body.len();
    assert_eq!(
        missing.head,
        [
            "content-type: application/json",
            "www-authenticate: Bearer",
            "cache-control: no-store",
            "x-content-type-options: nosniff",
            "cross-origin-resource-policy: same-origin",
            "content-security-policy: frame-ancestors 'none'",
            &format!("content-length: {length}"),
        ]
    );
    let check = |what: &str, headers: &str| {
        for path in BOTH {
            let one = format!("/devices/{FIRST}");
            let past = format!("/history?device={FIRST}&metric=cpu_usage&range=5m");
            let paths = [
                "/devices",
                "/devices/unknown",
                &one,
                "/stream",
                &past,
                "/history",
                "/history?device=unknown&metric=cpu_usage&range=5m",
                "/usage/days",
            ];
            for rest in paths {
                let head = format!("GET {path}{rest}\nHost: HOST\n{headers}");
                let reply = hub.ask(&head, b"");
                assert_eq!(reply.status, 401, "{what} {path}{rest}");
                assert_eq!((&reply.head, &reply.body), (&missing.head, &missing.body));
            }
        }
    };
    let unknown = "0".repeat(64);
    check("nothing", "X: y");
    check("unknown", &cookie(&unknown));
    check("unknown", &bearer(&unknown));
    check("empty", &cookie(""));
    check("too long", &cookie(&format!("{token}0")));
    check("other name", &format!("Cookie: other={token}"));
    check("of a machine", &cookie(&of_machine));
    check("of a machine", &bearer(&of_machine));
    // The header counts, not the cookie.
    check("two", &format!("{}\n{}", cookie(&token), bearer(&unknown)));
    check("twice", &format!("{0}\n{0}", bearer(&token)));

    // Nobody can send with the token of a browser.
    assert_eq!(hub.ingest(&token, EXAMPLE).error(), "401 unauthorized");

    let read = || [cookie(&token), bearer(&token)].map(|way| hub.devices(&way).status);
    assert_eq!(read(), [200, 200]);
    let from = |address: &str| {
        let set = format!("UPDATE credentials SET address = '{address}' WHERE role = 'viewer'");
        hub.execute(&set);
    };
    from("100.64.0.9");
    check("from another address", &cookie(&token));
    check("from another address", &bearer(&token));
    from("127.0.0.1");
    assert_eq!(read(), [200, 200]);

    // It ends at once, also on an open connection.
    let mut client = hub.connect();
    let head = format!("GET /v1/devices\nHost: HOST\n{}", cookie(&token));
    client.send(&head, b"");
    assert_eq!(client.reply().unwrap().status, 200);
    let db = hub.folder.db();
    assert_eq!(revoke(&db, "Browser"), Ok(Some(Role::Viewer)));
    client.send(&head, b"");
    assert_eq!(client.reply().unwrap().error(), "401 unauthorized");
    check("revoked", &cookie(&token));
    check("revoked", &bearer(&token));
}

#[test]
fn the_token_of_the_hub_only_reads() {
    let hub = Hub::start("own token");
    let (address, own) = &hub.own;
    assert_eq!(*address, SocketAddrV4::new(Ipv4Addr::LOCALHOST, hub.port));
    assert!(own.len() == 64 && own.bytes().all(|digit| digit.is_ascii_hexdigit()));
    hub.token(FIRST, "First");
    let browser = hub.viewer("Browser");
    let get = |path: &str, headers: &str| {
        let reply = hub.ask(&format!("GET {path}\nHost: HOST\n{headers}"), b"");
        assert!(!reply.head.iter().any(|line| line.starts_with("set-cookie")));
        reply.status
    };
    let past = format!("/history?device={FIRST}&metric=cpu_usage&range=5m");
    let one = format!("/devices/{FIRST}");
    let wrong = "0".repeat(64);
    for path in BOTH {
        for rest in ["/devices", &one, &past, "/usage/days"] {
            let path = format!("{path}{rest}");
            for (headers, expected) in [
                (bearer(own), 200),
                // The header wins over the cookie.
                (format!("{}\n{}", cookie(&browser), bearer(own)), 200),
                (format!("{}\n{}", cookie(&wrong), bearer(own)), 200),
                (format!("{}\n{}", cookie(own), bearer(&wrong)), 401),
                (cookie(own), 401),
                (bearer(&own[1..]), 401),
                (format!("{0}\n{0}", bearer(own)), 401),
            ] {
                assert_eq!(get(&path, &headers), expected, "{path}");
            }
        }
        assert_eq!(get(&format!("{path}/stream"), &bearer(own)), 401);
    }

    // It is no code and no token of a machine, and the hub has no path to change something else.
    assert_eq!(hub.ingest(own, EXAMPLE).error(), "401 unauthorized");
    let request = pair_request(own, SECOND, "Second");
    for (line, body, expected) in [
        (PAIR, &*request, "403 wrong_code"),
        (PAIR_VIEWER, &request, "403 wrong_code"),
        ("POST /v1/devices\nHost: HOST", b"", "405 wrong_method"),
        ("POST /v1/revoke\nHost: HOST", b"", "404 not_found"),
        ("POST /v1/price\nHost: HOST", b"", "404 not_found"),
        (
            &format!("DELETE /v1{one}\nHost: HOST"),
            b"",
            "405 wrong_method",
        ),
    ] {
        let reply = hub.ask(&format!("{line}\n{}", bearer(own)), body);
        assert_eq!(reply.error(), expected, "{line}");
    }
    // It is only in the memory of the hub, and there only its hash.
    let roles = hub.rows("SELECT role FROM credentials ORDER BY role");
    assert_eq!(roles, ["machine", "viewer"]);
    assert!(!hub.lines().join("\n").contains(&**own));
}

#[test]
fn the_token_of_the_hub_ends_with_the_hub() {
    let mut hub = Hub::start("own token, again");
    let folder = mem::replace(&mut hub.folder, Folder(PathBuf::new()));
    let old = hub.own.1.clone();
    drop(hub);
    let local = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0);
    let hub = Hub::serve(folder, Listen::Only(vec![local]));
    assert_eq!(hub.devices(&bearer(&old)).error(), "401 unauthorized");
    assert_eq!(hub.devices(&bearer(&hub.own.1)).status, 200);
}

#[test]
fn a_browser_reads_the_history() {
    let hub = Hub::start("history");
    let machine = hub.token(FIRST, "First");
    hub.token(SECOND, "Second");
    let ways = [cookie(&hub.viewer("Browser")), bearer(&hub.viewer("Tool"))];
    let ask = |query: &str| {
        let replies = BOTH.map(|path| {
            ways.each_ref().map(|way| {
                let head = format!("GET {path}/history{query}\nHost: HOST\n{way}");
                hub.ask(&head, b"")
            })
        });
        let [first, others @ ..] = replies.as_flattened() else {
            panic!("there are four");
        };
        let without = |head: &[String]| -> Vec<_> {
            let head = head.iter();
            head.filter(|line| !line.starts_with("content-length"))
                .cloned()
                .collect()
        };
        assert!(others.iter().all(|one| one.status == first.status));
        assert_eq!(
            without(&first.head),
            [
                "content-type: application/json",
                "cache-control: no-store",
                "x-content-type-options: nosniff",
                "cross-origin-resource-policy: same-origin",
                "content-security-policy: frame-ancestors 'none'",
            ]
        );
        let is_same = |one: &Reply| without(&one.head) == without(&first.head);
        assert!(others.iter().all(is_same));
        replies
            .into_iter()
            .next()
            .unwrap()
            .into_iter()
            .next()
            .unwrap()
    };
    let good = format!("?device={FIRST}&metric=memory_used&metric=cpu_usage&range=1h");
    let empty = ask(&good).json();
    assert_eq!(empty["series"], json!([]));
    assert_eq!(empty["breaks"][0]["kind"], "no_data");

    // Its buckets are there at once.
    assert_eq!(hub.ingest(&machine, EXAMPLE).status, 200);
    let answer = ask(&good).json();
    let history: History = serde_json::from_value(answer.clone()).unwrap();
    assert_eq!(json!(history), answer);
    assert_eq!((&*history.device, history.step_ms), (FIRST, 10_000));
    assert!(history.to_ms.abs_diff(unix_ms()) < 60_000);
    let metrics: Vec<_> = history.series.iter().map(|one| &*one.metric).collect();
    assert_eq!(metrics, ["memory_used", "cpu_usage"]);
    let kinds: Vec<_> = history.breaks.iter().map(|one| &*one.kind).collect();
    assert_eq!(kinds, ["paused", "asleep"]);
    let power = ask(&format!("?device={FIRST}&metric=power&range=7d")).json();
    assert_eq!(power["step_ms"], 900_000);

    for bad in [
        "".into(),
        "?".into(),
        format!("?device={FIRST}"),
        format!("{good}&metric=cpu_usage"),
        format!("{good}&"),
        format!("?device={FIRST}&metric=unknown&range=5m"),
        format!("?device={FIRST}&metric=cpu_usage&range=8d"),
        format!("?device={FIRST}&metric=cpu_usage&range=%FF"),
        // Also for a machine that nobody knows.
        "?device=unknown&metric=cpu_usage&range=0m".into(),
    ] {
        assert_eq!(ask(&bad).error(), "400 bad_request", "{bad}");
    }
    let unknown = format!("?device={}&metric=cpu_usage&range=5m", "3".repeat(32));
    assert_eq!(ask(&unknown).error(), "404 not_found");
    for path in BOTH {
        let head = format!("POST {path}/history{good}\nHost: HOST\n{}", ways[0]);
        assert_eq!(hub.ask(&head, b"").error(), "405 wrong_method");
    }

    // A revoked machine is unknown, also if its rows are still there.
    assert_eq!(revoke(&hub.folder.db(), "First"), Ok(Some(Role::Machine)));
    // Only one request at a time, because the hub can notice it between two of the four.
    let head = format!("GET /v1/history{good}\nHost: HOST\n{}", ways[1]);
    eventually(|| (hub.ask(&head, b"").status == 404).then_some(()));
    assert_eq!(ask(&good).error(), "404 not_found");
    assert_ne!(hub.rows("SELECT count(*) FROM p10"), ["0"]);
}

#[test]
fn a_stream_brings_the_whole_state_each_second() {
    /// A slow computer can bring each state so many milliseconds too late.
    const LATE: u64 = 900;
    let hub = Hub::start("stream");
    let of_machine = hub.token(FIRST, "First\u{2028}line");
    let token = hub.viewer("Browser");
    let with_a_state = AtomicUsize::new(0);
    thread::scope(|scope| {
        for path in BOTH {
            for way in [cookie(&token), bearer(&token)] {
                let (hub, of_machine, token) = (&hub, &of_machine, &token);
                let with_a_state = &with_a_state;
                scope.spawn(move || {
                    let mut client = hub.connect();
                    let start = Instant::now();
                    client.send(&format!("GET {path}/stream\nHost: HOST\n{way}"), b"");
                    let reply = client.reply().unwrap();
                    assert_eq!(reply.status, 200);
                    let mut head = reply.head.clone();
                    // The same token again, for another 400 days. Only a browser has a cookie.
                    if way.starts_with("Cookie") {
                        let rules = "Path=/t3th3r; HttpOnly; SameSite=Strict; Max-Age=34560000";
                        assert_eq!(reply.cookie(), (token.clone(), rules.into()));
                        head.retain(|line| !line.starts_with("set-cookie"));
                    }
                    assert_eq!(
                        head,
                        [
                            "content-type: text/event-stream",
                            "connection: close",
                            "cache-control: no-store",
                            "x-content-type-options: nosniff",
                            "cross-origin-resource-policy: same-origin",
                            "content-security-policy: frame-ancestors 'none'",
                            "transfer-encoding: chunked",
                        ]
                    );
                    assert_eq!(client.event().unwrap(), "retry: 1000");
                    let mut states = Vec::new();
                    for second in 0..3 {
                        states.push(client.state().unwrap());
                        let took = start.elapsed().as_millis() as u64;
                        let expected = second * 1_000..second * 1_000 + LATE;
                        assert!(expected.contains(&took), "{second} {took}");
                        // Only when each of the four has the state from before the sample.
                        if second == 0 && with_a_state.fetch_add(1, SeqCst) == 3 {
                            assert_eq!(hub.ingest(of_machine, EXAMPLE).status, 200);
                        }
                    }
                    // Each one is what the hub says to a single question at that moment.
                    let mut whole = hub.devices(&bearer(token)).json();
                    let without_times = |state: &mut Value| {
                        for field in ["now_ms", "devices"] {
                            state[field].take();
                        }
                        state.to_string()
                    };
                    let times = states.iter().map(|one| one["now_ms"].as_u64().unwrap());
                    let times: Vec<_> = times.collect();
                    // The one behind a late one comes sooner, because the hub keeps its rhythm.
                    for pair in times.windows(2) {
                        let took = pair[1] - pair[0];
                        assert!(took.abs_diff(1_000) < LATE, "{times:?}");
                    }
                    assert_eq!(states[0]["devices"][0]["name"], "First\u{2028}line");
                    assert_eq!(states[0]["devices"][0]["state"], "stale");
                    assert_eq!(states[2]["devices"][0]["state"], "online");
                    let last = states.last_mut().unwrap();
                    assert_eq!(without_times(last), without_times(&mut whole));
                });
            }
        }
    });

    // Only the token that fits is renewed, and only if it came by cookie.
    let unknown = "0".repeat(64);
    let among = format!("{}; t3th3r={token}; t3th3r=x", cookie(&unknown));
    let wins = format!("{}\n{}", cookie(&unknown), bearer(&token));
    let both = format!("{}\n{}", cookie(&token), bearer(&token));
    for (headers, is_renewed) in [(&among, true), (&wins, false), (&both, false)] {
        let mut client = hub.connect();
        client.send(
            &format!("GET /t3th3r/v1/stream\nHost: HOST\n{headers}"),
            b"",
        );
        let reply = client.reply().unwrap();
        assert_eq!(reply.status, 200);
        let has_cookie = reply.head.iter().any(|line| line.starts_with("set-cookie"));
        assert_eq!(has_cookie, is_renewed, "{headers}");
        if is_renewed {
            assert_eq!(reply.cookie().0, token);
        }
    }
    // No line has a secret, and a reader that leaves is no error.
    assert_eq!(hub.lines()[2..], ["paired", "viewer_paired"]);
}

#[test]
fn open_streams_do_not_hold_up_the_end_of_the_hub() {
    let mut hub = Hub::start("end");
    let token = bearer(&hub.viewer("Browser"));
    let mut streams: Vec<_> = (0..4).map(|_| hub.stream(&token)).collect();
    for stream in &mut streams {
        stream.state().unwrap();
    }
    // HEAD gives only the headers. It is no stream, so it does not end the oldest one.
    let mut head = hub.connect();
    head.send(&format!("HEAD /v1/stream\nHost: HOST\n{token}"), b"");
    let reply = head.reply().unwrap();
    assert_eq!(reply.status, 200);
    assert_eq!(reply.head[0], "content-type: text/event-stream");
    assert!(head.reply().is_none());
    streams[0].state().unwrap();
    let start = Instant::now();
    let (stop, thread) = hub.stop.take().unwrap();
    stop.send(()).unwrap();
    thread.join().unwrap();
    for mut stream in streams {
        while stream.state().is_ok() {}
    }
    assert!(start.elapsed() < Duration::from_millis(900));
}

#[test]
fn a_code_for_the_other_role_is_a_wrong_guess() {
    let hub = Hub::start("roles");
    let (of_machine, of_viewer) = (hub.code(), hub.viewer_code("Browser"));
    let wrong = || hub.rows("SELECT DISTINCT wrong FROM pair_codes");
    let refused = hub.pair_viewer(&of_machine);
    assert_eq!(refused.error(), "403 wrong_code");
    assert_eq!(wrong(), ["1"]);
    let other = hub.pair(&of_viewer, FIRST, "First");
    assert_eq!((&other.head, &other.body), (&refused.head, &refused.body));
    assert_eq!(wrong(), ["2"]);
    assert_eq!(hub.rows("SELECT count(*) FROM credentials"), ["0"]);
    // Both are still good for their own role.
    assert_eq!(hub.pair(&of_machine, FIRST, "First").status, 200);
    assert_eq!(hub.pair_viewer(&of_viewer).text("name"), "Browser");
    let roles = hub.rows("SELECT role FROM credentials ORDER BY role");
    assert_eq!(roles, ["machine", "viewer"]);

    // Five wrong guesses in all cancel the codes of both roles.
    let (of_machine, of_viewer) = (hub.code(), hub.viewer_code("Browser"));
    for _ in 0..2 {
        assert_eq!(hub.pair_viewer(&of_machine).error(), "403 wrong_code");
        assert_eq!(
            hub.pair(&of_viewer, FIRST, "First").error(),
            "403 wrong_code"
        );
    }
    assert_eq!(wrong(), ["4"]);
    assert_eq!(hub.pair_viewer(WRONG).error(), "403 wrong_code");
    assert_eq!(hub.rows("SELECT count(*) FROM pair_codes"), ["0"]);
    assert_eq!(
        hub.pair(&of_machine, FIRST, "First").error(),
        "403 wrong_code"
    );
    assert_eq!(hub.pair_viewer(&of_viewer).error(), "403 wrong_code");
    // A code for a browser is valid for 10 minutes too.
    let mut db = hub.folder.db();
    let old = new_viewer_code(&mut db, "Browser", unix_ms() - 600_000).unwrap();
    assert_eq!(hub.pair_viewer(&old).error(), "403 wrong_code");
}

#[test]
fn a_page_of_another_program_cannot_pair_or_read() {
    let hub = Hub::start("other pages");
    let token = hub.viewer("Browser");
    hub.viewer_code("Browser");
    let guess = br#"{"code":"BBBB-BBBB"}"#;
    let json = "Content-Type: application/json";
    let count = || hub.rows("SELECT wrong FROM pair_codes");
    let own = "Origin: http://HOST";
    let site = |value: &str| format!("{own}\nSec-Fetch-Site: {value}");
    let refused = [
        // A browser always says which page wants to pair.
        "X: y".to_string(),
        "Origin: null".into(),
        "Origin: http://127.0.0.1:1".into(),
        site("same-site"),
        site("cross-site"),
        site("future"),
        site(""),
        site("same-origin\nSec-Fetch-Site: cross-site"),
    ];
    for path in BOTH {
        for headers in &refused {
            let head = format!("POST {path}/pair/viewer\nHost: HOST\n{headers}\n{json}");
            assert_eq!(
                hub.ask(&head, guess).error(),
                "403 wrong_origin",
                "{headers}"
            );
            assert_eq!(count(), ["0"], "{headers}");
        }
        for (headers, expected) in [
            (own.to_string(), 200),
            (site("same-origin"), 200),
            (site("none"), 200),
            // Many browsers leave this out in a request that only reads.
            ("Sec-Fetch-Site: same-origin".into(), 200),
            ("Sec-Fetch-Site: none".into(), 200),
            ("Sec-Fetch-Site: same-site".into(), 403),
            ("Sec-Fetch-Site: cross-site".into(), 403),
            ("Origin: http://127.0.0.1:1".into(), 403),
        ] {
            for rest in ["devices", "stream", "usage/days"] {
                let head = format!("GET {path}/{rest}\nHost: HOST\n{headers}");
                let reply = hub.ask(&format!("{head}\n{}", cookie(&token)), b"");
                assert_eq!(reply.status, expected, "{rest} {headers}");
            }
        }
    }
    // What a page says about itself comes after its address, and before the path and the token.
    let other = "Sec-Fetch-Site: same-site";
    let check = |head: &str, expected: &str| assert_eq!(hub.ask(head, b"").error(), expected);
    check(
        &format!("GET /other\nHost: HOST\n{other}"),
        "403 wrong_origin",
    );
    check(
        &format!("GET /v1/devices\nHost: HOST\n{other}"),
        "403 wrong_origin",
    );
    check(
        &format!("GET /page.js\nHost: HOST\n{other}"),
        "403 wrong_origin",
    );
    check(&format!("GET /other\nHost: x\n{other}"), "421 wrong_host");
    for path in BOTH {
        let viewer = format!("{path}/pair/viewer");
        check(&format!("GET {viewer}\nHost: HOST"), "405 wrong_method");
        for rest in ["devices", "stream"] {
            let head = format!("POST {path}/{rest}\nHost: HOST");
            check(&head, "405 wrong_method");
        }
        check(&format!("GET {path}/devices/\nHost: HOST"), "404 not_found");
        check(
            &format!("GET {path}/devices/a/b\nHost: HOST"),
            "404 not_found",
        );
        let head = format!("POST {viewer}\nHost: HOST\n{own}");
        check(&head, "415 not_json");
        check(&format!("{head}\n{json}"), "400 bad_request");
    }
    for path in ["/pair", "/ingest"] {
        check(
            &format!("POST /t3th3r/v1{path}\nHost: HOST"),
            "404 not_found",
        );
    }
    assert_eq!(count(), ["0"]);
    // Anybody can follow a link to the page, also from another website.
    for value in ["none", "same-origin", "same-site", "cross-site"] {
        let head = format!("GET /\nHost: HOST\nSec-Fetch-Site: {value}");
        assert_eq!(hub.ask(&head, b"").status, 200, "{value}");
    }
    // The same request with the right headers is a guess.
    let guesses = [own.to_string(), site("same-origin"), site("none")];
    for (headers, wrong) in guesses.iter().zip(["1", "2", "3"]) {
        let head = format!("POST /t3th3r/v1/pair/viewer\nHost: HOST\n{headers}\n{json}");
        assert_eq!(hub.ask(&head, guess).error(), "403 wrong_code", "{headers}");
        assert_eq!(count(), [wrong]);
    }
}

#[test]
fn the_cookies_of_other_programs_do_not_lock_a_browser_out() {
    let hub = Hub::start("cookies");
    let token = hub.viewer("Browser");
    let others: String = (0..40)
        .map(|n| format!("other{n}={}; ", "x".repeat(1_015)))
        .collect();
    assert!(others.len() > 40 * 1_024);
    for path in ["/", "/t3th3r/v1/devices"] {
        let head = format!("GET {path}\nHost: HOST\nCookie: {others}t3th3r={token}");
        assert_eq!(hub.ask(&head, b"").status, 200, "{path}");
    }

    // A cookie with the same name and a longer path comes first.
    let same = |value: &str, times| format!("t3th3r={value}; ").repeat(times);
    let read = |cookies: &str| hub.devices(&format!("Cookie: {cookies}")).status;
    let (own, unknown) = (same(&token, 1), "0".repeat(64));
    for other in [
        "",
        "x",
        WRONG,
        &"ü".repeat(32),
        &format!("{token}0"),
        &unknown,
    ] {
        assert_eq!(read(&(same(other, 1) + &own)), 200, "{other}");
        let two = format!("{}\n{}", cookie(other), cookie(&token));
        assert_eq!(hub.devices(&two).status, 200, "{other}");
    }
    assert_eq!(read(&(same("x", 4_000) + &own)), 200);
    // The hub looks for 32 tokens at most. A browser never sends so many.
    assert_eq!(read(&(same(&unknown, 31) + &own)), 200);
    assert_eq!(read(&(same(&unknown, 32) + &own)), 401);
}

#[test]
fn a_browser_that_pairs_again_has_only_one_entry() {
    let hub = Hub::start("again");
    let of_machine = hub.token(FIRST, "First");
    let other = hub.viewer("Browser");
    let again = |code: &str, old: &str| {
        let request = json!({ "code": code }).to_string();
        hub.ask(&format!("{PAIR_VIEWER}\n{old}"), request.as_bytes())
    };
    let names = || names(&hub.folder.db(), Role::Viewer).unwrap();
    let read = |token: &str| hub.devices(&cookie(token)).status;

    let first = hub.viewer("Browser");
    assert_eq!(names(), ["Browser", "Browser (2)"]);
    // Only a right code ends the old token.
    assert_eq!(again(WRONG, &cookie(&first)).error(), "403 wrong_code");
    assert_eq!(read(&first), 200);
    // Another program can have set a cookie with the same name.
    let old = format!("{}; t3th3r={first}", cookie(&"0".repeat(64)));
    let reply = again(&hub.viewer_code("Browser"), &old);
    assert_eq!(reply.text("name"), "Browser (2)");
    let second = reply.cookie().0;
    assert_eq!([read(&first), read(&second)], [401, 200]);
    // It gets the new name, also if its address is another one now.
    hub.execute("UPDATE credentials SET address = '100.64.0.9' WHERE name = 'Browser (2)'");
    assert_eq!(read(&second), 401);
    let reply = again(&hub.viewer_code("My phone"), &cookie(&second));
    assert_eq!(reply.text("name"), "My phone");
    assert_eq!(names(), ["Browser", "My phone"]);
    // This takes nothing from a machine or from the other browser.
    again(&hub.viewer_code("My phone"), &cookie(&of_machine));
    assert_eq!(names(), ["Browser", "My phone", "My phone (2)"]);
    assert_eq!(hub.ingest(&of_machine, EXAMPLE).status, 200);
    assert_eq!(read(&other), 200);
}

#[test]
fn one_caller_has_16_connections_at_most() {
    let hub = Hub::start("places");
    let page = |client: &mut Client| {
        client.send("GET /\nHost: HOST", b"");
        client.reply().map(|reply| reply.status)
    };
    let mut clients: Vec<_> = (0..16).map(|_| hub.connect()).collect();
    for client in &mut clients {
        assert_eq!(page(client), Some(200));
    }
    for _ in 0..3 {
        assert_eq!(page(&mut hub.connect()), None);
    }
    // The others still work, and a closed connection gives its place back.
    assert_eq!(page(&mut clients[0]), Some(200));
    clients.pop();
    eventually(|| page(&mut hub.connect()));
    let line = "refused reason=too_many_connections count=1";
    assert_eq!(hub.lines()[2..], [line]);
}

/// Takes 30 seconds.
#[test]
fn a_slow_or_silent_caller_is_cut_off() {
    let hub = Hub::start("slow");
    let token = hub.token(FIRST, "First");
    hub.token(SECOND, "Second");
    let viewer = hub.viewer("Browser");
    let [revoked, replaced] = ["Revoked", "Replaced"].map(|name| cookie(&hub.viewer(name)));
    let start = Instant::now();
    let took = |seconds: u64| {
        let took = start.elapsed();
        assert!(took >= Duration::from_secs(seconds), "{took:?}");
        assert!(took < Duration::from_secs(seconds + 8), "{took:?}");
    };
    thread::scope(|scope| {
        scope.spawn(|| {
            assert!(hub.connect().reply().is_none());
            took(30);
        });
        scope.spawn(|| {
            let mut client = hub.connect();
            // A header that never ends, one letter at a time.
            write!(client.stream, "GET / HTTP/1.1\r\nX: ").unwrap();
            for _ in 0..20 {
                thread::sleep(Duration::from_secs(1));
                write!(client.stream, "y").unwrap();
            }
            assert!(client.reply().is_none());
            took(30);
        });
        scope.spawn(|| {
            // Nothing more after a good request.
            let mut client = hub.connect();
            client.send("GET /\nHost: HOST", b"");
            assert_eq!(client.reply().unwrap().status, 200);
            assert!(client.reply().is_none());
            took(30);
        });
        scope.spawn(|| {
            // Half of a body.
            let mut client = hub.connect();
            let length = EXAMPLE.len();
            let head = format!("{}\nContent-Length: {length}", with_token(&token));
            client.raw(&head).unwrap();
            client
                .stream
                .write_all(&EXAMPLE.as_bytes()[..length / 2])
                .unwrap();
            assert_eq!(client.reply().unwrap().error(), "408 too_slow");
            assert!(client.reply().is_none());
            took(20);
        });
        scope.spawn(|| {
            // Asks again and again, and never reads an answer. The 30 seconds of the hub begin when the system
            // takes the last bytes for this caller. On a Mac that can be 5 seconds after all the others.
            let mut client = hub.connect();
            client.stream.set_nonblocking(true).unwrap();
            let request = client.head("GET /page.js\nHost: HOST");
            let mut rest = request.as_bytes();
            loop {
                match client.stream.write(rest) {
                    // The hub has stopped reading, too.
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        assert!(start.elapsed() < Duration::from_secs(60));
                        thread::sleep(Duration::from_millis(100));
                    }
                    Err(_) => break,
                    // The system can take a part of a request, too.
                    Ok(size) if size < rest.len() => rest = &rest[size..],
                    Ok(_) => rest = request.as_bytes(),
                }
            }
            assert!(start.elapsed() >= Duration::from_secs(30));
        });
        scope.spawn(|| {
            // A browser that is revoked or paired again loses its streams. The others keep theirs.
            let ways = [&revoked, &replaced, &cookie(&viewer)];
            let [mut first, mut second, mut other] = ways.map(|way| hub.stream(way));
            for stream in [&mut first, &mut second, &mut other] {
                stream.state().unwrap();
            }
            let code = hub.viewer_code("Replaced");
            revoke(&hub.folder.db(), "Revoked").unwrap();
            let request = json!({ "code": code }).to_string();
            let reply = hub.ask(&format!("{PAIR_VIEWER}\n{replaced}"), request.as_bytes());
            assert_eq!(reply.status, 200);
            let ended = Instant::now();
            for stream in [&mut first, &mut second] {
                // Without the limit in here a stream that never ends would hold up the test.
                while stream.state().is_ok() {
                    assert!(ended.elapsed() < Duration::from_secs(10));
                }
            }
            let now = unix_ms();
            while other.state().unwrap()["now_ms"].as_u64().unwrap() <= now {}
        });
        scope.spawn(|| {
            // A slow body does not make its buckets late. The time of the header counts.
            let mut client = hub.connect();
            let body = run_number(11);
            let length = body.len();
            let head = format!("{}\nContent-Length: {length}", with_token(&token));
            let before = unix_ms();
            client.raw(&head).unwrap();
            thread::sleep(Duration::from_secs(5));
            let after = unix_ms();
            client.stream.write_all(body.as_bytes()).unwrap();
            assert_eq!(client.reply().unwrap().status, 200);
            let query = "SELECT first_ms + 7020 FROM buckets WHERE first_seq = 27
                         AND run_id LIKE '%11'";
            let arrived: u64 = hub.rows(query)[0].parse().unwrap();
            assert!((before..after).contains(&arrived));
        });
        scope.spawn(|| {
            // Not a caller, but this test runs long enough. Every 5 seconds the hub looks which
            // machines are paired.
            let names = || {
                let devices = hub.devices(&bearer(&viewer)).json();
                let devices = devices["devices"].as_array().unwrap().clone();
                devices
                    .iter()
                    .map(|one| one["name"].clone())
                    .collect::<Vec<_>>()
            };
            assert_eq!(names(), ["First", "Second"]);
            revoke(&hub.folder.db(), "Second").unwrap();
            let revoked = Instant::now();
            eventually(|| (names() == ["First"]).then_some(()));
            assert!(revoked.elapsed() < Duration::from_secs(10));
        });
        // Meanwhile the others get their answers.
        for run in 1..=10 {
            thread::sleep(Duration::from_millis(500));
            let sent = Instant::now();
            assert_eq!(hub.ingest(&token, &run_number(run)).status, 200);
            assert!(sent.elapsed() < Duration::from_secs(5));
        }
    });
    let lines = hub.lines();
    let lines: Vec<_> = lines[4..]
        .iter()
        .filter(|line| *line != "viewer_paired")
        .collect();
    assert_eq!(lines, ["refused reason=too_slow count=1"]);
}

fn unzipped(data: &[u8]) -> Vec<u8> {
    let mut gzip = GzDecoder::new(Vec::new());
    gzip.write_all(data).unwrap();
    gzip.finish().expect("the data has its end")
}

#[test]
fn only_a_caller_that_takes_gzip_gets_the_page_with_it() {
    let hub = Hub::start("page with gzip");
    for path in ["/", "/page.js", "/page.css", "/scheme.js", "/icon.png"] {
        let ask = |way: &str, said: &str| hub.bytes(&format!("{way} {path}\nHost: HOST{said}"));
        let plain = ask("GET", "");
        for said in [
            "",
            "identity",
            "gzip;q=0",
            "gzip, deflate, br\nAccept-Encoding: GZIP ; Q=0.000",
            "*;q=0",
            "br, gzip2, x gzip",
            "gzip;gzip",
            ";q=1,,;",
        ] {
            let answer = ask("GET", &format!("\nAccept-Encoding: {said}"));
            assert!(answer == plain, "{path} {said}");
        }
        for said in ["gzip, deflate", "br\nAccept-Encoding:  x ,GZip ; q=0.5"] {
            let said = format!("\nAccept-Encoding: {said}");
            let (head, body) = ask("GET", &said);
            if ["/scheme.js", "/icon.png"].contains(&path) {
                assert!((head, body) == plain);
                continue;
            }
            assert!(unzipped(&body) == plain.1, "{path} {said}");
            assert!(body.len() < plain.1.len());
            let length = |length: usize| format!("content-length: {length}");
            let mut rest = head.clone();
            rest.retain(|line| line != "content-encoding: gzip");
            assert_eq!(rest.len() + 1, head.len(), "{head:?}");
            for line in &mut rest {
                if *line == length(body.len()) {
                    *line = length(plain.1.len());
                }
            }
            assert_eq!(rest, plain.0);
            assert_eq!(ask("HEAD", &said), (head, vec![]));
        }
        assert_eq!(ask("HEAD", ""), (plain.0, vec![]));
    }
}

/// A full year has about 80 KB, and the page asks for it over Tailscale too.
#[test]
fn only_a_caller_that_takes_gzip_gets_the_days_with_it() {
    let hub = Hub::start("usage with gzip");
    let token = hub.token(FIRST, "First");
    let viewer = bearer(&hub.viewer("Browser"));
    let days: Vec<_> = (2..360)
        .map(|days| format!(r#"{{"day":"{}","tokens":{days}}}"#, day_before(days)))
        .collect();
    let body = usage("codex", "", &days.join(","));
    let head = format!("{USAGE}\n{}", bearer(&token));
    assert_eq!(hub.ask(&head, body.as_bytes()).status, 200);
    for path in BOTH {
        let ask = |said: &str| {
            hub.bytes(&format!(
                "GET {path}/usage/days\nHost: HOST\n{viewer}{said}"
            ))
        };
        let (plain, text) = ask("\nAccept-Encoding: br");
        let (head, body) = ask("\nAccept-Encoding: gzip, deflate");
        let coding = "content-encoding: gzip".to_string();
        assert!(head.contains(&coding) && !plain.contains(&coding));
        assert!(head.contains(&"content-type: application/json".to_string()));
        assert!(head.contains(&format!("content-length: {}", body.len())));
        assert!(
            body.len() < text.len() / 5,
            "{} of {}",
            body.len(),
            text.len()
        );
        let (_, year) = without_now(&unzipped(&body));
        assert_eq!(year["days"].as_array().unwrap().len(), 358);
        assert!(year == without_now(&text).1);
    }
}

/// The ages count from another moment in each stream.
fn without_ages(state: &mut Value) {
    match state {
        Value::Object(fields) => {
            fields.retain(|name, _| name != "now_ms" && name != "age_ms");
            fields.values_mut().for_each(without_ages);
        }
        Value::Array(all) => all.iter_mut().for_each(without_ages),
        _ => {}
    }
}

#[test]
fn a_stream_with_gzip_says_the_same_at_the_same_time() {
    const TAKES: &str = "\nAccept-Encoding: gzip, deflate";
    for (number, path) in BOTH.into_iter().enumerate() {
        let hub = Hub::start(&format!("stream with gzip {number}"));
        let of_machine = hub.token(FIRST, "First\u{2028}line");
        let token = bearer(&hub.viewer("Browser"));
        let ask = |way: &str, said: &str| {
            let mut client = hub.connect();
            let request = format!("{way} {path}/stream\nHost: HOST\n{token}{said}");
            client.send(&request, b"");
            let head = client.reply().unwrap().head;
            (client, head)
        };
        let (mut plain, plain_head) = ask("GET", "");
        let (mut short, mut head) = ask("GET", TAKES);
        assert!(plain.gzip.is_none() && short.gzip.is_some(), "{head:?}");
        // These are no streams. Four more would end the first two.
        for (said, of_get) in [("", &plain_head), (TAKES, &head)].repeat(2) {
            let (mut client, mut of_head) = ask("HEAD", said);
            // This one is about the body.
            of_head.push("transfer-encoding: chunked".into());
            assert_eq!(of_head.len(), of_get.len());
            assert!(of_head.iter().all(|line| of_get.contains(line)));
            assert!(client.reply().is_none());
        }
        head.retain(|line| line != "content-encoding: gzip");
        assert_eq!(head, plain_head);
        assert_eq!(short.event().unwrap(), "retry: 1000");
        for second in 0..3 {
            let mut states = [&mut short, &mut plain].map(|one| {
                let state = one.state().unwrap();
                // Nothing holds it back until the next one comes.
                let waited = unix_ms() - state["now_ms"].as_u64().unwrap();
                assert!(waited < 900, "{waited} ms");
                state
            });
            states.iter_mut().for_each(without_ages);
            assert_eq!(states[0], states[1]);
            if second == 0 {
                assert_eq!(hub.ingest(&of_machine, EXAMPLE).status, 200);
            }
        }
        // Four new ones end these two.
        let _more: Vec<_> = (0..4).map(|_| ask("GET", TAKES)).collect();
        for mut one in [short, plain] {
            let last = loop {
                let event = one.event().unwrap();
                if !event.starts_with("data: ") {
                    break event;
                }
            };
            let closed = "event: closed\ndata: {\"error\":\"too_many_streams\"}";
            assert_eq!(last, closed);
            assert_eq!(one.event(), Err(End::Whole));
        }
    }
}

/// The clock is the real one, so this works at any time of the day.
#[test]
fn a_new_hub_adds_up_the_energy_at_once() {
    let folder = Folder::new("energy");
    let first = unix_ms() / 10_000 * 10_000 - 100_000;
    // One machine that draws 360 W, also a minute from now. So there is some time after a midnight that
    // comes just now.
    let insert = format!(
        "INSERT INTO nodes(id, node_id, name) VALUES (1, '{FIRST}', 'First');
         INSERT INTO credentials(hash, role, node) VALUES (x'00', 'machine', 1);
         INSERT INTO series VALUES (1, 1, 'processor_power', '', 'windows_pdh', 'watts', 'estimated');
         WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 16)
         INSERT INTO buckets SELECT 1, 'a', i * 10 + 1, i * 10 + 10, 10, {first} / 1000 + i * 10,
           {first} + i * 10000, i * 10000, i * 10000 + 9000, i * 10000, i * 10000 + 9000, 1000, 0, 0 FROM n;
         INSERT INTO p10 SELECT t, 1, 10, 3600, 360, 360 FROM buckets;"
    );
    folder.db().execute_batch(&insert).unwrap();
    let local = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0);
    let hub = Hub::serve(folder, Listen::Only(vec![local]));
    let viewer = bearer(&hub.viewer("Browser"));
    let (answer, energy) = eventually(|| {
        let answer = hub.devices(&viewer).json();
        let energy = answer["devices"][0]["energy_today"].clone();
        energy.is_object().then_some((answer, energy))
    });
    assert_eq!(answer["devices"][0]["state"], "stale");
    let [value, covered_ms, since_ms] =
        ["value", "covered_ms", "since_ms"].map(|name| energy[name].as_f64().unwrap());
    assert_eq!(value, (covered_ms / 100.0).round() / 100.0);
    assert!((1.0..=170_000.0).contains(&covered_ms));
    assert!(since_ms <= answer["now_ms"].as_f64().unwrap());
    let total = &answer["totals"]["energy_today"];
    assert_eq!(
        (&total["value"], &total["machines"]),
        (&energy["value"], &json!(1))
    );
    assert_eq!(total["status"], "estimated");
}

#[test]
fn an_address_that_nobody_can_use_ends_the_start() {
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let folder = Folder::new("start");
    let run = |listen| {
        let db = open_and_migrate(&folder.0.join("hub.db")).unwrap();
        run(db, listen, || 0, |line| panic!("{line}"), |_, _| panic!())
    };
    let taken = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
    let tailscale = Box::new(Vec::new);
    for listen in [
        Listen::Standard { port, tailscale },
        Listen::Only(vec![taken]),
        // Every address must work, not only the first one.
        Listen::Only(vec![SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0), taken]),
    ] {
        let Err(StartError::Listen(address, error)) = run(listen) else {
            panic!("the hub needs its address");
        };
        assert_eq!(address, taken);
        assert_eq!(error.kind(), io::ErrorKind::AddrInUse);
    }
    // This one is for examples, so no computer has it.
    let missing = SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 1), 0);
    let Err(StartError::Listen(address, _)) = run(Listen::Only(vec![missing])) else {
        panic!("the hub cannot have this address");
    };
    assert_eq!(address, missing);
    assert_eq!(database::port(&folder.db()), Ok(None));
}

#[test]
fn old_rows_go_away_at_the_start() {
    let folder = Folder::new("retention");
    let now = unix_ms() / 1_000;
    let (old, new) = (now - 8 * 86_400, now - 60);
    let insert = format!("INSERT INTO p10 VALUES ({old}, 1, 1, 1, 1, 1), ({new}, 1, 1, 1, 1, 1)");
    folder.db().execute_batch(&insert).unwrap();
    let local = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0);
    let hub = Hub::serve(folder, Listen::Only(vec![local]));
    eventually(|| (hub.rows("SELECT t FROM p10") == [new.to_string()]).then_some(()));
}

#[test]
fn the_hub_follows_the_addresses_of_tailscale() {
    // Not every system has a second address of its own. A Mac has only 127.0.0.1.
    let second = Ipv4Addr::new(127, 0, 0, 2);
    let has_second = TcpListener::bind((second, 0)).is_ok();
    // No computer has this address, so it never opens.
    let missing = Ipv4Addr::new(192, 0, 2, 1);
    let addresses = Arc::new(Mutex::new(vec![missing]));
    let tailscale = {
        let addresses = addresses.clone();
        Box::new(move || addresses.lock().unwrap().clone())
    };
    let listen = Listen::Standard { port: 0, tailscale };
    let hub = Hub::serve(Folder::new("addresses"), listen);
    let port = hub.port;
    let line = |tailscale: &str| format!("listening port={port} tailscale={tailscale}");
    let mut expected = vec![line("no")];
    if has_second {
        for _ in 0..2 {
            addresses.lock().unwrap().push(second);
            eventually(|| TcpStream::connect((second, port)).ok());
            let mut client = Client::connect(second, port);
            client.send("GET /\nHost: HOST", b"");
            assert_eq!(client.reply().unwrap().status, 200);
            // Its other address is not the one of this connection.
            client.send("GET /\nHost: 127.0.0.1:PORT", b"");
            assert_eq!(client.reply().unwrap().error(), "421 wrong_host");
            addresses.lock().unwrap().pop();
            eventually(|| TcpStream::connect((second, port)).err());
            expected.extend([line("yes"), line("no")]);
        }
    }
    let reply = hub.ask("GET /\nHost: HOST", b"");
    assert_eq!(reply.status, 200);
    // The last line can come a moment later.
    eventually(|| (hub.lines().len() > expected.len()).then_some(()));
    let mut lines = hub.lines();
    lines.retain(|line| line.starts_with("listening"));
    assert_eq!(lines, expected);
}

#[test]
fn codes_look_the_same_for_everybody() {
    let hub = Hub::start("codes");
    let codes: BTreeSet<_> = (0..50).map(|_| hub.code()).collect();
    assert_eq!(codes.len(), 50);
    for code in codes {
        let (left, right) = code.split_once('-').unwrap();
        assert_eq!((left.len(), right.len()), (4, 4));
        let letters = "BCDFGHJKLMNPQRSTVWXZ";
        assert!(
            (left.to_string() + right)
                .chars()
                .all(|c| letters.contains(c))
        );
    }
}

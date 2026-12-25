//! One connection to the hub. It goes straight to an IPv4 address, without a proxy, and it follows
//! no redirect. It knows only what the hub answers: a status and a body with its length.

use serde::Serialize;
use std::fmt;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddrV4, TcpStream};
use std::time::{Duration, Instant};

const CONNECT: Duration = Duration::from_secs(5);
/// The time for sending a request and reading the answer together. A hub that takes its bytes very
/// slowly can stretch it, in a test to twice as long.
const REQUEST: Duration = Duration::from_secs(10);
/// The most bytes in one call. The system starts the time limit of a call again each time the hub
/// takes some of them, so with more a slow hub could hold a call much longer.
const PIECE: usize = 16 * 1024;
const MAX_HEAD: usize = 8 * 1024;
const MAX_BODY: usize = 64 * 1024;

/// Why the hub did not take a request. The log shows only these words, never a text of the hub.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    BadTokenFile,
    NoTailscale,
    /// Tailscale is on, but this machine has another address in it now.
    AddressChanged,
    /// The connection left from another address.
    WrongNetwork,
    NoConnection,
    NoAnswer,
    Timeout,
    Unauthorized,
    UnsupportedVersion,
    TooLarge,
    BadRequest,
    HubError,
    BadReply,
}

/// The same text as in JSON.
impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.serialize(f)
    }
}

/// Has no `Debug`, because the answer to a pairing holds the token.
pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
}

pub struct Connection {
    stream: TcpStream,
    hub: SocketAddrV4,
    /// The address from which it left.
    pub own: Ipv4Addr,
    limit: Duration,
}

impl Connection {
    /// Connects, and sends nothing. The connection must leave from an address that `is_own`
    /// accepts, so that a token cannot go into another network.
    pub fn open(hub: SocketAddrV4, is_own: impl Fn(Ipv4Addr) -> bool) -> Result<Self, Failure> {
        Self::open_within(hub, is_own, CONNECT)
    }

    /// The same with another time to connect.
    pub fn open_within(
        hub: SocketAddrV4,
        is_own: impl Fn(Ipv4Addr) -> bool,
        limit: Duration,
    ) -> Result<Self, Failure> {
        let stream = TcpStream::connect_timeout(&hub.into(), limit);
        let stream = stream.map_err(|_| Failure::NoConnection)?;
        let failed = |_| Failure::NoConnection;
        stream.set_nodelay(true).map_err(failed)?;
        let own = match stream.local_addr().map_err(failed)?.ip() {
            IpAddr::V4(own) if is_own(own) => own,
            _ => return Err(Failure::WrongNetwork),
        };
        Ok(Self {
            stream,
            hub,
            own,
            limit: REQUEST,
        })
    }

    /// Sends one request and reads the answer. After an error the connection cannot be used again.
    pub fn post(&mut self, path: &str, token: Option<&str>, body: &[u8]) -> Result<Reply, Failure> {
        let (hub, length) = (self.hub, body.len());
        let token = token.map(|token| format!("Authorization: Bearer {token}\r\n"));
        let token = token.unwrap_or_default();
        let head = format!(
            "POST {path} HTTP/1.1\r\nHost: {hub}\r\nContent-Type: application/json\r\n\
             {token}Content-Length: {length}\r\n\r\n"
        );
        let mut hub = self.within(self.limit);
        // The head and the beginning of the body go out together.
        let (first, rest) = body.split_at(length.min(PIECE.saturating_sub(head.len())));
        hub.write_all(&[head.as_bytes(), first].concat())?;
        for piece in rest.chunks(PIECE) {
            hub.write_all(piece)?;
        }
        read_reply(hub, MAX_BODY)
    }

    /// Asks for something with a limit of its own for the time and for the bytes of the body.
    pub fn get(
        &mut self,
        path: &str,
        token: &str,
        most: usize,
        limit: Duration,
    ) -> Result<Reply, Failure> {
        let head = format!(
            "GET {path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {token}\r\n\r\n",
            self.hub
        );
        let mut hub = self.within(limit);
        hub.write_all(head.as_bytes())?;
        read_reply(hub, most)
    }

    fn within(&self, limit: Duration) -> Timed<'_> {
        Timed {
            stream: &self.stream,
            end: Instant::now() + limit,
        }
    }
}

/// A connection whose calls all have the same end.
struct Timed<'a> {
    stream: &'a TcpStream,
    end: Instant,
}

impl Timed<'_> {
    fn left(&self) -> io::Result<Option<Duration>> {
        let left = self.end.saturating_duration_since(Instant::now());
        // The system takes zero for no limit.
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        Ok(Some(left))
    }
}

impl Read for Timed<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.stream.set_read_timeout(self.left()?)?;
        self.stream.read(bytes)
    }
}

impl Write for Timed<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.stream.set_write_timeout(self.left()?)?;
        self.stream.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            // The systems have different words for a time limit.
            ErrorKind::TimedOut | ErrorKind::WouldBlock => Self::Timeout,
            _ => Self::NoAnswer,
        }
    }
}

/// `most` is the limit for the bytes of the body.
fn read_reply(mut hub: impl Read, most: usize) -> Result<Reply, Failure> {
    let mut bytes = Vec::new();
    let mut read_more = |bytes: &mut Vec<u8>| -> Result<(), Failure> {
        let mut piece = [0; 4 * 1024];
        match hub.read(&mut piece)? {
            0 => Err(Failure::NoAnswer),
            count => {
                bytes.extend_from_slice(&piece[..count]);
                Ok(())
            }
        }
    };
    let (status, head, length) = loop {
        if let Some(found) = read_head(&bytes, most)? {
            break found;
        }
        read_more(&mut bytes)?;
    };
    while bytes.len() < head + length {
        read_more(&mut bytes)?;
    }
    // More than the answer would look like the answer to the next request.
    if bytes.len() > head + length {
        return Err(Failure::BadReply);
    }
    let body = bytes.split_off(head);
    Ok(Reply { status, body })
}

/// The status, the length of the head and the length of the body. None if there is more to come.
fn read_head(bytes: &[u8], most: usize) -> Result<Option<(u16, usize, usize)>, Failure> {
    let mut headers = [httparse::EMPTY_HEADER; 32];
    let mut head = httparse::Response::new(&mut headers);
    let parsed = head.parse(bytes).map_err(|_| Failure::BadReply)?;
    let end = match parsed {
        httparse::Status::Complete(end) => Some(end),
        httparse::Status::Partial => None,
    };
    if end.unwrap_or(bytes.len()) > MAX_HEAD {
        return Err(Failure::BadReply);
    }
    let Some(end) = end else { return Ok(None) };
    let named = |name| {
        let headers = head.headers.iter();
        headers.filter(move |header| header.name.eq_ignore_ascii_case(name))
    };
    let mut lengths = named("content-length");
    let (Some(1), Some(status), Some(length), None, None) = (
        head.version,
        head.code,
        lengths.next(),
        lengths.next(),
        named("transfer-encoding").next(),
    ) else {
        return Err(Failure::BadReply);
    };
    let length = length_of(length.value, most).ok_or(Failure::BadReply)?;
    Ok(Some((status, end, length)))
}

fn length_of(text: &[u8], most: usize) -> Option<usize> {
    // `parse` alone would also take a plus sign.
    let digits = text.iter().all(u8::is_ascii_digit);
    let length = str::from_utf8(text).ok()?.parse().ok()?;
    (digits && length <= most).then_some(length)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use std::thread;

    const LOCAL: Ipv4Addr = Ipv4Addr::LOCALHOST;

    fn listen() -> (TcpListener, SocketAddrV4) {
        let listener = TcpListener::bind((LOCAL, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        (listener, SocketAddrV4::new(LOCAL, port))
    }

    /// What a hub got.
    #[derive(Clone)]
    pub struct Request {
        pub head: String,
        pub body: Vec<u8>,
    }

    /// What an invented hub does with a request.
    pub enum Answer {
        /// Sends these bytes and waits for the next request.
        Bytes(Vec<u8>),
        /// Sends these bytes and closes the connection.
        Last(Vec<u8>),
        /// Says nothing, and keeps the connection open until the caller closes it.
        Silence,
    }

    pub fn answer(status: u16, body: &str) -> Vec<u8> {
        let length = body.len();
        format!("HTTP/1.1 {status} Invented\r\ncontent-length: {length}\r\n\r\n{body}").into()
    }

    /// An invented hub on this computer. Its threads end with their connections.
    pub struct FakeHub {
        pub address: SocketAddrV4,
        requests: Arc<Mutex<Vec<Request>>>,
        connections: Arc<Mutex<usize>>,
    }

    impl FakeHub {
        pub fn start(reply: impl FnMut(&Request) -> Answer + Send + 'static) -> Self {
            let (listener, address) = listen();
            let hub = Self {
                address,
                requests: Arc::default(),
                connections: Arc::default(),
            };
            let (requests, connections) = (hub.requests.clone(), hub.connections.clone());
            let reply = Arc::new(Mutex::new(reply));
            thread::spawn(move || {
                for stream in listener.incoming() {
                    let mut stream = stream.unwrap();
                    *connections.lock().unwrap() += 1;
                    let (requests, reply) = (requests.clone(), reply.clone());
                    thread::spawn(move || {
                        while let Some((head, body)) = read_request(&mut stream) {
                            let request = Request { head, body };
                            requests.lock().unwrap().push(request.clone());
                            let answer = (reply.lock().unwrap())(&request);
                            match answer {
                                Answer::Bytes(bytes) => stream.write_all(&bytes).unwrap(),
                                Answer::Last(bytes) => return stream.write_all(&bytes).unwrap(),
                                Answer::Silence => {}
                            }
                        }
                    });
                }
            });
            hub
        }

        pub fn requests(&self) -> Vec<Request> {
            self.requests.lock().unwrap().clone()
        }

        pub fn connections(&self) -> usize {
            *self.connections.lock().unwrap()
        }
    }

    /// A connection with another time limit.
    fn open(hub: SocketAddrV4, own: Ipv4Addr, limit: Duration) -> Result<Connection, Failure> {
        Connection::open(hub, |address| address == own).map(|open| within(open, limit))
    }

    pub fn within(connection: Connection, limit: Duration) -> Connection {
        Connection {
            limit,
            ..connection
        }
    }

    /// Enough also for a slow computer.
    const LONG: Duration = Duration::from_secs(20);

    fn read_request(stream: &mut TcpStream) -> Option<(String, Vec<u8>)> {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).ok()?;
            head.push(byte[0]);
        }
        let head = String::from_utf8(head).unwrap();
        let mut lengths = head
            .lines()
            .filter_map(|line| line.strip_prefix("Content-Length: "));
        // A question has no body.
        let mut body = vec![0; lengths.next().map_or(0, |length| length.parse().unwrap())];
        stream.read_exact(&mut body).ok()?;
        Some((head, body))
    }

    /// Sends one request to a hub that gives this answer.
    fn ask(answer: Answer, limit: Duration) -> Result<Reply, Failure> {
        let mut answer = Some(answer);
        let hub = FakeHub::start(move |_| answer.take().unwrap());
        open(hub.address, LOCAL, limit)?.post("/v1/ingest", None, b"{}")
    }

    fn result(answer: Answer, limit: Duration) -> String {
        match ask(answer, limit) {
            Ok(reply) => format!("status {}", reply.status),
            Err(problem) => problem.to_string(),
        }
    }

    #[test]
    fn a_request_has_exactly_the_headers_that_the_hub_wants() {
        let hub = FakeHub::start(|_| Answer::Bytes(answer(200, "{\"rejected\":0}")));
        let mut connection = open(hub.address, LOCAL, LONG).ok().unwrap();
        assert_eq!(connection.own, LOCAL);
        // The second one needs many calls.
        let long = vec![b'x'; 5 * PIECE + 1];
        for body in [b"{}".as_slice(), &long] {
            let reply = connection.post("/v1/ingest", Some("invented"), body);
            let reply = reply.unwrap_or_else(|problem| panic!("{problem}"));
            assert_eq!(
                (reply.status, &*reply.body),
                (200, &b"{\"rejected\":0}"[..])
            );
        }
        connection.post("/v1/pair", None, b"").ok().unwrap();
        let requests = hub.requests();
        let (port, length) = (hub.address.port(), long.len());
        let head = |path: &str, bearer: &str, length: usize| {
            format!(
                "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\
                 Content-Type: application/json\r\n{bearer}Content-Length: {length}\r\n\r\n"
            )
        };
        let bearer = "Authorization: Bearer invented\r\n";
        assert_eq!(requests[0].head, head("/v1/ingest", bearer, 2));
        assert_eq!(requests[1].head, head("/v1/ingest", bearer, length));
        assert!(requests[1].body == long);
        assert_eq!(requests[2].head, head("/v1/pair", "", 0));
        assert_eq!(hub.connections(), 1);
    }

    #[test]
    fn a_question_has_its_own_limits() {
        let full = "x".repeat(MAX_BODY + 1);
        let long = answer(200, &full);
        let hub = FakeHub::start(move |request| match &*request.head {
            head if head.starts_with("GET /silence ") => Answer::Silence,
            _ => Answer::Bytes(long.clone()),
        });
        let mut connection = open(hub.address, LOCAL, LONG).ok().unwrap();
        let mut get = |path, most, limit| {
            let reply = connection.get(path, "invented", most, limit);
            reply.map(|reply| (reply.status, reply.body.len()))
        };
        assert_eq!(get("/v1/x", full.len(), LONG), Ok((200, full.len())));
        let head = "GET /v1/x HTTP/1.1\r\nHost: 127.0.0.1:PORT\r\n\
                    Authorization: Bearer invented\r\n\r\n";
        let head = head.replace("PORT", &hub.address.port().to_string());
        assert_eq!(hub.requests()[0].head, head);
        assert_eq!(get("/v1/x", MAX_BODY, LONG), Err(Failure::BadReply));

        let mut connection = open(hub.address, LOCAL, LONG).ok().unwrap();
        let short = Duration::from_millis(100);
        let start = Instant::now();
        let silent = connection.get("/silence", "invented", 1, short);
        assert_eq!(silent.err(), Some(Failure::Timeout));
        assert!(start.elapsed() < LONG);
    }

    #[test]
    fn a_connection_from_another_address_sends_nothing() {
        let (listener, address) = listen();
        let opened = Connection::open(address, |own| own != LOCAL);
        assert_eq!(opened.err(), Some(Failure::WrongNetwork));
        let mut got = Vec::new();
        listener.accept().unwrap().0.read_to_end(&mut got).unwrap();
        assert_eq!(got, b"");
    }

    #[test]
    fn a_connection_has_ten_seconds_for_a_request_and_does_not_wait_to_fill_a_packet() {
        let hub = FakeHub::start(|_| Answer::Silence);
        let connection = Connection::open(hub.address, |_| true).ok().unwrap();
        assert_eq!(connection.limit, Duration::from_secs(10));
        assert_eq!((CONNECT, MAX_BODY), (Duration::from_secs(5), 64 * 1024));
        assert!(connection.stream.nodelay().unwrap());
    }

    #[test]
    fn only_a_complete_answer_with_its_length_counts() {
        let bytes = |text: &str| Answer::Bytes(text.into());
        for (text, expected) in [
            (
                "HTTP/1.1 500 X\r\nContent-Length: 2\r\n\r\n{}",
                "status 500",
            ),
            (
                "HTTP/1.1 200\r\ncontent-length: 0\r\ndate: x\r\n\r\n",
                "status 200",
            ),
            // No length, two of them, a wrong one, and a body that comes in pieces.
            ("HTTP/1.1 200 X\r\n\r\n", "bad_reply"),
            (
                "HTTP/1.1 200 X\r\ncontent-length: 2\r\ncontent-length: 2\r\n\r\n{}",
                "bad_reply",
            ),
            (
                "HTTP/1.1 200 X\r\ncontent-length: +2\r\n\r\n{}",
                "bad_reply",
            ),
            ("HTTP/1.1 200 X\r\ncontent-length: \r\n\r\n", "bad_reply"),
            (
                "HTTP/1.1 200 X\r\ncontent-length: 2\r\ntransfer-encoding: chunked\r\n\r\n{}",
                "bad_reply",
            ),
            (
                "HTTP/1.1 200 X\r\ncontent-length: 65537\r\n\r\n",
                "bad_reply",
            ),
            (
                "HTTP/1.1 200 X\r\ncontent-length: 99999999999999999999999\r\n\r\n",
                "bad_reply",
            ),
            // More than one answer.
            (
                "HTTP/1.1 200 X\r\ncontent-length: 2\r\n\r\n{}{}",
                "bad_reply",
            ),
            ("HTTP/1.0 200 X\r\ncontent-length: 2\r\n\r\n{}", "bad_reply"),
            ("SSH-2.0-invented\r\n", "bad_reply"),
        ] {
            assert_eq!(result(bytes(text), LONG), expected, "{text}");
        }
        let long = format!("HTTP/1.1 200 X\r\nlong: {}", "x".repeat(MAX_HEAD));
        assert_eq!(result(bytes(&long), LONG), "bad_reply");
        assert_eq!(
            result(bytes(&format!("{long}\r\ncontent-length: 0\r\n\r\n")), LONG),
            "bad_reply"
        );
        let full = "x".repeat(MAX_BODY);
        let reply = ask(Answer::Bytes(answer(200, &full)), LONG).ok().unwrap();
        assert!(reply.body == full.as_bytes());
    }

    #[test]
    fn a_hub_that_goes_away_gives_no_answer_and_a_silent_one_a_timeout() {
        let short = Duration::from_millis(100);
        for text in [
            "",
            "HTTP/1.1 200 X\r\ncontent-le",
            "HTTP/1.1 200 X\r\ncontent-length: 9\r\n\r\n{\"rej",
        ] {
            assert_eq!(
                result(Answer::Last(text.into()), LONG),
                "no_answer",
                "{text}"
            );
            assert_eq!(
                result(Answer::Bytes(text.into()), short),
                "timeout",
                "{text}"
            );
        }
        assert_eq!(result(Answer::Silence, short), "timeout");
    }

    /// Runs a peer that makes a little progress all the time.
    fn slow(mut peer: impl FnMut(&mut TcpStream) -> io::Result<()> + Send + 'static) -> Duration {
        let (listener, address) = listen();
        thread::spawn(move || {
            let mut stream = listener.accept().unwrap().0;
            while peer(&mut stream).is_ok() {
                thread::sleep(Duration::from_millis(5));
            }
        });
        let mut connection = open(address, LOCAL, Duration::from_millis(500))
            .ok()
            .unwrap();
        let start = Instant::now();
        // So much does not fit into the buffers of the system.
        let sent = connection.post("/v1/ingest", None, &vec![b'x'; 30_000_000]);
        assert_eq!(sent.err(), Some(Failure::Timeout));
        start.elapsed()
    }

    #[test]
    fn a_peer_that_takes_or_gives_a_little_at_a_time_gets_no_more_time() {
        // Either peer would go on for half a minute or longer.
        let limit = Duration::from_millis(500)..Duration::from_secs(5);
        let reads = slow(|stream| stream.read_exact(&mut [0; 4 * 1024]));
        assert!(limit.contains(&reads), "{reads:?}");

        let mut left = 30_000_000;
        let mut head = b"HTTP/1.1 200 X\r\nlong: ".iter().copied();
        let answers = slow(move |stream| {
            while left > 0 {
                left -= stream.read(&mut vec![0; 1 << 20])?.min(left);
            }
            // A head that never ends.
            stream.write_all(&[head.next().unwrap_or(b'x')])
        });
        assert!(limit.contains(&answers), "{answers:?}");
    }
}

//! The connection to a server on this computer. It goes straight there, without a proxy, and follows no redirect.
//! It only knows GET, and it refuses each path that is not on the list of the adapter.

use crate::{Allowed, Failure, Http, Reply};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

/// For each of the two places.
const CONNECT: Duration = Duration::from_millis(300);
/// For the whole question: connecting, sending and reading.
const REQUEST: Duration = Duration::from_secs(2);
/// The most bytes of a head, and of the line before a chunk.
const MAX_HEAD: usize = 8 * 1024;

/// One port of this computer. Each question has a connection of its own.
pub struct Local {
    allowed: &'static [Allowed],
    /// Where to look, in this order. After the first connection only the place that took it.
    places: Vec<SocketAddr>,
    connect: Duration,
    request: Duration,
}

impl Local {
    pub fn new(port: u16, allowed: &'static [Allowed]) -> Self {
        Self {
            allowed,
            places: vec![
                (Ipv4Addr::LOCALHOST, port).into(),
                (Ipv6Addr::LOCALHOST, port).into(),
            ],
            connect: CONNECT,
            request: REQUEST,
        }
    }

    fn open(&mut self) -> Result<(TcpStream, SocketAddr), Failure> {
        for &place in &self.places {
            if let Ok(stream) = TcpStream::connect_timeout(&place, self.connect) {
                // Another program can have this port at the other place.
                self.places = vec![place];
                return Ok((stream, place));
            }
        }
        Err(Failure::NoConnection)
    }
}

impl Http for Local {
    fn get(&mut self, path: &str) -> Result<Reply, Failure> {
        let mut allowed = self.allowed.iter();
        let allowed = allowed.find(|allowed| allowed.path == path);
        let most = allowed.ok_or(Failure::NotAllowed)?.most;
        let end = Instant::now() + self.request;
        let (stream, place) = self.open()?;
        let mut stream = Timed { stream, end };
        let head = format!("GET {path} HTTP/1.1\r\nHost: {place}\r\nConnection: close\r\n\r\n");
        stream.write_all(head.as_bytes())?;
        Answer::new(stream).read(most)
    }
}

/// A connection whose calls all have the same end.
struct Timed {
    stream: TcpStream,
    end: Instant,
}

impl Timed {
    fn left(&self) -> io::Result<Option<Duration>> {
        let left = self.end.saturating_duration_since(Instant::now());
        // The system takes zero for no limit.
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        Ok(Some(left))
    }
}

impl Read for Timed {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.stream.set_read_timeout(self.left()?)?;
        self.stream.read(bytes)
    }
}

impl Write for Timed {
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

/// How the body comes.
enum Length {
    Known(usize),
    Chunks,
}

/// An answer while it comes.
struct Answer<S> {
    stream: S,
    /// What came and is not dropped yet. The part before `at` is used up.
    bytes: Vec<u8>,
    at: usize,
}

impl<S: Read> Answer<S> {
    fn new(stream: S) -> Self {
        Self {
            stream,
            bytes: Vec::new(),
            at: 0,
        }
    }

    /// `most` is the limit for the bytes of the body.
    fn read(&mut self, most: usize) -> Result<Reply, Failure> {
        let (status, length) = self.head()?;
        let mut body = Vec::new();
        match length {
            Length::Known(count) => self.take(count, most, &mut body)?,
            Length::Chunks => loop {
                match self.chunk()? {
                    // Nothing after this belongs to the body.
                    0 => break,
                    count => self.take(count, most, &mut body)?,
                }
                let mut end = Vec::new();
                self.take(2, 2, &mut end)?;
                if end != b"\r\n" {
                    return Err(Failure::BadReply);
                }
            },
        }
        Ok(Reply { status, body })
    }

    /// Drops what is used up, and reads more.
    fn more(&mut self) -> Result<(), Failure> {
        self.bytes.drain(..self.at);
        self.at = 0;
        let mut piece = [0; 4 * 1024];
        let count = loop {
            match self.stream.read(&mut piece) {
                // Linux breaks a read off if the process was stopped and goes on.
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                read => break read?,
            }
        };
        if count == 0 {
            return Err(Failure::NoAnswer);
        }
        self.bytes.extend_from_slice(&piece[..count]);
        Ok(())
    }

    fn head(&mut self) -> Result<(u16, Length), Failure> {
        loop {
            if let Some((end, status, length)) = read_head(&self.bytes)? {
                self.at = end;
                return Ok((status, length));
            }
            self.more()?;
        }
    }

    /// The size of the next chunk.
    fn chunk(&mut self) -> Result<usize, Failure> {
        loop {
            let left = &self.bytes[self.at..];
            // httparse takes a line without a number for zero.
            if left.first().is_some_and(|byte| !byte.is_ascii_hexdigit()) {
                return Err(Failure::BadReply);
            }
            let found = match httparse::parse_chunk_size(left).map_err(|_| Failure::BadReply)? {
                httparse::Status::Complete(found) => Some(found),
                httparse::Status::Partial => None,
            };
            if found.map_or(left.len(), |(end, _)| end) > MAX_HEAD {
                return Err(Failure::BadReply);
            }
            if let Some((end, size)) = found {
                self.at += end;
                return usize::try_from(size).map_err(|_| Failure::BadReply);
            }
            self.more()?;
        }
    }

    /// Moves so many bytes into `body`, which never gets longer than `most`.
    fn take(&mut self, mut count: usize, most: usize, body: &mut Vec<u8>) -> Result<(), Failure> {
        if count > most - body.len() {
            return Err(Failure::BadReply);
        }
        while count > 0 {
            if self.at == self.bytes.len() {
                self.more()?;
            }
            let here = (self.bytes.len() - self.at).min(count);
            body.extend_from_slice(&self.bytes[self.at..self.at + here]);
            self.at += here;
            count -= here;
        }
        Ok(())
    }
}

/// The length of the head, the status, and how the body comes. None if there is more to come.
fn read_head(bytes: &[u8]) -> Result<Option<(usize, u16, Length)>, Failure> {
    let mut headers = [httparse::EMPTY_HEADER; 32];
    let mut head = httparse::Response::new(&mut headers);
    let end = match head.parse(bytes).map_err(|_| Failure::BadReply)? {
        httparse::Status::Complete(end) => Some(end),
        httparse::Status::Partial => None,
    };
    if end.unwrap_or(bytes.len()) > MAX_HEAD {
        return Err(Failure::BadReply);
    }
    let Some(end) = end else { return Ok(None) };
    let named = |name| {
        let headers = head.headers.iter();
        let named = headers.filter(move |header| header.name.eq_ignore_ascii_case(name));
        named.map(|header| header.value).collect::<Vec<_>>()
    };
    let length = match (
        &named("content-length")[..],
        &named("transfer-encoding")[..],
    ) {
        ([length], []) => Length::Known(length_of(length).ok_or(Failure::BadReply)?),
        ([], [coding]) if coding.eq_ignore_ascii_case(b"chunked") => Length::Chunks,
        _ => return Err(Failure::BadReply),
    };
    let (Some(1), Some(status)) = (head.version, head.code) else {
        return Err(Failure::BadReply);
    };
    Ok(Some((end, status, length)))
}

fn length_of(text: &[u8]) -> Option<usize> {
    // `parse` alone would also take a plus sign.
    let digits = text.iter().all(u8::is_ascii_digit);
    let length = str::from_utf8(text).ok()?.parse().ok()?;
    digits.then_some(length)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{Answer as Fake, FakeServer, answer};
    use std::net::TcpListener;

    /// Gives one byte in each second call. The others are broken off, as on Linux after a stop of the process.
    struct ByteByByte<'a> {
        rest: &'a [u8],
        is_ready: bool,
    }

    impl Read for ByteByByte<'_> {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            self.is_ready = !self.is_ready;
            if self.is_ready {
                return Err(ErrorKind::Interrupted.into());
            }
            self.rest.read(&mut bytes[..1])
        }
    }

    type Shown = Result<(u16, String), Failure>;

    fn shown(reply: Result<Reply, Failure>) -> Shown {
        reply.map(|reply| (reply.status, String::from_utf8(reply.body).unwrap()))
    }

    /// Reads an answer that comes at once, and the same one byte by byte.
    fn read(answer: &str, most: usize) -> Shown {
        let at_once = shown(Answer::new(answer.as_bytes()).read(most));
        let slowly = ByteByByte {
            rest: answer.as_bytes(),
            is_ready: false,
        };
        let slowly = shown(Answer::new(slowly).read(most));
        assert_eq!(at_once, slowly, "{answer}");
        at_once
    }

    fn chunked(rest: &str) -> String {
        format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{rest}")
    }

    fn with_length(body: &str) -> String {
        let length = body.len();
        format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n{body}")
    }

    #[test]
    fn an_answer_has_a_length_or_comes_in_chunks() {
        for (answer, body) in [
            (with_length("one body"), "one body"),
            (with_length(""), ""),
            // Nobody uses this connection again, so what follows does not matter.
            (with_length("one") + "HTTP/1.1 200 OK", "one"),
            (
                "HTTP/1.1 200\r\ncontent-LENGTH:  3 \r\nx: y\r\n\r\none".into(),
                "one",
            ),
            (chunked("8\r\none body\r\n0\r\n\r\n"), "one body"),
            (
                chunked("4\r\none \r\n0004\r\nbody\r\n0\r\n\r\n"),
                "one body",
            ),
            (
                chunked("A;a=\"b\"\r\n0123456789\r\nb  \r\n0123456789a\r\n0\r\nx: y\r\n\r\n"),
                "01234567890123456789a",
            ),
            (chunked("0\r\n\r\n"), ""),
            // The body is complete here.
            (chunked("1\r\nx\r\n0\r\n"), "x"),
            (
                "HTTP/1.1 200 OK\r\ntransfer-encoding: CHUNKED\r\n\r\n1\r\nx\r\n0\r\n\r\n".into(),
                "x",
            ),
        ] {
            assert_eq!(read(&answer, 100), Ok((200, body.into())), "{answer}");
        }
    }

    #[test]
    fn a_status_is_never_a_failure_and_a_redirect_is_only_a_status() {
        for (answer, expected) in [
            (
                "HTTP/1.1 302 Found\r\nLocation: /other\r\nContent-Length: 0\r\n\r\n",
                (302, ""),
            ),
            ("HTTP/1.1 500 X\r\nContent-Length: 2\r\n\r\n{}", (500, "{}")),
        ] {
            assert_eq!(read(answer, 2), Ok((expected.0, expected.1.into())));
        }
    }

    #[test]
    fn a_broken_answer_is_refused() {
        let head = |lines: &str| format!("HTTP/1.1 200 OK\r\n{lines}\r\n\r\n{{}}");
        // Only the head is wrong here.
        let chunks = |lines: &str| head(lines).replace("{}", "2\r\n{}\r\n0\r\n\r\n");
        for answer in [
            // No length, two of them, two kinds, and wrong ones.
            "HTTP/1.1 200 OK\r\n\r\n{}".into(),
            head("Content-Length: 2\r\nContent-Length: 2"),
            chunks("Content-Length: 12\r\nTransfer-Encoding: chunked"),
            chunks("Transfer-Encoding: chunked\r\nTransfer-Encoding: chunked"),
            chunks("Transfer-Encoding: gzip, chunked"),
            chunks("Transfer-Encoding: identity"),
            head("Content-Length: +2"),
            head("Content-Length: "),
            head("Content-Length: 2, 2"),
            head("Content-Length: 99999999999999999999999"),
            // No size, wrong sizes, one above 64 bits, and a chunk that is longer than its size.
            chunked("\r\n"),
            chunked(";a=b\r\n"),
            chunked("+4\r\nbody\r\n0\r\n\r\n"),
            chunked("-4\r\nbody\r\n0\r\n\r\n"),
            chunked("0x4\r\nbody\r\n0\r\n\r\n"),
            chunked("4\nbody\r\n0\r\n\r\n"),
            chunked("fffffffffffffffff\r\n"),
            chunked("4\r\nbodyX\r\n0\r\n\r\n"),
            chunked("4\r\nbody\n0\r\n\r\n"),
            chunked("4\r\nbody120\r\n\r\n"),
            // Not this version of HTTP, or none at all.
            "HTTP/1.0 200 OK\r\nContent-Length: 2\r\n\r\n{}".into(),
            "SSH-2.0-invented\r\n".into(),
            "{\"models\":[]}".into(),
        ] {
            assert_eq!(read(&answer, 100), Err(Failure::BadReply), "{answer}");
        }
    }

    #[test]
    fn an_answer_that_ends_too_early_is_none() {
        for answer in [
            "".into(),
            "HTTP/1.1 200 O".into(),
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n".into(),
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{".into(),
            chunked(""),
            chunked("4"),
            chunked("4\r\nbo"),
            chunked("4\r\nbody"),
            chunked("4\r\nbody\r"),
            chunked("4\r\nbody\r\n"),
            chunked("4\r\nbody\r\n0"),
        ] {
            assert_eq!(read(&answer, 100), Err(Failure::NoAnswer), "{answer}");
        }
    }

    #[test]
    fn each_part_of_an_answer_has_a_limit() {
        let too_large = Err(Failure::BadReply);
        let full = |body: &str| Ok((200, body.into()));
        assert_eq!(read(&with_length("1234"), 4), full("1234"));
        assert_eq!(read(&with_length("12345"), 4), too_large);
        assert_eq!(read(&chunked("4\r\n1234\r\n0\r\n\r\n"), 4), full("1234"));
        assert_eq!(read(&chunked("5\r\n12345\r\n0\r\n\r\n"), 4), too_large);
        // Each chunk is small enough, but not all together.
        assert_eq!(
            read(&chunked("3\r\n123\r\n1\r\n4\r\n0\r\n\r\n"), 4),
            full("1234")
        );
        assert_eq!(
            read(&chunked("3\r\n123\r\n2\r\n45\r\n0\r\n\r\n"), 4),
            too_large
        );
        assert_eq!(
            read(&chunked("4\r\n1234\r\nffffffffffffffff\r\n"), 4),
            too_large
        );

        let head = |bytes: usize| {
            let head = "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nx: \r\n\r\n";
            head.replace("x: ", &format!("x: {}", "y".repeat(bytes - head.len())))
        };
        assert_eq!(read(&head(MAX_HEAD), 4), full(""));
        assert_eq!(read(&head(MAX_HEAD + 1), 4), too_large);
        let lines = |count: usize| {
            let more = "x: y\r\n".repeat(count - 1);
            format!("HTTP/1.1 200 OK\r\nContent-Length: 0\r\n{more}\r\n")
        };
        assert_eq!(read(&lines(32), 4), full(""));
        assert_eq!(read(&lines(33), 4), too_large);
        let size =
            |bytes: usize| chunked(&format!("1;{}\r\nx\r\n0\r\n\r\n", "y".repeat(bytes - 4)));
        assert_eq!(read(&size(MAX_HEAD), 4), full("x"));
        assert_eq!(read(&size(MAX_HEAD + 1), 4), too_large);
    }

    #[test]
    fn an_endless_answer_ends_at_the_limit() {
        for (start, again) in [
            ("HTTP/1.1 200 OK\r\nx: ".into(), "y"),
            (chunked("1;"), "y"),
            (chunked(""), "1\r\nx\r\n"),
        ] {
            let text = start + &again.repeat(100_000);
            let mut rest = text.as_bytes();
            let read = shown(Answer::new(&mut rest).read(1_000));
            assert_eq!(read, Err(Failure::BadReply));
            assert!(
                rest.len() > text.len() / 2,
                "{again:?}: read {}",
                text.len() - rest.len()
            );
        }
    }

    #[test]
    fn what_is_used_up_needs_no_memory() {
        let chunk = format!("1;{}\r\nx\r\n", "y".repeat(8_000));
        let text = chunked(&chunk.repeat(100)) + "0\r\n\r\n";
        let mut answer = Answer::new(text.as_bytes());
        assert_eq!(shown(answer.read(100)), Ok((200, "x".repeat(100))));
        let kept = answer.bytes.capacity();
        assert!(kept <= 4 * MAX_HEAD, "{kept} bytes");
    }

    /// Enough also for a slow computer.
    const LONG: Duration = Duration::from_secs(20);
    const SHORT: Duration = Duration::from_millis(500);
    const ALLOWED: &[Allowed] = &[
        Allowed { path: "/", most: 4 },
        Allowed {
            path: "/api/long",
            most: 10,
        },
    ];

    fn local(places: &[SocketAddr], request: Duration) -> Local {
        Local {
            allowed: ALLOWED,
            places: places.into(),
            connect: LONG,
            request,
        }
    }

    /// A port that nobody listens on, and that nobody else can get while the two connections live.
    fn closed() -> (SocketAddr, [TcpStream; 2]) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let outgoing = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let incoming = listener.accept().unwrap().0;
        (outgoing.local_addr().unwrap(), [outgoing, incoming])
    }

    /// Fails if somebody has connected to this listener.
    fn assert_untouched(listener: &TcpListener) {
        listener.set_nonblocking(true).unwrap();
        let problem = listener.accept().map(|_| ()).unwrap_err();
        assert_eq!(problem.kind(), ErrorKind::WouldBlock);
    }

    #[test]
    fn a_question_has_only_these_bytes_and_a_connection_of_its_own() {
        let server = FakeServer::start("127.0.0.1", |request| {
            answer(
                200,
                if request.contains("long") {
                    "0123456789"
                } else {
                    "body"
                },
            )
        });
        let mut http = local(&[server.place], LONG);
        assert_eq!(shown(http.get("/")), Ok((200, "body".into())));
        let long = shown(http.get("/api/long"));
        assert_eq!(
            long,
            Ok((200, "0123456789".into())),
            "it has a limit of its own"
        );
        let request = |path: &str| {
            let place = server.place;
            format!("GET {path} HTTP/1.1\r\nHost: {place}\r\nConnection: close\r\n\r\n")
        };
        assert_eq!(server.requests(), [request("/"), request("/api/long")]);
    }

    #[test]
    fn a_path_that_is_not_on_the_list_opens_no_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut http = local(&[listener.local_addr().unwrap()], SHORT);
        for path in [
            "",
            "//",
            "/api",
            "/api/long/",
            "/api/long?a=b",
            "/api/LONG",
            "/api/generate",
            "/ HTTP/1.1\r\nx: y",
        ] {
            assert_eq!(shown(http.get(path)), Err(Failure::NotAllowed), "{path}");
        }
        assert_untouched(&listener);
    }

    #[test]
    fn a_port_has_two_places_and_short_limits() {
        let http = Local::new(65_535, ALLOWED);
        let places = http.places.iter().map(SocketAddr::to_string);
        assert_eq!(
            places.collect::<Vec<_>>(),
            ["127.0.0.1:65535", "[::1]:65535"]
        );
        let limits = (Duration::from_millis(300), Duration::from_secs(2));
        assert_eq!((http.connect, http.request), limits);
    }

    #[test]
    fn the_second_place_is_asked_only_if_nobody_takes_the_first() {
        let first = FakeServer::start("127.0.0.1", |_| answer(404, ""));
        let second = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut http = local(&[first.place, second.local_addr().unwrap()], LONG);
        for _ in 0..2 {
            assert_eq!(
                shown(http.get("/")),
                Ok((404, "".into())),
                "another program"
            );
        }
        assert_untouched(&second);

        let (nobody, _connections) = closed();
        let mut http = local(&[nobody, first.place], LONG);
        assert_eq!(shown(http.get("/")), Ok((404, "".into())));
        assert_eq!(http.places, [first.place], "it stays there");
        assert_eq!(first.requests().len(), 3);

        let (other, _connections) = closed();
        let mut http = local(&[nobody, other], LONG);
        assert_eq!(shown(http.get("/")), Err(Failure::NoConnection));
        assert_eq!(http.places, [nobody, other], "a server can still come");
    }

    #[test]
    fn a_server_with_only_the_new_kind_of_address_answers_too() {
        let server = FakeServer::start("[::1]", |_| answer(200, "body"));
        let (nobody, _connections) = closed();
        let mut http = local(&[nobody, server.place], LONG);
        assert_eq!(shown(http.get("/")), Ok((200, "body".into())));
        let port = server.place.port();
        assert!(server.requests()[0].contains(&format!("\r\nHost: [::1]:{port}\r\n")));
    }

    #[test]
    fn a_silent_server_and_a_slow_one_get_no_more_time() {
        // The slow one would need almost a minute, and its head is still below the limit then.
        let slow = format!("HTTP/1.1 200 OK\r\nx: {}", "y".repeat(8_000));
        let server = FakeServer::start("127.0.0.1", move |request| match request {
            request if request.contains("long") => Fake::Slowly(slow.clone().into()),
            _ => Fake::Silence,
        });
        let mut http = local(&[server.place], SHORT);
        for path in ["/", "/api/long"] {
            let start = Instant::now();
            assert_eq!(shown(http.get(path)), Err(Failure::Timeout), "{path}");
            assert!(start.elapsed() < LONG, "{path}");
        }
    }

    #[test]
    fn a_server_that_goes_away_gives_no_answer() {
        let server = FakeServer::start("127.0.0.1", |_| Fake::Bytes("HTTP/1.1 200".into()));
        let mut http = local(&[server.place], LONG);
        assert_eq!(shown(http.get("/")), Err(Failure::NoAnswer));
    }
}

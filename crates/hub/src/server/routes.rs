//! What the hub answers. The checks come in a fixed order: the address and the page that the caller
//! names, the path and the method, the type of the body, the token, and only then the body.

use super::Hub;
use crate::fleet::write_facts;
use crate::ingest::store;
use crate::pairing::{Pairing, is_valid, node, pair};
use axum::Router;
use axum::body::{Body, HttpBody};
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::http::header::{
    AUTHORIZATION, CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, HOST, HeaderMap, ORIGIN,
    REFERRER_POLICY, WWW_AUTHENTICATE, X_CONTENT_TYPE_OPTIONS,
};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use rusqlite::Connection;
use std::future::poll_fn;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};
use t3th3r_proto::v2::{Ingest, PairRequest, Problem, ReadError, Stored, unix_ms};
use tokio::time::timeout;

/// The longest time for one request.
const TIME: Duration = Duration::from_secs(20);
const MAX_PAIR: usize = 4 * 1024;
const MAX_INGEST: usize = 2 * 1024 * 1024;
const JSON: &str = "application/json";

const PAGE: &str = "<!doctype html>
<html lang=\"en\">
<meta charset=\"utf-8\">
<title>T3TH3R hub</title>
<p>The hub is running. It stores readings, but you cannot see them here yet.</p>
</html>
";

/// An answer with an error. The text is also the reason in the log.
#[derive(Clone, Copy, PartialEq)]
struct Refusal(StatusCode, &'static str);

const BAD_REQUEST: Refusal = Refusal(StatusCode::BAD_REQUEST, "bad_request");
const UNSUPPORTED_VERSION: Refusal = Refusal(StatusCode::BAD_REQUEST, "unsupported_version");
const UNAUTHORIZED: Refusal = Refusal(StatusCode::UNAUTHORIZED, "unauthorized");
const WRONG_CODE: Refusal = Refusal(StatusCode::FORBIDDEN, "wrong_code");
const WRONG_ORIGIN: Refusal = Refusal(StatusCode::FORBIDDEN, "wrong_origin");
const NOT_FOUND: Refusal = Refusal(StatusCode::NOT_FOUND, "not_found");
const WRONG_METHOD: Refusal = Refusal(StatusCode::METHOD_NOT_ALLOWED, "wrong_method");
const TOO_SLOW: Refusal = Refusal(StatusCode::REQUEST_TIMEOUT, "too_slow");
const TOO_LARGE: Refusal = Refusal(StatusCode::PAYLOAD_TOO_LARGE, "too_large");
const NOT_JSON: Refusal = Refusal(StatusCode::UNSUPPORTED_MEDIA_TYPE, "not_json");
const WRONG_HOST: Refusal = Refusal(StatusCode::MISDIRECTED_REQUEST, "wrong_host");
const FAILED: Refusal = Refusal(StatusCode::INTERNAL_SERVER_ERROR, "failed");

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let Self(status, error) = self;
        let problem = Problem {
            error: error.into(),
        };
        let mut answer = json(status, &problem);
        if self == UNAUTHORIZED {
            let bearer = "Bearer".parse().unwrap();
            answer.headers_mut().insert(WWW_AUTHENTICATE, bearer);
        }
        // For `check`, which counts it.
        answer.extensions_mut().insert(self);
        answer
    }
}

impl From<rusqlite::Error> for Refusal {
    fn from(_: rusqlite::Error) -> Self {
        FAILED
    }
}

impl From<ReadError> for Refusal {
    fn from(error: ReadError) -> Self {
        match error {
            ReadError::UnsupportedVersion(_) => UNSUPPORTED_VERSION,
            ReadError::Invalid => BAD_REQUEST,
        }
    }
}

fn json(status: StatusCode, body: &impl serde::Serialize) -> Response {
    let body = serde_json::to_vec(body).expect("the answers are plain JSON");
    (status, [(CONTENT_TYPE, JSON)], body).into_response()
}

/// One connection to the hub, with its two ends.
#[derive(Clone)]
pub struct Caller {
    pub hub: Arc<Hub>,
    pub local: SocketAddr,
    pub peer: SocketAddr,
}

pub fn routes(caller: Caller) -> Router {
    Router::new()
        .route("/", get(page))
        .route("/v1/pair", post(pair_machine))
        .route("/v1/ingest", post(ingest))
        .fallback(async || NOT_FOUND)
        .method_not_allowed_fallback(async || WRONG_METHOD)
        .layer(from_fn_with_state(caller.clone(), check))
        .with_state(caller)
}

/// Comes before every route.
async fn check(State(caller): State<Caller>, request: Request, next: Next) -> Response {
    let answer = match check_host(request.headers(), caller.local) {
        Ok(()) => timeout(TIME, next.run(request))
            .await
            .unwrap_or_else(|_| TOO_SLOW.into_response()),
        Err(refusal) => refusal.into_response(),
    };
    match answer.extensions().get() {
        Some(&FAILED) => caller.hub.log_failure(),
        Some(Refusal(_, reason)) => caller.hub.log_refusal(reason),
        None => {}
    }
    answer
}

/// A foreign page in a browser can reach the hub, but it cannot choose these two headers.
fn check_host(headers: &HeaderMap, local: SocketAddr) -> Result<(), Refusal> {
    let mut hosts = headers.get_all(HOST).iter();
    let (Some(host), None) = (hosts.next(), hosts.next()) else {
        return Err(BAD_REQUEST);
    };
    let localhost = format!("localhost:{}", local.port());
    if *host != local.to_string() && !(local.ip().is_loopback() && *host == localhost) {
        return Err(WRONG_HOST);
    }
    let own = [b"http://", host.as_bytes()].concat();
    let mut origins = headers.get_all(ORIGIN).iter();
    if origins.any(|origin| origin.as_bytes() != own) {
        return Err(WRONG_ORIGIN);
    }
    Ok(())
}

async fn page() -> impl IntoResponse {
    let policy = "default-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
    let headers = [
        (CONTENT_TYPE, "text/html; charset=utf-8"),
        (CONTENT_SECURITY_POLICY, policy),
        (X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (REFERRER_POLICY, "no-referrer"),
        (CACHE_CONTROL, "no-store"),
    ];
    (headers, PAGE)
}

async fn pair_machine(State(caller): State<Caller>, request: Request) -> Result<Response, Refusal> {
    check_type(request.headers())?;
    let body = read(request.into_body(), MAX_PAIR).await?;
    let request: PairRequest = serde_json::from_slice(&body).map_err(|_| BAD_REQUEST)?;
    if !is_valid(&request) {
        return Err(BAD_REQUEST);
    }
    let Caller { hub, peer, .. } = caller;
    let own = hub.clone();
    let change = move |db: &mut _| {
        let result = pair(db, &request, peer.ip(), unix_ms())?;
        if matches!(result, Pairing::Done(_)) {
            own.look_in(db);
        }
        Ok::<_, Refusal>(result)
    };
    match hub.with_db(change).await? {
        Pairing::Done(paired) => {
            hub.log.write("paired");
            Ok(json(StatusCode::OK, &paired))
        }
        Pairing::WrongCode { cancelled } => {
            if cancelled > 0 {
                hub.log.write("codes_cancelled");
            }
            Err(WRONG_CODE)
        }
    }
}

async fn ingest(State(caller): State<Caller>, request: Request) -> Result<Response, Refusal> {
    let Caller { hub, peer, .. } = caller;
    // The header has just arrived. The body can take longer.
    let arrived = hub.now();
    check_type(request.headers())?;
    let token = token(request.headers()).ok_or(UNAUTHORIZED)?;
    let find = move |db: &Connection| node(db, &token, peer.ip())?.ok_or(UNAUTHORIZED);
    // Without a good token the hub does not take the body.
    let early = find.clone();
    let node = hub.with_db(move |db| early(db)).await?;
    let body = read(request.into_body(), MAX_INGEST).await?;
    // A bad body can take a tenth of a second and 17 MB. So the hub also reads it inside a call to
    // the database, because there is only one at a time.
    let own = hub.clone();
    let read_and_store = move |db: &mut _| -> Result<_, Refusal> {
        let (ingest, broken) = Ingest::read(&body).inspect_err(|error| {
            if let ReadError::UnsupportedVersion(_) = error {
                own.with_fleet(|fleet| fleet.other_version(node));
            }
        })?;
        // The token can be gone by now.
        let node = find(db)?;
        let stored = store(db, node, arrived.unix_ms, &ingest);
        // Also after an error, so that a full disk does not make a machine look offline.
        let facts = own.with_fleet(|fleet| {
            fleet.take(node, arrived, &ingest);
            fleet.new_facts(node, arrived)
        });
        let lost = stored?;
        if let Some(Some(facts)) = facts {
            match write_facts(db, node, &facts) {
                Ok(()) => {
                    own.with_fleet(|fleet| fleet.facts_written(node, facts));
                }
                Err(_) => own.log_failure(),
            }
        }
        Ok((lost, broken))
    };
    let (lost, broken) = hub.with_db(read_and_store).await?;
    let rejected = lost.buckets + broken;
    let now = Instant::now();
    hub.log.count("rejected buckets={}", rejected, now);
    hub.log.count("dropped series={}", lost.series, now);
    Ok(json(StatusCode::OK, &Stored { rejected }))
}

/// A foreign page cannot send this type without asking the hub first.
fn check_type(headers: &HeaderMap) -> Result<(), Refusal> {
    match headers.get(CONTENT_TYPE) {
        Some(kind) if kind == JSON => Ok(()),
        _ => Err(NOT_JSON),
    }
}

fn token(headers: &HeaderMap) -> Option<String> {
    let mut all = headers.get_all(AUTHORIZATION).iter();
    let (Some(only), None) = (all.next(), all.next()) else {
        return None;
    };
    only.to_str().ok()?.strip_prefix("Bearer ").map(Into::into)
}

/// Copies the body piece by piece. A piece keeps its whole buffer of 8 KB or more, also if it is
/// only one byte, so collecting them like `to_bytes` could take all the memory.
async fn read(mut body: Body, limit: usize) -> Result<Vec<u8>, Refusal> {
    let mut all = Vec::new();
    while let Some(piece) = poll_fn(|context| Pin::new(&mut body).poll_frame(context)).await {
        // The connection broke.
        let piece = piece.map_err(|_| BAD_REQUEST)?;
        // The other kind is a header at the end.
        if let Ok(data) = piece.into_data() {
            if all.len() + data.len() > limit {
                return Err(TOO_LARGE);
            }
            all.extend_from_slice(&data);
        }
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::in_memory;
    use crate::pairing::{new_code, revoke};
    use axum::body::Bytes;
    use hyper::body::Frame;
    use serde_json::{Value, json};
    use std::convert::Infallible;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Mutex, Weak};
    use std::task::{Context, Poll};
    use t3th3r_proto::api::Device;

    /// Six buckets of one run.
    const EXAMPLE: &str = include_str!("../../../proto/tests/fixtures/ingest-v2.json");
    const PC: &str = include_str!("../../../proto/tests/fixtures/snapshot-v2-windows.json");

    /// A hub without a network, with one machine.
    struct Test {
        runtime: tokio::runtime::Runtime,
        /// The boot clock of its computer.
        clock: Arc<AtomicU64>,
        hub: Arc<Hub>,
        lines: Arc<Mutex<Vec<String>>>,
        token: String,
    }

    impl Test {
        fn new() -> Self {
            let runtime = tokio::runtime::Builder::new_current_thread().build();
            let lines = Arc::new(Mutex::new(Vec::new()));
            let log = lines.clone();
            let log = move |line: &str| log.lock().unwrap().push(line.to_string());
            let clock = Arc::new(AtomicU64::new(1_000_000));
            let of_hub = clock.clone();
            let boot_ms = move || of_hub.load(Ordering::Relaxed);
            let mut test = Self {
                runtime: runtime.unwrap(),
                clock,
                hub: Arc::new(Hub::new(in_memory(), boot_ms, log)),
                lines,
                token: String::new(),
            };
            test.token = test.pair(1, "Example PC");
            test
        }

        fn request(&self, path: &str, body: &Value) -> (State<Caller>, Request) {
            let address = SocketAddr::from(([127, 0, 0, 1], 1));
            let body = Body::new(Slow {
                clock: self.clock.clone(),
                left: Some(body.to_string().into()),
            });
            let request = Request::post(path)
                .header(CONTENT_TYPE, JSON)
                .header(AUTHORIZATION, format!("Bearer {}", self.token))
                .body(body);
            let caller = Caller {
                hub: self.hub.clone(),
                local: address,
                peer: address,
            };
            (State(caller), request.unwrap())
        }

        fn db<T: Send + 'static>(
            &self,
            work: impl FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
        ) -> T {
            self.runtime.block_on(self.hub.with_db(work)).unwrap()
        }

        /// Gives the token.
        fn pair(&self, machine: u32, name: &str) -> String {
            let code = self.db(|db| new_code(db, unix_ms()));
            let node_id = format!("{machine:032x}");
            let body = json!({"code": code, "node_id": node_id, "name": name});
            let (caller, request) = self.request("/v1/pair", &body);
            let paired = self.runtime.block_on(async {
                let answer = pair_machine(caller, request).await.ok().unwrap();
                read(answer.into_body(), MAX_PAIR).await.ok().unwrap()
            });
            let paired: Value = serde_json::from_slice(&paired).unwrap();
            paired["token"].as_str().unwrap().into()
        }

        /// Sends the buckets of the example with another snapshot. Gives the reason of a refusal.
        fn ingest(&self, live: Value) -> Result<(), &'static str> {
            let mut body: Value = serde_json::from_str(EXAMPLE).unwrap();
            body["sent_at_unix_ms"] = json!(unix_ms());
            (body["sent_boot_ms"], body["live"]) = (live["boot_ms"].clone(), live);
            let (caller, request) = self.request("/v1/ingest", &body);
            let answer = self.runtime.block_on(ingest(caller, request));
            answer.map(|_| ()).map_err(|refusal| refusal.1)
        }

        fn devices(&self) -> Vec<Device> {
            let devices = self.hub.with_fleet(|fleet| fleet.devices(self.hub.now()));
            devices.unwrap().devices
        }

        fn count(&self, query: &'static str) -> i64 {
            self.db(|db| db.query_row(query, [], |row| row.get(0)))
        }
    }

    /// A body that needs 2 seconds.
    struct Slow {
        clock: Arc<AtomicU64>,
        left: Option<Bytes>,
    }

    impl HttpBody for Slow {
        type Data = Bytes;
        type Error = Infallible;

        fn poll_frame(
            mut self: Pin<&mut Self>,
            _: &mut Context,
        ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
            let left = self.left.take();
            if left.is_some() {
                self.clock.fetch_add(2_000, Ordering::Relaxed);
            }
            Poll::Ready(left.map(|all| Ok(Frame::data(all))))
        }
    }

    fn pc() -> Value {
        serde_json::from_str(PC).unwrap()
    }

    #[test]
    fn a_full_disk_does_not_make_a_machine_look_offline() {
        let test = Test::new();
        test.db(|db| {
            let fail = "CREATE TRIGGER fail BEFORE INSERT ON p300
                        BEGIN SELECT RAISE(ABORT, 'full'); END";
            db.execute_batch(fail)
        });
        assert_eq!(test.ingest(pc()), Err("failed"));
        assert_eq!(test.count("SELECT count(*) FROM buckets"), 0);
        let [pc] = &test.devices()[..] else {
            panic!("there is one machine");
        };
        assert_eq!(pc.state, "online");
        assert!(pc.power.is_some());
        // It counts from the header of the request and not from the end of its body.
        assert_eq!(pc.metrics["memory_used"].age_ms, Some(2_000));
    }

    #[test]
    fn a_fault_in_the_newest_readings_does_not_stop_the_storing() {
        let test = Test::new();
        let fault = test.hub.with_fleet::<()>(|_| panic!("a fault"));
        assert_eq!(fault, None);
        let line = "error Could not keep the newest readings.";
        assert_eq!(*test.lines.lock().unwrap(), ["paired", line]);
        assert_eq!(test.ingest(pc()), Ok(()));
        assert_eq!(test.count("SELECT count(*) FROM buckets"), 6);
        assert_eq!(test.devices()[0].state, "online");
    }

    #[test]
    fn a_machine_is_in_the_list_as_long_as_it_is_paired() {
        let test = Test::new();
        // At once after its pairing, before any look.
        assert_eq!(test.devices()[0].name, "Example PC");
        test.pair(2, "Example Mac");
        test.ingest(pc()).unwrap();
        // A second pairing keeps its place and its readings.
        test.pair(1, "Renamed");
        let names = |test: &Test| -> Vec<String> {
            test.devices().into_iter().map(|one| one.name).collect()
        };
        assert_eq!(names(&test), ["Renamed", "Example Mac"]);
        assert_eq!(test.devices()[0].state, "online");
        test.db(|db| revoke(db, "Renamed"));
        test.runtime.block_on(test.hub.look());
        assert_eq!(names(&test), ["Example Mac"]);
    }

    #[test]
    fn the_hardware_goes_into_the_database() {
        let test = Test::new();
        let query = "SELECT count(*) FROM nodes WHERE facts LIKE '%\"Example CPU\"%'";
        assert_eq!(test.count(query), 0);
        test.ingest(pc()).unwrap();
        assert_eq!(test.count(query), 1);
        // Once is enough. A second write would bring it back.
        test.db(|db| db.execute("UPDATE nodes SET facts = NULL", []));
        let mut next = pc();
        next["seq"] = json!(1_000_000);
        test.ingest(next).unwrap();
        assert_eq!(test.count(query), 0);
        // Also after the minute in which it could not come back anyway.
        let mut later = test.hub.now();
        later.boot_ms += 120_000;
        let facts = test.hub.with_fleet(|fleet| fleet.new_facts(1, later));
        assert_eq!(facts, Some(None));
    }

    #[test]
    fn a_machine_with_another_format_needs_an_update() {
        let test = Test::new();
        let mut other = pc();
        other["version"] = json!(3);
        assert_eq!(test.ingest(other), Err("unsupported_version"));
        assert_eq!(test.devices()[0].problems, ["unsupported_version"]);
        test.ingest(pc()).unwrap();
        assert_eq!(test.devices()[0].problems, [""; 0]);
    }

    /// A caller that sends one byte at a time. Each comes in a buffer of its own, as from hyper.
    struct Drops {
        left: usize,
        last: Weak<[u8]>,
    }

    impl HttpBody for Drops {
        type Data = Bytes;
        type Error = Infallible;

        fn poll_frame(
            mut self: Pin<&mut Self>,
            _: &mut Context,
        ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
            assert!(
                self.last.upgrade().is_none(),
                "the last buffer is still there"
            );
            if self.left == 0 {
                return Poll::Ready(None);
            }
            self.left -= 1;
            let buffer: Arc<[u8]> = Arc::new([b'x'; 8 * 1024]);
            self.last = Arc::downgrade(&buffer);
            let byte = Bytes::from_owner(buffer).slice(..1);
            Poll::Ready(Some(Ok(Frame::data(byte))))
        }
    }

    #[test]
    fn a_body_in_small_pieces_needs_no_more_memory() {
        let runtime = tokio::runtime::Builder::new_current_thread().build();
        let runtime = runtime.unwrap();
        let read = |bytes| {
            let last = Weak::<[u8; 0]>::new();
            let body = Body::new(Drops { left: bytes, last });
            runtime.block_on(read(body, 4))
        };
        assert!(read(4).is_ok_and(|body| body[..] == *b"xxxx"));
        assert!(read(5) == Err(TOO_LARGE));
    }
}

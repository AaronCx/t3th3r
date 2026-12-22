//! What the hub answers. The checks come in a fixed order: the address and the page that the caller
//! names, the path and the method, the type of the body, the token, and only then the body.

use super::Hub;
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
    let change = move |db: &mut _| pair(db, &request, peer.ip(), unix_ms());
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
    // The header has just arrived. The body can take longer.
    let arrived = unix_ms();
    let Caller { hub, peer, .. } = caller;
    check_type(request.headers())?;
    let token = token(request.headers()).ok_or(UNAUTHORIZED)?;
    let find = move |db: &Connection| node(db, &token, peer.ip())?.ok_or(UNAUTHORIZED);
    // Without a good token the hub does not take the body.
    let early = find.clone();
    hub.with_db(move |db| early(db)).await?;
    let body = read(request.into_body(), MAX_INGEST).await?;
    // A bad body can take a tenth of a second and 17 MB. So the hub also reads it inside a call to
    // the database, because there is only one at a time.
    let read_and_store = move |db: &mut _| -> Result<_, Refusal> {
        let (ingest, broken) = Ingest::read(&body)?;
        // The token can be gone by now.
        let node = find(db)?;
        Ok((store(db, node, arrived, &ingest)?, broken))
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
    use axum::body::Bytes;
    use hyper::body::Frame;
    use std::convert::Infallible;
    use std::sync::Weak;
    use std::task::{Context, Poll};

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

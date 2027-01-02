//! What the hub answers. The checks come in a fixed order: the address and the page that the caller
//! names, the path and the method, the type of the body, the token, and only then the body.
//!
//! Every path for browsers and tools has two addresses. The one below `/t3th3r` is for the page. A
//! browser sends a cookie to every port of a computer, and other programs use `/v1` too, such as local
//! model servers. They would get the cookie.

use super::Hub;
use super::connection::Line;
use super::gzip::{self, Gzip};
use super::stream::Events;
use crate::fleet::write_facts;
use crate::history::{self, Question};
use crate::ingest::store;
use crate::pairing::{self, Pairing, hash, is_valid, node, pair, pair_viewer, viewer};
use crate::usage::{self, Refused};
use axum::Router;
use axum::body::{Body, Bytes, HttpBody};
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, RawQuery, Request, State};
use axum::http::StatusCode;
use axum::http::header::{
    AUTHORIZATION, CACHE_CONTROL, CONNECTION, CONTENT_SECURITY_POLICY, CONTENT_TYPE, COOKIE, HOST,
    HeaderMap, HeaderValue, ORIGIN, REFERRER_POLICY, SET_COOKIE, WWW_AUTHENTICATE,
    X_CONTENT_TYPE_OPTIONS,
};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use rusqlite::Connection;
use serde::Deserialize;
use std::future::poll_fn;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use t3th3r_proto::api::{Devices, History, OneDevice, Usage};
use t3th3r_proto::v2::{
    Ingest, PairRequest, Paired, Problem, ReadError, Stored, UsageReport, unix_ms,
};
use tokio::time::timeout;

/// The longest time for one request.
const TIME: Duration = Duration::from_secs(20);
const MAX_PAIR: usize = 4 * 1024;
const MAX_INGEST: usize = 2 * 1024 * 1024;
const JSON: &str = "application/json";

/// The rules of the cookie. It lives for 400 days, which is the longest time that a browser allows.
const COOKIE_RULES: &str = "Path=/t3th3r; HttpOnly; SameSite=Strict; Max-Age=34560000";

/// Nothing inside of the page itself works, neither a script nor a style. Only Svelte can turn text
/// into HTML. The last word is the name that it gives to its own policy.
const PAGE_POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; \
                           connect-src 'self'; base-uri 'none'; form-action 'none'; \
                           frame-ancestors 'none'; require-trusted-types-for 'script'; \
                           trusted-types svelte-trusted-html";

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
const OTHER_MACHINE: Refusal = Refusal(StatusCode::CONFLICT, "other_machine");
const OTHER_ACCOUNT: Refusal = Refusal(StatusCode::CONFLICT, "other_account");
const NOT_JSON: Refusal = Refusal(StatusCode::UNSUPPORTED_MEDIA_TYPE, "not_json");
const WRONG_HOST: Refusal = Refusal(StatusCode::MISDIRECTED_REQUEST, "wrong_host");
const FAILED: Refusal = Refusal(StatusCode::INTERNAL_SERVER_ERROR, "failed");
/// `with_fleet` gave no answer. It has written that into the log already.
const FAULT: Refusal = Refusal(StatusCode::INTERNAL_SERVER_ERROR, "fault");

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

impl From<Refused> for Refusal {
    fn from(refused: Refused) -> Self {
        match refused {
            Refused::OtherMachine => OTHER_MACHINE,
            Refused::OtherAccount => OTHER_ACCOUNT,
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
    pub line: Arc<Line>,
}

impl Caller {
    /// Whether this is the token that the hub made at its start, from the computer of the hub.
    fn is_own(&self, token: &str) -> bool {
        self.peer.ip() == self.local.ip() && self.hub.own.get() == Some(&hash(token))
    }
}

pub fn routes(caller: Caller) -> Router {
    let for_viewers = Router::new()
        .route("/v1/devices", get(devices))
        .route("/v1/devices/{id}", get(device))
        .route("/v1/history", get(history))
        .route("/v1/stream", get(stream))
        .route("/v1/usage/days", get(usage_days))
        .route("/v1/pair/viewer", post(pair_browser));
    let html = async |headers: HeaderMap| HTML.answer(&headers);
    let script = async |headers: HeaderMap| SCRIPT.answer(&headers);
    let style = async |headers: HeaderMap| STYLE.answer(&headers);
    // gzip would make this one larger.
    let scheme = async || file(SCRIPT.kind, include_str!("scheme.js"));
    let icon = async || file("image/png", include_bytes!("icon.png"));
    Router::new()
        .route("/", get(html))
        .route("/page.js", get(script))
        .route("/page.css", get(style))
        .route("/scheme.js", get(scheme))
        .route("/icon.png", get(icon))
        .route("/v1/pair", post(pair_machine))
        .route("/v1/ingest", post(ingest))
        .route("/v1/ingest/usage", post(ingest_usage))
        .merge(for_viewers.clone())
        .nest("/t3th3r", for_viewers)
        .fallback(async || NOT_FOUND)
        .method_not_allowed_fallback(async || WRONG_METHOD)
        .layer(from_fn_with_state(caller.clone(), check))
        .with_state(caller)
}

/// Comes before every route.
async fn check(State(caller): State<Caller>, request: Request, next: Next) -> Response {
    let mut answer = match check_caller(&request, caller.local) {
        Ok(()) => timeout(TIME, next.run(request))
            .await
            .unwrap_or_else(|_| TOO_SLOW.into_response()),
        Err(refusal) => refusal.into_response(),
    };
    match answer.extensions().get() {
        Some(&FAILED) => caller.hub.log_failure(),
        Some(&FAULT) | None => {}
        Some(Refusal(_, reason)) => caller.hub.log_refusal(reason),
    }
    let headers = answer.headers_mut();
    // Every answer is new.
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    // No page of another program can load it, not even as a script or a picture, or show it in a frame.
    let policy = HeaderValue::from_static("same-origin");
    headers.insert("cross-origin-resource-policy", policy);
    let policy = HeaderValue::from_static("frame-ancestors 'none'");
    headers.entry(CONTENT_SECURITY_POLICY).or_insert(policy);
    answer
}

fn check_caller(request: &Request, local: SocketAddr) -> Result<(), Refusal> {
    check_host(request.headers(), local)?;
    // Anybody can follow a link to the page, for example from a chat.
    if request.uri().path() == "/" {
        return Ok(());
    }
    check_site(request.headers())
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

/// The page of another program on this computer has the same site as the hub, so the browser adds the
/// cookie to its requests. Browsers say here where a request comes from. They leave it out on the
/// address of Tailscale, because that has no HTTPS.
fn check_site(headers: &HeaderMap) -> Result<(), Refusal> {
    let mut sites = headers.get_all("sec-fetch-site").iter();
    if sites.all(|site| site == "same-origin" || site == "none") {
        Ok(())
    } else {
        Err(WRONG_ORIGIN)
    }
}

// The folder web has the sources of these three, and of scheme.js.
static HTML: Text = Text::new("text/html; charset=utf-8", include_str!("page.html"));
static SCRIPT: Text = Text::new("text/javascript; charset=utf-8", include_str!("page.js"));
static STYLE: Text = Text::new("text/css; charset=utf-8", include_str!("page.css"));

/// A file of the page that gzip makes smaller.
struct Text {
    kind: &'static str,
    text: &'static str,
    /// Made once, for the first caller that takes it.
    gzip: OnceLock<Bytes>,
}

impl Text {
    const fn new(kind: &'static str, text: &'static str) -> Self {
        let gzip = OnceLock::new();
        Self { kind, text, gzip }
    }

    fn answer(&self, headers: &HeaderMap) -> Response {
        if gzip::is_wanted(headers) {
            let gzip = self.gzip.get_or_init(|| gzip::whole(self.text));
            (gzip::HEADER, file(self.kind, gzip.clone())).into_response()
        } else {
            file(self.kind, self.text).into_response()
        }
    }
}

/// The page or a part of it.
fn file(kind: &'static str, content: impl IntoResponse) -> impl IntoResponse {
    let headers = [
        (CONTENT_TYPE, kind),
        (CONTENT_SECURITY_POLICY, PAGE_POLICY),
        (REFERRER_POLICY, "no-referrer"),
    ];
    (headers, content)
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
    let paired = use_code(&hub, move |db| {
        let result = pair(db, &request, peer.ip(), unix_ms())?;
        if let Pairing::Done(Paired { name, .. }) = &result {
            own.look_in(db);
            own.with_fleet(|fleet| fleet.paired(name, own.now()));
        }
        Ok(result)
    });
    let paired = paired.await?;
    hub.log.write("paired");
    Ok(json(StatusCode::OK, &paired))
}

/// What the page sends.
#[derive(Deserialize)]
struct Code {
    code: String,
}

async fn pair_browser(State(caller): State<Caller>, request: Request) -> Result<Response, Refusal> {
    // A browser always names the page that wants to pair, and `check` has looked at it.
    if !request.headers().contains_key(ORIGIN) {
        return Err(WRONG_ORIGIN);
    }
    check_type(request.headers())?;
    let old = cookies(request.headers());
    let body = read(request.into_body(), MAX_PAIR).await?;
    let Code { code } = serde_json::from_slice(&body).map_err(|_| BAD_REQUEST)?;
    let Caller { hub, peer, .. } = caller;
    let paired = use_code(&hub, move |db| {
        pair_viewer(db, &code, &old, peer.ip(), unix_ms())
    });
    let Paired { token, name } = paired.await?;
    hub.log.write("viewer_paired");
    let mut answer = json(StatusCode::OK, &serde_json::json!({ "name": name }));
    set_cookie(&mut answer, &token);
    Ok(answer)
}

fn set_cookie(answer: &mut Response, token: &str) {
    let cookie = format!("t3th3r={token}; {COOKIE_RULES}");
    let cookie = cookie.parse().expect("a token has only plain letters");
    answer.headers_mut().insert(SET_COOKIE, cookie);
}

async fn use_code(
    hub: &Hub,
    pair: impl FnOnce(&mut Connection) -> rusqlite::Result<Pairing> + Send + 'static,
) -> Result<Paired, Refusal> {
    match hub.with_db(pair).await? {
        Pairing::Done(paired) => Ok(paired),
        Pairing::WrongCode { cancelled } => {
            if cancelled > 0 {
                hub.log.write("codes_cancelled");
            }
            Err(WRONG_CODE)
        }
    }
}

/// All machines with their newest readings
#[cfg_attr(test, utoipa::path(
    get,
    path = "/v1/devices",
    responses(
        (status = 200, description = "All paired machines", body = Devices),
        (status = 401, description = "No token, or it is not valid", body = Problem),
    ),
))]
async fn devices(State(caller): State<Caller>, headers: HeaderMap) -> Result<Response, Refusal> {
    let devices = newest(&caller, &headers).await?;
    Ok(json(StatusCode::OK, &devices))
}

/// One machine with its newest readings
#[cfg_attr(test, utoipa::path(
    get,
    path = "/v1/devices/{id}",
    params(("id" = String, Path, description = "The `id` of the machine")),
    responses(
        (status = 200, description = "The machine", body = OneDevice),
        (status = 401, description = "No token, or it is not valid", body = Problem),
        (status = 404, description = "No paired machine has this ID", body = Problem),
    ),
))]
async fn device(
    State(caller): State<Caller>,
    id: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
) -> Result<Response, Refusal> {
    let Devices {
        now_ms, devices, ..
    } = newest(&caller, &headers).await?;
    let Path(id) = id.map_err(|_| NOT_FOUND)?;
    let device = devices.into_iter().find(|device| device.id == id);
    let device = device.ok_or(NOT_FOUND)?;
    Ok(json(StatusCode::OK, &OneDevice { now_ms, device }))
}

/// The past of one machine
///
/// The lines of a chart, with a hole wherever nobody measured. For the last days they come from sums of
/// 10 seconds or 5 minutes, and for 5 minutes or less from single samples in the memory of the hub.
///
/// - **`power` is what the machine draws,** like `power` in `/v1/devices`. It has one `scope` for the whole
///   answer, and only times in which every part of it has a value. If one GPU goes and another one comes
///   with another key, no time has both, so there is no `power` while the range contains the first one.
/// - **The newest stored values are up to 20 seconds old.** So a line of more than 5 minutes ends that much
///   before `to_ms`, and `breaks` says nothing about it.
/// - **After a time without the hub or the network** the agent sends what the hub missed. Ask again to
///   see it.
/// - **The requests of one browser wait for each other.** Ask for the metrics of a machine in one request
///   instead of many.
#[cfg_attr(test, utoipa::path(
    get,
    path = "/v1/history",
    params(
        ("device" = String, Query, description = "The `id` of the machine",
            example = "00000000000000000000000000000001"),
        ("metric" = Vec<String>, Query, min_items = 1, max_items = 8, example = json!(["cpu_usage"]),
            description = "`power`, or a name from snapshot format 2 that changes with time, but not \
                `uptime`. For a metric of the GPUs the answer has all GPUs. Use the parameter again for \
                each metric, each one once. All of them together can have 32 series, and `power` counts \
                as all the series of watts that it can come from"),
        ("range" = String, Query, pattern = "^[0-9]{1,5}[mhd]$", example = "5m",
            description = "How far back: a whole number with `m`, `h` or `d`, from `1m` to `7d`"),
    ),
    responses(
        (status = 200, description = "What is known about this time", body = History),
        (status = 400, description = "A parameter is wrong, unknown or missing, or comes twice, or the \
            answer has too many series", body = Problem),
        (status = 401, description = "No token, or it is not valid", body = Problem),
        (status = 404, description = "No paired machine has this ID", body = Problem),
    ),
))]
async fn history(
    State(caller): State<Caller>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Result<Response, Refusal> {
    let token = viewer_token(&caller, &headers).await?;
    let is_own = caller.is_own(&token);
    let question = Question::read(&query.unwrap_or_default()).ok_or(BAD_REQUEST)?;
    let Caller { hub, peer, .. } = caller;
    let (own, queue) = (hub.clone(), hash(&token));
    let read = move |db: &mut Connection| {
        // It can have waited, so the token can be gone by now, and the time begins only here.
        if !is_own {
            viewer(db, vec![token], peer.ip())?.ok_or(UNAUTHORIZED)?;
        }
        let latest = own.with_fleet(|fleet| {
            let now = own.now();
            fleet.latest(now, &question).map(|latest| (now, latest))
        });
        let (now, latest) = latest.ok_or(FAULT)?.ok_or(NOT_FOUND)?;
        let history: History = history::read(db, now, &question, latest)?.ok_or(BAD_REQUEST)?;
        // A long answer takes some time, and the network must not wait for it.
        Ok(json(StatusCode::OK, &history))
    };
    hub.with_history(queue, read).await
}

/// The tokens of each day in the last 53 weeks
///
/// For a picture with one square for each day, and one column for each week from Sunday to Saturday. The last column
/// ends today, so it can be shorter. It has all sources together, and each of them alone.
///
/// - **A day without a number is not a 0.** It is not in `days`, or the source is not in its day.
/// - **A number is exact only if nobody is `missing`.** Otherwise it is at least that much. This goes also for the
///   days before somebody has switched a source on: Codex can have a year at once, Claude Code only its last weeks.
/// - **Days change only once a day,** so nobody has to ask more often than every few minutes.
/// - With `Accept-Encoding: gzip` the answer is compressed. A full year then has about 20 KB instead of 80.
#[cfg_attr(test, utoipa::path(
    get,
    path = "/v1/usage/days",
    responses(
        (status = 200, description = "What is known about this time", body = Usage),
        (status = 401, description = "No token, or it is not valid", body = Problem),
    ),
))]
async fn usage_days(State(caller): State<Caller>, headers: HeaderMap) -> Result<Response, Refusal> {
    let token = viewer_token(&caller, &headers).await?;
    let is_own = caller.is_own(&token);
    let is_gzip = gzip::is_wanted(&headers);
    let Caller { hub, peer, .. } = caller;
    let queue = hash(&token);
    let read = move |db: &mut Connection| {
        // It can have waited, so the token can be gone by now.
        if !is_own {
            viewer(db, vec![token], peer.ip())?.ok_or(UNAUTHORIZED)?;
        }
        let year: Usage = usage::year(db, unix_ms())?;
        let text = serde_json::to_string(&year).expect("the answers are plain JSON");
        let kind = [(CONTENT_TYPE, JSON)];
        Ok(if is_gzip {
            (gzip::HEADER, kind, gzip::whole(&text)).into_response()
        } else {
            (kind, text).into_response()
        })
    };
    hub.with_history(queue, read).await
}

/// All machines with their newest readings, again each second
///
/// Server-sent events, as the HTML standard describes them. A browser reads them with `EventSource`.
/// The answer begins with `retry: 1000` and the first event, and then one comes each second:
///
/// ```text
/// data: {"now_ms":1800000000000,"hub_version":"0.1.0", and so on}
/// ```
///
/// - `data` is the whole answer of `/v1/devices` on one line, a `Devices`. The event has no name and no
///   ID, because nobody has to know the ones before.
/// - **An event can wait in the network, and then its readings are older than they say.** A reader that
///   is too slow falls behind more and more. For each event take your own clock at its arrival minus
///   `now_ms`, and keep the lowest of these numbers since the connection began. What an event has more
///   than the lowest is the time that it waited. Add that to every age, and also the time since the
///   event arrived. The two clocks do not have to agree.
/// - **On a very slow connection these ages are still too low,** because the event with the lowest number
///   needed some time itself. That was at most the time from your request to the first event. If it was
///   more than a few seconds, add it to every age too.
/// - **If an event has waited more than 10 seconds, end this stream and open a new one.** Nothing waits
///   in a new one. This also helps after somebody has set one of the two clocks.
/// - **With `Accept-Encoding: gzip` the answer is compressed,** and each event still comes at once. But the
///   network holds many more of these small events for a reader that stops for a while. On a Mac these
///   were 23 minutes of three machines instead of 48 seconds. When it reads again it gets all of them, so
///   it needs the rule before this one.
/// - **One browser can have 4 open streams, and one address 8.** One more ends the oldest one. That one
///   gets a last event with the name `closed` and a `Problem`, unless its reader is too slow. If more
///   than two streams of one address have to end within a second, only the last two are sure to get it.
///   Do not connect again by yourself after `closed`, because that would end another stream. An
///   `EventSource` connects again until you call `close()`.
///
///   ```text
///   event: closed
///   data: {"error":"too_many_streams"}
///   ```
/// - **A stream that ends without `closed`** has lost the hub, was revoked, had a reader that was too
///   slow, or was one of more than two that had to end within a second. The hub ends every connection
///   on which its system takes no more data for 30 seconds. On a Mac that also happened to a reader that
///   took about 270 KB in 30 seconds. Connect again after a second. An `EventSource` does that by
///   itself, and it gives up after an answer like 401. It does not say why, so ask `/v1/devices` then.
#[cfg_attr(test, utoipa::path(
    get,
    path = "/v1/stream",
    responses(
        (status = 200, description = "Server-sent events. The first one comes at once",
            body = String, content_type = "text/event-stream"),
        (status = 401, description = "No token, or it is not valid", body = Problem),
    ),
))]
async fn stream(State(caller): State<Caller>, headers: HeaderMap) -> Result<Response, Refusal> {
    // Not the token of the hub, because `Streams::keep` ends every stream that is not of a browser.
    let token = browser_token(&caller, &headers).await?;
    let Caller {
        hub, peer, line, ..
    } = caller;
    let is_gzip = gzip::is_wanted(&headers);
    let gzip = is_gzip.then(Gzip::new);
    let events = Events::new(hub, hash(&token), peer.ip(), line, gzip);
    // The connection ends with the stream, so that its place is free at once.
    let kind = [(CONTENT_TYPE, "text/event-stream"), (CONNECTION, "close")];
    let coding = is_gzip.then_some(gzip::HEADER);
    let mut answer = (kind, coding, Body::new(events)).into_response();
    // A browser that comes back within 400 days never has to pair again.
    if !headers.contains_key(AUTHORIZATION) {
        set_cookie(&mut answer, &token);
    }
    Ok(answer)
}

/// What the hub knows now, if the caller may read it.
async fn newest(caller: &Caller, headers: &HeaderMap) -> Result<Devices, Refusal> {
    viewer_token(caller, headers).await?;
    let Caller { hub, .. } = caller;
    hub.devices().ok_or(FAULT)
}

/// The token with which the caller may read. That of the hub needs no database, so its owner gets an answer
/// also while something holds that up.
async fn viewer_token(caller: &Caller, headers: &HeaderMap) -> Result<String, Refusal> {
    match token(headers).filter(|token| caller.is_own(token)) {
        Some(token) => Ok(token),
        None => browser_token(caller, headers).await,
    }
}

/// The same for the token of a browser.
async fn browser_token(caller: &Caller, headers: &HeaderMap) -> Result<String, Refusal> {
    // The header wins over the cookie.
    let tokens = match headers.contains_key(AUTHORIZATION) {
        true => token(headers).into_iter().collect(),
        false => cookies(headers),
    };
    let address = caller.peer.ip();
    let find = move |db: &mut _| viewer(db, tokens, address);
    caller.hub.with_db(find).await?.ok_or(UNAUTHORIZED)
}

/// The token of the machine that sends this request, its row and the body.
async fn from_machine(
    caller: &Caller,
    request: Request,
) -> Result<(String, i64, Vec<u8>), Refusal> {
    check_type(request.headers())?;
    let token = token(request.headers()).ok_or(UNAUTHORIZED)?;
    // Without a good token the hub does not take the body.
    let (early, address) = (token.clone(), caller.peer.ip());
    let find = move |db: &mut Connection| node(db, &early, address);
    let node = caller.hub.with_db(find).await?.ok_or(UNAUTHORIZED)?;
    let body = read(request.into_body(), MAX_INGEST).await?;
    Ok((token, node, body))
}

async fn ingest(State(caller): State<Caller>, request: Request) -> Result<Response, Refusal> {
    // The header has just arrived. The body can take longer.
    let arrived = caller.hub.now();
    let (token, node, body) = from_machine(&caller, request).await?;
    let Caller { hub, peer, .. } = caller;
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
        let node = pairing::node(db, &token, peer.ip())?.ok_or(UNAUTHORIZED)?;
        let stored = store(db, node, arrived.unix_ms, &ingest);
        // Also after an error, so that a full disk does not make a machine look offline.
        let facts = own.with_fleet(|fleet| {
            fleet.take(node, arrived, &ingest);
            if stored.is_err() {
                // The agent begins to wait only after the answer.
                fleet.not_stored(node, own.now());
            }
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

/// The tokens of whole days.
async fn ingest_usage(State(caller): State<Caller>, request: Request) -> Result<Response, Refusal> {
    let (token, _, body) = from_machine(&caller, request).await?;
    let Caller { hub, peer, .. } = caller;
    let read_and_store = move |db: &mut _| -> Result<_, Refusal> {
        let report = UsageReport::read(&body)?;
        // The token can be gone by now.
        let node = pairing::node(db, &token, peer.ip())?.ok_or(UNAUTHORIZED)?;
        Ok(usage::store(db, node, unix_ms(), &report)??)
    };
    let stored = hub.with_db(read_and_store).await?;
    hub.log
        .count("rejected usage_days={}", stored.rejected, Instant::now());
    Ok(json(StatusCode::OK, &stored))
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

/// All that can be the token of a browser. Other programs on this computer can have cookies too, with
/// any bytes and also with this name. A browser sends one for each path that fits, the longest path
/// first, and Chromium can send two. That makes 16 with the paths of today and 4 more for each level.
/// Without a limit they could keep the database busy.
fn cookies(headers: &HeaderMap) -> Vec<String> {
    let all = headers.get_all(COOKIE).iter();
    let pairs = all.flat_map(|cookies| cookies.as_bytes().split(|byte| *byte == b';'));
    let values = pairs.filter_map(|pair| pair.trim_ascii().strip_prefix(b"t3th3r="));
    let texts = values.filter_map(|value| str::from_utf8(value).ok());
    let is_digit = |byte: u8| byte.is_ascii_hexdigit();
    let tokens = texts.filter(|text| text.len() == 64 && text.bytes().all(is_digit));
    tokens.take(32).map(Into::into).collect()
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
    use crate::fleet::known;
    use crate::pairing::{new_code, new_viewer_code, revoke};
    use axum::http::header::ACCEPT_ENCODING;
    use hyper::body::Frame;
    use hyper::service::Service;
    use hyper_util::service::TowerToHyperService;
    use serde_json::{Value, json};
    use std::convert::Infallible;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Mutex, Weak};
    use std::task::{Context, Poll};
    use t3th3r_proto::api::Device;

    /// Six buckets of one run.
    const EXAMPLE: &str = include_str!("../../../proto/tests/fixtures/ingest-v2.json");
    const PC: &str = include_str!("../../../proto/tests/fixtures/snapshot-v2-windows.json");

    /// With this time the clock of the hub does not work.
    const BROKEN: u64 = u64::MAX;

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
            let mut runtime = tokio::runtime::Builder::new_current_thread();
            let runtime = runtime.enable_time().build();
            let lines = Arc::new(Mutex::new(Vec::new()));
            let log = lines.clone();
            let log = move |line: &str| log.lock().unwrap().push(line.to_string());
            let clock = Arc::new(AtomicU64::new(1_000_000));
            let of_hub = clock.clone();
            let boot_ms = move || {
                let ms = of_hub.load(Ordering::Relaxed);
                assert!(ms != BROKEN, "a fault");
                ms
            };
            let mut test = Self {
                runtime: runtime.unwrap(),
                clock,
                hub: Arc::new(Hub::new(in_memory(), in_memory(), boot_ms, log)),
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
                line: Arc::default(),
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
            self.pair_as(machine, name, false)
        }

        fn pair_as(&self, machine: u32, name: &str, may_sleep: bool) -> String {
            let code = self.db(move |db| new_code(db, may_sleep, unix_ms()));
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
            self.hub.devices().unwrap().devices
        }

        /// The hub is awake for so long. Its only machine has this state in each second, and no alert.
        fn wait(&self, seconds: u64, state: &str) {
            for _ in 0..seconds {
                self.clock.fetch_add(1_000, Ordering::Relaxed);
                self.runtime.block_on(self.hub.beat());
                let answer = self.hub.devices().unwrap();
                assert_eq!((&*answer.devices[0].state, answer.alerts), (state, vec![]));
            }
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
        test.wait(58, "stale");
        test.db(|db| {
            let fail = "CREATE TRIGGER fail BEFORE INSERT ON p300
                        BEGIN SELECT RAISE(ABORT, 'full'); END";
            db.execute_batch(fail)
        });
        assert_eq!(test.ingest(pc()), Err("failed"));
        test.runtime.block_on(test.hub.beat());
        assert_eq!(test.count("SELECT count(*) FROM buckets"), 0);
        let [pc] = &test.devices()[..] else {
            panic!("there is one machine");
        };
        assert_eq!(pc.state, "online");
        assert!(pc.power.is_some());
        // It counts from the header of the request and not from the end of its body.
        assert_eq!(pc.metrics["memory_used"].age_ms, Some(2_000));
        // Now the agent waits before it tries again. That is no silence, and its minute begins with the
        // answer.
        test.wait(2, "online");
        test.wait(57, "stale");
    }

    /// Without them the hub refuses every sample, so it is no fault of a machine that none comes.
    #[test]
    fn a_hub_that_cannot_read_the_tokens_makes_no_alert() {
        let test = Test::new();
        test.wait(59, "stale");
        test.ingest(pc()).unwrap();
        test.runtime.block_on(test.hub.beat());
        test.db(|db| db.execute_batch("ALTER TABLE credentials RENAME TO away"));
        assert_eq!(test.ingest(pc()), Err("failed"));
        test.wait(2, "online");
        test.wait(70, "stale");
        test.db(|db| db.execute_batch("ALTER TABLE away RENAME TO credentials"));
        test.wait(60, "stale");
        // Now it could have sent for a minute.
        test.clock.fetch_add(1_000, Ordering::Relaxed);
        test.runtime.block_on(test.hub.beat());
        let answer = test.hub.devices().unwrap();
        let kinds: Vec<_> = answer.alerts.iter().map(|one| &*one.kind).collect();
        assert_eq!(kinds, ["offline"]);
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
    fn a_fault_in_the_newest_readings_is_no_empty_answer() {
        let test = Test::new();
        let code = test.db(|db| new_viewer_code(db, "Browser", unix_ms()));
        let local = SocketAddr::from(([127, 0, 0, 1], 1));
        let viewer = test.db(move |db| pair_viewer(db, &code, &[], local.ip(), unix_ms()));
        let Pairing::Done(Paired { token, .. }) = viewer else {
            panic!("the code is good");
        };
        let (State(caller), _) = test.request("/", &json!({}));
        let app = TowerToHyperService::new(routes(caller));
        let read = || {
            let request = Request::get("/t3th3r/v1/devices")
                .header(HOST, "127.0.0.1:1")
                .header(COOKIE, format!("t3th3r={token}"))
                .body(Body::empty());
            test.runtime.block_on(async {
                let answer = app.call(request.unwrap()).await.unwrap();
                let status = answer.status().as_u16();
                (status, read(answer.into_body(), MAX_INGEST).await.ok())
            })
        };
        assert_eq!(read().0, 200);
        test.clock.store(BROKEN, Ordering::Relaxed);
        assert_eq!(read(), (500, Some(br#"{"error":"fault"}"#.into())));
        test.clock.store(2_000_000, Ordering::Relaxed);
        assert_eq!(read().0, 200);
        // The log has one line about it, and that does not blame the database.
        let line = "error Could not keep the newest readings.";
        assert_eq!(*test.lines.lock().unwrap(), ["paired", line]);
    }

    #[test]
    fn the_token_of_a_browser_belongs_to_the_address_of_the_browser() {
        let test = Test::new();
        let code = test.db(|db| new_viewer_code(db, "Browser", unix_ms()));
        // The hub has the first address of the network, and the browser another one.
        let ask = |last: u8, request: axum::http::request::Builder, body: String| {
            let request = request
                .header(HOST, "100.64.0.1:7433")
                .body(Body::from(body));
            let app = TowerToHyperService::new(routes(Caller {
                hub: test.hub.clone(),
                local: ([100, 64, 0, 1], 7433).into(),
                peer: ([100, 64, 0, last], 50_000).into(),
                line: Arc::default(),
            }));
            test.runtime.block_on(app.call(request.unwrap())).unwrap()
        };
        let request = Request::post("/t3th3r/v1/pair/viewer")
            .header(ORIGIN, "http://100.64.0.1:7433")
            .header(CONTENT_TYPE, JSON);
        let answer = ask(2, request, json!({ "code": code }).to_string());
        assert_eq!(answer.status(), 200);
        let cookie = answer.headers()[SET_COOKIE].to_str().unwrap();
        let token = cookie.split(';').next().unwrap();
        let read = |last| {
            let request = Request::get("/t3th3r/v1/devices").header(COOKIE, token);
            ask(last, request, String::new()).status().as_u16()
        };
        assert_eq!([2, 3, 1].map(read), [200, 401, 401]);
    }

    #[test]
    fn the_token_of_the_hub_works_only_on_its_computer_and_waits_for_nothing() {
        let test = Test::new();
        let token = "a".repeat(64);
        let _ = test.hub.own.set(hash(&token));
        let past = "/v1/history?device=00000000000000000000000000000001&metric=cpu_usage&range=5m";
        let ask = |local: [u8; 4], peer: [u8; 4]| {
            ["/v1/devices", past].map(|path| {
                let (local, peer) = ((local, 7433).into(), (peer, 50_000).into());
                let request = Request::get(path)
                    .header(HOST, SocketAddr::to_string(&local))
                    .header(AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty());
                let app = TowerToHyperService::new(routes(Caller {
                    hub: test.hub.clone(),
                    local,
                    peer,
                    line: Arc::default(),
                }));
                let answer = test.runtime.block_on(app.call(request.unwrap()));
                answer.unwrap().status().as_u16()
            })
        };
        // All of them have the same number in both places, but the last one is another computer.
        let (local, own, other) = ([127, 0, 0, 1], [100, 64, 0, 1], [100, 64, 0, 2]);
        assert_eq!(ask(local, other), [401, 401]);
        assert_eq!(ask(own, other), [401, 401]);
        // Something holds up the database. A browser would get its answer only after that.
        let _held = test.runtime.block_on(test.hub.db.clone().lock_owned());
        assert_eq!(ask(local, local), [200, 200]);
        assert_eq!(ask(own, own), [200, 200]);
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

    /// The history belongs to the machine, and the last code says whether it may sleep.
    #[test]
    fn another_pairing_decides_anew_whether_a_machine_may_sleep() {
        let mut test = Test::new();
        test.ingest(pc()).unwrap();
        test.pair(2, "Example Mac");
        for (may_sleep, name) in [
            (true, "Sleeper"),
            (false, "Example PC"),
            (true, "Example PC"),
        ] {
            let new = test.pair_as(1, name, may_sleep);
            assert_eq!(test.ingest(pc()), Err("unauthorized"));
            test.token = new;
            assert_eq!(test.ingest(pc()), Ok(()));
            assert_eq!(test.count("SELECT count(*) FROM buckets"), 6);
            let known = test.db(|db| known(db));
            let known: Vec<_> = known
                .iter()
                .map(|one| (one.node, &*one.name, one.may_sleep))
                .collect();
            assert_eq!(known, [(1, name, may_sleep), (2, "Example Mac", false)]);
        }
        // A code is only for one machine, so this stays with the first one.
        assert_eq!(test.count("SELECT count(*) FROM pair_codes"), 0);
    }

    /// Nobody could hear it between the two, also if the hub did not look meanwhile.
    #[test]
    fn a_machine_that_is_paired_again_is_not_silent() {
        for has_looked in [true, false] {
            let mut test = Test::new();
            test.wait(59, "stale");
            test.ingest(pc()).unwrap();
            test.runtime.block_on(test.hub.beat());
            assert_eq!(test.devices()[0].state, "online");
            assert!(test.db(|db| revoke(db, "Example PC")).is_some());
            if has_looked {
                test.runtime.block_on(test.hub.look());
                assert_eq!(test.devices(), []);
            }
            test.clock.fetch_add(2_000, Ordering::Relaxed);
            test.runtime.block_on(test.hub.beat());
            // The body needs two more seconds.
            test.token = test.pair(1, "Example PC");
            test.wait(55, "stale");
        }
    }

    /// The first question after a sleep of the hub computer comes before any of its regular work.
    #[test]
    fn no_machine_is_offline_because_the_hub_slept() {
        let test = Test::new();
        test.ingest(pc()).unwrap();
        assert_eq!(test.devices()[0].state, "online");
        test.clock.fetch_add(8 * 3_600_000, Ordering::Relaxed);
        let answer = test.hub.devices().unwrap();
        assert_eq!(
            (&*answer.devices[0].state, answer.machines.stale),
            ("stale", 1)
        );
        assert_eq!(answer.alerts, []);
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

    #[test]
    fn gzip_works_on_a_file_only_once() {
        let runtime = tokio::runtime::Builder::new_current_thread().build();
        let runtime = runtime.unwrap();
        let headers = HeaderMap::from_iter([(ACCEPT_ENCODING, HeaderValue::from_static("gzip"))]);
        let [first, second] = [(); 2].map(|()| {
            let mut body = SCRIPT.answer(&headers).into_body();
            let frame = poll_fn(|context| Pin::new(&mut body).poll_frame(context));
            let frame = runtime.block_on(frame).unwrap().unwrap();
            frame.into_data().unwrap()
        });
        // Not only the same bytes, but in the same place.
        assert_eq!(first.as_ptr(), second.as_ptr());
        assert!(first.len() < include_str!("page.js").len());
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

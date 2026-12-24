//! The hub on the network: its addresses, its connections and its regular work.

mod connection;
mod log;
#[cfg(test)]
mod openapi;
mod routes;
mod stream;

use crate::database::{delete_old, reader, set_port, shorten_log};
use crate::fleet::{Fleet, Now, known};
use crate::pairing::{Hash, viewers};
use connection::Line;
use hyper::server::conn::http1;
use hyper_util::rt::TokioTimer;
use hyper_util::service::TowerToHyperService;
use log::Log;
use rusqlite::Connection;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::convert::Infallible;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddrV4};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};
use stream::Streams;
use t3th3r_proto::v2::unix_ms;
use tokio::net::TcpListener;
use tokio::task::{AbortHandle, spawn_blocking};
use tokio::time::sleep;

/// Where the hub listens.
pub enum Listen {
    /// On 127.0.0.1 and on the addresses that the function gives, with one port. The hub asks it
    /// every 5 seconds, because Tailscale comes and goes. The function must not wait.
    Standard {
        port: u16,
        tailscale: Box<dyn Fn() -> Vec<Ipv4Addr> + Send>,
    },
    /// On exactly these, at least one.
    Only(Vec<SocketAddrV4>),
}

#[derive(Debug)]
pub enum StartError {
    /// The hub cannot listen on this address. Another program can have the port.
    Listen(SocketAddrV4, io::Error),
    Database(rusqlite::Error),
    /// The system gives no way to wait for the network.
    Network(io::Error),
}

/// Runs the hub until the process ends. The caller holds the lock of the hub. `boot_ms` is the time
/// since the computer started, with sleep, and `log` gets every line without its time.
pub fn run(
    db: Connection,
    listen: Listen,
    boot_ms: impl Fn() -> u64 + Send + Sync + 'static,
    log: impl Fn(&str) + Send + Sync + 'static,
) -> Result<Infallible, StartError> {
    // One thread for the network. The calls to the database block, so they get their own.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(StartError::Network)?;
    runtime.block_on(serve(db, listen, boot_ms, log))
}

/// The same for a caller with its own runtime.
pub async fn serve(
    db: Connection,
    listen: Listen,
    boot_ms: impl Fn() -> u64 + Send + Sync + 'static,
    log: impl Fn(&str) + Send + Sync + 'static,
) -> Result<Infallible, StartError> {
    let history = reader(&db).map_err(StartError::Database)?;
    let hub = Arc::new(Hub::new(db, history, boot_ms, log));
    let (fixed, tailscale) = match listen {
        Listen::Standard { port, tailscale } => {
            let local = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
            (vec![local], Some(tailscale))
        }
        Listen::Only(addresses) => (addresses, None),
    };
    let mut open = Vec::new();
    for address in fixed {
        let failed = |error| StartError::Listen(address, error);
        let listener = TcpListener::bind(address).await.map_err(failed)?;
        // With port 0 the system has chosen one.
        let port = listener.local_addr().map_err(failed)?.port();
        open.push((SocketAddrV4::new(*address.ip(), port), listener));
    }
    let port = open.first().map_or(0, |(address, _)| address.port());
    hub.with_db(move |db| set_port(db, port))
        .await
        .map_err(StartError::Database)?;
    // Before the first connection, so that no sample comes too early.
    hub.look().await;

    let (version, pid) = (env!("CARGO_PKG_VERSION"), std::process::id());
    hub.log
        .write(&format!("started version={version} pid={pid}"));
    for (address, listener) in open {
        if tailscale.is_none() {
            hub.log_address(address.port(), is_tailscale((*address.ip()).into()));
        }
        tokio::spawn(accept(listener, hub.clone()));
    }
    tokio::spawn(delete_every_hour(hub.clone()));
    tokio::spawn(keep_the_log_short(hub.clone()));
    let mut following = Following {
        port,
        open: HashMap::new(),
    };
    if let Some(tailscale) = &tailscale {
        following.look(&hub, &tailscale()).await;
        hub.log_address(port, !following.open.is_empty());
    }
    loop {
        sleep(Duration::from_secs(5)).await;
        hub.log.write_counts(Instant::now());
        if let Some(tailscale) = &tailscale
            && following.look(&hub, &tailscale()).await
        {
            hub.log_address(port, !following.open.is_empty());
        }
        hub.look().await;
    }
}

struct Hub {
    /// One connection for everything else than the history, so there is one call at a time.
    db: Arc<tokio::sync::Mutex<Connection>>,
    /// Only for `with_history`. A long answer must not hold up the agents and the logins.
    history: Arc<tokio::sync::Mutex<Connection>>,
    /// The browsers that wait for the history or read it now. The requests of one wait here for each
    /// other.
    queues: Mutex<HashMap<Hash, Weak<tokio::sync::Mutex<()>>>>,
    /// Only for `with_fleet`.
    fleet: Mutex<Fleet>,
    streams: Streams,
    /// A caller that takes nothing of its answer for so long loses its connection.
    patience: Duration,
    /// The time between two events of a stream.
    step: Duration,
    boot_ms: Box<dyn Fn() -> u64 + Send + Sync>,
    log: Log,
}

impl Hub {
    fn new(
        db: Connection,
        history: Connection,
        boot_ms: impl Fn() -> u64 + Send + Sync + 'static,
        log: impl Fn(&str) + Send + Sync + 'static,
    ) -> Self {
        let now = Now {
            unix_ms: unix_ms(),
            boot_ms: boot_ms(),
        };
        Self {
            db: Arc::new(tokio::sync::Mutex::new(db)),
            history: Arc::new(tokio::sync::Mutex::new(history)),
            queues: Mutex::default(),
            fleet: Mutex::new(Fleet::new(now)),
            streams: Streams::default(),
            patience: Duration::from_secs(30),
            step: Duration::from_secs(1),
            boot_ms: Box::new(boot_ms),
            log: Log::new(log),
        }
    }

    fn now(&self) -> Now {
        Now {
            unix_ms: unix_ms(),
            boot_ms: (self.boot_ms)(),
        }
    }

    /// A fault in there ends here, because it must not stop the storing. Then there is no answer.
    fn with_fleet<T>(&self, work: impl FnOnce(&mut Fleet) -> T) -> Option<T> {
        let mut fleet = self.fleet.lock().unwrap_or_else(PoisonError::into_inner);
        let done = catch_unwind(AssertUnwindSafe(|| work(&mut fleet)));
        if done.is_err() {
            let line = "error Could not keep the newest readings.";
            self.log.count(line, 1, Instant::now());
        }
        done.ok()
    }

    /// Looks which machines and browsers are paired.
    async fn look(self: &Arc<Self>) {
        let hub = self.clone();
        self.with_db(move |db| hub.look_in(db)).await;
    }

    fn look_in(&self, db: &Connection) {
        match known(db) {
            Ok(known) => {
                self.with_fleet(|fleet| fleet.look(self.now(), known));
            }
            Err(_) => self.log_failure(),
        }
        match viewers(db) {
            Ok(viewers) => self.streams.keep(&viewers),
            Err(_) => self.log_failure(),
        }
    }

    /// A call that has begun always finishes, also if nobody waits for it any more.
    async fn with_db<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> T + Send + 'static,
    ) -> T {
        let mut db = self.db.clone().lock_owned().await;
        spawn_blocking(move || work(&mut db)).await.unwrap()
    }

    /// The same with the second connection. The requests of one browser wait for each other first, so
    /// only one of them can be before the request of another one.
    async fn with_history<T: Send + 'static>(
        &self,
        viewer: Hash,
        work: impl FnOnce(&mut Connection) -> T + Send + 'static,
    ) -> T {
        let queue = {
            let mut queues = self.queues.lock().unwrap();
            queues.retain(|_, queue| queue.strong_count() > 0);
            let known = queues.get(&viewer).and_then(Weak::upgrade);
            let queue = known.unwrap_or_default();
            queues.insert(viewer, Arc::downgrade(&queue));
            queue
        };
        let turn = queue.lock_owned().await;
        let mut db = self.history.clone().lock_owned().await;
        let work = move || {
            // A caller that is gone keeps its place until the end of its read.
            let _turn = turn;
            work(&mut db)
        };
        spawn_blocking(work).await.unwrap()
    }

    /// Waits for the end of an answer, and the next one waits for this.
    async fn shorten_log(&self) {
        let _nobody_reads = self.history.lock().await;
        if self.with_db(|db| shorten_log(db)).await.is_err() {
            self.log_failure();
        }
    }

    fn log_address(&self, port: u16, tailscale: bool) {
        let tailscale = if tailscale { "yes" } else { "no" };
        self.log
            .write(&format!("listening port={port} tailscale={tailscale}"));
    }

    fn log_refusal(&self, reason: &str) {
        let line = format!("refused reason={reason} count={{}}");
        self.log.count(&line, 1, Instant::now());
    }

    /// Also for a failed read. It has the same reasons.
    fn log_failure(&self) {
        let line = "error Could not write to the database.";
        self.log.count(line, 1, Instant::now());
    }
}

async fn delete_every_hour(hub: Arc<Hub>) {
    loop {
        if hub.with_db(|db| delete_old(db, unix_ms())).await.is_err() {
            hub.log_failure();
        }
        sleep(Duration::from_secs(3_600)).await;
    }
}

async fn keep_the_log_short(hub: Arc<Hub>) {
    loop {
        sleep(Duration::from_secs(5)).await;
        hub.shorten_log().await;
    }
}

/// The listeners on addresses that come and go.
struct Following {
    port: u16,
    open: HashMap<Ipv4Addr, AbortHandle>,
}

impl Following {
    /// Listens on these addresses and on no others. An address that does not work yet gets another
    /// try the next time. Tells whether something changed.
    async fn look(&mut self, hub: &Arc<Hub>, wanted: &[Ipv4Addr]) -> bool {
        let gone = self.open.extract_if(|address, _| !wanted.contains(address));
        let mut changed = false;
        for (_, listener) in gone {
            listener.abort();
            changed = true;
        }
        for address in wanted {
            if !self.open.contains_key(address)
                && let Ok(listener) = TcpListener::bind((*address, self.port)).await
            {
                let task = tokio::spawn(accept(listener, hub.clone()));
                self.open.insert(*address, task.abort_handle());
                changed = true;
            }
        }
        changed
    }
}

/// Takes the connections of one listener.
async fn accept(listener: TcpListener, hub: Arc<Hub>) {
    let places = Arc::new(Places::default());
    let mut http = http1::Builder::new();
    http.timer(TokioTimer::new())
        // This also ends a connection without a request.
        .header_read_timeout(Duration::from_secs(30))
        // A browser also sends the cookies that other programs on this computer have set.
        .max_header_size(48 * 1024)
        .max_buf_size(64 * 1024);
    loop {
        let (stream, peer) = match listener.accept().await {
            Ok(connection) => connection,
            // The caller has ended the connection already.
            Err(error) if is_of_caller(&error) => continue,
            // Too many open files, for example.
            Err(_) => {
                sleep(Duration::from_secs(1)).await;
                continue;
            }
        };
        let Ok(local) = stream.local_addr() else {
            continue;
        };
        // Leaving out a stream closes it.
        if !may_call(local.ip(), peer.ip()) {
            hub.log_refusal("wrong_network");
            continue;
        }
        let Some(place) = places.take(peer.ip()) else {
            hub.log_refusal("too_many_connections");
            continue;
        };
        let line = Arc::new(Line::default());
        let io = connection::Connection::new(stream, line.clone(), hub.patience);
        let app = routes::routes(routes::Caller {
            hub: hub.clone(),
            local,
            peer,
            line: line.clone(),
        });
        let work = http.serve_connection(io, TowerToHyperService::new(app));
        let task = tokio::spawn(async move {
            // An error here is only a connection that broke.
            let _ = work.await;
            drop(place);
        });
        line.set_task(task.abort_handle());
    }
}

fn is_of_caller(error: &io::Error) -> bool {
    use io::ErrorKind::{ConnectionAborted, ConnectionReset};
    matches!(error.kind(), ConnectionAborted | ConnectionReset)
}

/// Whether an address belongs to Tailscale, or to another network of its kind.
fn is_tailscale(address: IpAddr) -> bool {
    matches!(address, IpAddr::V4(address) if matches!(address.octets(), [100, 64..=127, ..]))
}

/// Another network could send packets to the address of Tailscale, so its callers must be there too.
fn may_call(local: IpAddr, peer: IpAddr) -> bool {
    !is_tailscale(local) || is_tailscale(peer)
}

/// The open connections of one listener, for each caller. One device cannot take all of them.
#[derive(Default)]
struct Places(Mutex<HashMap<IpAddr, usize>>);

/// Dropping it gives the place back.
struct Place(Arc<Places>, IpAddr);

impl Places {
    fn take(self: &Arc<Self>, caller: IpAddr) -> Option<Place> {
        let mut open = self.0.lock().unwrap();
        let own = open.get(&caller).copied().unwrap_or(0);
        if own >= 16 || open.values().sum::<usize>() >= 64 {
            return None;
        }
        open.insert(caller, own + 1);
        Some(Place(self.clone(), caller))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut open = self.0.0.lock().unwrap();
        if let Entry::Occupied(mut own) = open.entry(self.1) {
            *own.get_mut() -= 1;
            if *own.get() == 0 {
                own.remove();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::{in_file, in_memory, open};
    use crate::pairing::{Pairing, new_code, new_viewer_code, pair, pair_viewer, revoke};
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{SocketAddr, TcpStream};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::{Receiver, channel};
    use std::thread;
    use t3th3r_proto::v2::{PairRequest, Paired};
    use tokio::net::TcpSocket;
    use tokio::runtime::Handle;
    use tokio::sync::oneshot;
    use tokio::task::yield_now;

    /// Six buckets of one run.
    const EXAMPLE: &str = include_str!("../../proto/tests/fixtures/ingest-v2.json");

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn one_device_cannot_lock_out_the_others() {
        let places = Arc::new(Places::default());
        let take = |device: usize| places.take(ip(&format!("100.64.0.{device}")));
        let mut first: Vec<_> = (0..16).map(|_| take(1).unwrap()).collect();
        assert!(take(1).is_none());
        let others: Vec<_> = (16..64).map(|n| take(n / 16 + 1).unwrap()).collect();
        assert!(take(5).is_none(), "the 65th in all");
        first.pop();
        let fifth = take(5).unwrap();
        assert!(take(1).is_none());
        drop((first, others, fifth));
        assert!(places.0.lock().unwrap().is_empty());
    }

    #[test]
    fn only_tailscale_can_call_the_address_of_tailscale() {
        for (local, peer, good) in [
            ("100.64.0.1", "100.64.0.2", true),
            ("100.64.0.1", "100.127.255.255", true),
            ("100.64.0.1", "100.63.255.255", false),
            ("100.64.0.1", "100.128.0.0", false),
            ("100.64.0.1", "192.168.0.2", false),
            ("100.127.255.255", "127.0.0.1", false),
            ("127.0.0.1", "127.0.0.1", true),
            // Somebody chose this address with --listen.
            ("192.168.0.1", "192.168.0.2", true),
        ] {
            assert_eq!(may_call(ip(local), ip(peer)), good, "{peer} to {local}");
        }
    }

    /// Works with one address, so it also runs on a Mac.
    #[test]
    fn a_listener_comes_and_goes_with_its_address() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let db = Connection::open_in_memory().unwrap();
            let hub = Arc::new(Hub::new(db, in_memory(), || 0, |_| ()));
            let local = Ipv4Addr::LOCALHOST;
            let free = std::net::TcpListener::bind((local, 0)).unwrap();
            let port = free.local_addr().unwrap().port();
            let can_connect = || TcpStream::connect((local, port)).is_ok();
            let mut following = Following {
                port,
                open: HashMap::new(),
            };
            // Another program has the port. The next look tries again.
            assert!(!following.look(&hub, &[local]).await);
            drop(free);
            assert!(!can_connect());
            for _ in 0..2 {
                assert!(following.look(&hub, &[local, local]).await);
                assert!(!following.look(&hub, &[local]).await);
                assert!(can_connect());
                assert!(following.look(&hub, &[]).await);
                assert!(!following.look(&hub, &[]).await);
                tokio::task::yield_now().await;
                assert!(!can_connect());
            }
        });
    }

    /// Callers over real connections, beside a hub in the same process.
    struct Network {
        address: SocketAddr,
        hub: Arc<Hub>,
        runtime: Handle,
        machine: String,
        viewers: [String; 3],
    }

    impl Network {
        /// The streams of this hub are fast. It also knows so many machines that the system holds only
        /// a few events for a slow reader.
        fn run(patience: Duration, work: impl FnOnce(&Network) + Send + 'static) {
            let (mut db, history, _file) = in_file();
            let mut runtime = tokio::runtime::Builder::new_current_thread();
            let runtime = runtime.enable_all().build().unwrap();
            runtime.block_on(async {
                let local = IpAddr::from(Ipv4Addr::LOCALHOST);
                let code = new_code(&mut db, unix_ms()).unwrap();
                let machine = PairRequest {
                    code,
                    node_id: "0".repeat(32),
                    name: "Example".into(),
                };
                let machine = pair(&mut db, &machine, local, unix_ms());
                let viewers = ["First", "Second", "Third"].map(|name| {
                    let code = new_viewer_code(&mut db, name, unix_ms()).unwrap();
                    pair_viewer(&mut db, &code, &[], local, unix_ms())
                });
                let token = |paired| match paired {
                    Ok(Pairing::Done(Paired { token, .. })) => token,
                    _ => panic!("the code is good"),
                };
                let others =
                    "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n LIMIT 999)
                     INSERT INTO nodes(node_id, name) SELECT 'id ' || i, 'Other ' || i FROM n;
                     INSERT INTO credentials(hash, role, node)
                     SELECT randomblob(32), 'machine', id FROM nodes WHERE name LIKE 'Other %'";
                db.execute_batch(others).unwrap();
                let mut hub = Hub::new(db, history, || 0, |_| ());
                (hub.patience, hub.step) = (patience, Duration::from_millis(50));
                let hub = Arc::new(hub);
                hub.look().await;
                let listener = TcpListener::bind((local, 0)).await.unwrap();
                let network = Network {
                    address: listener.local_addr().unwrap(),
                    hub: hub.clone(),
                    runtime: Handle::current(),
                    machine: token(machine),
                    viewers: viewers.map(token),
                };
                tokio::spawn(accept(listener, hub));
                spawn_blocking(move || work(&network)).await.unwrap();
            });
        }

        /// The system holds little for this caller.
        fn connect(&self) -> TcpStream {
            let connect = async {
                let socket = TcpSocket::new_v4()?;
                socket.set_recv_buffer_size(16 * 1024)?;
                socket.connect(self.address).await?.into_std()
            };
            let client = self.runtime.block_on(connect).unwrap();
            client.set_nonblocking(false).unwrap();
            let limit = Some(Duration::from_secs(20));
            client.set_read_timeout(limit).unwrap();
            client.set_write_timeout(limit).unwrap();
            client
        }

        fn request(&self, line: &str, token: &str, body: &str) -> String {
            let (host, length) = (self.address, body.len());
            format!(
                "{line} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\n\
                 Content-Type: application/json\r\nContent-Length: {length}\r\n\r\n{body}"
            )
        }

        /// Sends a request and reads only that the answer is good.
        fn ask(&self, request: &str) -> TcpStream {
            let mut client = self.connect();
            client.write_all(request.as_bytes()).unwrap();
            let mut status = [0; 12];
            client.read_exact(&mut status).unwrap();
            assert_eq!(&status, b"HTTP/1.1 200");
            client
        }

        fn stream(&self, viewer: usize) -> TcpStream {
            self.ask(&self.request("GET /v1/stream", &self.viewers[viewer], ""))
        }

        /// Waits until the system takes nothing more for any stream. How much it holds is not the same
        /// everywhere, and it can still take a bit more after it was full.
        fn wait_until_full(&self) {
            let (start, mut last) = (Instant::now(), Instant::now());
            while last.elapsed() < Duration::from_millis(300) {
                if !self.hub.streams.are_full() {
                    last = Instant::now();
                }
                assert!(start.elapsed() < Duration::from_secs(20), "not full");
                thread::sleep(Duration::from_millis(5));
            }
        }

        /// What an agent does each second, but on a new connection. It waits until the hub has ended
        /// that one, so that its place is free again.
        fn ingest(&self) {
            let request = self.request("POST /v1/ingest", &self.machine, EXAMPLE);
            read_to_end(self.ask(&request.replacen("Host", "Connection: close\r\nHost", 1)));
        }

        /// Takes the token of a browser away.
        fn revoke(&self, name: &'static str) {
            self.runtime.block_on(async {
                let revoked = self.hub.with_db(move |db| revoke(db, name)).await;
                revoked.unwrap();
                self.hub.look().await;
            });
        }
    }

    #[test]
    fn a_greedy_browser_holds_up_nobody_for_longer_than_one_read() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let hub = Arc::new(Hub::new(in_memory(), in_memory(), || 0, |_| ()));
            let order = Arc::new(Mutex::new(Vec::new()));
            let ask = |viewer: u8, wait: Option<(oneshot::Sender<()>, Receiver<()>)>| {
                let (hub, order) = (hub.clone(), order.clone());
                let read = move |_: &mut Connection| {
                    // The first one goes on when the test says it.
                    if let Some((at_work, wait)) = wait {
                        at_work.send(()).unwrap();
                        wait.recv().unwrap();
                    }
                    order.lock().unwrap().push(viewer);
                };
                tokio::spawn(async move { hub.with_history([viewer; 32], read).await })
            };
            let ((go, wait), (at_work, is_at_work)) = (channel(), oneshot::channel());
            let first = ask(1, Some((at_work, wait)));
            let mut others: Vec<_> = (1..16).map(|_| ask(1, None)).collect();
            is_at_work.await.unwrap();
            // With one thread every task gets its turn before this one again.
            yield_now().await;
            others.push(ask(2, None));
            yield_now().await;
            // Its caller goes away, but its read still counts.
            first.abort();
            yield_now().await;
            // Storing and the login do not wait for any of them.
            hub.with_db(|_| ()).await;
            assert!(order.lock().unwrap().is_empty());
            go.send(()).unwrap();
            for other in others {
                other.await.unwrap();
            }
            let order = order.lock().unwrap().clone();
            assert_eq!((order.len(), &order[..3]), (17, &[1, 2, 1][..]));
            // No browser stays in the list.
            hub.with_history([3; 32], |_| ()).await;
            assert_eq!(hub.queues.lock().unwrap().len(), 1);
        });
    }

    /// The largest answer that there is, again and again. One of its 32 series comes from the agent.
    #[test]
    fn long_answers_do_not_hold_up_an_agent_and_a_login() {
        Network::run(Duration::from_secs(3_600), |network| {
            let last = unix_ms() / 10_000 * 10 - 10;
            let fill = format!(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 31)
                 INSERT INTO series SELECT i, 1, 'core_power', i, 'a', 'watts', 'measured' FROM n;
                 WITH RECURSIVE slot(t) AS (
                   SELECT {last} UNION ALL SELECT t - 120 FROM slot WHERE t > {last} - 118000)
                 INSERT INTO p10 SELECT t, id, 10, 1234.5, 100.25, 199.75 FROM slot, series;"
            );
            let fill = network.hub.with_db(move |db| db.execute_batch(&fill));
            network.runtime.block_on(fill).unwrap();

            let id = "0".repeat(32);
            let line = format!("GET /v1/history?device={id}&metric=core_power&range=33h");
            let ask = |viewer: usize| {
                let mut client = BufReader::new(network.connect());
                let request = network.request(&line, &network.viewers[viewer], "");
                client.get_mut().write_all(request.as_bytes()).unwrap();
                client
            };
            let read = |mut client: BufReader<TcpStream>| {
                let (mut head, mut length) = (String::new(), 0);
                while head != "\r\n" {
                    head.clear();
                    client.read_line(&mut head).unwrap();
                    assert!(
                        !head.starts_with("HTTP/1.1") || head.contains(" 200 "),
                        "{head}"
                    );
                    if let Some(text) = head.strip_prefix("content-length: ") {
                        length = text.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; length];
                client.read_exact(&mut body).unwrap();
                assert!(length > 500_000);
            };
            let done = AtomicUsize::new(0);
            thread::scope(|threads| {
                let greedy: Vec<_> = (0..8).map(|_| ask(0)).collect();
                for client in greedy {
                    threads.spawn(|| {
                        read(client);
                        done.fetch_add(1, Ordering::SeqCst);
                    });
                }
                // The first one of them has its turn now.
                let start = Instant::now();
                while network.hub.history.try_lock().is_ok() {
                    assert!(start.elapsed() < Duration::from_secs(5));
                }
                let before = done.load(Ordering::SeqCst);
                let other = ask(1);
                let mut agent = 0;
                while agent < 5 || done.load(Ordering::SeqCst) == before {
                    assert!(start.elapsed() < Duration::from_secs(20));
                    let sent = Instant::now();
                    network.ingest();
                    network.revoke("Third");
                    assert!(sent.elapsed() < Duration::from_secs(1));
                    agent += 1;
                }
                read(other);
                // It waits for one read, but this side can see the end of another one late.
                assert!(done.load(Ordering::SeqCst) <= before + 3);
            });
        });
    }

    #[test]
    fn a_browser_that_is_revoked_while_it_waits_gets_no_history() {
        Network::run(Duration::from_secs(3_600), |network| {
            let id = "0".repeat(32);
            let line = format!("GET /v1/history?device={id}&metric=cpu_usage&range=5m");
            let history = network.hub.history.clone();
            let another = network.runtime.block_on(history.lock_owned());
            let clients = [0, 1].map(|viewer| {
                let mut client = network.connect();
                let request = network.request(&line, &network.viewers[viewer], "");
                client.write_all(request.as_bytes()).unwrap();
                client
            });
            // Both tokens are good, so both requests wait for the other read now.
            let start = Instant::now();
            while network.hub.queues.lock().unwrap().len() < 2 {
                assert!(start.elapsed() < Duration::from_secs(5));
                thread::sleep(Duration::from_millis(1));
            }
            network.revoke("First");
            drop(another);
            let status = clients.map(|mut client| {
                let mut status = [0; 12];
                client.read_exact(&mut status).unwrap();
                String::from_utf8(status.into()).unwrap()
            });
            assert_eq!(status, ["HTTP/1.1 401", "HTTP/1.1 200"]);
        });
    }

    /// SQLite alone writes the log from its beginning again only while nobody reads.
    #[test]
    fn the_log_of_the_database_stays_short_while_browsers_read() {
        const LIMIT: u64 = 8 * 1024 * 1024;
        let (db, history, file) = in_file();
        let mut runtime = tokio::runtime::Builder::new_current_thread();
        let runtime = runtime.enable_all().build().unwrap();
        runtime.block_on(async {
            let hub = Arc::new(Hub::new(db, history, || 0, |_| ()));
            let store = async || {
                let store = "CREATE TABLE IF NOT EXISTS many(x BLOB) STRICT;
                             INSERT INTO many SELECT zeroblob(1000000)";
                hub.with_db(|db| db.execute_batch(store)).await.unwrap();
            };
            let count = |db: &Connection| {
                let count = "SELECT count(*) FROM many";
                db.query_row(count, [], |row| row.get::<_, i64>(0)).unwrap()
            };
            store().await;
            let ((go, wait), (at_work, is_at_work)) = (channel::<()>(), oneshot::channel());
            let own = hub.clone();
            let first = tokio::spawn(async move {
                let read = move |db: &mut Connection| {
                    let read = db.transaction().unwrap();
                    count(&read);
                    at_work.send(()).unwrap();
                    wait.recv().unwrap();
                };
                own.with_history([1; 32], read).await
            });
            is_at_work.await.unwrap();
            for _ in 0..10 {
                store().await;
            }
            assert!(file.log_size() > LIMIT);
            let own = hub.clone();
            let shorten = tokio::spawn(async move { own.shorten_log().await });
            yield_now().await;
            // This one comes directly after the first one, but the log has its turn before.
            let own = hub.clone();
            let second = async move { own.with_history([2; 32], move |db| count(db)).await };
            let second = tokio::spawn(second);
            yield_now().await;
            go.send(()).unwrap();
            assert_eq!(second.await.unwrap(), 11);
            assert_eq!(file.log_size(), 0);
            first.await.unwrap();
            shorten.await.unwrap();

            // A short log stays. SQLite needs no new file for it.
            store().await;
            let short = file.log_size();
            hub.shorten_log().await;
            assert_eq!((file.log_size(), short > 0), (short, true));

            // Another program makes a copy. The agents do not wait for its end.
            let mut other = open(&file.0).unwrap();
            let copy = other.transaction().unwrap();
            count(&copy);
            for _ in 0..10 {
                store().await;
            }
            let start = Instant::now();
            hub.shorten_log().await;
            assert!(start.elapsed() < Duration::from_secs(2));
            assert!(file.log_size() > LIMIT);
            drop(copy);
            hub.shorten_log().await;
            assert_eq!(file.log_size(), 0);
        });
    }

    /// Everything that comes until the hub ends the connection. Events can come all the time, so the
    /// limit for one read is not enough.
    fn read_to_end(mut client: TcpStream) -> String {
        let start = Instant::now();
        let (mut all, mut piece) = (Vec::new(), vec![0; 64 * 1024]);
        loop {
            let size = client.read(&mut piece).unwrap();
            if size == 0 {
                return String::from_utf8(all).unwrap();
            }
            all.extend(&piece[..size]);
            assert!(start.elapsed() < Duration::from_secs(10), "it does not end");
        }
    }

    /// Waits until exactly so many of these connections are open.
    fn wait_for_open(clients: &[TcpStream], expected: usize) {
        let start = Instant::now();
        while clients.iter().filter(|one| is_open(one)).count() != expected {
            assert!(start.elapsed() < Duration::from_secs(5), "not {expected}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Writing fails as soon as the hub has ended the connection.
    fn is_open(mut client: &TcpStream) -> bool {
        client.write_all(b"x").is_ok()
    }

    #[test]
    fn a_caller_that_takes_nothing_loses_its_connection() {
        const PATIENCE: Duration = Duration::from_millis(500);
        Network::run(PATIENCE, |network| {
            // They ask again and again, but they never read an answer.
            let devices = network.request("GET /v1/devices", &network.viewers[0], "");
            let start = Instant::now();
            let callers = (0..15).map(|_| {
                let mut client = network.connect();
                client.write_all(devices.repeat(40).as_bytes()).unwrap();
                client
            });
            let callers: Vec<_> = callers.collect();
            while callers.iter().any(is_open) {
                // The last place is enough for an agent.
                network.ingest();
                assert!(start.elapsed() < Duration::from_secs(10));
            }
            assert!(start.elapsed() > PATIENCE);
            // All places are free again.
            let _open: Vec<_> = (0..15).map(|_| network.connect()).collect();
            network.ingest();
        });
    }

    #[test]
    fn slow_streams_do_not_hold_up_an_agent() {
        const HOUR: Duration = Duration::from_secs(3_600);
        Network::run(HOUR, |network| {
            let mut slow: Vec<_> = (0..8).map(|n| network.stream(n / 4)).collect();
            network.wait_until_full();
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(500) {
                let sent = Instant::now();
                network.ingest();
                assert!(sent.elapsed() < Duration::from_secs(1));
            }
            // The ninth ends the oldest, also if nobody reads that one.
            let _ninth = network.stream(2);
            let oldest = read_to_end(slow.remove(0));
            let closed = "event: closed\ndata: {\"error\":\"too_many_streams\"}\n\n\r\n0\r\n\r\n";
            assert!(oldest.ends_with(closed));
            // The others get the events that the system holds, and then a new one. While it took nothing
            // more, there was none for at least 300 ms, and not one each 50 ms.
            for client in slow {
                let (now, mut last, mut gap) = (unix_ms(), None, 0);
                for line in BufReader::new(client).lines() {
                    let line = line.unwrap();
                    let Some(state) = line.strip_prefix("data: {\"now_ms\":") else {
                        continue;
                    };
                    let at: u64 = state.split(',').next().unwrap().parse().unwrap();
                    gap = gap.max(at.saturating_sub(last.unwrap_or(at)));
                    last = Some(at);
                    if at >= now {
                        break;
                    }
                }
                assert!(gap > 200, "{gap}");
            }
        });
    }

    /// A stream that is replaced keeps its connection while its reader takes nothing.
    #[test]
    fn replaced_streams_leave_room_for_an_agent() {
        const HOUR: Duration = Duration::from_secs(3_600);
        Network::run(HOUR, |network| {
            let old: Vec<_> = (0..8).map(|n| network.stream(n / 4)).collect();
            network.wait_until_full();
            let new = (0..8).map(|n| {
                let new = network.stream(n / 4);
                // An agent that connects anew each time gets in.
                network.ingest();
                new
            });
            let new: Vec<_> = new.collect();
            wait_for_open(&old, 2);
            wait_for_open(&new, 8);
        });
    }

    #[test]
    fn a_revoked_browser_loses_also_a_stream_that_waits() {
        const HOUR: Duration = Duration::from_secs(3_600);
        Network::run(HOUR, |network| {
            let [waits, other] = [0, 1].map(|viewer| network.stream(viewer));
            network.wait_until_full();
            // With four more the first one is replaced.
            let mut own = vec![waits];
            own.extend((0..4).map(|_| network.stream(0)));
            network.runtime.block_on(network.hub.look());
            wait_for_open(&own, 5);
            network.revoke("First");
            wait_for_open(&own, 0);
            assert!(is_open(&other));
        });
    }
}

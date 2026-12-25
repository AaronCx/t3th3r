//! The streams. Each one brings the newest state again and again, for as long as somebody reads it.

use super::Hub;
use super::connection::Line;
use super::gzip::Gzip;
use crate::pairing::Hash;
use axum::body::{Bytes, HttpBody};
use hyper::body::Frame;
use std::convert::Infallible;
use std::mem;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, ready};
use t3th3r_proto::v2::Problem;
use tokio::time::{Interval, MissedTickBehavior, interval};

/// The most open streams of one browser.
const FOR_VIEWER: usize = 4;
/// The most open streams of one address.
const FOR_ADDRESS: usize = 8;
/// So many replaced streams of one address can wait until their readers take the last event. The agent
/// of the hub computer shares its 16 places there with all browsers, so some must stay free.
const REPLACED: usize = 2;

/// All streams, the oldest first. Also one that is replaced stays here until its connection has ended,
/// because it still has a place. These are in the order in which they were replaced.
#[derive(Default)]
pub struct Streams(Mutex<Vec<Arc<Open>>>);

struct Open {
    viewer: Hash,
    address: IpAddr,
    line: Arc<Line>,
    /// Another stream has taken the place of this one.
    is_replaced: AtomicBool,
}

impl Open {
    fn is_replaced(&self) -> bool {
        self.is_replaced.load(Ordering::Relaxed)
    }
}

impl Streams {
    /// One too many ends the oldest. A phone that lost its connection must get in again.
    fn add(&self, new: Arc<Open>) {
        let mut all = self.0.lock().unwrap();
        all.retain(|one| one.line.is_open());
        all.push(new.clone());
        let of_viewer = |one: &Open| !one.is_replaced() && one.viewer == new.viewer;
        let of_address = |one: &Open| !one.is_replaced() && one.address == new.address;
        let replaced = |one: &Open| one.is_replaced() && one.address == new.address;
        // All streams of a browser have the same address. So there is never one too many for both.
        let too_many = one_too_many(&all, FOR_VIEWER, of_viewer)
            .or_else(|| one_too_many(&all, FOR_ADDRESS, of_address));
        if let Some(oldest) = too_many {
            let one = all.remove(oldest);
            one.is_replaced.store(true, Ordering::Relaxed);
            all.push(one);
        }
        // This one does not get the last event. It has waited the longest, so its reader is the most
        // likely to be stuck.
        if let Some(oldest) = one_too_many(&all, REPLACED, replaced) {
            all.remove(oldest).line.cut();
        }
    }

    /// Ends the streams of all other browsers. They are revoked or have another token now.
    pub fn keep(&self, viewers: &[Hash]) {
        let mut all = self.0.lock().unwrap();
        for gone in all.extract_if(.., |one| !viewers.contains(&one.viewer)) {
            gone.line.cut();
        }
    }
}

#[cfg(test)]
impl Streams {
    /// Whether an event waits on every connection, because the system does not take it.
    pub fn are_full(&self) -> bool {
        self.0.lock().unwrap().iter().all(|one| one.line.is_full())
    }
}

/// The oldest of these streams, if there are more than `most`.
fn one_too_many(all: &[Arc<Open>], most: usize, is_one: impl Fn(&Open) -> bool) -> Option<usize> {
    let mut these = (0..all.len()).filter(|n| is_one(&all[*n]));
    let oldest = these.next()?;
    (these.count() >= most).then_some(oldest)
}

/// The body of the answer.
pub struct Events {
    hub: Arc<Hub>,
    open: Arc<Open>,
    seconds: Interval,
    /// Only for a reader that takes it, and until the end of its data.
    gzip: Option<Gzip>,
    is_new: bool,
    is_over: bool,
}

impl Events {
    pub fn new(
        hub: Arc<Hub>,
        viewer: Hash,
        address: IpAddr,
        line: Arc<Line>,
        gzip: Option<Gzip>,
    ) -> Self {
        let open = Arc::new(Open {
            viewer,
            address,
            line,
            is_replaced: AtomicBool::new(false),
        });
        // The first one is due at once.
        let mut seconds = interval(hub.step);
        seconds.set_missed_tick_behavior(MissedTickBehavior::Skip);
        Self {
            hub,
            open,
            seconds,
            gzip,
            is_new: true,
            is_over: false,
        }
    }
}

impl HttpBody for Events {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        context: &mut Context,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        // Nobody asks for the body of an answer to HEAD, so that one never becomes a stream.
        if mem::take(&mut self.is_new) {
            self.hub.streams.add(self.open.clone());
            // How long a browser waits before it connects again, in milliseconds.
            return self.send("retry: 1000\n\n".into());
        }
        loop {
            if self.is_over {
                let end = self.gzip.take().map(Gzip::end);
                return Poll::Ready(end.map(|end| Ok(Frame::data(end))));
            }
            ready!(self.seconds.poll_tick(context));
            if self.open.is_replaced() {
                self.is_over = true;
                let error = "too_many_streams".into();
                return self.send(format!(
                    "event: closed\ndata: {}\n\n",
                    json(&Problem { error })
                ));
            }
            // The last event still waits. This one would be old when its turn comes.
            if self.open.line.is_full() {
                continue;
            }
            // After a fault there is no event this time.
            let Some(state) = self.hub.devices() else {
                continue;
            };
            // JSON has no line break in it, also if a text has one.
            return self.send(format!("data: {}\n\n", json(&state)));
        }
    }
}

type Sent = Poll<Option<Result<Frame<Bytes>, Infallible>>>;

impl Events {
    /// Nothing decides after this whether the text goes out.
    fn send(&mut self, text: String) -> Sent {
        let bytes = match &mut self.gzip {
            Some(gzip) => gzip.add(&text),
            None => text.into(),
        };
        Poll::Ready(Some(Ok(Frame::data(bytes))))
    }
}

fn json(value: &impl serde::Serialize) -> String {
    serde_json::to_string(value).expect("the answers are plain JSON")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::in_memory;
    use crate::fleet::{Fleet, Known};
    use flate2::write::GzDecoder;
    use serde_json::Value;
    use std::future::{pending, poll_fn};
    use std::io::Write;
    use std::sync::atomic::AtomicU64;
    use std::thread;
    use std::time::Duration;
    use t3th3r_proto::v2::unix_ms;
    use tokio::task::yield_now;
    use tokio::time::timeout;

    const STEP: Duration = Duration::from_millis(20);
    /// With this time the clock of the hub does not work.
    const BROKEN: u64 = u64::MAX;

    /// A hub without a network. Its streams are faster.
    struct Test {
        runtime: tokio::runtime::Runtime,
        clock: Arc<AtomicU64>,
        hub: Arc<Hub>,
    }

    impl Test {
        fn new() -> Self {
            let mut runtime = tokio::runtime::Builder::new_current_thread();
            let clock = Arc::new(AtomicU64::new(1_000_000));
            let of_hub = clock.clone();
            let boot_ms = move || {
                let ms = of_hub.load(Ordering::Relaxed);
                assert!(ms != BROKEN, "a fault");
                ms
            };
            let mut hub = Hub::new(in_memory(), in_memory(), boot_ms, |_| ());
            hub.step = STEP;
            Self {
                runtime: runtime.enable_time().build().unwrap(),
                clock,
                hub: Arc::new(hub),
            }
        }

        /// A new stream. Its connection does nothing until somebody ends it.
        fn open(&self, viewer: u8, address: u8) -> Events {
            let mut events = self.begin(viewer, address, None);
            let first = self.next(&mut events);
            assert_eq!(first, Some(Some("retry: 1000\n\n".into())));
            events
        }

        /// The same before its first line.
        fn begin(&self, viewer: u8, address: u8, gzip: Option<Gzip>) -> Events {
            let _inside = self.runtime.enter();
            let line = Arc::new(Line::default());
            line.set_task(tokio::spawn(pending::<()>()).abort_handle());
            let address = IpAddr::from([100, 64, 0, address]);
            Events::new(self.hub.clone(), [viewer; 32], address, line, gzip)
        }

        /// The reader has left.
        fn leave(&self, events: Events) {
            events.open.line.cut();
            self.runtime.block_on(yield_now());
        }

        /// What comes within ten steps. The outer None means nothing.
        fn next(&self, events: &mut Events) -> Option<Option<String>> {
            let bytes = self.next_bytes(events)?;
            Some(bytes.map(|bytes| String::from_utf8(bytes.into()).unwrap()))
        }

        fn next_bytes(&self, events: &mut Events) -> Option<Option<Bytes>> {
            let frame = poll_fn(|context| Pin::new(&mut *events).poll_frame(context));
            let next = async { timeout(10 * STEP, frame).await };
            let frame = self.runtime.block_on(next).ok()?;
            Some(frame.map(|frame| frame.unwrap().into_data().unwrap()))
        }

        /// The clock of the hub in the next event.
        fn state(&self, events: &mut Events) -> u64 {
            let event = self.next(events).unwrap().unwrap();
            let json = event.strip_prefix("data: ").expect(&event);
            assert_eq!(json.find('\n'), Some(json.len() - 2), "{event}");
            let state: Value = serde_json::from_str(json).unwrap();
            assert_eq!(state["machines"]["online"], 0);
            state["now_ms"].as_u64().unwrap()
        }

        fn is_closed(&self, events: &mut Events) {
            let closed = "event: closed\ndata: {\"error\":\"too_many_streams\"}\n\n";
            assert_eq!(self.next(events), Some(Some(closed.into())));
            assert_eq!(self.next(events), Some(None));
        }
    }

    #[test]
    fn one_more_stream_ends_the_oldest() {
        let test = Test::new();
        let read = |open: &mut Vec<Events>| {
            open.iter_mut().for_each(|one| {
                test.state(one);
            })
        };
        let end = |mut one: Events| {
            test.is_closed(&mut one);
            test.leave(one);
        };
        // Eight of one address, and four of these from one browser.
        let mut open: Vec<_> = [2, 1, 1, 1, 1, 2, 2, 2].map(|n| test.open(n, 1)).into();
        read(&mut open);
        // One more of this browser ends its first one, and not the oldest of all as well.
        open.push(test.open(1, 1));
        end(open.remove(1));
        read(&mut open);
        // One more of the address ends the oldest of all.
        open.push(test.open(3, 1));
        end(open.remove(0));
        read(&mut open);
        // Another address has its own places.
        open.extend((0..4).map(|_| test.open(4, 2)));
        read(&mut open);
        // A reader that leaves gives its place back.
        test.leave(open.pop().unwrap());
        open.push(test.open(4, 2));
        test.leave(open.remove(0));
        open.push(test.open(3, 1));
        read(&mut open);
        assert_eq!(open.len(), 12);
    }

    #[test]
    fn a_replaced_stream_counts_until_its_connection_ends() {
        let test = Test::new();
        let four = |viewer, address| -> Vec<_> {
            let open = (0..4).map(|_| test.open(viewer, address));
            open.collect()
        };
        let lines = |open: &[Events]| -> Vec<_> {
            let line = |one: &Events| one.open.line.clone();
            open.iter().map(line).collect()
        };
        let are_open = |lines: &[Arc<Line>]| -> Vec<_> {
            test.runtime.block_on(yield_now());
            lines.iter().map(|line| line.is_open()).collect()
        };
        let mut old = four(1, 1);
        let old_lines = lines(&old);
        let mut new = four(1, 1);
        // The last event has left the hub, but the reader has not taken it.
        old.iter_mut().for_each(|one| test.is_closed(one));
        drop(old);
        // Only two can wait like this.
        assert_eq!(are_open(&old_lines), [false, false, true, true]);
        // Another address does not change that.
        let mut others = four(2, 2);
        others.extend(four(2, 2));
        assert_eq!(are_open(&old_lines), [false, false, true, true]);

        // A database that nobody can read says nothing about a browser.
        let broken = rusqlite::Connection::open_in_memory().unwrap();
        test.hub.look_in(&broken);
        assert_eq!(are_open(&lines(&new)), [true; 4]);
        new.iter_mut().for_each(|one| {
            test.state(one);
        });
        // A revoked browser loses all of them.
        test.hub.streams.keep(&[[2; 32]]);
        assert_eq!(are_open(&old_lines), [false; 4]);
        assert_eq!(are_open(&lines(&new)), [false; 4]);
        assert_eq!(are_open(&lines(&others[4..])), [true; 4]);

        // The one that was replaced first has to go, and not the one that was opened first.
        let mut first = four(3, 3);
        let stuck = four(4, 3);
        let _more = [4, 4, 5].map(|viewer| test.open(viewer, 3));
        assert_eq!(are_open(&lines(&first)), [true; 4]);
        assert_eq!(are_open(&lines(&stuck)), [false, true, true, true]);
        test.is_closed(&mut first[0]);
        test.state(&mut first[1]);
    }

    #[test]
    fn a_connection_that_is_full_gets_only_what_is_new() {
        let test = Test::new();
        let mut events = test.open(1, 1);
        test.state(&mut events);
        let line = events.open.line.clone();
        line.set_full(true);
        assert_eq!(test.next(&mut events), None);
        let later = unix_ms();
        line.set_full(false);
        assert!(test.state(&mut events) >= later);
        // The seconds that nobody asked for do not come all at once.
        thread::sleep(20 * STEP);
        let times = [(); 6].map(|()| test.state(&mut events));
        assert!(times[5] - times[0] > 40, "{times:?}");
        // The last event does not have to wait. It is short, and nothing comes after it.
        line.set_full(true);
        let _more: Vec<_> = (0..4).map(|_| test.open(1, 1)).collect();
        test.is_closed(&mut events);
    }

    /// An event that nobody gets must not go into the encoder, because the reader needs all that is in there.
    #[test]
    fn a_reader_of_gzip_can_read_each_event_also_after_some_were_left_out() {
        let test = Test::new();
        let mut events = test.begin(1, 1, Some(Gzip::new()));
        let mut reader = GzDecoder::new(Vec::new());
        let mut next = |events: &mut Events| {
            let bytes = test.next_bytes(events)??;
            reader.write_all(&bytes).unwrap();
            reader.flush().unwrap();
            let text = String::from_utf8(mem::take(reader.get_mut())).unwrap();
            Some((text, bytes.len()))
        };
        assert_eq!(next(&mut events).unwrap().0, "retry: 1000\n\n");
        let line = events.open.line.clone();
        let mut last = 0;
        for round in 0..4 {
            let now = unix_ms();
            for _ in 0..3 {
                let (event, size) = next(&mut events).unwrap();
                let json = event.strip_prefix("data: ").expect(&event);
                let json = json.strip_suffix("\n\n").expect(&event);
                let state: Value = serde_json::from_str(json).unwrap();
                let at = state["now_ms"].as_u64().unwrap();
                assert!(at >= now && at >= last, "{at}");
                last = at;
                // The later ones look almost like the ones before.
                assert!(round == 0 || size * 5 < event.len(), "{size} bytes");
            }
            line.set_full(true);
            assert_eq!(next(&mut events), None);
            line.set_full(false);
        }
        let _more: Vec<_> = (0..4).map(|_| test.open(1, 1)).collect();
        let closed = "event: closed\ndata: {\"error\":\"too_many_streams\"}\n\n";
        assert_eq!(next(&mut events).unwrap().0, closed);
        assert_eq!(next(&mut events).unwrap().0, "");
        reader.try_finish().expect("the data has its end");
        assert_eq!(test.next_bytes(&mut events), Some(None));
    }

    #[test]
    fn the_first_event_after_a_sleep_of_the_hub_calls_no_machine_offline() {
        let test = Test::new();
        let machine = Known {
            node: 1,
            id: "1".into(),
            name: "Example PC".into(),
            facts: None,
            last_seen_ms: None,
            may_sleep: false,
        };
        let look = |fleet: &mut Fleet| fleet.look(test.hub.now(), vec![machine]);
        test.hub.with_fleet(look).unwrap();
        let mut events = test.open(1, 1);
        for slept in [0, 20_000, 8 * 3_600_000] {
            test.clock.fetch_add(slept, Ordering::Relaxed);
            let event = test.next(&mut events).unwrap().unwrap();
            let machines = "\"online\":0,\"stale\":1,\"offline\":0";
            assert!(event.contains(machines), "{event}");
        }
    }

    #[test]
    fn a_fault_in_the_newest_readings_is_no_event() {
        let test = Test::new();
        test.clock.store(BROKEN, Ordering::Relaxed);
        let mut events = test.open(1, 1);
        for _ in 0..2 {
            assert_eq!(test.next(&mut events), None);
            test.clock.store(2_000_000, Ordering::Relaxed);
            test.state(&mut events);
            test.clock.store(BROKEN, Ordering::Relaxed);
        }
    }
}

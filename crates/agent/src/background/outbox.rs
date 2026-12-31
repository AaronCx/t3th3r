//! What waits for the hub, between the thread that samples and the one that sends.

use super::buckets::Closed;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use t3th3r_proto::v2::Snapshot;

/// The most memory for buckets. That is 36 hours with 15 series.
const LIMIT: usize = 8_000_000;

#[derive(Default)]
pub struct Outbox {
    state: Mutex<State>,
    news: Condvar,
}

#[derive(Default)]
struct State {
    /// The newest sample. In a pause it has no programs and no model servers.
    live: Option<Arc<Snapshot>>,
    /// Whether the machine is in a pause, so that no newer sample comes.
    is_paused: bool,
    /// The buckets that the hub does not have yet, the oldest first.
    waiting: VecDeque<Arc<Closed>>,
    /// The size of all of them.
    bytes: usize,
    /// Without a hub nobody could ever receive a bucket, so none is kept.
    paired: bool,
    /// How many buckets were lost since the sender asked.
    dropped: u64,
    /// Whether something came since the sender looked.
    has_news: bool,
}

impl Outbox {
    /// Adds what the sampling thread has: a sample, the bucket before it, or both. Without a sample the
    /// machine is in a pause. It never waits for the network.
    pub fn put(&self, live: Option<Box<Snapshot>>, closed: Option<Closed>) {
        let mut guard = self.state.lock().unwrap();
        let state = &mut *guard;
        state.is_paused = live.is_none();
        if let Some(live) = live {
            state.live = Some(live.into());
        } else if let Some(last) = &mut state.live {
            // A pause can last for days, and these names say what somebody did before it.
            let last = Arc::make_mut(last);
            (last.programs, last.servers) = (None, None);
        }
        if let Some(closed) = closed.filter(|_| state.paired) {
            state.bytes += closed.size();
            state.waiting.push_back(Arc::new(closed));
            while state.bytes > LIMIT
                && let Some(oldest) = state.waiting.pop_front()
            {
                state.bytes -= oldest.size();
                state.dropped += 1;
            }
        }
        // A pause can begin before the first sample. Then there is nothing to send.
        state.has_news = state.live.is_some();
        drop(guard);
        self.news.notify_one();
    }

    /// Waits until something new came.
    pub fn wait(&self) {
        let state = self.state.lock().unwrap();
        let mut state = self
            .news
            .wait_while(state, |state| !state.has_news)
            .unwrap();
        state.has_news = false;
    }

    /// With a hub it keeps buckets from now on. Without one it forgets them all.
    pub fn set_paired(&self, paired: bool) {
        let mut state = self.state.lock().unwrap();
        state.paired = paired;
        if !paired {
            state.waiting = VecDeque::new();
            state.bytes = 0;
        }
    }

    /// Whether there is a hub, as the sender last said.
    pub fn is_paired(&self) -> bool {
        self.state.lock().unwrap().paired
    }

    /// The newest sample, whether there is a pause since then, and the oldest buckets. They stay here.
    /// Only for a sender that has waited.
    pub fn look(&self, most: usize) -> (Arc<Snapshot>, bool, Vec<Arc<Closed>>) {
        let state = self.state.lock().unwrap();
        let live = state
            .live
            .clone()
            .expect("there is no news without a sample");
        let waiting = state.waiting.iter().take(most).cloned().collect();
        (live, state.is_paused, waiting)
    }

    /// How many buckets wait.
    pub fn waiting(&self) -> usize {
        self.state.lock().unwrap().waiting.len()
    }

    /// Forgets the buckets up to the one that begins with this sample. It goes by the number of the
    /// sample, because older buckets can be gone meanwhile.
    pub fn forget(&self, first_seq: u64) {
        let mut guard = self.state.lock().unwrap();
        let state = &mut *guard;
        while let Some(sent) = state
            .waiting
            .pop_front_if(|one| one.first_seq() <= first_seq)
        {
            state.bytes -= sent.size();
        }
    }

    /// How many buckets were lost since the last call.
    pub fn take_dropped(&self) -> u64 {
        std::mem::take(&mut self.state.lock().unwrap().dropped)
    }
}

#[cfg(test)]
mod tests {
    use super::super::buckets::{Buckets, tests::Machine};
    use super::*;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;
    use t3th3r_proto::v2::{Programs, Reason, Servers, Source};

    /// Buckets of one sample each.
    fn bucket(machine: &mut Machine) -> Option<Closed> {
        let mut buckets = Buckets::default();
        buckets.sample(machine.next());
        buckets.close()
    }

    fn firsts(outbox: &Outbox, most: usize) -> Vec<u64> {
        let (.., buckets) = outbox.look(most);
        buckets.iter().map(|one| one.first_seq()).collect()
    }

    #[test]
    fn it_keeps_the_newest_sample_and_with_a_hub_also_the_buckets() {
        let outbox = Outbox::default();
        let mut machine = Machine::new();
        let mut put = |count| {
            for _ in 0..count {
                let closed = bucket(&mut machine);
                outbox.put(Some(Box::new(machine.0.clone())), closed);
            }
            (outbox.look(0).0.seq, outbox.waiting())
        };
        assert_eq!(put(3), (3, 0));
        assert!(!outbox.is_paired());
        outbox.set_paired(true);
        assert!(outbox.is_paired());
        assert_eq!(put(3), (6, 3));
        // At the beginning of a pause there is only a bucket.
        outbox.put(None, bucket(&mut machine));
        assert_eq!((outbox.look(0).0.seq, outbox.waiting()), (6, 4));
        assert!(outbox.look(0).1);
        outbox.put(None, None);
        assert!(outbox.look(0).1);
        let next = Box::new(machine.next().clone());
        outbox.put(Some(next), None);
        assert_eq!((outbox.look(0).0.seq, outbox.look(0).1), (8, false));
        assert_eq!(firsts(&outbox, 0), [0; 0]);
        assert_eq!(firsts(&outbox, 2), [4, 5]);
        for _ in 0..2 {
            outbox.forget(5);
            assert_eq!(firsts(&outbox, 10), [6, 7]);
        }
        outbox.forget(7);
        assert_eq!((outbox.waiting(), outbox.take_dropped()), (0, 0));
    }

    #[test]
    fn a_pause_takes_only_the_programs_and_the_servers_out_of_the_last_sample() {
        let outbox = Outbox::default();
        let mut machine = Machine::new();
        machine.0.programs = Some(Programs::Unavailable {
            source: Source::MACOS_LIBPROC,
            attempted_at_unix_ms: 1,
            reason: Reason::NO_WINDOW,
        });
        machine.0.servers = Some(Servers::Measured { list: Vec::new() });
        let sample = machine.next().clone();
        outbox.put(Some(Box::new(sample.clone())), None);
        // A request can be on its way when the pause begins.
        let (on_its_way, ..) = outbox.look(0);
        for _ in 0..2 {
            outbox.put(None, None);
            let expected = Snapshot {
                programs: None,
                servers: None,
                ..sample.clone()
            };
            assert!(*outbox.look(0).0 == expected);
        }
        assert!(*on_its_way == sample);
        outbox.put(Some(Box::new(sample.clone())), None);
        assert!(*outbox.look(0).0 == sample);
    }

    #[test]
    fn above_the_limit_the_oldest_buckets_go() {
        let outbox = Outbox::default();
        outbox.set_paired(true);
        let mut machine = Machine::new();
        let mut put = |count| {
            for _ in 0..count {
                outbox.put(None, bucket(&mut machine));
            }
            outbox.put(Some(Box::new(machine.0.clone())), None);
            (outbox.waiting(), outbox.take_dropped())
        };
        // Each has one series.
        let fit = LIMIT / 160;
        assert_eq!(put(fit), (fit, 0));
        assert_eq!(put(3), (fit, 3));
        assert_eq!(put(0), (fit, 0));
        assert_eq!(firsts(&outbox, 1), [4]);
        // The hub has the first five by now. Two of them were still here, so there is room for two.
        outbox.forget(5);
        assert_eq!(put(0), (fit - 2, 0));
        assert_eq!(put(3), (fit, 1));
        assert_eq!(firsts(&outbox, 1), [7]);
        // Without a hub all of them go, but that is no loss. Later there is room for as many again.
        outbox.set_paired(false);
        assert_eq!(put(3), (0, 0));
        outbox.set_paired(true);
        assert_eq!(put(fit), (fit, 0));
    }

    #[test]
    fn news_wakes_the_sender_once_also_if_it_was_busy() {
        let outbox = Arc::new(Outbox::default());
        let mut machine = Machine::new();
        let (woke, wakes) = mpsc::channel();
        let sender = {
            let outbox = outbox.clone();
            thread::spawn(move || {
                for _ in 0..2 {
                    outbox.wait();
                    woke.send(()).unwrap();
                }
            })
        };
        let none = || wakes.recv_timeout(Duration::from_millis(50)).is_err();
        let some = || wakes.recv_timeout(Duration::from_secs(20)).is_ok();
        assert!(none());
        // A pause before the first sample is no news, because there is nothing to send.
        outbox.put(None, None);
        assert!(none());
        outbox.put(Some(Box::new(machine.next().clone())), None);
        assert!(some());
        assert!(none());
        outbox.put(None, None);
        assert!(some());
        sender.join().unwrap();

        // Nobody waits now. The next wait ends at once.
        outbox.put(None, None);
        outbox.put(None, None);
        outbox.wait();
    }
}

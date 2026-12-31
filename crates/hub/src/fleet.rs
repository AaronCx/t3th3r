//! What the hub knows about each machine right now, and its last 5 minutes. The readings are only in
//! memory, and the hardware is also in the database. No function here reads a clock.

use crate::history::energy::Today;
use crate::history::{Key as SeriesKey, Latest, Question, Recent};
use crate::ingest::{MAX_NUMBER, MAX_SERIES};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use servers::{Down, Seen};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Display;
use std::iter::once;
use std::mem;
use t3th3r_proto::api::{
    Alert, Device, Devices, Energy, Fact, Facts, Gpu, Machines, Metric, Power, Programs,
    ServerTotal, Total, Totals, Value, Word,
};
use t3th3r_proto::v2::{
    self, DeviceFacts, Entry, Ingest, MAX_WHOLE, Reason, Snapshot, Status, Unit, WITHOUT_HISTORY,
    clean_name,
};

mod servers;

/// So long a machine is online after its newest sample or paused after its last word, and a reading counts
/// after its last value.
const CURRENT_MS: u64 = 5_000;
/// So long the hub waits for a machine before it is offline, also after a time in which it could not hear
/// it. A high level needs as much time with lower ones to be over.
const PATIENCE_MS: u64 = 60_000;
/// The hub shows once a second that it is awake. After so much time without that it was away for a moment,
/// because it hung or its computer slept.
const AWAY_MS: u64 = 2_500;
/// After so much time without that it has really slept, and nobody knows what the machines did meanwhile.
const SLEPT_MS: u64 = 15_000;
/// The fastest way of a request is the one of the last 5 to 10 minutes.
const WINDOW_MS: u64 = 300_000;
/// No request is on its way for longer, because the hub closes its connection first. Only one that
/// waits while the hub sleeps can take longer.
const MAX_LATE_MS: u64 = 60_000;
/// The database gets the hardware of a machine once in this time at most.
const WRITE_MS: u64 = 60_000;
/// The time between two sums of the energy.
const SUM_MS: u64 = 60_000;
/// A clock that is wrong by more is a problem.
const MAX_WRONG_MS: u64 = 60_000;
// A machine can send any text, and everybody gets the answer again each second. With these limits,
// `MAX_SERIES`, ten programs and the limits of the format for servers and models one machine adds 80 KB at most.
// A PC with 16 GPUs needs less than half of that.
/// The most GPUs of one machine. A snapshot can have twice as many.
const MAX_GPUS: usize = 32;
/// The longest text, such as the name of a processor, in bytes of the JSON.
const MAX_TEXT: usize = 128;
/// The longest source, reason or key of a GPU. The longest known one has 19 bytes.
const MAX_WORD: usize = 32;

const ONLINE: &str = "online";
const STALE: &str = "stale";
const OFFLINE: &str = "offline";
const PAUSED: &str = "paused";
/// The metrics that make an alert while they are high, and its kind.
const LEVELS: [(&str, &str); 2] = [
    ("thermal_state", "heat"),
    ("memory_pressure", "memory_pressure"),
];
/// The kind of the alert for the model servers that somebody has added.
const SERVER_DOWN: &str = "server_down";
pub(crate) const MEASURED: &str = "measured";
const ESTIMATED: &str = "estimated";
const UNAVAILABLE: &str = "unavailable";
/// No snapshot has this unit.
const WATT_HOURS: &str = "watt_hours";

/// Both clocks of the hub at one moment.
#[derive(Clone, Copy, Debug)]
pub struct Now {
    /// The time of day. Somebody can set it, so no age comes from it.
    pub unix_ms: u64,
    /// The time since the hub computer started, with sleep. An `Instant` would leave out the sleep
    /// of a Mac.
    pub boot_ms: u64,
}

impl Now {
    fn since(self, earlier: Self) -> u64 {
        self.boot_ms.saturating_sub(earlier.boot_ms)
    }
}

/// How old something was when its request arrived.
#[derive(Clone, Copy)]
struct Age {
    arrived: Now,
    ms: u64,
}

impl Age {
    /// Also at a time before the request arrived.
    fn at(self, now: Now) -> u64 {
        (now.boot_ms + self.ms).saturating_sub(self.arrived.boot_ms)
    }

    fn is_current(self, now: Now) -> bool {
        self.at(now) < CURRENT_MS
    }

    /// The age of a part of the sample with this age. Both times are of the machine, so it does not matter
    /// whether its clock is right. No part is younger than its sample.
    fn of_part(self, taken_at_unix_ms: u64, at_unix_ms: u64) -> Self {
        Self {
            ms: self.ms + taken_at_unix_ms.saturating_sub(at_unix_ms),
            ..self
        }
    }

    /// When it was, by the clock of the hub. This number stays the same from one answer to the next, unless
    /// somebody has set that clock.
    fn unix_ms(self, now: Now) -> u64 {
        let noted = self.arrived.unix_ms.saturating_sub(self.ms);
        let counted = now.unix_ms.saturating_sub(self.at(now));
        // Two clocks are never equally fast, so a small difference is no news. But no time is later than now.
        if noted > now.unix_ms || noted.abs_diff(counted) > MAX_WRONG_MS {
            counted
        } else {
            noted
        }
    }
}

/// A machine with a token, as the database knows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Known {
    /// Its row.
    pub node: i64,
    pub id: String,
    pub name: String,
    /// Its hardware as JSON.
    pub facts: Option<String>,
    /// The end of its newest step.
    pub last_seen_ms: Option<u64>,
    /// Paired with `--may-sleep`, so nobody has to know when it is away.
    pub may_sleep: bool,
}

/// All machines with a token, in the order of their first pairing.
pub fn known(db: &Connection) -> rusqlite::Result<Vec<Known>> {
    let mut query = db.prepare(
        "SELECT id, node_id, name, facts, may_sleep,
           (SELECT first_ms + last_boot_ms - first_boot_ms FROM buckets
            WHERE node = nodes.id ORDER BY first_ms DESC LIMIT 1)
         FROM nodes WHERE id IN (SELECT node FROM credentials WHERE role = 'machine') ORDER BY id",
    )?;
    let rows = query.query_map([], |row| {
        let last_seen_ms: Option<i64> = row.get(5)?;
        Ok(Known {
            node: row.get(0)?,
            id: row.get(1)?,
            name: row.get(2)?,
            facts: row.get(3)?,
            last_seen_ms: last_seen_ms.and_then(|ms| ms.try_into().ok()),
            may_sleep: row.get(4)?,
        })
    })?;
    rows.collect()
}

pub fn write_facts(db: &Connection, node: i64, facts: &str) -> rusqlite::Result<()> {
    let update = "UPDATE nodes SET facts = ?1 WHERE id = ?2";
    db.execute(update, params![facts, node]).map(|_| ())
}

/// All machines with a token.
pub struct Fleet {
    /// When the hub last showed that it is awake.
    looked: Now,
    machines: Vec<Machine>,
    /// None until the first sum, and after one that failed.
    today: Option<Today>,
}

impl Fleet {
    pub fn new(now: Now) -> Self {
        Self {
            looked: now,
            machines: Vec::new(),
            today: None,
        }
    }

    /// Gives the machines another minute if the hub itself was away. Call it before `devices`, because the
    /// first question after a sleep can come before the first `beat`. Then all of them would look offline.
    pub fn notice(&mut self, now: Now) {
        let away_ms = now.since(self.looked);
        if away_ms <= AWAY_MS {
            return;
        }
        for machine in &mut self.machines {
            // After a short time one that was silent before gets nothing. Otherwise a hub that hangs again
            // and again would never find a machine that is off.
            let word = machine.last_word();
            let was_here = word.is_some_and(|word| word.is_current(self.looked));
            if was_here || away_ms > SLEPT_MS {
                machine.can_be_heard = now;
            }
        }
    }

    /// The hub is awake and can take samples. It calls this once a second.
    pub fn beat(&mut self, now: Now) {
        self.notice(now);
        self.looked = now;
    }

    /// Takes over which machines are paired. The hub calls it every 5 seconds and after a pairing.
    pub fn look(&mut self, now: Now, known: Vec<Known>) {
        self.notice(now);
        self.looked = now;
        let old = self.machines.drain(..);
        let mut old: HashMap<_, _> = old.map(|one| (one.known.node, one)).collect();
        let machine = |known: Known| match old.remove(&known.node) {
            Some(mut machine) => {
                machine.known.name = known.name;
                machine.known.may_sleep = known.may_sleep;
                machine
            }
            None => Machine::new(known, now),
        };
        self.machines = known.into_iter().map(machine).collect();
    }

    /// Takes the newest sample of a machine. `arrived` is when the header of its request came.
    pub fn take(&mut self, node: i64, arrived: Now, ingest: &Ingest) {
        if let Some(machine) = self.machine(node) {
            machine.take(arrived, ingest);
        }
    }

    /// The machine with this name has a new token. Its old one can have stopped long before.
    pub fn paired(&mut self, name: &str, now: Now) {
        let mut machines = self.machines.iter_mut();
        if let Some(machine) = machines.find(|one| one.known.name == name) {
            machine.can_be_heard = now;
        }
    }

    /// The hub could not store what the machine sent. The agent then waits before it sends again.
    pub fn not_stored(&mut self, node: i64, now: Now) {
        if let Some(machine) = self.machine(node) {
            machine.can_be_heard = now;
        }
    }

    /// The machine has sent a snapshot in another format.
    pub fn other_version(&mut self, node: i64) {
        if let Some(machine) = self.machine(node) {
            machine.has_other_version = true;
        }
    }

    /// The hardware of a machine, if the database does not have it yet. Once a minute at most.
    pub fn new_facts(&mut self, node: i64, now: Now) -> Option<String> {
        self.machine(node)?.new_facts(now)
    }

    /// The database has these facts now.
    pub fn facts_written(&mut self, node: i64, facts: String) {
        if let Some(machine) = self.machine(node) {
            machine.known.facts = Some(facts);
        }
    }

    /// Whether it is time for another sum of the energy.
    pub fn needs_sum(&self, now: Now) -> bool {
        let is_good = |today: &Today| today.day.has(now.unix_ms) && now.since(today.at) < SUM_MS;
        !self.today.as_ref().is_some_and(is_good)
    }

    /// The rows of all machines in the database.
    pub fn nodes(&self) -> Vec<i64> {
        self.machines.iter().map(|one| one.known.node).collect()
    }

    /// Takes the newest sum of the energy.
    pub fn set_today(&mut self, today: Option<Today>) {
        self.today = today;
    }

    fn machine(&mut self, node: i64) -> Option<&mut Machine> {
        self.machines.iter_mut().find(|one| one.known.node == node)
    }

    /// What the answer to this question needs from here. None if no machine has this ID.
    pub fn latest(&self, now: Now, question: &Question) -> Option<Latest> {
        let mut machines = self.machines.iter();
        let machine = machines.find(|one| one.known.id == question.device)?;
        let newest = machine.newest.as_ref();
        let recent = question.has_seconds().then_some(&machine.recent);
        let way = machine.way.as_ref().filter(|_| question.has_seconds());
        Some(Latest {
            node: machine.known.node,
            is_online: newest.is_some_and(|newest| newest.age.is_current(now)),
            first_ms: machine.recent.first(now),
            began_ms: way.map(|way| now.unix_ms as i64 - now.boot_ms as i64 + way.fastest()),
            samples: recent.map_or(Vec::new(), |recent| recent.samples(now)),
            values: recent.map_or(Vec::new(), |recent| recent.values(now, &question.sources())),
        })
    }

    /// None after midnight until the next sum. The one of yesterday must not look like today's.
    fn energy_today(&self, machine: &Machine, now: Now) -> Option<Energy> {
        let today = self.today.as_ref();
        let today = today.filter(|today| today.day.has(now.unix_ms))?;
        let used = today.machines.get(&machine.known.node)?;
        Some(Energy {
            value: rounded(Value::Real(used.watt_hours)),
            unit: WATT_HOURS.into(),
            status: status(used.is_estimated),
            age_ms: now.since(today.at),
            sources: used.sources.iter().cloned().collect(),
            since_ms: today.day.from_ms,
            covered_ms: used.covered_ms,
            scope: used.scope.into(),
        })
    }

    /// The answer for everybody who may read.
    pub fn devices(&self, now: Now) -> Devices {
        let device = |one: &Machine| one.device(now, self.energy_today(one, now));
        let devices: Vec<_> = self.machines.iter().map(device).collect();
        let count = |state| devices.iter().filter(|one| one.state == state).count() as u64;
        let both = self.machines.iter().zip(&devices);
        let alerts = both.flat_map(|(one, device)| one.alerts(now, device));
        Devices {
            now_ms: now.unix_ms,
            hub_version: env!("CARGO_PKG_VERSION").into(),
            machines: Machines {
                online: count(ONLINE),
                stale: count(STALE),
                offline: count(OFFLINE),
                paused: count(PAUSED),
            },
            totals: totals(&devices),
            // After midnight the one of yesterday stays until the next sum, or there would be none for a moment
            // every night.
            price: self.today.as_ref().and_then(|today| today.price.clone()),
            alerts: alerts.collect(),
            devices,
        }
    }
}

/// What stays true while a machine is off. The database holds it as JSON.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Hardware {
    agent_version: Option<String>,
    platform: Option<Word>,
    facts: Facts,
    metrics: BTreeMap<Word, Metric>,
    gpus: Vec<Gpu>,
}

fn is_hardware(metric: &str) -> bool {
    WITHOUT_HISTORY.contains(&metric) && metric != "uptime"
}

struct Machine {
    known: Known,
    /// Since when the hub can hear it without a break of its own. Its silence before that says nothing.
    can_be_heard: Now,
    hardware: Hardware,
    /// The end of its newest step in the database when the hub got to know it. None if nobody knows it.
    seen_before: Option<Age>,
    newest: Option<Sample>,
    /// The last word of an agent in a pause. None as soon as there is a new sample.
    paused: Option<Age>,
    /// In the order of `LEVELS`. None if nobody knows the level, also in a pause.
    levels: [Option<Level>; LEVELS.len()],
    /// The model servers that somebody has added. None in a pause.
    down: Down,
    recent: Recent,
    way: Option<Way>,
    has_other_version: bool,
    /// When somebody last got the hardware for the database.
    facts_given: Option<Now>,
}

/// The newest sample, with what its run said before.
struct Sample {
    run_id: String,
    seq: u64,
    /// The boot clock of the machine in the request.
    sent_boot_ms: u64,
    age: Age,
    has_wrong_clock: bool,
    /// When each GPU was in a sample.
    gpus: BTreeMap<String, Age>,
    readings: BTreeMap<Key, Reading>,
    /// The watts that had a value in this run.
    powers: BTreeSet<Key>,
    /// Only from this sample. One without a list ends the one before. The names in it are private, so
    /// they are only here and in the answer.
    programs: Option<(Programs, Age)>,
    /// The same for the model servers.
    servers: Option<Seen>,
}

/// The key of the GPU and the metric. A metric of the whole machine has no GPU.
type Key = (Option<String>, &'static str);

/// One metric that changes.
struct Reading {
    last: Option<(Metric, Age)>,
    /// Whether the last value is from the newest sample.
    is_newest: bool,
    /// What the newest sample has instead of a value.
    failure: Option<(Metric, Age)>,
}

impl Reading {
    /// One failed read is no news, so the last value stays for a while.
    fn at(&self, now: Now) -> Option<Metric> {
        let last = self.last.as_ref();
        let last = last.filter(|(_, age)| self.is_newest || age.is_current(now));
        let (metric, age) = last.or(self.failure.as_ref())?;
        Some(Metric {
            value: metric.value.map(rounded),
            age_ms: Some(age.at(now).min(MAX_WHOLE)),
            ..metric.clone()
        })
    }

    fn is_current(&self, now: Now) -> bool {
        let mut both = [&self.last, &self.failure].into_iter().flatten();
        both.any(|(_, age)| age.is_current(now))
    }
}

/// A metric that is an alert while it is high.
#[derive(Clone, Copy)]
struct Level {
    /// The last sample that had a value for it. A failed read says nothing.
    last: Age,
    high: Option<High>,
}

#[derive(Clone, Copy)]
struct High {
    /// The first high sample. None if it can have begun before.
    since: Option<Age>,
    /// The first lower sample after the last high one.
    lower: Option<Age>,
}

impl Level {
    /// After so much time nobody knows whether it is still true. The machine is off, the hub slept, or each
    /// read fails.
    fn is_known(&self, now: Now) -> bool {
        self.last.at(now) < PATIENCE_MS
    }

    /// The level after another sample of this age.
    fn next(before: Option<Self>, age: Age, is_high: bool) -> Self {
        let before = before.filter(|before| before.is_known(age.arrived));
        let high = match (before, is_high) {
            (None, true) => Some(High {
                since: None,
                lower: None,
            }),
            (None, false) => None,
            (Some(before), true) => Some(High {
                since: before.high.map_or(Some(age), |high| high.since),
                lower: None,
            }),
            (Some(before), false) => before.high.and_then(|high| {
                let lower = high.lower.unwrap_or(age);
                let is_over = lower.at(age.arrived) >= age.ms + PATIENCE_MS;
                let lower = Some(lower);
                (!is_over).then_some(High { lower, ..high })
            }),
        };
        Self { last: age, high }
    }
}

impl Machine {
    fn new(known: Known, now: Now) -> Self {
        // Another version of the hub can have written them in another way.
        let read = |facts: &String| serde_json::from_str(facts).ok();
        // Somebody can have set the clock back since. Then the step would be later than now.
        let seen_ms = known.last_seen_ms;
        let seen_ago = seen_ms.and_then(|ms| now.unix_ms.checked_sub(ms));
        Self {
            hardware: known.facts.as_ref().and_then(read).unwrap_or_default(),
            known,
            can_be_heard: now,
            seen_before: seen_ago.map(|ms| Age { arrived: now, ms }),
            newest: None,
            paused: None,
            levels: [None; LEVELS.len()],
            down: Down::default(),
            recent: Recent::default(),
            way: None,
            has_other_version: false,
            facts_given: None,
        }
    }

    fn take(&mut self, arrived: Now, ingest: &Ingest) {
        let live = &ingest.live;
        let clocks = [
            ingest.sent_at_unix_ms,
            ingest.sent_boot_ms,
            live.taken_at_unix_ms,
            live.boot_ms,
            live.awake_ms,
        ];
        if clocks.iter().any(|clock| *clock > MAX_WHOLE) {
            return;
        }
        let run_id = cut(&live.run_id, MAX_TEXT);
        // In a pause the same sample comes again and again. Then the later request counts.
        let this = (live.seq, ingest.sent_boot_ms);
        let is_newer =
            |newest: &Sample| newest.run_id == run_id && (newest.seq, newest.sent_boot_ms) > this;
        if self.newest.as_ref().is_some_and(is_newer) {
            return;
        }

        let first = Way::new(arrived, ingest.sent_boot_ms);
        let way = self.way.get_or_insert(first);
        let late = way.late(arrived, ingest.sent_boot_ms);
        let age = Age {
            arrived,
            ms: late + ingest.sent_boot_ms.saturating_sub(live.boot_ms),
        };
        let sent = arrived.unix_ms.saturating_sub(late);
        // The agent reads it once in each run, and it does not change. So a failed read says nothing.
        let mut facts = facts(&live.device);
        let old = &mut self.hardware.facts.form_factor;
        facts.form_factor = facts.form_factor.or_else(|| old.take());
        // What the same run said before. It says nothing about another one.
        let (mut known, mut before, mut seen, powers) = match self.newest.take() {
            Some(old) if old.run_id == run_id => {
                let known = mem::take(&mut self.hardware);
                (known, old.readings, old.gpus, old.powers)
            }
            _ => Default::default(),
        };
        let mut sample = Sample {
            run_id,
            seq: live.seq,
            sent_boot_ms: ingest.sent_boot_ms,
            age,
            has_wrong_clock: sent.abs_diff(ingest.sent_at_unix_ms) > MAX_WRONG_MS,
            gpus: BTreeMap::new(),
            readings: BTreeMap::new(),
            powers,
            programs: programs(live, age),
            servers: Seen::of(live, age),
        };
        let mut hardware = Hardware {
            agent_version: Some(cut(&live.agent_version, MAX_TEXT)),
            platform: Some(word(live.platform)),
            facts,
            ..Hardware::default()
        };
        let taken = live.taken_at_unix_ms;
        let own = live.metrics.entries();
        hardware.metrics = sample.add(None, own, taken, known.metrics, &mut before);
        for gpu in live.gpus.iter().take(MAX_GPUS) {
            let key = cut(&gpu.key, MAX_WORD);
            // Nobody can say which of two with one key is right.
            if sample.gpus.contains_key(&key) {
                continue;
            }
            sample.gpus.insert(key.clone(), age);
            let same = known.gpus.iter_mut().find(|known| known.key == key);
            let same = same.map(|known| mem::take(&mut known.metrics));
            let (own, same) = (gpu.metrics.entries(), same.unwrap_or_default());
            hardware.gpus.push(Gpu {
                metrics: sample.add(Some(&key), own, taken, same, &mut before),
                name: fact(&gpu.name),
                key,
            });
        }
        // Windows can lose the list of GPUs for one sample, and a reading with it.
        for gpu in known.gpus {
            if hardware.gpus.len() < MAX_GPUS
                && !sample.gpus.contains_key(&gpu.key)
                && let Some(age) = seen.remove(&gpu.key)
                && age.is_current(arrived)
            {
                sample.gpus.insert(gpu.key.clone(), age);
                hardware.gpus.push(gpu);
            }
        }
        hardware.gpus.sort_by(|a, b| a.key.cmp(&b.key));
        for (key, mut reading) in before {
            if reading.is_current(arrived) && sample.readings.len() < MAX_SERIES {
                reading.is_newest = false;
                sample.readings.insert(key, reading);
            }
        }

        // If the request is later than any can be, nobody knows when its sample was. A chart must not show
        // it at a wrong time.
        if late <= MAX_LATE_MS
            && let Some(at_ms) = arrived.boot_ms.checked_sub(age.ms)
        {
            self.recent.add(at_ms, sample.values());
        }
        self.paused = ingest.paused.then_some(Age { arrived, ms: late });
        for (level, (metric, _)) in self.levels.iter_mut().zip(LEVELS) {
            if ingest.paused {
                *level = None;
            } else if let Some(is_high) = sample.is_high(metric) {
                *level = Some(Level::next(*level, age, is_high));
            }
        }
        if ingest.paused {
            self.down = Down::default();
        } else {
            self.down.add(live, age);
        }
        self.hardware = hardware;
        self.newest = Some(sample);
        self.has_other_version = false;
    }

    fn new_facts(&mut self, now: Now) -> Option<String> {
        // What came out of the database does not have to go back.
        self.newest.as_ref()?;
        let facts = serde_json::to_string(&self.hardware).expect("the hardware is plain JSON");
        let is_early = |given| now.since(given) < WRITE_MS;
        if self.known.facts.as_ref() == Some(&facts) || self.facts_given.is_some_and(is_early) {
            return None;
        }
        self.facts_given = Some(now);
        Some(facts)
    }

    /// How old the last sign of the agent is. In a pause that is no sample.
    fn last_word(&self) -> Option<Age> {
        self.paused.or(Some(self.newest.as_ref()?.age))
    }

    /// Whether it is too early to say that it is silent.
    fn has_time(&self, now: Now) -> bool {
        now.since(self.can_be_heard) < PATIENCE_MS
    }

    fn device(&self, now: Now, energy_today: Option<Energy>) -> Device {
        let is_paused = self.paused.is_some();
        let state = match self.last_word().map(|word| word.at(now)) {
            Some(..CURRENT_MS) if is_paused => PAUSED,
            Some(..CURRENT_MS) => ONLINE,
            Some(..PATIENCE_MS) => STALE,
            _ if self.has_time(now) => STALE,
            _ => OFFLINE,
        };
        let mut problems: Vec<Word> = Vec::new();
        if self.has_other_version {
            problems.push("unsupported_version".into());
        }
        if let Some(newest) = &self.newest
            && newest.has_wrong_clock
        {
            problems.push("wrong_clock".into());
        }
        let Hardware {
            agent_version,
            platform,
            facts,
            mut metrics,
            mut gpus,
        } = self.hardware.clone();
        let main_gpu = main_gpu(&gpus);
        let newest = self.newest.as_ref().map(|newest| newest.age);
        let last_seen = newest.or(self.seen_before);
        // The last values are from before the pause, however long that was.
        let live = self.newest.as_ref();
        let live = live.filter(|_| state != OFFLINE && !is_paused);
        if let Some(newest) = live {
            let memory = metrics.get("memory_total").and_then(|one| one.value);
            for ((gpu, name), reading) in &newest.readings {
                let list = match gpu {
                    None => Some(&mut metrics),
                    Some(key) => {
                        let mut gpus = gpus.iter_mut();
                        gpus.find(|gpu| gpu.key == *key).map(|gpu| &mut gpu.metrics)
                    }
                };
                if let Some(list) = list
                    && let Some(mut metric) = reading.at(now)
                {
                    let is_high = |value| is_high(name, value, memory);
                    metric.high = metric.value.is_some_and(is_high);
                    list.insert((*name).into(), metric);
                }
            }
        }
        Device {
            id: self.known.id.clone(),
            name: self.known.name.clone(),
            state: state.into(),
            last_seen_ms: last_seen.map(|age| age.unix_ms(now)),
            problems,
            agent_version,
            platform,
            facts,
            metrics,
            gpus,
            main_gpu,
            power: live.and_then(|newest| newest.power(now)),
            energy_today,
            programs: live.and_then(|newest| newest.programs(now)),
            servers: live.and_then(|newest| Some(newest.servers.as_ref()?.at(now))),
        }
    }

    /// `device` is the answer for this machine.
    fn alerts(&self, now: Now, device: &Device) -> Vec<Alert> {
        let alert = |kind: &Word, since_ms| Alert {
            kind: kind.clone(),
            device: device.id.clone(),
            since_ms,
            ports: Vec::new(),
        };
        let mut alerts = Vec::new();
        let form_factor = device.facts.form_factor.as_ref();
        let is_desktop = form_factor.is_some_and(|fact| fact.value == "desktop");
        let should_be_on = is_desktop && !self.known.may_sleep;
        // In a pause nobody expects a sample, so one lost message is no alert.
        let is_silent = device.state == OFFLINE || device.state == STALE && self.paused.is_none();
        if is_silent && should_be_on && !self.has_time(now) {
            // Its last sample is from before the pause, but the agent was here after that.
            let since_ms = self.paused.map(|word| word.unix_ms(now));
            alerts.push(alert(&device.state, since_ms.or(device.last_seen_ms)));
        }
        for (level, (_, kind)) in self.levels.iter().zip(LEVELS) {
            let level = level.filter(|level| level.is_known(now));
            if let Some(high) = level.and_then(|level| level.high) {
                let since_ms = high.since.map(|since| since.unix_ms(now));
                alerts.push(alert(&kind.into(), since_ms));
            }
        }
        if let Some((ports, since)) = self.down.at(now) {
            let since_ms = since.map(|since| since.unix_ms(now));
            alerts.push(Alert {
                ports,
                ..alert(&SERVER_DOWN.into(), since_ms)
            });
        }
        alerts
    }
}

impl Sample {
    fn programs(&self, now: Now) -> Option<Programs> {
        let (programs, age) = self.programs.as_ref()?;
        Some(Programs {
            age_ms: age.at(now).min(MAX_WHOLE),
            ..programs.clone()
        })
    }

    /// Whether this metric of the machine is high. None if this sample has no value for it.
    fn is_high(&self, metric: &'static str) -> Option<bool> {
        let reading = self.readings.get(&(None, metric));
        let (last, _) = reading.filter(|one| one.is_newest)?.last.as_ref()?;
        Some(is_high(metric, last.value?, None))
    }

    /// Adds the readings of the machine or of one GPU, and gives its hardware. `known` and `before`
    /// are what the same run said earlier.
    fn add(
        &mut self,
        gpu: Option<&str>,
        entries: Vec<Entry>,
        taken_at_unix_ms: u64,
        known: BTreeMap<Word, Metric>,
        before: &mut BTreeMap<Key, Reading>,
    ) -> BTreeMap<Word, Metric> {
        let mut hardware = known;
        for entry in entries {
            // No reader could use such a number, and sums of it could be infinite.
            let is_good = match entry.value {
                Ok((_, Value::Whole(value))) => value <= MAX_WHOLE,
                Ok((_, Value::Real(value))) => value.abs() <= MAX_NUMBER,
                Err(_) => true,
            };
            if !is_good || entry.at_unix_ms > MAX_WHOLE {
                continue;
            }
            let metric = metric(&entry);
            if is_hardware(entry.metric) {
                // It does not change, so a failed read says nothing about it. A default is an answer.
                let failed =
                    matches!(entry.value, Err(reason) if *reason != Reason::SYSTEM_DEFAULT);
                if !failed || !hardware.contains_key(entry.metric) {
                    hardware.insert(entry.metric.into(), metric);
                }
                continue;
            }
            if self.readings.len() >= MAX_SERIES {
                continue;
            }
            let key = (gpu.map(String::from), entry.metric);
            let age = self.age.of_part(taken_at_unix_ms, entry.at_unix_ms);
            let before = before.remove(&key);
            let is_newest = entry.value.is_ok();
            let (last, failure) = if is_newest {
                (Some((metric, age)), None)
            } else {
                (before.and_then(|before| before.last), Some((metric, age)))
            };
            if is_newest && POWERS.contains(&entry.metric) && self.powers.len() < MAX_SERIES {
                self.powers.insert(key.clone());
            }
            let reading = Reading {
                last,
                is_newest,
                failure,
            };
            self.readings.insert(key, reading);
        }
        hardware
    }

    /// The values that this sample has for the history, each with how much older than it. A value from an
    /// earlier sample, which stays after a failed read, is not in here.
    fn values(&self) -> impl Iterator<Item = (SeriesKey, u64, f64)> {
        let readings = self
            .readings
            .iter()
            .filter(|(_, reading)| reading.is_newest);
        readings.filter_map(|((gpu, name), reading)| {
            let (metric, age) = reading.last.as_ref()?;
            let key = SeriesKey {
                metric: name,
                gpu: gpu.clone(),
                source: metric.source.clone(),
                unit: metric.unit.clone(),
                status: metric.status.clone(),
            };
            let value = metric.value.filter(|_| !WITHOUT_HISTORY.contains(name))?;
            Some((key, age.ms - self.age.ms, real(value)))
        })
    }

    /// What the machine draws. A scope counts if this run had a value for it. So a failed reading never
    /// makes the watts smaller.
    fn power(&self, now: Now) -> Option<Power> {
        let has = |name: &str| self.powers.iter().any(|key| key.1 == name);
        let (scope, metrics) = power_scope(has);
        let parts = self.powers.iter().filter(|key| metrics.contains(&key.1));
        let part = |key: &Key| Sum::of(&self.readings.get(key)?.at(now)?);
        // One missing part is enough for no answer.
        let parts: Option<Vec<_>> = parts.map(part).collect();
        let sum = parts?.into_iter().reduce(Sum::plus)?;
        let is_estimated = sum.is_estimated || scope != "machine";
        Some(Power {
            value: sum.value,
            unit: word(Unit::Watts),
            status: status(is_estimated),
            age_ms: sum.age_ms.unwrap_or_default(),
            sources: sum.sources.into_iter().collect(),
            scope: scope.into(),
        })
    }
}

const SYSTEM: &str = "system_power";
const CHIP: &str = "chip_power";
const PROCESSOR: &str = "processor_power";
const BOARD: &str = "board_power";

/// Everything that the watts of a machine can come from.
pub(crate) const POWERS: [&str; 4] = [SYSTEM, CHIP, PROCESSOR, BOARD];

/// What the watts of a machine contain, and the metrics to add for them. The first one that fits is
/// used, because each one contains the next.
pub(crate) fn power_scope(has: impl Fn(&str) -> bool) -> (&'static str, &'static [&'static str]) {
    if has(SYSTEM) {
        ("machine", &[SYSTEM])
    } else if has(CHIP) {
        ("chip", &[CHIP])
    } else {
        match (has(PROCESSOR), has(BOARD)) {
            (true, true) => ("processor_and_gpus", &[PROCESSOR, BOARD]),
            (true, false) => ("processor", &[PROCESSOR]),
            _ => ("gpus", &[BOARD]),
        }
    }
}

/// How long the requests of a machine are on their way, compared with the fastest one. Each number
/// is the boot clock of the hub minus that of the machine, so only their differences say something.
struct Way {
    since: Now,
    /// The lowest number since then, and the one of the time before.
    lowest: [i64; 2],
    /// The number of the last request, and the boot clock of the machine in it.
    last: (i64, u64),
}

impl Way {
    fn new(arrived: Now, sent_ms: u64) -> Self {
        let number = arrived.boot_ms as i64 - sent_ms as i64;
        Self {
            since: arrived,
            lowest: [number; 2],
            last: (number, sent_ms),
        }
    }

    /// Where the boot clock of the machine began, by the one of the hub.
    fn fastest(&self) -> i64 {
        let [current, before] = self.lowest;
        current.min(before)
    }

    /// How much later than the fastest one this request is.
    fn late(&mut self, arrived: Now, sent_ms: u64) -> u64 {
        let number = arrived.boot_ms as i64 - sent_ms as i64;
        let (last, last_sent_ms) = mem::replace(&mut self.last, (number, sent_ms));
        let late = (number - self.fastest()).max(0) as u64;
        let [current, _] = self.lowest;
        if late > MAX_LATE_MS {
            // Its boot clock went back, so the machine itself has started again. It did that after it
            // sent the last request, which took a minute at most. Otherwise this is an older one.
            let last_arrived = last + last_sent_ms as i64;
            let is_after_last = number + MAX_LATE_MS as i64 >= last_arrived;
            let has_started = sent_ms < last_sent_ms && is_after_last;
            // Two in a row that agree are no accident.
            let is_normal = number.abs_diff(last) < CURRENT_MS;
            if !has_started && !is_normal {
                // It has waited while the hub slept.
                return late;
            }
            let normal = if has_started {
                number
            } else {
                number.min(last)
            };
            self.since = arrived;
            self.lowest = [normal; 2];
            return (number - normal) as u64;
        }
        let age = arrived.since(self.since);
        if age >= 2 * WINDOW_MS {
            // Two boot clocks are not equally fast, so the old numbers count for the last time.
            self.since = arrived;
            self.lowest = [number; 2];
        } else if age >= WINDOW_MS {
            self.since = arrived;
            self.lowest = [number, current];
        } else {
            self.lowest[0] = current.min(number);
        }
        late
    }
}

/// Readings that are added up.
struct Sum {
    value: Value,
    is_estimated: bool,
    age_ms: Option<u64>,
    sources: BTreeSet<Word>,
}

impl Sum {
    /// None if there is no value.
    fn of(metric: &Metric) -> Option<Self> {
        Some(Self {
            value: metric.value?,
            is_estimated: metric.status != MEASURED,
            age_ms: metric.age_ms,
            sources: once(metric.source.clone()).collect(),
        })
    }

    fn plus(mut self, other: Self) -> Self {
        self.value = match (self.value, other.value) {
            (Value::Whole(a), Value::Whole(b)) => Value::Whole((a + b).min(MAX_WHOLE)),
            (a, b) => rounded(Value::Real(real(a) + real(b))),
        };
        self.is_estimated |= other.is_estimated;
        self.age_ms = self.age_ms.max(other.age_ms);
        self.sources.extend(other.sources);
        self
    }
}

fn totals(devices: &[Device]) -> Totals {
    let of = |name| move |device: &Device| device.metrics.get(name).and_then(Sum::of);
    let of_gpus = |name| {
        move |device: &Device| -> Vec<Sum> {
            let metrics = device.gpus.iter().filter_map(|gpu| gpu.metrics.get(name));
            metrics.filter_map(Sum::of).collect()
        }
    };
    let power = |device: &Device| {
        let power = device.power.as_ref()?;
        Some(Sum {
            value: power.value,
            is_estimated: power.status != MEASURED,
            age_ms: Some(power.age_ms),
            sources: power.sources.iter().cloned().collect(),
        })
    };
    let other_gpus = |device: &Device| {
        let is_mac = device.platform.as_deref() == Some("macos");
        of("gpu_count")(device).filter(|_| !is_mac)
    };
    let online = devices.iter().filter(|device| device.state == ONLINE);
    let lists = online.filter_map(|device| device.servers.as_ref());
    let lists = lists.filter(|servers| servers.status == MEASURED);
    Totals {
        power: total(devices, Unit::Watts, power),
        energy_today: total_energy(devices),
        cpu_cores: total(devices, Unit::Count, of("cpu_physical_cores")),
        apple_gpu_cores: total(devices, Unit::Count, of_gpus("cores")),
        other_gpus: total(devices, Unit::Count, other_gpus),
        vram: total(devices, Unit::Bytes, of_gpus("vram_total")),
        memory: total(devices, Unit::Bytes, of("memory_total")),
        servers: Some(ServerTotal {
            machines: lists.clone().count() as u64,
            sum: servers::sum(lists.flat_map(|servers| &servers.list)),
        }),
    }
}

/// Adds up what the machines have that are on. `parts` are those of one machine.
fn total<P: IntoIterator<Item = Sum>>(
    devices: &[Device],
    unit: Unit,
    parts: impl Fn(&Device) -> P,
) -> Option<Total> {
    let online = devices.iter().filter(|device| device.state == ONLINE);
    let sums = online.filter_map(|device| parts(device).into_iter().reduce(Sum::plus));
    total_of(sums, word(unit))
}

/// Also of the machines that are off now, because they have used it.
fn total_energy(devices: &[Device]) -> Option<Total> {
    let all = devices.iter().filter_map(|one| one.energy_today.as_ref());
    let since_ms = all.clone().next()?.since_ms;
    let sums = all.map(|energy| Sum {
        value: energy.value,
        is_estimated: energy.status != MEASURED,
        age_ms: Some(energy.age_ms),
        sources: energy.sources.iter().cloned().collect(),
    });
    Some(Total {
        since_ms: Some(since_ms),
        ..total_of(sums, WATT_HOURS.into())?
    })
}

/// `sums` has one for each machine.
fn total_of(sums: impl Iterator<Item = Sum>, unit: Word) -> Option<Total> {
    let sums: Vec<_> = sums.collect();
    let machines = sums.len() as u64;
    let sum = sums.into_iter().reduce(Sum::plus)?;
    Some(Total {
        value: sum.value,
        unit,
        status: status(sum.is_estimated),
        age_ms: sum.age_ms,
        sources: sum.sources.into_iter().collect(),
        machines,
        since_ms: None,
    })
}

/// The GPU with the most memory of its own. Not the busiest one, so that its lines never jump to
/// another. The key decides between two with the same memory.
fn main_gpu(gpus: &[Gpu]) -> Option<String> {
    let memory = |gpu: &Gpu| match gpu.metrics.get("vram_total")?.value? {
        Value::Whole(bytes) => Some(bytes),
        Value::Real(_) => None,
    };
    let size = |gpu: &&Gpu| (memory(gpu).unwrap_or(0), Reverse(gpu.key.clone()));
    Some(gpus.iter().max_by_key(size)?.key.clone())
}

/// Whether somebody should look at this value. It is the one that the reader sees.
fn is_high(metric: &str, value: Value, memory_total: Option<Value>) -> bool {
    match (metric, value) {
        ("cpu_usage", Value::Real(percent)) => percent >= 90.0,
        // Of a GPU in a PC.
        ("temperature", Value::Real(celsius)) => celsius >= 85.0,
        ("thermal_state" | "memory_pressure", Value::Whole(level)) => level >= 2,
        ("memory_used", Value::Whole(used)) => {
            matches!(memory_total, Some(Value::Whole(total)) if used * 10 >= total * 9)
        }
        _ => false,
    }
}

pub(crate) fn real(value: Value) -> f64 {
    match value {
        Value::Whole(value) => value as f64,
        Value::Real(value) => value,
    }
}

/// With two decimals at most.
pub(crate) fn rounded(value: Value) -> Value {
    match value {
        Value::Whole(value) => Value::Whole(value),
        Value::Real(value) => Value::Real((value * 100.0).round() / 100.0),
    }
}

fn metric(entry: &Entry) -> Metric {
    let (status, value, reason) = match entry.value {
        Ok((is, value)) => (status(is == Status::Estimated), Some(value), None),
        Err(reason) => (UNAVAILABLE.into(), None, Some(word(reason))),
    };
    Metric {
        status,
        value,
        reason,
        unit: word(entry.unit),
        source: word(entry.source),
        age_ms: None,
        high: false,
    }
}

/// The list of a sample of this age. None if there is no list, or if its times cannot be true. The reader of
/// the request has cut the lists and the names already.
fn programs(live: &Snapshot, age: Age) -> Option<(Programs, Age)> {
    let (at_unix_ms, programs) = match live.programs.as_ref()? {
        v2::Programs::Measured {
            source,
            scope,
            window_start_unix_ms,
            observed_at_unix_ms,
            by_cpu,
            by_memory,
        } => {
            let window_ms = observed_at_unix_ms.checked_sub(*window_start_unix_ms)?;
            let programs = Programs {
                status: MEASURED.into(),
                reason: None,
                source: visible(source),
                scope: Some(visible(scope)),
                age_ms: 0,
                window_ms: Some(window_ms),
                by_cpu: by_cpu.clone(),
                by_memory: by_memory.clone(),
            };
            (*observed_at_unix_ms, programs)
        }
        v2::Programs::Unavailable {
            source,
            attempted_at_unix_ms,
            reason,
        } => {
            let programs = Programs {
                status: UNAVAILABLE.into(),
                reason: Some(visible(reason)),
                source: visible(source),
                scope: None,
                age_ms: 0,
                window_ms: None,
                by_cpu: Vec::new(),
                by_memory: Vec::new(),
            };
            (*attempted_at_unix_ms, programs)
        }
    };
    let age = age.of_part(live.taken_at_unix_ms, at_unix_ms);
    (at_unix_ms <= MAX_WHOLE).then_some((programs, age))
}

fn status(is_estimated: bool) -> Word {
    if is_estimated { ESTIMATED } else { MEASURED }.into()
}

fn facts(device: &DeviceFacts) -> Facts {
    Facts {
        os_version: fact(&device.os_version),
        model: fact(&device.model),
        cpu_name: fact(&device.cpu_name),
        form_factor: fact(&device.form_factor),
    }
}

fn fact<T: Display>(fact: &Option<v2::Fact<T>>) -> Option<Fact> {
    let fact = fact.as_ref()?;
    Some(Fact {
        value: cut(&fact.value.to_string(), MAX_TEXT),
        source: word(&fact.source),
    })
}

pub(crate) fn word(text: impl Display) -> Word {
    cut(&text.to_string(), MAX_WORD).into()
}

/// The same without letters that nobody can see, for a text that the reader of the request does not check.
fn visible(text: impl Display) -> Word {
    word(clean_name(&text.to_string()).unwrap_or_default())
}

/// The beginning of a text that needs so many bytes in JSON at most. Control characters need six bytes
/// each and say nothing, so they are left out.
fn cut(text: &str, mut bytes: usize) -> String {
    let fits = |letter: &char| {
        let size = match letter {
            '"' | '\\' => 2,
            _ => letter.len_utf8(),
        };
        let left = bytes.checked_sub(size);
        bytes = left.unwrap_or(0);
        left.is_some()
    };
    let letters = text.chars().filter(|letter| !letter.is_control());
    letters.take_while(fits).collect()
}

//! What a terminal shows of an answer of the hub, by the rules of the page.

use super::card::{self, Card};
use super::models::{self, Models};
use super::totals::{Sum, totals};
use super::words;
use std::borrow::Cow;
use std::collections::BTreeMap;
use t3th3r_proto::api::{self, Device, Devices, Metric, Price, Total, Totals, Value};

/// All machines in the order of the hub.
pub struct Fleet {
    pub machines: Vec<Machine>,
    /// The most important one first.
    pub alerts: Vec<Alert>,
    pub sums: Sums,
    /// All sums of the page, for the live view.
    pub totals: [Sum; 7],
    /// How many models are loaded on all machines: "3", "3+" or "no". Empty if nobody can say it, and None if no machine
    /// has a model server.
    pub loaded: Option<String>,
}

pub fn fleet(all: &Devices) -> Fleet {
    let machine = |device: &Device| {
        let readings = readings(device, all.price.as_ref());
        Machine {
            id: device.id.clone(),
            name: words::name(&device.name),
            state: state(device, all.now_ms),
            has_alert: all.alerts.iter().any(|alert| alert.device == device.id),
            seen_ms: device.last_seen_ms,
            card: card::card(device, &readings, &all.alerts, all.now_ms),
            readings,
            models: Models::new(device, all.now_ms, all.totals.servers.is_none()),
        }
    };
    Fleet {
        machines: all.devices.iter().map(machine).collect(),
        alerts: alerts(all),
        sums: sums(all),
        totals: totals(all),
        loaded: loaded(all),
    }
}

fn loaded(all: &Devices) -> Option<String> {
    let (servers, machines) = (all.totals.servers.as_ref()?, &all.machines);
    let lists = all.devices.iter().filter_map(|one| one.servers.as_ref());
    let mut list = lists.flat_map(|servers| &servers.list);
    list.find(|one| models::is_server(one))?;
    let Some(mut count) = servers.sum.models else {
        return Some(String::new());
    };
    // The sum has nothing of a machine that is stale, and its models stand on the screen too.
    let is_all = machines.stale == 0 && servers.machines == machines.online;
    count.at_least |= !is_all;
    Some(match count.value {
        0 if is_all => "no".into(),
        0 => String::new(),
        _ => models::least(Some(&count)),
    })
}

pub struct Machine {
    pub id: String,
    pub name: String,
    pub state: State,
    pub has_alert: bool,
    /// When the hub has last heard it.
    pub seen_ms: Option<u64>,
    pub readings: Readings,
    /// The same and more, for the live view.
    pub card: Card,
    /// None if it says nothing now.
    pub models: Option<Models>,
}

impl Machine {
    pub fn is_online(&self) -> bool {
        self.state.sign == Sign::Online
    }
}

/// The shape before a machine. The page draws the same ones.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sign {
    Online,
    Stale,
    Paused,
    Offline,
    /// Somebody has to do something.
    Look,
    Unknown,
}

pub struct State {
    pub sign: Sign,
    pub word: String,
    /// How long ago the hub has heard it, if that belongs to the word.
    pub age: Option<String>,
    /// Since when it is silent, to put it behind the word. None if this computer cannot say the time.
    pub silent: Option<String>,
}

impl State {
    /// Such as "stale 22 s".
    pub fn text(&self) -> String {
        match &self.age {
            Some(age) => format!("{} {age}", self.word),
            None => self.word.clone(),
        }
    }
}

fn state(device: &Device, now_ms: u64) -> State {
    let is = |sign, word: &str, age| State {
        sign,
        word: word.into(),
        age,
        silent: None,
    };
    let time = |ms| words::clock(ms, now_ms);
    let since = || {
        let time = device.last_seen_ms.and_then(time);
        time.map_or(String::new(), |time| format!(" since {time}"))
    };
    let is_silent = |sign, word| State {
        silent: match device.last_seen_ms {
            None => Some(", never seen".into()),
            Some(ms) => time(ms).map(|time| format!(", last seen {time}")),
        },
        ..is(sign, word, None)
    };
    if device
        .problems
        .iter()
        .any(|problem| problem == "unsupported_version")
    {
        let mut state = is_silent(Sign::Look, "update needed");
        if device.state == "paused" {
            state.silent = Some(format!(", paused{}", since()));
        }
        return state;
    }
    match &*device.state {
        "stale" if !has_reading(device) => is_silent(Sign::Stale, "waiting"),
        "stale" => {
            let seen = device.last_seen_ms;
            let age = seen.map(|seen| words::old(now_ms.saturating_sub(seen)));
            is(Sign::Stale, "stale", age)
        }
        "online" => is(Sign::Online, "online", None),
        "paused" => State {
            silent: Some(since()),
            ..is(Sign::Paused, "paused", None)
        },
        "offline" => is_silent(Sign::Offline, "offline"),
        other => is(Sign::Unknown, words::visible(other).trim(), None),
    }
}

pub fn has_reading(device: &Device) -> bool {
    let gpus = device.gpus.iter().flat_map(|gpu| gpu.metrics.values());
    // Only hardware has no age.
    let mut all = device.metrics.values().chain(gpus);
    all.any(|metric| metric.age_ms.is_some())
}

/// A number, and whether somebody should look at it. The page has it in orange then.
#[derive(Clone, Copy)]
pub struct Reading {
    pub value: f64,
    pub is_high: bool,
}

/// What a machine says about itself. Without a value there is none here, and the reason is only on the page.
pub struct Readings {
    /// The one of the main GPU.
    pub gpu: Option<Reading>,
    pub cpu: Option<Reading>,
    pub ram: Option<Ram>,
    pub watts: Option<String>,
    /// Whether the watts are an estimate.
    pub is_estimated: bool,
    pub heat: Option<Heat>,
    /// The cost of an hour, and its unit.
    pub an_hour: Option<(String, &'static str)>,
}

pub struct Ram {
    pub used: String,
    /// All of it, as the unit.
    pub of: String,
    pub percent: String,
    pub is_high: bool,
}

pub struct Heat {
    /// A Mac can have only the word.
    pub degrees: Option<String>,
    /// Only if it is hot.
    pub word: Option<String>,
    pub is_high: bool,
}

pub type Metrics = BTreeMap<Cow<'static, str>, Metric>;

pub fn number(value: Value) -> f64 {
    match value {
        Value::Whole(value) => value as f64,
        Value::Real(value) => value,
    }
}

fn readings(device: &Device, price: Option<&Price>) -> Readings {
    let is_silent = card::is_silent(device);
    let read = |metrics: &Metrics, name: &str| {
        let Metric { value, high, .. } = metrics.get(name).filter(|_| !is_silent)?;
        Some(Reading {
            value: number((*value)?),
            is_high: *high,
        })
    };
    let of = |name| read(&device.metrics, name);
    let main = card::main_gpu(device);
    let of_gpu = |name| main.and_then(|gpu| read(&gpu.metrics, name));
    let is_high = |reading: Option<Reading>| reading.is_some_and(|reading| reading.is_high);

    let all = of("memory_total").filter(|all| all.value > 0.0);
    let ram = of("memory_used").zip(all);
    let ram = ram.map(|(part, all)| {
        let (used, of_all) = words::memory(part.value, all.value);
        Ram {
            used,
            of: of_all,
            percent: words::percent(part.value * 100.0 / all.value),
            is_high: part.is_high || is_high(of("memory_pressure")),
        }
    });
    let (gpu, degrees, level) = if card::is_mac(device) {
        let gpu = of_gpu("active_residency");
        (gpu, of("die_temperature"), of("thermal_state"))
    } else {
        let gpu = of_gpu("busiest_engine_usage");
        (gpu, of_gpu("temperature"), None)
    };
    let hot = level.filter(|level| level.is_high);
    let heat = (degrees.is_some() || hot.is_some()).then(|| Heat {
        // Cut like a percent, because this has a limit too.
        degrees: degrees.map(|degrees| degrees.value.floor().to_string()),
        word: hot.map(|level| words::heat(level.value)),
        is_high: is_high(degrees) || hot.is_some(),
    });
    let power = device.power.as_ref().filter(|_| !is_silent);
    let watts = power.map(|power| number(power.value));
    let cost = |watts| Some(words::cost_of(watts, price?.cents_per_kwh));
    Readings {
        gpu,
        cpu: of("cpu_usage"),
        ram,
        watts: watts.map(words::short),
        is_estimated: power.is_some_and(|power| power.status == "estimated"),
        heat,
        an_hour: watts.and_then(cost).map(words::an_hour),
    }
}

pub struct Alert {
    pub kind: String,
    /// The `id` of the machine.
    pub device: String,
    /// The name of the machine.
    pub name: String,
    /// The heat or the part of the memory in use, if it is about that.
    pub value: Option<String>,
    /// "since 14:09". Empty if this computer cannot say the time.
    pub since: String,
}

impl Alert {
    /// In the words of the page.
    pub fn text(&self) -> String {
        words::alert(&self.kind, &self.name)
    }
}

const ORDER: [&str; 4] = ["offline", "heat", "memory_pressure", "stale"];

fn alerts(all: &Devices) -> Vec<Alert> {
    let mut alerts: Vec<_> = all.alerts.iter().collect();
    let rank = |kind: &str| ORDER.iter().position(|known| *known == kind);
    alerts.sort_by_key(|alert| rank(&alert.kind).unwrap_or(ORDER.len()));
    let alert = |alert: &api::Alert| {
        let device = all.devices.iter().find(|device| device.id == alert.device);
        let readings = device.map(|device| readings(device, None));
        let since = |ms| words::clock(ms, all.now_ms).map(|time| format!("since {time}"));
        Alert {
            since: match alert.since_ms {
                Some(ms) => since(ms).unwrap_or_default(),
                None => "beginning not known".into(),
            },
            kind: alert.kind.to_string(),
            device: alert.device.clone(),
            name: words::name(device.map_or("", |device| &device.name)),
            value: readings.and_then(|own| match &*alert.kind {
                "heat" => own.heat?.degrees,
                "memory_pressure" => Some(own.ram?.percent),
                _ => None,
            }),
        }
    };
    alerts.into_iter().map(alert).collect()
}

/// The watts of all machines that are on, and what they cost. None if nobody knows. A cost is always an
/// estimate.
pub struct Sums {
    pub watts: Option<String>,
    /// Whether the watts are an estimate.
    pub is_estimated: bool,
    /// The cost of an hour, and its unit.
    pub an_hour: Option<(String, &'static str)>,
    /// The cost since midnight.
    pub today: Option<String>,
}

fn sums(all: &Devices) -> Sums {
    let Totals {
        power,
        energy_today,
        ..
    } = &all.totals;
    let number = |total: &Total| number(total.value);
    let cost = |total: &Option<Total>| {
        let price = all.price.as_ref()?.cents_per_kwh;
        Some(words::cost_of(number(total.as_ref()?), price))
    };
    Sums {
        watts: power.as_ref().map(|power| words::short(number(power))),
        is_estimated: power
            .as_ref()
            .is_some_and(|power| power.status == "estimated"),
        an_hour: cost(power).map(words::an_hour),
        today: cost(energy_today).map(words::dollars),
    }
}

#[cfg(test)]
mod tests {
    use super::super::card::{DASH, Field};
    use super::super::past::{self, Lines};
    use super::super::programs::{self, Choice, List, Sort, View};
    use super::*;
    use serde::Deserialize;
    use serde_json::{Value as Json, json};

    /// The page has a test that reads the same cases (web/tests/unit/shown.test.ts). So a change of a text here is
    /// red there, until both say the same.
    const CASES: &str = include_str!("../../../proto/tests/fixtures/shown.json");
    const DEVICES: &str = include_str!("../../../hub/tests/fixtures/devices.json");
    const HARD: &str = include_str!("../../../hub/tests/fixtures/devices-hard.json");

    #[derive(Deserialize)]
    struct Case {
        rule: String,
        #[serde(rename = "in")]
        from: Json,
        out: Json,
    }

    fn cost(value: &Json, price: &Json) -> f64 {
        words::cost_of(value.as_f64().unwrap(), price.as_f64().unwrap())
    }

    fn an_hour(cents: f64) -> String {
        let (value, unit) = words::an_hour(cents);
        format!("{value} {unit}")
    }

    /// All numbers from 0.00 to 99.99, but only those at which the text becomes another one.
    fn changes(text: impl Fn(f64) -> String) -> Json {
        let (mut last, mut all) = (String::new(), Vec::new());
        for value in (0..10_000).map(|number| f64::from(number) / 100.0) {
            let own = text(value);
            if own != last {
                all.push(format!("{value:.2}: {own}"));
                last = own;
            }
        }
        json!(all)
    }

    /// The sign and the words.
    fn said_state(device: &Device, all: &Devices) -> [String; 2] {
        let state = state(device, all.now_ms);
        [format!("{:?}", state.sign).to_lowercase(), state.text()]
    }

    fn said_sums(all: &Devices) -> Json {
        let sums = sums(all);
        let est = if sums.is_estimated { " est." } else { "" };
        let an_hour = sums
            .an_hour
            .map(|(value, unit)| format!("{value} {unit} est."));
        json!([
            sums.watts.map(|watts| format!("{watts} W{est}")),
            an_hour,
            sums.today
        ])
    }

    /// One of the two frozen answers of the hub, as it is.
    fn answer(name: &Json) -> Json {
        let text = match name.as_str().unwrap() {
            "devices" => DEVICES,
            "devices-hard" => HARD,
            name => panic!("no answer has the name {name}"),
        };
        let all: Devices = serde_json::from_str(text).unwrap();
        let machine = |device: &Device| {
            let [sign, word] = said_state(device, &all);
            [words::name(&device.name), sign, word]
        };
        let machines: Vec<_> = all.devices.iter().map(machine).collect();
        let readings: Vec<_> = all
            .devices
            .iter()
            .map(|device| said_readings(device, &all))
            .collect();
        json!({
            "machines": machines, "readings": readings, "alerts": said_alerts(&all), "sums": said_sums(&all)
        })
    }

    /// The page has the same order. A value in orange ends with an exclamation mark.
    fn said_readings(device: &Device, all: &Devices) -> Json {
        let own = readings(device, all.price.as_ref());
        let mark = |is_high| if is_high { "!" } else { "" };
        let percent = |of: Reading| words::percent(of.value) + mark(of.is_high);
        let ram = own.ram.as_ref();
        let est = if own.is_estimated { " est." } else { "" };
        let heat = own.heat.map(|heat| {
            let degrees = heat.degrees.map(|degrees| format!("{degrees} °C"));
            let parts: Vec<_> = [degrees, heat.word].into_iter().flatten().collect();
            parts.join(" ") + mark(heat.is_high)
        });
        json!([
            own.gpu.map(percent),
            own.cpu.map(percent),
            ram.map(|ram| format!("{} {}{}", ram.used, ram.of, mark(ram.is_high))),
            ram.map(|ram| ram.percent.clone() + mark(ram.is_high)),
            own.watts.map(|watts| format!("{watts} W{est}")),
            heat,
            own.an_hour.map(|(value, unit)| format!("{value} {unit}")),
        ])
    }

    fn readings_of(from: &Json) -> Json {
        let mut all: Json = serde_json::from_str(DEVICES).unwrap();
        let machine = from["machine"].as_u64().unwrap() as usize;
        for (path, change) in from["change"].as_object().unwrap() {
            let (place, name) = path.rsplit_once('/').unwrap();
            let place = all["devices"][machine].pointer_mut(place).unwrap();
            match change.as_object() {
                Some(values) => place[name].as_object_mut().unwrap().extend(values.clone()),
                // A machine can leave out a metric, but not a field of its own.
                None if path.contains("metrics") => {
                    drop(place.as_object_mut().unwrap().remove(name))
                }
                None => place[name] = change.clone(),
            }
        }
        let all: Devices = serde_json::from_value(all).unwrap();
        said_readings(&all.devices[machine], &all)
    }

    /// Year, month, day, hour and minute.
    #[cfg(target_os = "macos")]
    fn local(time: &Json) -> u64 {
        words::time_here(serde_json::from_value(time.clone()).unwrap())
    }

    #[cfg(target_os = "macos")]
    fn silent_of(from: &Json) -> Json {
        let mut all: Devices = serde_json::from_str(HARD).unwrap();
        all.now_ms = local(&from["now"]);
        let device = &mut all.devices[0];
        device.state = from["state"].as_str().unwrap().to_string().into();
        device.last_seen_ms = (!from["seen"].is_null()).then(|| local(&from["seen"]));
        device.problems = serde_json::from_value(from["problems"].clone()).unwrap();
        if from["readings"] == false {
            device.metrics.clear();
        }
        let State { word, silent, .. } = state(&all.devices[0], all.now_ms);
        json!(word + &silent.unwrap_or_default())
    }

    fn state_of(from: &Json) -> Json {
        let mut all: Devices = serde_json::from_str(HARD).unwrap();
        let device = &mut all.devices[0];
        device.state = from["state"].as_str().unwrap().to_string().into();
        let seen = from["seen_ms_ago"].as_i64();
        device.last_seen_ms = seen.map(|ago| all.now_ms.checked_add_signed(-ago).unwrap());
        device.problems = serde_json::from_value(from["problems"].clone()).unwrap();
        if from["readings"] == false {
            device.metrics.clear();
        }
        json!(said_state(&all.devices[0], &all))
    }

    fn alerts_of(from: &Json) -> Json {
        let mut all: Devices = serde_json::from_str(DEVICES).unwrap();
        for (device, name) in all
            .devices
            .iter_mut()
            .zip(from["names"].as_array().unwrap())
        {
            device.name = name.as_str().unwrap().into();
        }
        let alerts: Vec<(String, usize)> = serde_json::from_value(from["alerts"].clone()).unwrap();
        let alert = |(kind, index): (String, usize)| api::Alert {
            kind: kind.into(),
            device: match all.devices.get(index) {
                Some(device) => device.id.clone(),
                None => "unknown".into(),
            },
            since_ms: None,
            ports: Vec::new(),
        };
        all.alerts = alerts.into_iter().map(alert).collect();
        said_alerts(&all)
    }

    fn said_alerts(all: &Devices) -> Json {
        json!(alerts(all).iter().map(Alert::text).collect::<Vec<_>>())
    }

    fn sums_of(from: &Json) -> Json {
        let mut all: Json = serde_json::from_str(DEVICES).unwrap();
        for (path, value) in [
            ("/totals/power", &from["watts"]),
            ("/totals/energy_today", &from["watt_hours"]),
        ] {
            let sum = all.pointer_mut(path).unwrap();
            match value.is_null() {
                true => *sum = Json::Null,
                false => sum["value"] = value.clone(),
            }
        }
        if !from["watts"].is_null() {
            all["totals"]["power"]["status"] = from["status"].clone();
        }
        match from["cents"].is_null() {
            true => all["price"] = Json::Null,
            false => all["price"]["cents_per_kwh"] = from["cents"].clone(),
        }
        said_sums(&serde_json::from_value(all).unwrap())
    }

    /// A frozen answer with other values. A metric that is null is missing, and so is a value of it.
    fn changed(from: &Json) -> Devices {
        let text = match from["answer"].as_str().unwrap() {
            "devices" => DEVICES,
            _ => HARD,
        };
        let mut all: Json = serde_json::from_str(text).unwrap();
        for (path, change) in from["change"].as_object().unwrap() {
            let (place, name) = path.rsplit_once('/').unwrap();
            let place = all.pointer_mut(place).unwrap();
            let is_metric = path.contains("/metrics/");
            match change.as_object() {
                Some(values) => {
                    if !place[name].is_object() {
                        place[name] = json!({});
                    }
                    let own = place[name].as_object_mut().unwrap();
                    own.extend(values.clone());
                    own.retain(|_, value| !is_metric || !value.is_null());
                }
                None if is_metric && change.is_null() => {
                    place.as_object_mut().unwrap().remove(name);
                }
                None => place[name] = change.clone(),
            }
        }
        serde_json::from_value(all).unwrap()
    }

    fn said_field(field: &Field) -> String {
        let mut text = format!("{} {} {}", field.label, field.value, field.unit);
        text.truncate(text.trim_end().len());
        text += if field.is_estimated { " est." } else { "" };
        if let Some(bar) = field.bar {
            text += &format!(" [{}]", bar.min(100.0).round());
        }
        if !field.note.is_empty() {
            text += &format!(", {}", field.note);
        }
        text + if field.is_high { "!" } else { "" }
    }

    /// The page has fan and "Up" in the same place.
    fn said_foot(card: &Card) -> Vec<String> {
        let mark =
            |(text, is_high): &(String, bool)| text.clone() + if *is_high { "!" } else { "" };
        let fan = card.fan.as_ref().map(said_field);
        let up = card.up.as_ref().map(|up| format!("Up {up}"));
        let all = [fan, up].into_iter().flatten();
        all.chain(card.foot.iter().map(mark)).collect()
    }

    fn card_of(from: &Json) -> Json {
        let all = changed(from);
        let fleet = fleet(&all);
        let card = &fleet.machines[from["machine"].as_u64().unwrap() as usize].card;
        let [cpu, gpu, ram, fifth] = &card.bars;
        let numbers = [cpu, gpu, &card.heat, ram, fifth, &card.power].map(said_field);
        let cost = said_field(&card.cost).replace("Cost ", "");
        let parts: Vec<_> = card.parts.iter().map(said_field).collect();
        json!({
            "hardware": card.hardware.join(", "),
            "numbers": numbers,
            "cost": cost.trim_start_matches(DASH),
            // That of a silent machine has times, and the rule "foot" has those.
            "foot": if card.is_silent { vec![] } else { said_foot(card) },
            "parts": parts,
            "problem": card.problem,
        })
    }

    fn totals_of(from: &Json) -> Json {
        let say = |sum: &Sum| {
            let number = format!("{} {}", sum.value, sum.unit);
            let text = format!("{} | {} | {}", number.trim_end(), sum.below, sum.missing);
            text.trim_end().to_string()
        };
        let said: Vec<_> = fleet(&changed(from)).totals.iter().map(say).collect();
        json!(said)
    }

    #[cfg(target_os = "macos")]
    fn foot_of(from: &Json) -> Json {
        let mut all: Devices = serde_json::from_str(HARD).unwrap();
        all.now_ms = local(&from["now"]);
        let time = |of: &Json| (!of.is_null()).then(|| local(of));
        let device = &mut all.devices[0];
        device.state = from["state"].as_str().unwrap().to_string().into();
        device.last_seen_ms = time(&from["seen"]);
        let form = from["form"].as_str();
        device.facts.form_factor = form.map(|form| api::Fact {
            value: form.into(),
            source: "windows_power".into(),
        });
        if from["readings"] == false {
            device.metrics.clear();
        }
        let alert = from.get("alert").map(|since| api::Alert {
            kind: "offline".into(),
            device: device.id.clone(),
            since_ms: time(since),
            ports: Vec::new(),
        });
        all.alerts = alert.into_iter().collect();
        let fleet = fleet(&all);
        let mut said = vec![json!(said_foot(&fleet.machines[0].card))];
        said.extend(fleet.alerts.iter().map(|alert| json!(alert.since)));
        json!(said)
    }

    #[cfg(target_os = "macos")]
    fn gap_of(from: &Json) -> Json {
        let now_ms = local(&from["now"]);
        let breaks: Vec<(String, u64, u64)> =
            serde_json::from_value(from["breaks"].clone()).unwrap();
        let of = |(kind, ago, ms): (String, u64, u64)| {
            let to_ms = now_ms - ago;
            json!({"kind": kind, "from_ms": to_ms - ms, "to_ms": to_ms, "ms": ms})
        };
        let mut lines = Lines::default();
        lines.hear_history(history(
            now_ms - 300_000,
            now_ms,
            json!([]),
            breaks.into_iter().map(of).collect(),
        ));
        json!(lines.gap(now_ms).map_or(String::new(), |(_, text)| text))
    }

    #[cfg(target_os = "macos")]
    fn caption_of(from: &Json) -> Json {
        let now_ms = local(&from["now"]);
        let [end, seen] = ["end", "seen"].map(|name| now_ms - from[name].as_u64().unwrap());
        json!(past::caption(end, Some(seen), now_ms))
    }

    fn history(from_ms: u64, to_ms: u64, series: Json, breaks: Json) -> api::History {
        let all = json!({
            "device": "", "from_ms": from_ms, "to_ms": to_ms, "step_ms": 1_000, "series": series,
            "breaks": breaks,
        });
        serde_json::from_value(all).unwrap()
    }

    /// The line of the CPU of a machine, and when its history is due. All times are milliseconds after the same
    /// moment. An event has its value, the age of the value and its source, and a history has pieces with seconds and
    /// a source. All values are whole.
    fn points_of(steps: &Json) -> Json {
        const START: u64 = 1_800_000_000_000;
        let all: Devices = serde_json::from_str(DEVICES).unwrap();
        let mut device = all.devices[0].clone();
        device.metrics.retain(|name, _| name == "cpu_usage");
        (device.gpus, device.power) = (vec![], None);
        let mut lines = Lines::default();
        for step in steps.as_array().unwrap() {
            let now = START + step[1].as_u64().unwrap();
            match step[0].as_str().unwrap() {
                "begin" => lines.begin(now),
                "asked" => lines.asked(),
                "event" => {
                    let cpu = device.metrics.get_mut("cpu_usage").unwrap();
                    cpu.value = serde_json::from_value(step[2].clone()).unwrap();
                    cpu.age_ms = Some(step[3].as_u64().unwrap_or(0));
                    cpu.source = step[4].as_str().unwrap_or("one").to_string().into();
                    lines.hear(&device, now);
                }
                _ => {
                    let series = step.as_array().unwrap()[2..].iter().map(|one| {
                        let (source, pieces) = one.as_array().unwrap().split_first().unwrap();
                        json!({
                            "metric": "cpu_usage", "gpu": null, "sources": [source], "unit": "percent",
                            "status": "measured", "pieces": pieces,
                        })
                    });
                    lines.hear_history(history(START, now, series.collect(), json!([])));
                }
            }
        }
        let pieces = lines.kinds[0].iter().map(|piece| {
            let points = piece.points.iter();
            points
                .map(|(at, value)| (at - START, *value as u64))
                .collect()
        });
        let pieces: Vec<Vec<_>> = pieces.collect();
        json!({"pieces": pieces, "again": lines.again.map(|again| again - START)})
    }

    /// An invented machine with a list. Its name is its id, and each program has its name, its CPU usage and its GB.
    fn with_programs(name: &str, own: &Json) -> Device {
        let all: Json = serde_json::from_str(DEVICES).unwrap();
        let is_mac = own["platform"] == "macos";
        let mut device = all["devices"][if is_mac { 0 } else { 1 }].clone();
        let bytes = |gb: &Json| json!((gb.as_f64().unwrap() * f64::from(1 << 30)).round() as u64);
        match own.get("ram") {
            Some(Json::Null) => drop(
                device["metrics"]
                    .as_object_mut()
                    .unwrap()
                    .remove("memory_total"),
            ),
            Some(ram) => {
                device["metrics"]["memory_used"]["value"] = bytes(&ram[0]);
                device["metrics"]["memory_total"]["value"] = bytes(&ram[1]);
            }
            None => {}
        }
        (device["id"], device["name"], device["problems"]) = (json!(name), json!(name), json!([]));
        for name in ["state", "problems"] {
            if let Some(value) = own.get(name) {
                device[name] = value.clone();
            }
        }
        device["programs"] = own["programs"].clone();
        if let Some(programs) = device["programs"].as_object_mut() {
            for list in ["by_cpu", "by_memory"] {
                let rows = programs.get(list).and_then(Json::as_array).cloned();
                let row = |row: Json| json!({"name": row[0], "cpu_percent": row[1], "memory_bytes": bytes(&row[2])});
                let rows: Vec<_> = rows.unwrap_or_default().into_iter().map(row).collect();
                programs.insert(list.into(), json!(rows));
            }
            for (name, value) in [
                ("status", json!("measured")),
                ("source", json!("one")),
                ("scope", json!("machine")),
                ("age_ms", json!(600)),
                ("window_ms", json!(5_000)),
            ] {
                programs.entry(name).or_insert(value);
            }
        }
        serde_json::from_value(device).unwrap()
    }

    fn sort_of(name: &Json) -> Sort {
        match name.as_str().unwrap() {
            "cpu" => Sort::Cpu,
            "memory" => Sort::Memory,
            _ => Sort::Name,
        }
    }

    fn name_of_sort(sort: Sort) -> String {
        format!("{sort:?}").to_lowercase()
    }

    /// The list of the programs after each answer of the hub, in lines. A step has the seconds since the first one, and
    /// what is not as before.
    fn programs_of(steps: &Json) -> Json {
        let mut all: Devices = serde_json::from_str(DEVICES).unwrap();
        all.alerts.clear();
        let start = all.now_ms;
        let mut view = json!({"sort": "cpu", "tab": null, "isHidden": false, "isHeld": false});
        let mut before: Option<List> = None;
        let mut said = Vec::new();
        for step in steps.as_array().unwrap() {
            all.now_ms = start + (step["after"].as_f64().unwrap() * 1_000.0).round() as u64;
            if let Some(machines) = step["machines"].as_array() {
                let machine = |own: &Json| with_programs(own[0].as_str().unwrap(), &own[1]);
                all.devices = machines.iter().map(machine).collect();
            }
            if let Some(other) = step["view"].as_object() {
                view.as_object_mut().unwrap().extend(other.clone());
            }
            if let Some(pick) = step["pick"].as_array() {
                let is_it = |row: &programs::Row| {
                    [&row.program.device, &row.program.name]
                        == [pick[0].as_str().unwrap(), pick[1].as_str().unwrap()]
                };
                let list = before.as_mut().unwrap();
                while !list.rows.get(list.place).is_some_and(is_it) {
                    let place = list.place;
                    list.step(true);
                    assert_ne!(place, list.place);
                }
            }
            let own = View {
                sort: sort_of(&view["sort"]),
                tab: view["tab"].as_str(),
                is_hidden: view["isHidden"] == true,
                is_held: view["isHeld"] == true,
            };
            let list = programs::list(before.as_ref(), &all, &fleet(&all).machines, &own);
            let tabs = list.tabs.iter().map(|(id, count)| match count {
                Some(count) => format!(" | {id} {count}"),
                None => format!(" | {id}"),
            });
            let mut lines = vec![name_of_sort(list.sort)];
            if !list.tabs.is_empty() {
                lines[0] += &format!(" | All {}{}", list.count, tabs.collect::<String>());
            }
            for (place, row) in list.rows.iter().enumerate() {
                let sign = if list.is_there && place == list.place {
                    "> "
                } else {
                    ""
                };
                let size = format!("{} {}", row.size.0, row.size.1);
                let [cpu, memory] = row.bars.map(f64::round);
                let old = if row.is_old { " | old" } else { "" };
                lines.push(format!(
                    "{sign}{} | {} | {} | {} | {cpu} | {memory}{old}",
                    row.label,
                    row.program.device,
                    row.cpu,
                    size.trim()
                ));
            }
            lines.extend(list.notes.iter().map(|note| note.text(str::to_string)));
            lines.push(match &list.program {
                Some(Choice {
                    device,
                    name,
                    seen_ms,
                }) => {
                    format!(
                        "{name} | {device} | {} s",
                        (all.now_ms - seen_ms) as f64 / 1_000.0
                    )
                }
                None => "no choice".into(),
            });
            said.push(lines);
            before = Some(list);
        }
        json!(said)
    }

    /// The details of a program. `cpu` has the CPU usage of its machine in each second until the list was made.
    fn program_details(from: &Json) -> Json {
        let mut all: Devices = serde_json::from_str(DEVICES).unwrap();
        #[cfg(target_os = "macos")]
        if let Some(now) = from.get("now") {
            all.now_ms = local(now);
        }
        all.devices = vec![with_programs("Desk", &from["machine"])];
        let device = &all.devices[0];
        let age = device
            .programs
            .as_ref()
            .map_or(0, |programs| programs.age_ms);
        let cpu: Vec<f64> = from
            .get("cpu")
            .map_or(vec![], |cpu| serde_json::from_value(cpu.clone()).unwrap());
        let mut lines = Lines::default();
        lines.kinds[0] = past::line(all.now_ms - age + 1_000 - cpu.len() as u64 * 1_000, &cpu);
        let choice = Choice {
            device: "Desk".into(),
            name: from["name"].as_str().unwrap().into(),
            #[cfg(target_os = "macos")]
            seen_ms: from.get("seen").map_or(0, local),
            #[cfg(not(target_os = "macos"))]
            seen_ms: 0,
        };
        let now_ms = all.now_ms + from["later"].as_u64().unwrap_or(0);
        let machine = &fleet(&all).machines[0];
        let is_hidden = from["isHidden"] == true;
        let own = programs::details(
            &choice,
            device,
            machine,
            Some(&lines),
            &all,
            now_ms,
            is_hidden,
        );
        let bar = |name: &str, part: &programs::Part| {
            let number = format!("{name} {} {}", part.value, part.unit);
            format!(
                "{} [{}+{}]",
                number.trim_end(),
                part.percent.round(),
                part.rest.round()
            )
        };
        json!([
            own.label,
            bar("CPU", &own.cpu),
            bar("RAM", &own.ram),
            own.texts.join(" ")
        ])
    }

    /// An old name has a "~", what has to stay of a long one stands behind "|", and "!" is bright.
    fn servers_of(from: &Json) -> Json {
        let mut all: Devices = serde_json::from_str(HARD).unwrap();
        let device = &mut all.devices[0];
        let is_silent = from["silent"] == true;
        device.state = if is_silent { "offline" } else { "online" }.into();
        device.servers = serde_json::from_value(from["servers"].clone()).unwrap();
        if from["readings"] == false {
            device.metrics.clear();
        }
        let nothing =
            json!({"decode": "", "loaded": DASH, "disk": "", "names": [], "rows": [], "text": ""});
        let Some(mut own) = Models::new(device, all.now_ms, false) else {
            return nothing;
        };
        if from["hidden"] == true {
            own.hide();
        }
        let name = |one: &models::Name| {
            let (start, end) = &one.parts;
            let sign = if one.is_old { "~" } else { "" };
            let mark = if end.is_empty() { "" } else { "|" };
            format!("{sign}{start}{mark}{end}")
        };
        let row = |one: &models::Row| {
            let sign = if one.is_bright { "! " } else { "" };
            let mark = if one.text.is_empty() { "" } else { " | " };
            format!("{sign}{}{mark}{}", one.name, one.text)
        };
        json!({"decode": own.decode, "loaded": own.loaded, "disk": own.disk, "text": own.text,
            "names": own.names.iter().map(name).collect::<Vec<_>>(),
            "rows": own.rows.iter().map(row).collect::<Vec<_>>()})
    }

    #[test]
    fn the_terminal_says_what_the_page_says() {
        let cases: Vec<Case> = serde_json::from_str(CASES).unwrap();
        assert!(!cases.is_empty());
        let mut wrong = Vec::new();
        for Case { rule, from, out } in cases {
            let said = match &*rule {
                "watts" => json!(words::short(from.as_f64().unwrap())),
                "watts from 0.00 to 99.99" => changes(words::short),
                "cost of an hour" => json!(an_hour(cost(&from["watts"], &from["cents"]))),
                // At 20 cents, 50 W cost one cent.
                "cents an hour from 0.00 to 99.99" => {
                    changes(|cents| an_hour(words::cost_of(cents * 50.0, 20.0)))
                }
                "cost of a day" => {
                    json!(words::dollars(cost(&from["watt_hours"], &from["cents"])))
                }
                "percent" => json!(words::percent(from.as_f64().unwrap())),
                "memory" => {
                    let part = |index: usize| from[index].as_f64().unwrap();
                    let (used, of) = words::memory(part(0), part(1));
                    json!(format!("{used} {of}"))
                }
                "heat" => json!(words::heat(from.as_f64().unwrap())),
                "readings" => readings_of(&from),
                #[cfg(target_os = "macos")]
                "silent" => silent_of(&from),
                // Only a Mac can say the time so far.
                #[cfg(not(target_os = "macos"))]
                "silent" => out.clone(),
                "name" => json!(words::name(from.as_str().unwrap())),
                "state" => state_of(&from),
                "alerts" => alerts_of(&from),
                "sums" => sums_of(&from),
                "answer" => answer(&from),
                "energy" => {
                    let (value, unit) = words::energy(from.as_f64().unwrap());
                    json!(format!("{value} {unit}"))
                }
                "month" => json!(words::a_month(cost(&from["watts"], &from["cents"]))),
                "installed" => json!(words::installed(from.as_f64().unwrap())),
                "reason" => json!(words::reason(from.as_str())),
                "card" => card_of(&from),
                "totals" => totals_of(&from),
                #[cfg(target_os = "macos")]
                "foot" => foot_of(&from),
                "servers" => servers_of(&from),
                #[cfg(target_os = "macos")]
                "no answer" => json!(models::no_answer(from["age"].as_u64(), local(&from["now"]))),
                "model name" => {
                    let name = words::visible(from.as_str().unwrap());
                    json!(models::split(name.trim()))
                }
                "no speed" => {
                    let kinds = from.as_array().unwrap().iter();
                    json!(models::no_speed(kinds.map(|kind| kind.as_str().unwrap())))
                }
                "context" => json!(models::tokens(from.as_u64().unwrap())),
                "highest watts" => {
                    let watts: Vec<f64> = serde_json::from_value(from.clone()).unwrap();
                    json!(past::highest(&past::line(0, &watts)) as u64)
                }
                "points" => points_of(&from),
                "programs" => programs_of(&from),
                "next sort" => json!(name_of_sort(sort_of(&from[0]).next(from[1] == true))),
                "program" => program_details(&from),
                #[cfg(target_os = "macos")]
                "program that left" => program_details(&from),
                #[cfg(target_os = "macos")]
                "gap" => gap_of(&from),
                #[cfg(target_os = "macos")]
                "caption" => caption_of(&from),
                #[cfg(not(target_os = "macos"))]
                "foot" | "gap" | "caption" | "program that left" | "no answer" => out.clone(),
                _ => panic!("nobody here knows the rule \"{rule}\""),
            };
            if said != out {
                wrong.push(format!("{rule} {from}: {said} instead of {out}"));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn an_alert_has_the_number_that_it_is_about() {
        let mut all: Devices = serde_json::from_str(DEVICES).unwrap();
        let said = |all: &Devices| {
            let alerts = alerts(all).into_iter();
            alerts.map(|alert| alert.value).collect::<Vec<_>>()
        };
        assert_eq!(said(&all), [Some("51".into()), Some("62%".into())]);
        // It lasts for some time after the last value.
        all.devices[0].metrics.clear();
        assert_eq!(said(&all), [None, None]);
        let all: Devices = serde_json::from_str(HARD).unwrap();
        assert_eq!(said(&all), [None]);
    }
}

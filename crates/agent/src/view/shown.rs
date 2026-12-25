//! What a terminal shows of an answer of the hub, by the rules of the page.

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
}

pub fn fleet(all: &Devices) -> Fleet {
    let machine = |device: &Device| Machine {
        id: device.id.clone(),
        name: words::name(&device.name),
        state: state(device, all.now_ms),
        has_alert: all.alerts.iter().any(|alert| alert.device == device.id),
        readings: readings(device, all.price.as_ref()),
    };
    Fleet {
        machines: all.devices.iter().map(machine).collect(),
        alerts: alerts(all),
        sums: sums(all),
    }
}

pub struct Machine {
    pub id: String,
    pub name: String,
    pub state: State,
    pub has_alert: bool,
    pub readings: Readings,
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

fn has_reading(device: &Device) -> bool {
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

type Metrics = BTreeMap<Cow<'static, str>, Metric>;

fn number(value: Value) -> f64 {
    match value {
        Value::Whole(value) => value as f64,
        Value::Real(value) => value,
    }
}

fn readings(device: &Device, price: Option<&Price>) -> Readings {
    let read = |metrics: &Metrics, name: &str| {
        let Metric { value, high, .. } = metrics.get(name)?;
        Some(Reading {
            value: number((*value)?),
            is_high: *high,
        })
    };
    let of = |name| read(&device.metrics, name);
    let main = device.main_gpu.as_ref();
    let main = main.and_then(|key| device.gpus.iter().find(|gpu| gpu.key == *key));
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
    let (gpu, degrees, level) = if device.platform.as_deref() == Some("macos") {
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
    let power = device.power.as_ref();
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
        Alert {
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

    /// The times are those of the computer that runs the test: year, month, day, hour and minute.
    #[cfg(target_os = "macos")]
    fn local(time: &Json) -> u64 {
        let part = |index: usize| i32::try_from(time[index].as_i64().unwrap()).unwrap();
        // SAFETY: zeros are a valid `tm`.
        let mut local = unsafe { std::mem::zeroed::<libc::tm>() };
        (local.tm_year, local.tm_mon, local.tm_mday) = (part(0) - 1_900, part(1) - 1, part(2));
        (local.tm_hour, local.tm_min, local.tm_isdst) = (part(3), part(4), -1);
        // SAFETY: it points to a value that lives until the end of the call.
        u64::try_from(unsafe { libc::mktime(&mut local) }).unwrap() * 1_000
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
